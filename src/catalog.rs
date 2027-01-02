//! On-demand, offline search of saved notes. Run on a background executor.
//! No index or UI tree: retain one bounded note, the open directory branch and
//! the first page of hits, regardless of the number of files in the library.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use percent_encoding::percent_decode_str;
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

use crate::markdown::strip_frontmatter;

const MAX_HITS: usize = 200;
const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_OPEN_DIRS: usize = 64;
const MAX_TAGS_SHOWN: usize = 8;
const LITERAL_BATCH_BYTES: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Files,
    Text,
    Tags,
    Backlinks,
}

/// Applies only to literal, line-oriented `Mode::Text` searches.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextCase {
    #[default]
    Sensitive,
    /// Compare Unicode lowercase scalars, as in the in-document finder.
    Insensitive,
}

#[derive(Clone, Debug)]
pub struct Hit {
    pub path: PathBuf,
    /// One-based source line, or zero for a path-only result.
    pub line: usize,
    pub snippet: String,
}

#[derive(Clone, Debug, Default)]
pub struct Results {
    pub hits: Vec<Hit>,
    /// Unreadable, invalid, oversized or excluded entries; a pruned subtree counts once.
    pub skipped: usize,
    /// At least one more result existed beyond the result limit.
    pub truncated: bool,
}

impl Results {
    fn push(&mut self, path: &Path, line: usize, snippet: String) {
        if self.hits.len() == MAX_HITS {
            self.truncated = true;
        } else {
            self.hits.push(Hit {
                path: path.to_owned(),
                line,
                snippet,
            });
        }
    }
}

fn check(cancel: &AtomicBool) -> io::Result<()> {
    if cancel.load(Ordering::Relaxed) {
        Err(io::ErrorKind::Interrupted.into())
    } else {
        Ok(())
    }
}

fn is_note(path: &Path) -> bool {
    path.extension().is_some_and(|ext| {
        ["md", "markdown", "mdown", "mkd", "mdx"]
            .iter()
            .any(|suffix| ext.eq_ignore_ascii_case(suffix))
    })
}

fn excluded(entry: &fs::DirEntry, kind: fs::FileType, all_names: bool) -> bool {
    let name = entry.file_name();
    if ((!all_names || kind.is_dir()) && name.as_encoded_bytes().starts_with(b"."))
        || (!kind.is_dir() && !kind.is_file())
    {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Always skip reparse points. Only filename searches may include hidden files.
        let mask = if all_names && kind.is_file() {
            0x400
        } else {
            0x2 | 0x400
        };
        if !entry
            .metadata()
            .is_ok_and(|m| m.file_attributes() & mask == 0)
        {
            return true;
        }
    }
    kind.is_dir()
        && [
            "trash",
            "$RECYCLE.BIN",
            "System Volume Information",
            "node_modules",
        ]
        .iter()
        .any(|dir| name.eq_ignore_ascii_case(dir))
}

/// Search visible library paths without ever reading file contents. Show All
/// includes non-note and dot files, but never descends into hidden directories.
pub fn search_names(
    root: &Path,
    query: &str,
    show_all: bool,
    cancel: &AtomicBool,
) -> io::Result<Results> {
    check(cancel)?;
    if query.is_empty() {
        return Ok(Results::default());
    }
    let absolute = std::path::absolute(root)?;
    let filter = query.replace('\\', "/").to_lowercase();
    scan(
        absolute.components().as_path(),
        cancel,
        show_all,
        |path, relative, results| {
            if relative
                .to_string_lossy()
                .replace('\\', "/")
                .to_lowercase()
                .contains(&filter)
            {
                results.push(path, 0, String::new());
            }
            Ok(())
        },
    )
}

/// Case-sensitive, literal source lines in `Text`; case-insensitive filters
/// otherwise. Empty Files/Text searches and Backlinks without a current note
/// return no hits. Cancellation returns `ErrorKind::Interrupted`, never stale hits.
pub fn search(
    root: &Path,
    mode: Mode,
    query: &str,
    current: Option<&Path>,
    cancel: &AtomicBool,
) -> io::Result<Results> {
    search_with_text_case(root, mode, query, current, TextCase::Sensitive, cancel)
}

/// Like [`search`], with a choice of case matching for [`Mode::Text`].
/// Other modes retain their usual filters regardless of `text_case`.
/// Insensitive queries are limited to 4 KiB, like in-document Find.
pub fn search_with_text_case(
    root: &Path,
    mode: Mode,
    query: &str,
    current: Option<&Path>,
    text_case: TextCase,
    cancel: &AtomicBool,
) -> io::Result<Results> {
    check(cancel)?;
    if mode == Mode::Files {
        return search_names(root, query, false, cancel);
    }
    if mode == Mode::Text && query.is_empty() {
        return Ok(Results::default());
    }
    // Remove a trailing separator before symlink_metadata: on Unix `link/`
    // would otherwise dereference even the last component of the root.
    let absolute: PathBuf = std::path::absolute(root)?.components().collect();
    let current = current.and_then(|path| {
        let relative = if path.is_absolute() {
            path.strip_prefix(&absolute).ok()?
        } else {
            path.strip_prefix(root).unwrap_or(path)
        };
        resolve(Path::new(""), relative)
    });
    if mode == Mode::Backlinks && current.is_none() {
        return Ok(Results::default());
    }
    let filter = match mode {
        Mode::Text => String::new(),
        Mode::Tags => query.trim().trim_start_matches('#').to_lowercase(),
        _ => query.replace('\\', "/").to_lowercase(),
    };
    let mut folded = if mode == Mode::Text && text_case == TextCase::Insensitive {
        Some(FoldedPattern::new(query, cancel)?)
    } else {
        None
    };
    let mut bytes = Vec::new();
    scan(&absolute, cancel, false, |path, relative, results| {
        let matches_path = || {
            filter.is_empty()
                || relative
                    .to_string_lossy()
                    .replace('\\', "/")
                    .to_lowercase()
                    .contains(&filter)
        };
        if mode == Mode::Backlinks && current.as_deref().is_some_and(|p| same_path(relative, p)) {
            return Ok(());
        }
        let text = if let Ok(text) = read_note(path, &mut bytes, cancel) {
            text
        } else {
            check(cancel)?;
            results.skipped += 1;
            return Ok(());
        };
        match mode {
            Mode::Files => unreachable!("filename scans never read content"),
            Mode::Text => text_hits(text, query, &mut folded, path, cancel, results)?,
            Mode::Tags => {
                if let Some((line, tags)) = note_tags(text, &filter, cancel)? {
                    results.push(path, line, tags);
                }
            }
            Mode::Backlinks => backlinks(
                text,
                path,
                relative,
                current.as_deref().expect("checked above"),
                if matches_path() { "" } else { &filter },
                cancel,
                results,
            )?,
        }
        Ok(())
    })
}

