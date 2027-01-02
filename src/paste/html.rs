//! Streaming HTML5 token sink for a deliberately small, balanced fragment
//! vocabulary. html5ever handles tags, attributes, entities and raw text. No
//! DOM, browser repair heuristics, CSS, script execution or resource loader.
//! Abort the entire conversion on ambiguity, never paste a partial result.

use super::{escape_data, table_rule, MAX_CELLS, MAX_TABLE_BYTES};
use html5ever::tokenizer::{
    states::RawKind, BufferQueue, Tag, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer,
};
use std::cell::{Cell, RefCell};

const MAX_DEPTH: usize = 32;
const MAX_TAGS: usize = 50_000;
const MAX_OUTPUT: usize = MAX_TABLE_BYTES;

pub(super) fn markdown(mut fragment: &str) -> Option<String> {
    let sink = Sink {
        writer: RefCell::new(Some(Writer::default())),
        progress: Cell::new(false),
    };
    let tokenizer = Tokenizer::new(sink, Default::default());
    let input = BufferQueue::default();
    // Stop early on rejection. Also bound an individual unfinished token:
    // e.g. a huge tag with thousands of distinct attribute names can make
    // duplicate-attribute checking expensive even before a tag is emitted.
    let mut stalled = 0;
    while !fragment.is_empty() {
        let split = fragment.floor_char_boundary(2048);
        let (chunk, rest) = fragment.split_at(split);
        fragment = rest;
        input.push_back(chunk.into());
        let _ = tokenizer.feed(&input);
        tokenizer.sink.writer.borrow().as_ref()?;
        if tokenizer.sink.progress.replace(false) {
            stalled = 0;
        } else {
            stalled += 1;
            if stalled > 2 {
                return None;
            }
        }
    }
    tokenizer.end();
    tokenizer.sink.writer.into_inner()?.finish()
}

struct Sink {
    writer: RefCell<Option<Writer>>,
    progress: Cell<bool>,
}

impl TokenSink for Sink {
    type Handle = ();

    fn process_token(&self, token: Token, _: u64) -> TokenSinkResult<()> {
        self.progress.set(true);
        let mut writer = self.writer.borrow_mut();
        if let Some(result) = writer.as_mut().and_then(|w| w.token(token)) {
            result
        } else {
            *writer = None;
            TokenSinkResult::Continue
        }
    }
}

#[derive(Default)]
struct Frame {
    name: String,
    text: String,
    href: Option<String>,
    ordinal: Option<u32>,
    verbatim: bool,
}

#[derive(Default)]
struct Grid {
    rows: usize,
    width: usize,
    columns: usize,
    cells: usize,
    implicit: bool,
}

#[derive(Default)]
struct Writer {
    root: Frame,
    stack: Vec<Frame>,
    grid: Option<Grid>,
    tags: usize,
}

fn attr<'a>(tag: &'a Tag, name: &str) -> Option<&'a str> {
    tag.attrs
        .iter()
        .find(|a| &*a.name.local == name)
        .map(|a| a.value.as_ref())
}

fn block_parent(name: &str) -> bool {
    matches!(
        name,
        "" | "div" | "section" | "article" | "blockquote" | "li"
    )
}

impl Writer {
    fn current(&mut self) -> &mut Frame {
        self.stack.last_mut().unwrap_or(&mut self.root)
    }

    fn finish(mut self) -> Option<String> {
        if self.grid.as_ref().is_some_and(|grid| grid.implicit) {
            self.close("table")?;
        }
        let text = self.root.text.trim();
        (self.stack.is_empty() && !text.is_empty()).then(|| text.to_owned())
    }

