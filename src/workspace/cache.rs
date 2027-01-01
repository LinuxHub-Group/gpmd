//! Bounded reuse of clean Markdown parses only. A path is a lookup hint, never
//! evidence of freshness: every navigation still opens a new watcher and reads
//! the complete guarded snapshot on a worker before accepting a candidate.
use super::*;
use mdview::markdown::{TableCell, TextSpan};
use std::mem::{size_of, size_of_val};

// Keep at most one entry per tab while the whole working set fits. Smaller
// counts cause avoidable reparsing in round-robin navigation. See reading-bench.
const MAX_ENTRIES: usize = MAX_TABS;
const MAX_BYTES: usize = 48 * 1024 * 1024;

#[derive(Clone)]
pub(in crate::app) struct Candidate {
    version: vault::NoteVersion,
    parsed: LoadedDocument,
    bytes: usize,
}

impl Candidate {
    pub(super) fn prepare(base: &Snapshot, parsed: &LoadedDocument) -> Option<Self> {
        let version = base.version();
        // Account for the version stamp and the path used as a lookup key.
        let bytes = weight(parsed) + 2 * version.heap_bytes();
        (bytes <= MAX_BYTES).then(|| Self {
            version,
            parsed: parsed.clone(),
            bytes,
        })
    }

    pub(super) fn reuse(self, base: &Snapshot, font: f32, width: f32) -> Option<Self> {
        if !self.version.matches(base) {
            return None;
        }
        // The layout may have changed while this tab was in the background.
        let mut next = self;
        next.parsed.estimated_item_height = next.parsed.doc.estimate_mean_block_height(font, width);
        Some(next)
    }

    pub(super) fn parsed(&self) -> LoadedDocument {
        self.parsed.clone()
    }
}

#[derive(Default)]
pub(super) struct Recent(Vec<(PathBuf, Candidate)>);

impl Recent {
    pub(super) fn lookup(&self, path: &Path) -> Option<Candidate> {
        self.0
            .iter()
            .find(|(p, _)| p == path)
            .map(|(_, entry)| entry.clone())
    }

    // Return evictions to the caller so destruction of large block trees never
    // runs on the foreground thread. At most MAX_ENTRIES + 1 entries to visit.
    fn replace(&mut self, path: &Path, next: Option<Candidate>) -> Vec<Candidate> {
        let mut retired = Vec::new();
        if let Some(i) = self.0.iter().position(|(p, _)| p == path) {
            retired.push(self.0.remove(i).1);
        }
        if let Some(next) = next {
            self.0.push((path.to_owned(), next));
            while self.0.len() > MAX_ENTRIES
                || self.0.iter().map(|(_, c)| c.bytes).sum::<usize>() > MAX_BYTES
            {
                retired.push(self.0.remove(0).1);
            }
        }
        retired
    }

    pub(super) fn update(&mut self, path: &Path, next: Option<Candidate>, cx: &App) {
        let retired = self.replace(path, next);
        if !retired.is_empty() {
            cx.background_executor()
                .spawn(async move { drop(retired) })
                .detach();
        }
    }
}

// Approximate owned storage, not RSS. Include per-allocation slack and count
// shared links repeatedly rather than keeping a pointer set for large tables.
fn spans_bytes(spans: &[TextSpan]) -> usize {
    size_of_val(spans)
        + 16
        + spans
            .iter()
            .map(|s| s.text.len() + 16 + s.link.as_ref().map_or(0, |link| link.len() + 32))
            .sum::<usize>()
}

fn row_bytes(cells: &[TableCell]) -> usize {
    size_of_val(cells) + 16 + cells.iter().map(|cell| spans_bytes(cell)).sum::<usize>()
}