fn text_hits(
    text: &str,
    query: &str,
    folded: &mut Option<FoldedPattern>,
    path: &Path,
    cancel: &AtomicBool,
    results: &mut Results,
) -> io::Result<()> {
    let possible = match folded {
        None => may_contain_match(text, cancel, |batch| batch.contains(query))?,
        Some(pattern) => match &mut pattern.ascii_probe {
            Some(probe) => may_contain_match(text, cancel, |batch| probe.possible(batch))?,
            None => true,
        },
    };
    if !possible {
        return Ok(());
    }
    for (index, line) in text.lines().enumerate() {
        check(cancel)?;
        let start = match folded {
            Some(pattern) => pattern.find(line, cancel)?,
            None => line.find(query),
        };
        if let Some(start) = start {
            results.push(path, index + 1, snippet(line, start));
            if results.truncated {
                break;
            }
        }
    }
    Ok(())
}

// Reject misses in batches instead of starting a search on every line. Cut
// only at LF so a literal within a line can never straddle two batches.
// On a long line defer to the normal matcher, as for any possible hit.
fn may_contain_match(
    mut text: &str,
    cancel: &AtomicBool,
    mut possible: impl FnMut(&str) -> bool,
) -> io::Result<bool> {
    loop {
        check(cancel)?;
        let end = text.floor_char_boundary(LITERAL_BATCH_BYTES);
        if possible(&text[..end]) {
            return Ok(true);
        }
        if end == text.len() {
            return Ok(false);
        }
        let Some(lf) = text[..end].rfind('\n') else {
            return Ok(true);
        };
        text = &text[lf + 1..];
    }
}

// Stream lowercase scalars through KMP without copying even a single long
// line. The ring maps matches back to original UTF-8 boundaries: mappings
// can shrink (K -> k) or expand (İ -> i + combining dot).
struct FoldedPattern {
    ascii_probe: Option<AsciiProbe>,
    needle: Vec<char>,
    prefix: Vec<u32>,
    starts: Vec<u32>,
}

// Only these non-ASCII characters can produce an ASCII scalar under
// char::to_lowercase. Fall back to the original matcher for the entire note
// if either occurs. A test checks the full Unicode table on toolchain updates.
const ASCII_ALIASES: [char; 2] = ['İ', 'K'];

struct AsciiProbe {
    lower: String,
    scratch: String,
}

impl AsciiProbe {
    fn possible(&mut self, batch: &str) -> bool {
        self.scratch.clear();
        self.scratch.push_str(batch);
        self.scratch.make_ascii_lowercase();
        self.scratch.contains(&self.lower) || ASCII_ALIASES.iter().any(|&ch| batch.contains(ch))
    }
}

impl FoldedPattern {
    fn new(query: &str, cancel: &AtomicBool) -> io::Result<Self> {
        // At most 48 KiB across the three tables, even on a large paste.
        if query.len() > 4096 || query.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Use 1–4096 bytes for case-insensitive search, or enable Match case.",
            ));
        }
        let mut needle = Vec::new();
        let mut prefix = Vec::<u32>::new();
        let mut matched = 0;
        for (i, ch) in query.chars().flat_map(char::to_lowercase).enumerate() {
            if i.is_multiple_of(4096) {
                check(cancel)?;
            }
            while matched > 0 && needle[matched] != ch {
                matched = prefix[matched - 1] as usize;
            }
            if i > 0 && needle[matched] == ch {
                matched += 1;
            }
            needle.push(ch);
            prefix.push(matched as u32);
        }
        Ok(Self {
            ascii_probe: query.is_ascii().then(|| AsciiProbe {
                lower: query.to_ascii_lowercase(),
                scratch: String::with_capacity(LITERAL_BATCH_BYTES),
            }),
            starts: vec![0; needle.len()],
            needle,
            prefix,
        })
    }

    fn find(&mut self, line: &str, cancel: &AtomicBool) -> io::Result<Option<usize>> {
        let mut matched = 0;
        let mut cursor = 0;
        for (offset, c) in line.char_indices() {
            if offset % 4096 < 4 {
                check(cancel)?;
            }
            // With no pending prefix, an ASCII miss cannot contribute to
            // the match or its source offsets. Still fold every non-ASCII
            // scalar: even an ASCII query can match K or part of İ.
            if matched == 0 && c.is_ascii() && c.to_ascii_lowercase() != self.needle[0] {
                continue;
            }
            for ch in c.to_lowercase() {
                self.starts[cursor] = offset as u32;
                cursor += 1;
                if cursor == self.needle.len() {
                    cursor = 0;
                }
                while matched > 0 && self.needle[matched] != ch {
                    matched = self.prefix[matched - 1] as usize;
                }
                if self.needle[matched] == ch {
                    matched += 1;
                    if matched == self.needle.len() {
                        return Ok(Some(self.starts[cursor] as usize));
                    }
                }
            }
        }
        Ok(None)
    }
}