    fn token(&mut self, token: Token) -> Option<TokenSinkResult<()>> {
        match token {
            Token::TagToken(tag) => {
                self.tags += 1;
                if self.tags > MAX_TAGS || tag.attrs.len() > 64 || tag.had_duplicate_attributes {
                    return None;
                }
                let name = tag.name.as_ref();
                if tag.kind == TagKind::EndTag {
                    self.close(name)?;
                } else {
                    self.open(&tag)?;
                    match name {
                        "script" => return Some(TokenSinkResult::RawData(RawKind::ScriptData)),
                        "style" => return Some(TokenSinkResult::RawData(RawKind::Rawtext)),
                        _ => (),
                    }
                }
            }
            Token::CharacterTokens(text) => {
                let table = self.grid.is_some();
                self.current().characters(&text, table)?;
            }
            Token::CommentToken(_) | Token::EOFToken => (),
            _ => return None,
        }
        (self.current().text.len() <= MAX_OUTPUT).then_some(TokenSinkResult::Continue)
    }

    fn open(&mut self, tag: &Tag) -> Option<()> {
        if self.stack.len() >= MAX_DEPTH {
            return None;
        }
        let name: &str = &tag.name;
        // Some spreadsheet selections delimit complete rows, leaving the
        // outer table in the CF_HTML context (which we must not import).
        if name == "tr" && self.stack.is_empty() && self.root.text.trim().is_empty() {
            self.grid = Some(Grid {
                implicit: true,
                ..Grid::default()
            });
            self.stack.push(Frame {
                name: "table".into(),
                ..Frame::default()
            });
        }
        let current = self.stack.last().unwrap_or(&self.root);
        let parent = current.name.as_str();
        if name == "meta" && attr(tag, "charset").is_some() {
            // Some browser selections start with a charset declaration.
            // CF_HTML is always UTF-8; there is no encoding switch here.
            return Some(());
        }
        if name == "col" && matches!(parent, "table" | "colgroup") {
            return Some(());
        }
        if name == "br" {
            // A break in an otherwise empty cell is a common placeholder.
            // Validate it just once when closing the cell.
            if current.verbatim || matches!(parent, "th" | "td") {
                self.current().text.push('\n');
            } else if self.grid.is_some() || matches!(parent, "ol" | "ul") {
                return None;
            } else {
                self.current().text.push_str("  \n");
            }
            return Some(());
        }
        if tag.self_closing || attr(tag, "hidden").is_some() {
            return None;
        }
        // Editors also export preformatted source as CSS-styled divs.
        // We don't interpret CSS: preserve their plain-text indentation
        // rather than flattening it as ordinary HTML whitespace.
        if !current.verbatim
            && !matches!(name, "pre" | "code")
            && attr(tag, "style").is_some_and(|style| {
                let style = style.to_ascii_lowercase();
                style.contains("white-space") && style.contains("pre")
            })
        {
            return None;
        }
        let mut frame = Frame {
            name: name.to_owned(),
            ..Frame::default()
        };
        if current.verbatim {
            // Syntax highlighting may split a single C line into many spans.
            if !matches!(name, "span" | "code" | "b" | "i" | "em" | "strong" | "font") {
                return None;
            }
            frame.verbatim = true;
        } else if matches!(parent, "ul" | "ol") {
            if name != "li" || attr(tag, "value").is_some() {
                return None;
            }
        } else if self.grid.is_some() {
            match (parent, name) {
                ("table", "thead" | "tbody" | "tfoot" | "colgroup") => (),
                ("table" | "thead" | "tbody" | "tfoot", "tr") => (),
                ("tr", "th" | "td") => {
                    for key in ["rowspan", "colspan"] {
                        if attr(tag, key).is_some_and(|v| v.trim() != "1") {
                            return None;
                        }
                    }
                    let grid = self.grid.as_mut()?;
                    grid.cells += 1;
                    if grid.cells > MAX_CELLS {
                        return None;
                    }
                    grid.columns += 1;
                }
                ("table" | "thead" | "tbody" | "tfoot" | "colgroup" | "tr", _) => return None,
                (_, "span" | "font" | "b" | "strong" | "i" | "em") => (),
                _ => return None,
            }
        } else {
            match name {
                "span" | "font" | "b" | "strong" | "i" | "em" | "script" | "style" => (),
                "code" => frame.verbatim = true,
                "a" if !self.stack.iter().any(|f| f.name == "a") => {
                    frame.href = attr(tag, "href").and_then(destination);
                }
                _ if !block_parent(parent) => return None,
                "div" | "section" | "article" | "p" | "blockquote" | "ul" | "h1" | "h2" | "h3"
                | "h4" | "h5" | "h6" => (),
                "pre" => frame.verbatim = true,
                "ol" if attr(tag, "reversed").is_none() => {
                    frame.ordinal = Some(attr(tag, "start").unwrap_or("1").parse().ok()?);
                }
                "table" => self.grid = Some(Grid::default()),
                _ => return None,
            }
        }
        self.stack.push(frame);
        Some(())
    }