fn weight(parsed: &LoadedDocument) -> usize {
    let doc = &parsed.doc;
    let mut bytes = 1024
        + doc.title.as_ref().map_or(0, String::capacity)
        + doc.blocks.capacity() * size_of::<Block>()
        + parsed.lines.capacity() * size_of::<usize>()
        + parsed.outline.capacity() * size_of::<OutlineEntry>()
        + parsed.heading_anchors.capacity() * (size_of::<(String, usize)>() + 16);
    if bytes > MAX_BYTES {
        return bytes;
    }
    for entry in parsed.outline.iter() {
        bytes += entry.title.capacity() + 16;
    }
    for key in parsed.heading_anchors.keys() {
        bytes += key.capacity() + 16;
    }
    for block in &doc.blocks {
        bytes += match block {
            Block::Heading { spans, id, .. } => spans_bytes(spans) + id.len() + 16,
            Block::Paragraph { spans }
            | Block::ListItem { spans, .. }
            | Block::BlockQuote { spans, .. } => spans_bytes(spans),
            Block::CodeBlock(code) => {
                let shared = if code.chunk.is_first() {
                    code.full_code.as_ref().map_or(0, |text| text.len())
                } else {
                    0
                };
                size_of_val(code.as_ref())
                    + 96
                    + code.language.as_ref().map_or(0, |s| s.len())
                    + code.code.len()
                    + shared
            }
            Block::Table(table) => {
                size_of_val(table.as_ref())
                    + 64
                    + row_bytes(&table.headers)
                    + size_of_val(table.alignments.as_ref())
                    + size_of_val(table.col_char_widths.as_ref())
                    + size_of_val(table.rows.as_ref())
                    + table.rows.iter().map(|row| row_bytes(row)).sum::<usize>()
            }
            Block::Image(im) => {
                size_of_val(im.as_ref()) + 64 + im.alt.len() + im.title.len() + im.url.len()
            }
            Block::Math { source } | Block::Mermaid { source } => source.len() + 32,
            Block::ThematicBreak => 0,
        };
        if bytes > MAX_BYTES {
            break;
        }
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_identical_guarded_snapshot_can_reuse_a_parse() {
        let tmp = tempfile::tempdir().unwrap();
        let note = tmp.path().canonicalize().unwrap().join("note.md");
        std::fs::write(&note, "# A\n\n| a | b |\n| - | - |\n| 中 | B |\n").unwrap();
        let first = Opened::read(&note, 14., 800.).unwrap();
        let cached = first.reuse.clone().unwrap();
        assert!(cached.bytes > first.base.text.len());
        assert_eq!(Arc::strong_count(&first.base.text), 1);
        let mut restricted = first.base.clone();
        restricted.read_only = Some("changed permissions".into());
        assert!(cached.clone().reuse(&restricted, 14., 800.).is_none());
        let second = Opened::read_with(&note, 22., 410., Some(cached.clone())).unwrap();
        assert!(Arc::ptr_eq(&first.parsed.doc, &second.parsed.doc));
        assert!(Arc::ptr_eq(&first.parsed.lines, &second.parsed.lines));
        assert_eq!(
            second.parsed.estimated_item_height,
            first.parsed.doc.estimate_mean_block_height(22., 410.)
        );
        // Matching path, identity and length are insufficient.
        std::fs::write(&note, first.base.text.replace("# A", "# Z")).unwrap();
        let third = Opened::read_with(&note, 14., 800., Some(cached.clone())).unwrap();
        assert!(!Arc::ptr_eq(&first.parsed.doc, &third.parsed.doc));
        assert_eq!(third.parsed.outline[0].title, "Z");
        let missing = note.with_file_name("missing.md");
        assert!(Opened::read_with(&missing, 14., 800., Some(cached)).is_err());
    }

    #[test]
    #[ignore = "manual, requires GPMD_READING_FIXTURES from tools/reading-bench"]
    fn benchmark_verified_reopen() {
        use std::time::Instant;
        let root = std::env::var_os("GPMD_READING_FIXTURES").expect("fixture directory");
        let root = PathBuf::from(root).canonicalize().unwrap();
        for name in ["01-note.md", "02-report.md", "03-mixed.md", "04-scope.md"] {
            let path = root.join(name);
            let initial = Opened::read(&path, 15., 880.).unwrap();
            let Some(entry) = initial.reuse else {
                eprintln!("{name}: above cache budget");
                continue;
            };
            let mut samples = [Vec::with_capacity(5), Vec::with_capacity(5)];
            for round in 0..5 {
                for order in 0..2 {
                    let slot = (round + order) % 2;
                    let candidate = (slot == 1).then(|| entry.clone());
                    let start = Instant::now();
                    let opened = Opened::read_with(&path, 15., 880., candidate).unwrap();
                    samples[slot].push(start.elapsed());
                    assert_eq!(
                        Arc::ptr_eq(&initial.parsed.doc, &opened.parsed.doc),
                        slot == 1
                    );
                }
            }
            let [mut fresh, mut reused] = samples;
            fresh.sort();
            reused.sort();
            eprintln!(
                "{name}: weight={} fresh={:?} verified_reuse={:?}",
                entry.bytes, fresh[2], reused[2]
            );
        }
    }

    #[test]
    fn eviction_respects_both_recency_and_weight() {
        let tmp = tempfile::tempdir().unwrap();
        let note = tmp.path().canonicalize().unwrap().join("note.md");
        std::fs::write(&note, "# Test").unwrap();
        let mut sample = Opened::read(&note, 14., 800.).unwrap().reuse.unwrap();
        let mut cache = Recent::default();
        for ix in 0..MAX_ENTRIES {
            cache.replace(Path::new(&ix.to_string()), Some(sample.clone()));
        }
        cache.replace(Path::new("0"), Some(sample.clone()));
        cache.replace(Path::new("extra"), Some(sample.clone()));
        assert!(cache.lookup(Path::new("1")).is_none());
        assert!(cache.lookup(Path::new("0")).is_some());
        sample.bytes = MAX_BYTES;
        assert_eq!(
            cache.replace(Path::new("large"), Some(sample)).len(),
            MAX_ENTRIES
        );
        assert_eq!(cache.0.len(), 1);
        assert_eq!(cache.replace(Path::new("large"), None).len(), 1);
        assert!(cache.0.is_empty());
    }
}