fn scan(
    root: &Path,
    cancel: &AtomicBool,
    all_names: bool,
    mut visit: impl FnMut(&Path, &Path, &mut Results) -> io::Result<()>,
) -> io::Result<Results> {
    let mut results = Results::default();
    let meta = fs::symlink_metadata(root)?;
    if !meta.is_dir() {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    // Stream even very wide directories. Don't sort or materialize siblings
    // when the open-directory limit is reached; report the skipped subtree.
    let mut dirs = vec![fs::read_dir(root)?];
    while let Some(dir) = dirs.last_mut() {
        check(cancel)?;
        let Some(next) = dir.next() else {
            dirs.pop();
            continue;
        };
        let Ok((entry, kind)) = next.and_then(|e| e.file_type().map(|kind| (e, kind))) else {
            results.skipped += 1;
            continue;
        };
        if excluded(&entry, kind, all_names) {
            results.skipped += 1;
            continue;
        }
        let path = entry.path();
        if kind.is_dir() {
            if dirs.len() == MAX_OPEN_DIRS {
                results.skipped += 1;
            } else {
                match fs::read_dir(path) {
                    Ok(children) => dirs.push(children),
                    Err(_) => results.skipped += 1,
                }
            }
            continue;
        }
        if !all_names && !is_note(&path) {
            continue;
        }
        let relative = path.strip_prefix(root).expect("read_dir child of root");
        visit(&path, relative, &mut results)?;
        if results.truncated {
            break;
        }
    }
    results
        .hits
        .sort_unstable_by(|a, b| a.path.cmp(&b.path).then(a.line.cmp(&b.line)));
    check(cancel)?;
    Ok(results)
}

fn open_note(path: &Path) -> io::Result<File> {
    let mut options = File::options();
    options.read(true);
    // The entry may change between read_dir and open. On desktop targets
    // also reject a replacement link at open time and never block on a FIFO.
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(crate::file_flags::REGULAR);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x00200000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    options.open(path)
}

fn read_note<'a>(path: &Path, bytes: &'a mut Vec<u8>, cancel: &AtomicBool) -> io::Result<&'a str> {
    let mut file = open_note(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > MAX_BYTES as u64 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    bytes.clear();
    bytes.reserve(meta.len() as usize);
    // Also enforce the cap if a writer grows the file after the metadata check.
    loop {
        check(cancel)?;
        let chunk = (MAX_BYTES + 1 - bytes.len()).min(64 * 1024);
        let read = file.by_ref().take(chunk as u64).read_to_end(bytes)?;
        if bytes.len() > MAX_BYTES {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if read < chunk {
            break;
        }
    }
    if bytes
        .iter()
        .any(|&b| b < b' ' && !matches!(b, b'\t' | b'\r' | b'\n'))
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    // `str::lines` handles CRLF. Normalize lone CRs without copying the note.
    if bytes.contains(&b'\r') {
        for i in 0..bytes.len() {
            if bytes[i] == b'\r' && bytes.get(i + 1) != Some(&b'\n') {
                bytes[i] = b'\n';
            }
        }
    }
    let text = std::str::from_utf8(bytes).map_err(|_| io::ErrorKind::InvalidData)?;
    Ok(text.strip_prefix('\u{feff}').unwrap_or(text))
}

fn snippet(line: &str, start: usize) -> String {
    let left = line[..start]
        .char_indices()
        .rev()
        .nth(31)
        .map_or(0, |(i, _)| i);
    let right = line[start..]
        .char_indices()
        .nth(128)
        .map_or(line.len(), |(i, _)| start + i);
    let prefix = if left > 0 { "…" } else { "" };
    let suffix = if right < line.len() { "…" } else { "" };
    format!("{prefix}{}{suffix}", &line[left..right])
}

// Keep the parser's interpretation of links, code, math and tables in sync
// with the reader. The offset iterator gives *source* locations, not DOM text.
fn markdown(body: &str) -> Parser<'_> {
    Parser::new_ext(
        body,
        Options::ENABLE_TABLES
            | Options::ENABLE_STRIKETHROUGH
            | Options::ENABLE_TASKLISTS
            | Options::ENABLE_FOOTNOTES
            | Options::ENABLE_MATH,
    )
}

/// Resolve a relative destination lexically within the vault. Never open,
/// canonicalize, fetch, or fall back to the basename of a link target.
fn resolve(base: &Path, relative: &Path) -> Option<PathBuf> {
    let mut out = base.to_owned();
    for part in relative.components() {
        match part {
            Component::Normal(part) => out.push(part),
            Component::CurDir => (),
            Component::ParentDir if out.pop() => (),
            _ => return None,
        }
    }
    Some(out)
}