    fn close(&mut self, name: &str) -> Option<()> {
        let frame = self.stack.pop()?;
        if frame.name != name {
            return None;
        }
        let text = &frame.text;
        let trimmed = text.trim();
        if let Some(grid) = self.grid.as_mut() {
            let parent = self.stack.last_mut().unwrap_or(&mut self.root);
            match name {
                "table" => {
                    if grid.rows < 2 {
                        return None;
                    }
                    self.grid = None;
                    parent.block(trimmed);
                }
                "td" | "th" => {
                    if text.contains('\n') && !trimmed.is_empty() {
                        return None;
                    }
                    if parent.text.is_empty() {
                        parent.text.push('|');
                    }
                    parent.text.push(' ');
                    parent.text.push_str(trimmed);
                    parent.text.push_str(" |");
                }
                "tr" => {
                    if grid.rows == 0 {
                        grid.width = grid.columns;
                    }
                    if grid.width < 2 || grid.columns != grid.width {
                        return None;
                    }
                    parent.text.push_str(text);
                    if grid.rows == 0 {
                        table_rule(&mut parent.text, grid.width);
                    }
                    parent.text.push('\n');
                    grid.columns = 0;
                    grid.rows += 1;
                }
                _ => parent.text.push_str(text),
            }
            return Some(());
        }
        let parent = self.current();
        if parent.verbatim {
            parent.text.push_str(text);
            return Some(());
        }
        match name {
            "script" | "style" => (),
            "span" | "font" => parent.inline(text),
            "pre" => parent.block(&code(text, true)?),
            "code" => parent.inline(&code(text, false)?),
            "a" | "b" | "strong" | "i" | "em" => {
                if text.starts_with(' ') {
                    parent.space();
                }
                if !trimmed.is_empty() {
                    let mark = match name {
                        "b" | "strong" => "**",
                        "i" | "em" => "*",
                        _ => "",
                    };
                    if let Some(link) = frame.href {
                        parent.text.push_str(&format!("[{trimmed}]({link})"));
                    } else {
                        parent.inline(&format!("{mark}{trimmed}{mark}"));
                    }
                }
                if text.ends_with(' ') {
                    parent.space();
                }
            }
            "li" => {
                let marker = if let Some(next) = &mut parent.ordinal {
                    if *next > 999_999_999 {
                        return None;
                    }
                    let marker = format!("{next}. ");
                    *next += 1;
                    marker
                } else {
                    "- ".to_owned()
                };
                if !parent.text.is_empty() {
                    parent.text.push('\n');
                }
                parent
                    .text
                    .push_str(&prefixed(trimmed, &marker, &" ".repeat(marker.len()))?);
            }
            "blockquote" => parent.block(&prefixed(trimmed, "> ", "> ")?),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                let level = usize::from(name.as_bytes()[1] - b'0');
                parent.block(&format!("{} {trimmed}", "#".repeat(level)));
            }
            _ => parent.block(trimmed),
        }
        Some(())
    }
}

impl Frame {
    fn space(&mut self) {
        if !self.text.ends_with([' ', '\n']) {
            self.text.push(' ');
        }
    }