fn same_path(a: &Path, b: &Path) -> bool {
    #[cfg(windows)]
    {
        a == b || a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

fn links_to(parent: &Path, url: &str, current: &Path) -> bool {
    let encoded = url.split(['?', '#']).next().unwrap_or_default();
    let Ok(path) = percent_decode_str(encoded).decode_utf8() else {
        return false;
    };
    if path.is_empty() || path.contains([':', '\0']) || path.starts_with(['/', '\\']) {
        return false;
    }
    resolve(parent, Path::new(path.as_ref())).is_some_and(|target| same_path(&target, current))
}

fn backlinks(
    text: &str,
    path: &Path,
    relative: &Path,
    current: &Path,
    filter: &str,
    cancel: &AtomicBool,
    results: &mut Results,
) -> io::Result<()> {
    let body = strip_frontmatter(text);
    if !body.contains('[') || !body.contains(']') {
        return Ok(());
    }
    let parent = relative.parent().unwrap_or(Path::new(""));
    let mut lines = text.split_inclusive('\n').enumerate();
    let mut next = 0;
    let mut images = 0usize;
    check(cancel)?;
    for (event, range) in markdown(body).into_offset_iter() {
        check(cancel)?;
        // Alt text can itself contain syntactically valid links.
        let dest_url = match event {
            Event::Start(Tag::Image { .. }) => {
                images += 1;
                continue;
            }
            Event::End(TagEnd::Image) => {
                images -= 1;
                continue;
            }
            Event::Start(Tag::Link { dest_url, .. }) if images == 0 => dest_url,
            _ => continue,
        };
        let offset = text.len() - body.len() + range.start;
        if offset < next || !links_to(parent, &dest_url, current) {
            continue;
        }
        // Advance once through the source, coalescing repeated links on a
        // single line without constructing a line-offset table for every note.
        for (i, source) in lines.by_ref() {
            check(cancel)?;
            let start = next;
            next += source.len();
            if offset < next {
                let line = source.trim_end_matches(['\r', '\n']);
                if filter.is_empty() || line.to_lowercase().contains(filter) {
                    results.push(path, i + 1, snippet(line, offset - start));
                }
                break;
            }
        }
        if results.truncated {
            break;
        }
    }
    Ok(())
}

struct Tags<'a> {
    filter: &'a str,
    first: usize,
    labels: Vec<&'a str>,
}

impl<'a> Tags<'a> {
    fn add(&mut self, label: &'a str, offset: usize) {
        let label = label.trim().trim_start_matches('#');
        if self.labels.len() > MAX_TAGS_SHOWN
            || label.is_empty()
            || (!self.filter.is_empty() && !label.to_lowercase().contains(self.filter))
            || self.labels.contains(&label)
        {
            return;
        }
        if self.labels.is_empty() {
            self.first = offset;
        }
        self.labels.push(label);
    }

    fn summary(&self) -> String {
        let mut out = String::new();
        for label in self.labels.iter().take(MAX_TAGS_SHOWN) {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push('#');
            out.extend(label.chars().take(40));
            if label.chars().nth(40).is_some() {
                out.push('…');
            }
        }
        if self.labels.len() > MAX_TAGS_SHOWN {
            out.push_str(" …");
        }
        out
    }
}

/// Common top-level YAML `tags` scalars, inline lists and dash lists. This
/// intentionally does not interpret arbitrary YAML objects or aliases.
fn yaml_tags<'a>(front: &'a str, tags: &mut Tags<'a>, cancel: &AtomicBool) -> io::Result<()> {
    let mut list = false;
    let mut offset = 0;
    for source in front.split_inclusive('\n') {
        check(cancel)?;
        let start = offset;
        offset += source.len();
        let line = source.trim_end();
        if line.is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let value = if list && line.trim_start().starts_with("- ") {
            &line.trim_start()[2..]
        } else {
            list = false;
            let Some((key, value)) = line.split_once(':') else {
                continue;
            };
            if !["tag", "tags"]
                .iter()
                .any(|k| key.trim_end().eq_ignore_ascii_case(k))
            {
                continue;
            }
            if value.trim().is_empty() || value.trim_start().starts_with('#') {
                list = true;
                continue;
            }
            value
        };
        if value.trim_start().starts_with('#') {
            continue;
        }
        let value = value.split_once(" #").map_or(value, |(v, _)| v).trim();
        for item in value.trim_matches(['[', ']']).split(',') {
            check(cancel)?;
            if tags.labels.len() > MAX_TAGS_SHOWN {
                return Ok(());
            }
            let item = item.trim();
            if item.starts_with(['\'', '"']) {
                tags.add(item.trim_matches(['\'', '"']), start);
            } else {
                for token in item.split_whitespace() {
                    check(cancel)?;
                    tags.add(token, start);
                    if tags.labels.len() > MAX_TAGS_SHOWN {
                        return Ok(());
                    }
                }
            }
        }
    }
    Ok(())
}

fn starts_tag(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn note_tags(text: &str, filter: &str, cancel: &AtomicBool) -> io::Result<Option<(usize, String)>> {
    let body = strip_frontmatter(text);
    let front_len = text.len() - body.len();
    let mut tags = Tags {
        filter,
        first: 0,
        labels: Vec::new(),
    };
    yaml_tags(&text[..front_len], &mut tags, cancel)?;
    // Most notes contain headings but no hashtags. Don't build a Markdown
    // parse tree unless the body contains at least one plausible tag.
    if tags.labels.len() <= MAX_TAGS_SHOWN
        && body
            .match_indices('#')
            .any(|(i, _)| body[i + 1..].starts_with(starts_tag))
    {
        check(cancel)?;
        let mut code = false;
        for (event, range) in markdown(body).into_offset_iter() {
            check(cancel)?;
            match event {
                Event::Start(Tag::CodeBlock(_)) => code = true,
                Event::End(TagEnd::CodeBlock) => code = false,
                Event::Text(_) if !code => {
                    for (i, _) in body[range.clone()].match_indices('#') {
                        check(cancel)?;
                        let pos = range.start + i;
                        if body[..pos]
                            .ends_with(|c: char| c.is_alphanumeric() || "_/#\\".contains(c))
                        {
                            continue;
                        }
                        let tail = &body[pos + 1..range.end];
                        let end = tail
                            .find(|c: char| !c.is_alphanumeric() && !"_-/".contains(c))
                            .unwrap_or(tail.len());
                        let label = tail[..end].trim_end_matches(['-', '/']);
                        if label.starts_with(starts_tag) {
                            tags.add(label, front_len + pos);
                        }
                        if tags.labels.len() > MAX_TAGS_SHOWN {
                            break;
                        }
                    }
                }
                _ => (),
            }
            if tags.labels.len() > MAX_TAGS_SHOWN {
                break;
            }
        }
    }
    if tags.labels.is_empty() {
        return Ok(None);
    }
    let line = text[..tags.first].bytes().filter(|&b| b == b'\n').count() + 1;
    Ok(Some((line, tags.summary())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    struct Vault(PathBuf);

    impl Vault {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let root =
                std::env::temp_dir().join(format!("gpmd-catalog-{}-{id}", std::process::id()));
            fs::create_dir(&root).unwrap();
            Self(root)
        }

        fn put(&self, name: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
            let path = self.0.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, bytes).unwrap();
            path
        }

        fn find(&self, mode: Mode, query: &str) -> Results {
            search(&self.0, mode, query, None, &AtomicBool::new(false)).unwrap()
        }

        fn insensitive(&self, query: &str) -> Results {
            search_with_text_case(
                &self.0,
                Mode::Text,
                query,
                None,
                TextCase::Insensitive,
                &AtomicBool::new(false),
            )
            .unwrap()
        }

        fn links(&self, path: &Path, filter: &str) -> Vec<Hit> {
            search(
                &self.0,
                Mode::Backlinks,
                filter,
                Some(path),
                &AtomicBool::new(false),
            )
            .unwrap()
            .hits
        }
    }

    impl Drop for Vault {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    #[ignore = "disposable library benchmark; see docs/search-bench.md"]
    fn synthetic_library_benchmark() {
        use std::time::{Duration, Instant};

        fn measure(label: &str, mut sample: impl FnMut() -> Duration) {
            sample(); // Warm up, including filesystem caches.
            let mut times: [_; 5] = std::array::from_fn(|_| sample());
            times.sort_unstable();
            println!("{label}: median {:?}, max {:?}", times[2], times[4]);
        }

        let v = Vault::new();
        let target = v.put("manual.md", "# Reference\n");
        let body = concat!(
            "## PWM capture\n\n",
            "采样窗口：检查电机转速与相位，记录波形。\n\n",
            "```c\n",
            "TIM1_CCR1 = 128;\nTIM1_CCR2 = 256;\n",
            "if (status & READY) capture(channel);\n",
            "```\n\n",
            "| channel | time (us) |\n| --- | --- |\n| ADC1 | 14 |\n\n",
        )
        .repeat(128);
        let mut bytes = 0;
        let count = if std::env::var_os("GPMD_LARGE_CATALOG").is_some() {
            4096
        } else {
            512
        };
        // Hold the number of hits constant so even the larger run scans all notes.
        let stride = count / 32;
        for i in 0..count {
            let mut text = format!("# 记录 {i}\n\n{body}");
            let name = if i % stride == 0 { "Scope" } else { "Log" };
            match i % stride {
                0 => text.push_str("过流保护：TIM1_CCR4 = 32;\n"),
                1 => text.push_str("tim1_ccr4 = 64;\n"),
                2 => text.push_str("标签：#Motor\n"),
                3 => text.push_str("[参考](../manual.md)\n"),
                4 => text.push_str("#Other [记录](../other.md)\n"),
                _ => (),
            }
            if i % 3 == 0 {
                text = format!("\u{feff}{}", text.replace('\n', "\r\n"));
            }
            bytes += text.len();
            v.put(&format!("测量{:02}/{name}-{i:04}.md", i / 32), text);
        }
        println!("{count} notes ({bytes} bytes) + manual.md");

        use TextCase::{Insensitive, Sensitive};
        // Isolate the matching cost from filesystem and decoding variance.
        for (query, case) in [
            ("过流", Sensitive),
            ("TIM1_CCR4", Sensitive),
            ("TIM1_CCR4", Insensitive),
        ] {
            let cancel = AtomicBool::new(false);
            let mut folded =
                (case == Insensitive).then(|| FoldedPattern::new(query, &cancel).unwrap());
            let mut result = Results::default();
            measure(&format!("in-memory miss {query} {case:?}"), || {
                let start = Instant::now();
                for _ in 0..count {
                    text_hits(
                        std::hint::black_box(&body),
                        query,
                        &mut folded,
                        &target,
                        &cancel,
                        &mut result,
                    )
                    .unwrap();
                }
                let elapsed = start.elapsed();
                assert!(result.hits.is_empty());
                elapsed
            });
        }
        for (mode, query, case, expected) in [
            (Mode::Files, "scope", Sensitive, 32),
            (Mode::Text, "过流", Sensitive, 32),
            (Mode::Text, "TIM1_CCR4", Sensitive, 32),
            (Mode::Text, "TIM1_CCR4", Insensitive, 64),
            (Mode::Tags, "#motor", Sensitive, 32),
            (Mode::Backlinks, "", Sensitive, 32),
        ] {
            let label = if mode == Mode::Text {
                format!("Text {query} {case:?} ({expected})")
            } else {
                format!("{mode:?} {query} ({expected})")
            };
            measure(&label, || {
                let cancel = AtomicBool::new(false);
                let start = Instant::now();
                let result =
                    search_with_text_case(&v.0, mode, query, Some(&target), case, &cancel).unwrap();
                let elapsed = start.elapsed();
                assert_eq!(result.hits.len(), expected);
                assert!(!result.truncated && result.skipped == 0);
                elapsed
            });
        }
        measure("cancel to Interrupted (insensitive TIM1_CCR4)", || {
            let cancel = AtomicBool::new(false);
            std::thread::scope(|scope| {
                let timer = scope.spawn(|| {
                    std::thread::sleep(Duration::from_millis(5));
                    let sent = Instant::now();
                    cancel.store(true, Ordering::Relaxed);
                    sent
                });
                let result = search_with_text_case(
                    &v.0,
                    Mode::Text,
                    "TIM1_CCR4",
                    None,
                    Insensitive,
                    &cancel,
                );
                let end = Instant::now();
                assert_eq!(result.unwrap_err().kind(), io::ErrorKind::Interrupted);
                end.duration_since(timer.join().unwrap())
            })
        });
    }

    #[test]
    fn show_all_search_lists_binary_and_dot_files_without_searching_their_contents() {
        let v = Vault::new();
        let pdf = v.put("手册/Driver.PDF", [0xff, 0x00]);
        let dot = v.put(".local", "do not search this");
        v.put(".cache/more.local", "hidden subtree");
        let cancel = AtomicBool::new(false);
        let find = |s| search_names(&v.0, s, true, &cancel).unwrap().hits;
        assert_eq!(find("driver.pdf")[0].path, pdf);
        assert_eq!(find(".local").len(), 1);
        assert_eq!(find(".local")[0].path, dot);
        assert!(v.find(Mode::Files, "driver.pdf").hits.is_empty());
        assert!(v.find(Mode::Text, "do not search").hits.is_empty());
    }

    #[test]
    fn recursive_path_filter_is_not_a_content_search() {
        let v = Vault::new();
        for ext in ["MD", "markDown", "mdx", "mdown", "mkd", "txt", "md.bak"] {
            v.put(&format!("硬件 V1/未展开/FOC.{ext}"), "STM32G431");
        }
        v.put("调试/FOC.md", "硬件 V1");
        let found = v.find(Mode::Files, "v1\\未展开/foc");
        assert_eq!(found.hits.len(), 5);
        assert!(found
            .hits
            .iter()
            .all(|h| h.line == 0 && h.path.is_absolute() && h.path.is_file()));
        assert_eq!(v.find(Mode::Files, "FOC").hits.len(), 6);
        assert!(v.find(Mode::Files, "STM32G431").hits.is_empty());
        assert!(v.find(Mode::Files, "").hits.is_empty());
        assert!(v.find(Mode::Text, "").hits.is_empty());
    }

    #[test]
    fn literal_source_lines_and_snippets_are_unicode_safe_and_fresh() {
        let v = Vault::new();
        let path = v.put(
            "电机/试验 A/过流.MD",
            format!(
            "\u{feff}# STM32G431\r\n\r\n触发：过流，过流\r\n```c\rTIM1_CCR4 = 23;\r\n```\n{}过流{}",
            "波形📈".repeat(80), "테스트".repeat(90)),
        );
        v.put("电机/试验 B/过流.md", "# STM32G474\nTIM1_CCR40 = 35;");
        let hits = v.find(Mode::Text, "过流").hits;
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].line, 3);
        assert_eq!(hits[0].path, path);
        assert_eq!(hits[0].snippet, "触发：过流，过流");
        assert_eq!(hits[1].line, 7);
        assert!(hits[1].snippet.starts_with('…') && hits[1].snippet.ends_with('…'));
        assert!(hits[1].snippet.contains("过流"));
        assert!(hits[1].snippet.chars().count() <= 162);
        assert_eq!(v.find(Mode::Text, "TIM1_CCR4 =").hits[0].line, 5);
        assert_eq!(
            v.find(Mode::Text, "STM32G431").hits[0].snippet,
            "# STM32G431"
        );
        assert!(v.find(Mode::Text, "stm32g431").hits.is_empty());
        assert!(v.find(Mode::Text, "STM32G4.*").hits.is_empty());
        fs::write(path, "已解决").unwrap();
        assert!(v.find(Mode::Text, "过流").hits.is_empty());
        assert_eq!(v.find(Mode::Text, "已解决").hits.len(), 1);
    }

    #[test]
    fn literal_batches_preserve_partial_lines_and_unbounded_exact_queries() {
        let v = Vault::new();
        let prefix = "x\n".repeat(LITERAL_BATCH_BYTES / 2 - 1);
        let long = "a".repeat(LITERAL_BATCH_BYTES + 1);
        v.put("note.md", format!("{prefix}过流过流\r\n{long}TIM1_CCR4"));
        let hits = v.find(Mode::Text, "过流").hits;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].line, LITERAL_BATCH_BYTES / 2);
        assert_eq!(hits[0].snippet, "过流过流");
        assert_eq!(v.find(Mode::Text, &long).hits.len(), 1);
        assert_eq!(
            v.find(Mode::Text, "TIM1_CCR4").hits[0].line,
            hits[0].line + 1
        );
        assert!(v.find(Mode::Text, "过流\r\na").hits.is_empty());
    }

    #[test]
    fn every_non_ascii_lowercase_alias_bypasses_the_ascii_probe() {
        let aliases: Vec<char> = ('\u{80}'..=char::MAX)
            .filter(|ch| ch.to_lowercase().any(|part| part.is_ascii()))
            .collect();
        assert_eq!(aliases, ASCII_ALIASES);
    }

    #[test]
    fn ascii_probe_preserves_original_lines_and_unicode_expansions() {
        let v = Vault::new();
        let prefix = "x\n".repeat(LITERAL_BATCH_BYTES / 2 - 2);
        v.put(
            "note.md",
            format!("{prefix}标志：KKelvin\r\n标志：İ\r\nTiM1_Ccr4"),
        );
        assert_eq!(v.insensitive("kkElvIn").hits[0].snippet, "标志：KKelvin");
        let matches = v.insensitive("I");
        assert_eq!(matches.hits.len(), 3);
        assert_eq!(matches.hits[1].line, LITERAL_BATCH_BYTES / 2);
        assert_eq!(
            v.insensitive("TIM1_CCR4").hits[0].line,
            LITERAL_BATCH_BYTES / 2 + 1
        );
        let mut matcher = FoldedPattern::new("tim1_ccr4", &AtomicBool::new(false)).unwrap();
        let probe = matcher.ascii_probe.as_mut().unwrap();
        assert!(probe.possible("TiM1_Ccr4"));
        assert!(!probe.possible("无匹配 TiM1_Ccr1"));
        assert!(matcher.ascii_probe.unwrap().scratch.capacity() <= LITERAL_BATCH_BYTES);
    }

    #[test]
    fn ascii_misses_do_not_hide_unicode_match_starts_or_overlaps() {
        let cancel = AtomicBool::new(false);
        let prefix = "x".repeat(8192);
        let line = format!("{prefix}KKkİm");
        for (query, suffix) in [
            ("kkki", "KKkİm"),
            ("kki", "Kkİm"),
            ("i", "İm"),
            ("\u{307}m", "İm"),
        ] {
            let mut pattern = FoldedPattern::new(query, &cancel).unwrap();
            let start = pattern.find(&line, &cancel).unwrap().unwrap();
            assert_eq!(&line[start..], suffix);
        }
    }

    #[test]
    fn ignoring_case_is_opt_in_literal_and_preserves_source_lines() {
        let v = Vault::new();
        v.put(
            "試験.md",
            "\u{feff}# Überblick\r\n\r\n電機：ÉTAT[1]，電機：ÉTAT[1]\r電機：état[1]\n電機：état1",
        );
        let query = "電機：état[1]";
        let exact = v.find(Mode::Text, query);
        assert_eq!(exact.hits.len(), 1);
        assert_eq!(exact.hits[0].line, 4);
        let hits = v.insensitive(query).hits;
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].line, 3);
        assert_eq!(hits[0].snippet, "電機：ÉTAT[1]，電機：ÉTAT[1]");
        assert_eq!(hits[1].line, 4);
        assert!(v.insensitive("").hits.is_empty());
        assert!(v.insensitive("[1]電機").hits.is_empty());
    }

    #[test]
    fn folded_pattern_bounds_large_pastes() {
        let cancel = AtomicBool::new(false);
        assert!(FoldedPattern::new(&"a".repeat(4096), &cancel).is_ok());
        assert!(FoldedPattern::new(&"a".repeat(4097), &cancel).is_err());
    }

    #[test]
    fn text_case_does_not_change_other_modes() {
        let v = Vault::new();
        let target = v.put("target.md", "");
        let source = v.put("Motor.md", "#Motor\n\n[Motor](target.md)");
        for mode in [Mode::Files, Mode::Tags, Mode::Backlinks] {
            for case in [TextCase::Sensitive, TextCase::Insensitive] {
                let result = search_with_text_case(
                    &v.0,
                    mode,
                    "MOTOR",
                    Some(&target),
                    case,
                    &AtomicBool::new(false),
                )
                .unwrap();
                assert_eq!(result.hits.len(), 1);
                assert_eq!(result.hits[0].path, source);
            }
        }
    }

    #[test]
    fn lowercase_expansion_and_overlap_keep_snippets_on_original_boundaries() {
        let v = Vault::new();
        v.put(
            "readings.md",
            format!("{}温度：Kİ例\nAaAaB", "İK".repeat(100)),
        );
        let hits = v.insensitive("温度：ki\u{307}例").hits;
        assert_eq!(hits[0].snippet, format!("…{}温度：Kİ例", "İK".repeat(16)));
        assert_eq!(v.insensitive("aaab").hits[0].line, 2);
    }

    #[test]
    fn one_tag_summary_per_note_with_line_of_first_matching_tag() {
        let v = Vault::new();
        let a = v.put("A.md", "\u{feff}---\r\ntitle: '#ignore'\r\ntags: [motor, '驱动', \"#STM32\"] # ignore\r\n---\r\n# 实测\r\n标签：#motor #电机/过流 #test_bench #field-test。");
        let b = v.put(
            "B.md",
            "---\ntags:\n  - 'motor control'\n  # ignore\n  - 校准\nnotes:\n  - ignore\n...\n正文",
        );
        v.put("C.md", "---\ntags: motor, 控制器\n---\n");
        v.put("D.md", "# 普通标题\n\n用 **#Motor** 及 #电机 记录。\n");
        v.put("E.md", "# 忽略\n\n`#ignore` [标题](#ignore) C#ignore \\#ignore https://example.org/#ignore\n\n    #ignore\n\n~~~rust\n#ignore\n~~~");
        let found = v.find(Mode::Tags, "").hits;
        assert_eq!(found.len(), 4, "{found:?}");
        assert_eq!(found[0].path, a);
        assert_eq!(found[0].line, 3);
        assert_eq!(
            found[0].snippet,
            "#motor #驱动 #STM32 #电机/过流 #test_bench #field-test"
        );
        assert_eq!(found[1].path, b);
        assert_eq!(found[1].snippet, "#motor control #校准");
        assert_eq!(found[2].snippet, "#motor #控制器");
        assert_eq!(found[3].snippet, "#Motor #电机");
        assert_eq!(v.find(Mode::Tags, "#MOTOR").hits.len(), 4);
        assert_eq!(v.find(Mode::Tags, "校准").hits[0].line, 5);
        assert_eq!(v.find(Mode::Tags, "#电机/过流").hits[0].line, 6);
        assert!(v.find(Mode::Tags, "ignore").hits.is_empty());
    }

    #[test]
    fn bounded_tag_preview_does_not_limit_later_filters() {
        let v = Vault::new();
        v.put(
            "tags.md",
            format!("#{} #a #b #c #d #e #f #g #h\n#尾部", "电".repeat(5000)),
        );
        let preview = &v.find(Mode::Tags, "").hits[0].snippet;
        assert!(preview.ends_with('…') && preview.chars().count() < 100);
        let hit = &v.find(Mode::Tags, "尾部").hits[0];
        assert_eq!(hit.line, 2);
        assert_eq!(hit.snippet, "#尾部");
    }

    #[test]
    fn relative_backlinks_resolve_encoded_cjk_and_disambiguate_duplicate_names() {
        let v = Vault::new();
        let a = v.put("样机 A/电机 #1.md", "[自己](电机%20%231.md)");
        let b = v.put("样机 B/电机 #1.md", "# B");
        let source = v.put(
            "记录/调试.md",
            concat!(
            "\u{feff}---\r\ntitle: 过流\r\n---\r\n",
            "[波形](../样机%20A/%E7%94%B5%E6%9C%BA%20%231.md?raw#硬件 \"G431\") [重复][ref]\r\n",
            "[另一个](../样机%20B/电机%20%231.md)\r\n",
            "[Motor][ref]\r\n\r\n[ref]: <../样机 A/./电机 %231.md>\r\n"),
        );
        let hits = v.links(&a, "");
        assert_eq!(hits.len(), 2, "{hits:?}");
        assert_eq!(hits[0].path, source);
        assert_eq!(hits[0].line, 4);
        assert!(hits[0].snippet.contains("波形"));
        assert_eq!(hits[1].line, 6);
        assert_eq!(hits[1].snippet, "[Motor][ref]");
        assert_eq!(v.links(&a, "调试").len(), 2);
        assert_eq!(v.links(&a, "motor")[0].line, 6);
        assert!(v.links(&a, "另一个").is_empty());
        assert_eq!(v.links(&b, "").len(), 1);
        assert_eq!(v.links(Path::new("样机 B/电机 #1.md"), "")[0].line, 5);
        assert!(v.find(Mode::Backlinks, "").hits.is_empty());
        assert!(v.links(&v.0.join("../电机 #1.md"), "").is_empty());
    }

    #[test]
    fn backlinks_are_markdown_links_not_code_images_or_remote_urls() {
        let v = Vault::new();
        let current = v.put("target.md", "# 标题");
        v.put(
            "source.md",
            concat!(
            "---\ntitle: '[text](target.md)'\n---\n",
            "`[text](target.md)` ![image](target.md) [local](#target.md)\n\n",
            "![alt [nested](target.md)](demo.png)\n\n",
            "```md\n[text](target.md)\n```\n\n    [indented](target.md)\n\n",
            "[web](https://example.com/target.md) [absolute](/target.md) [escape](../target.md)\n",
            "[email](mailto:target.md) [invalid](%fftarget.md) <!-- [hidden](target.md) -->\n"),
        );
        assert!(v.links(&current, "").is_empty());
    }

    #[test]
    fn excluded_subtrees_and_unreadable_notes_are_counted_not_searched() {
        let v = Vault::new();
        for dir in [".git", "A/.hidden", "Trash", "$RECYCLE.BIN", ".trash"] {
            v.put(&format!("{dir}/x/old.md"), "needle");
        }
        v.put(".private.md", "needle");
        v.put("file.txt", "needle");
        v.put("binary.md", b"needle\0");
        v.put("control.md", b"needle\x01");
        v.put("broken.md", b"needle\xff");
        let big = v.put("big.md", "needle");
        File::options()
            .write(true)
            .open(&big)
            .unwrap()
            .set_len(MAX_BYTES as u64 + 1)
            .unwrap();
        v.put("visible.md", "needle");
        let result = v.find(Mode::Text, "needle");
        assert_eq!(result.hits.len(), 1);
        assert_eq!(result.skipped, 10);
        assert!(!result.truncated);
        let insensitive = v.insensitive("NEEDLE");
        assert_eq!(insensitive.hits.len(), 1);
        assert_eq!(insensitive.skipped, result.skipped);
        assert_eq!(v.find(Mode::Files, "big").hits[0].path, big);
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_loops_and_special_files_are_never_opened() {
        use std::os::unix::{fs::symlink, net::UnixListener};
        let v = Vault::new();
        let outside = Vault::new();
        let secret = outside.put("out.md", "secret");
        symlink(&secret, v.0.join("file.md")).unwrap();
        symlink(&outside.0, v.0.join("dir")).unwrap();
        symlink(&v.0, v.0.join("loop")).unwrap();
        let _socket = UnixListener::bind(v.0.join("socket.md")).unwrap();
        let r = v.find(Mode::Text, "secret");
        assert!(r.hits.is_empty());
        assert_eq!(r.skipped, 4);
        let root = v.0.join("dir/");
        assert!(search(&root, Mode::Text, "secret", None, &AtomicBool::new(false)).is_err());
    }

    #[test]
    fn last_bytes_of_a_limit_sized_note_are_searchable() {
        let v = Vault::new();
        let end = "\n驱动器：TIM1_CCR4";
        let note = "x".repeat(MAX_BYTES - end.len()) + end;
        v.put("报告.md", note);
        let result = v.find(Mode::Text, "TIM1_CCR4");
        assert_eq!(result.skipped, 0);
        assert_eq!(result.hits[0].line, 2);
        assert_eq!(result.hits[0].snippet, "驱动器：TIM1_CCR4");
        let insensitive = v.insensitive("tim1_ccr4");
        assert_eq!(insensitive.skipped, 0);
        assert_eq!(insensitive.hits[0].line, 2);
        assert_eq!(insensitive.hits[0].snippet, result.hits[0].snippet);
    }

    #[test]
    fn reports_depth_and_result_limits_separately() {
        let v = Vault::new();
        v.put(&format!("{}deep.md", "x/".repeat(MAX_OPEN_DIRS)), "needle");
        v.put("ordinary.md", "needle\n".repeat(MAX_HITS));
        let r = v.find(Mode::Text, "needle");
        assert_eq!(r.hits.len(), MAX_HITS);
        assert!(!r.truncated);
        assert_eq!(r.skipped, 1);
        v.put("ordinary.md", "needle\n".repeat(MAX_HITS + 1));
        let r = v.find(Mode::Text, "needle");
        assert_eq!(r.hits.len(), MAX_HITS);
        assert!(r.truncated);
        assert_eq!(r.hits.last().unwrap().line, MAX_HITS);
        let insensitive = v.insensitive("NEEDLE");
        assert!(insensitive.truncated);
        assert_eq!(insensitive.hits.len(), MAX_HITS);
        assert_eq!(insensitive.hits.last().unwrap().line, MAX_HITS);
    }

    #[test]
    fn cancellation_discards_results_before_and_during_a_scan() {
        let v = Vault::new();
        v.put("A.md", "needle");
        v.put("B.md", "needle");
        let cancel = AtomicBool::new(false);
        let err = scan(&v.0, &cancel, false, |path, _, results| {
            assert!(results.hits.is_empty());
            results.push(path, 1, "needle".into());
            cancel.store(true, Ordering::Relaxed);
            Ok(())
        })
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::Interrupted);
        assert_eq!(
            may_contain_match("miss", &cancel, |batch| batch.contains("needle"))
                .unwrap_err()
                .kind(),
            io::ErrorKind::Interrupted
        );
        let mut pattern = FoldedPattern::new("NEEDLE", &AtomicBool::new(false)).unwrap();
        assert_eq!(
            pattern.find("needle", &cancel).unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        let missing = v.0.join("missing");
        assert_eq!(
            search(&missing, Mode::Tags, "", None, &cancel)
                .unwrap_err()
                .kind(),
            io::ErrorKind::Interrupted
        );
        cancel.store(false, Ordering::Relaxed);
        assert_eq!(
            search(&missing, Mode::Tags, "", None, &cancel)
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );
    }
}