    fn inline(&mut self, text: &str) {
        // Adjacent code delimiters can merge into an unrelated backtick
        // run, exposing the second span as active Markdown. This applies
        // even through transparent spans or stripped unsafe links.
        if self.text.ends_with('`') && text.starts_with('`') {
            self.text.push(' ');
        }
        self.text.push_str(text);
    }

    fn characters(&mut self, text: &str, table: bool) -> Option<()> {
        match self.name.as_str() {
            "script" | "style" => return Some(()),
            "ul" | "ol" | "table" | "thead" | "tbody" | "tfoot" | "colgroup" | "tr" => {
                return text.trim().is_empty().then_some(());
            }
            _ => (),
        }
        if self.verbatim {
            self.text
                .extend(text.chars().map(|c| if c == '\u{a0}' { ' ' } else { c }));
            return Some(());
        }
        for (i, ch) in text.char_indices() {
            if ch.is_ascii_whitespace() {
                self.space();
            } else {
                // Text nodes are literal data, never nested Markdown, raw
                // HTML, images, reference definitions, or math delimiters.
                let marker = !table
                    && match ch {
                        '!' | '#' => true,
                        '+' | '-' | '=' => {
                            matches!(self.text.as_str(), "" | " ")
                                && !text.as_bytes().get(i + 1).is_some_and(u8::is_ascii_digit)
                        }
                        '.' | ')' => {
                            self.text.len() <= 10
                                && !self.text.trim().is_empty()
                                && self.text.trim().bytes().all(|b| b.is_ascii_digit())
                                && !text.as_bytes().get(i + 1).is_some_and(u8::is_ascii_digit)
                        }
                        _ => false,
                    };
                if escape_data(ch) || marker {
                    self.text.push('\\');
                }
                self.text.push(ch);
            }
        }
        Some(())
    }

    fn block(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if !self.text.is_empty() && !self.text.ends_with("\n\n") {
            self.text.push_str("\n\n");
        }
        self.text.push_str(text);
        self.text.push_str("\n\n");
    }
}

fn prefixed(text: &str, first: &str, rest: &str) -> Option<String> {
    let mut out = String::new();
    for (i, line) in text.split('\n').enumerate() {
        if i == 0 {
            out.push_str(first);
        } else {
            out.push('\n');
            out.push_str(rest);
        }
        out.push_str(line);
        if out.len() > MAX_OUTPUT {
            return None;
        }
    }
    Some(out)
}

fn code(text: &str, block: bool) -> Option<String> {
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    if longest > 64 || text.contains('\r') {
        return None;
    }
    if block {
        let fence = "`".repeat(3.max(longest + 1));
        let body = text.strip_prefix('\n').unwrap_or(text);
        let newline = if body.ends_with('\n') { "" } else { "\n" };
        Some(format!("{fence}\n{body}{newline}{fence}"))
    } else {
        if text.is_empty() || text.contains('\n') {
            return None;
        }
        let ticks = "`".repeat(longest + 1);
        // CommonMark strips one pair of padding spaces (except all spaces).
        let pad = if text.starts_with('`')
            || text.ends_with('`')
            || (text.starts_with(' ') && text.ends_with(' ') && !text.trim().is_empty())
        {
            " "
        } else {
            ""
        };
        Some(format!("{ticks}{pad}{text}{pad}{ticks}"))
    }
}

fn destination(href: &str) -> Option<String> {
    if href.len() > 4096 || href.contains('\\') || href.chars().any(char::is_control) {
        return None;
    }
    let (scheme, rest) = href.split_once("://")?;
    if !(scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
        || rest.starts_with('/')
    {
        return None;
    }
    let url = url::Url::parse(href).ok()?;
    if !url.has_host() || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    // Preserve URL semantics through Markdown entity and delimiter parsing.
    Some(
        url.as_str()
            .replace('&', "&amp;")
            .replace('(', "%28")
            .replace(')', "%29")
            .replace('<', "%3C")
            .replace('>', "%3E"),
    )
}
