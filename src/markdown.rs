//! Fast GFM Markdown parser producing a flat, virtualization-friendly [`Document`].
//!
//! Blocks are emitted in display order so GPUI's `ListState` / `list()` can render only the
//! visible viewport even for multi-megabyte documents with 10,000+ blocks. Syntax highlighting
//! is intentionally deferred to [`crate::highlight`] at render time.

use std::collections::HashMap;
use std::ops::Range;

use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

/// Maximum number of body rows kept inside a single [`Block::Table`] before splitting into
/// continuation chunks (with empty `headers`) so huge tables still virtualize smoothly.
pub const MAX_TABLE_ROWS_PER_BLOCK: usize = 64;

/// Summary metrics for a parsed Markdown document.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DocStats {
    pub byte_len: usize,
    pub line_count: usize,
    pub word_count: usize,
    pub block_count: usize,
    pub heading_count: usize,
    pub code_block_count: usize,
}

/// Parsed Markdown document ready for virtualized block rendering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Document {
    pub blocks: Vec<Block>,
    pub title: Option<String>,
    pub stats: DocStats,
}

/// Column alignment in a GitHub Flavored Markdown table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TableAlign {
    None,
    Left,
    Center,
    Right,
}

impl From<Alignment> for TableAlign {
    fn from(value: Alignment) -> Self {
        match value {
            Alignment::None => Self::None,
            Alignment::Left => Self::Left,
            Alignment::Center => Self::Center,
            Alignment::Right => Self::Right,
        }
    }
}

/// Inline styled text fragment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextSpan {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub strikethrough: bool,
    pub code: bool,
    pub link: Option<String>,
}

impl TextSpan {
    /// Creates an unstyled plain text span.
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            bold: false,
            italic: false,
            strikethrough: false,
            code: false,
            link: None,
        }
    }

    #[inline]
    fn same_style(&self, other: &Self) -> bool {
        self.bold == other.bold
            && self.italic == other.italic
            && self.strikethrough == other.strikethrough
            && self.code == other.code
            && self.link == other.link
    }
}

/// Contiguous byte-range styling run produced by [`flatten_spans`] for GPUI `StyledText` / `TextRun`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineRun {
    pub start: usize,
    pub end: usize,
    pub bold: bool,
    pub italic: bool,
    pub strikethrough: bool,
    pub code: bool,
    pub link: Option<String>,
}

impl InlineRun {
    /// Byte length of this run.
    #[inline]
    pub const fn len(&self) -> usize {
        self.end - self.start
    }

    /// Returns `true` if this run has zero byte length.
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.start == self.end
    }

    /// Returns the byte range `start..end`.
    #[inline]
    pub const fn range(&self) -> Range<usize> {
        self.start..self.end
    }

    #[inline]
    fn same_style_as_span(&self, span: &TextSpan) -> bool {
        self.bold == span.bold
            && self.italic == span.italic
            && self.strikethrough == span.strikethrough
            && self.code == span.code
            && self.link == span.link
    }
}

/// Flattened, virtualizable Markdown block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    Heading {
        level: u8,
        spans: Vec<TextSpan>,
        id: String,
    },
    Paragraph {
        spans: Vec<TextSpan>,
    },
    CodeBlock {
        language: Option<String>,
        code: String,
        line_count: usize,
    },
    BlockQuote {
        depth: u8,
        spans: Vec<TextSpan>,
    },
    ListItem {
        depth: u8,
        ordered: Option<u64>,
        checked: Option<bool>,
        spans: Vec<TextSpan>,
    },
    Table {
        headers: Vec<Vec<TextSpan>>,
        alignments: Vec<TableAlign>,
        rows: Vec<Vec<Vec<TextSpan>>>,
    },
    ThematicBreak,
    Image {
        alt: String,
        url: String,
        title: String,
    },
}

/// Flattens a slice of [`TextSpan`]s into a single UTF-8 string and contiguous byte-range
/// [`InlineRun`]s ready for GPUI `StyledText` / `TextRun` and `InteractiveText`.
///
/// Adjacent spans with identical styling and link target are coalesced automatically.
pub fn flatten_spans(spans: &[TextSpan]) -> (String, Vec<InlineRun>) {
    let total_bytes: usize = spans.iter().map(|s| s.text.len()).sum();
    let mut text = String::with_capacity(total_bytes);
    let mut runs: Vec<InlineRun> = Vec::with_capacity(spans.len());

    for span in spans {
        if span.text.is_empty() {
            continue;
        }
        let start = text.len();
        text.push_str(&span.text);
        let end = text.len();

        if let Some(last) = runs.last_mut() {
            if last.end == start && last.same_style_as_span(span) {
                last.end = end;
                continue;
            }
        }
        runs.push(InlineRun {
            start,
            end,
            bold: span.bold,
            italic: span.italic,
            strikethrough: span.strikethrough,
            code: span.code,
            link: span.link.clone(),
        });
    }

    (text, runs)
}

/// Concatenates the plain text contents of `spans` without formatting metadata.
pub fn plain_text(spans: &[TextSpan]) -> String {
    let total: usize = spans.iter().map(|s| s.text.len()).sum();
    let mut out = String::with_capacity(total);
    for span in spans {
        out.push_str(&span.text);
    }
    out
}

/// Strips an optional leading YAML frontmatter block (`--- ... ---` or `--- ... ...`) and
/// returns the remaining Markdown body slice.
pub fn strip_frontmatter(input: &str) -> &str {
    let s = input.strip_prefix('\u{FEFF}').unwrap_or(input);
    let after_open = if let Some(rest) = s.strip_prefix("---\r\n") {
        rest
    } else if let Some(rest) = s.strip_prefix("---\n") {
        rest
    } else {
        return s;
    };

    let mut offset = 0usize;
    for line in after_open.split_inclusive('\n') {
        let trimmed = line.trim_end_matches(['\r', '\n']).trim();
        offset += line.len();
        if trimmed == "---" || trimmed == "..." {
            return &after_open[offset..];
        }
    }

    // No closing delimiter found: leave input intact (e.g. starts with a thematic break).
    s
}

/// Parses GitHub Flavored Markdown into a flat [`Document`] suitable for virtualized scrolling.
pub fn parse(input: &str) -> Document {
    let byte_len = input.len();
    let body = strip_frontmatter(input);
    let frontmatter_len = input.len() - body.len();
    let (line_count, word_count) = count_lines_and_words(input, frontmatter_len);

    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES;

    let parser = Parser::new_ext(body, options);
    let mut builder = DocBuilder::new(body.len());
    for event in parser {
        builder.handle_event(event);
    }
    builder.finish(byte_len, line_count, word_count)
}

fn count_lines_and_words(input: &str, body_offset: usize) -> (usize, usize) {
    if input.is_empty() {
        return (0, 0);
    }
    let bytes = input.as_bytes();
    let mut newlines = 0usize;
    let mut words = 0usize;
    let mut in_word = false;

    for &b in &bytes[..body_offset] {
        if b == b'\n' {
            newlines += 1;
        }
    }
    for &b in &bytes[body_offset..] {
        if b == b'\n' {
            newlines += 1;
            in_word = false;
        } else if b.is_ascii_whitespace() {
            in_word = false;
        } else if !in_word {
            words += 1;
            in_word = true;
        }
    }
    let line_count = newlines + usize::from(bytes[bytes.len() - 1] != b'\n');
    (line_count, words)
}

struct ActiveImage {
    url: String,
    title: String,
    alt: String,
    link: Option<String>,
}

struct ItemState {
    depth: u8,
    ordered: Option<u64>,
    checked: Option<bool>,
    emitted: bool,
}

struct TableState {
    alignments: Vec<TableAlign>,
    headers: Vec<Vec<TextSpan>>,
    rows: Vec<Vec<Vec<TextSpan>>>,
    in_head: bool,
    current_row: Vec<Vec<TextSpan>>,
    current_cell: Vec<TextSpan>,
}

struct DocBuilder {
    blocks: Vec<Block>,
    title: Option<String>,
    fallback_title: Option<String>,
    heading_count: usize,
    code_block_count: usize,
    slug_counts: HashMap<String, usize>,

    // Block state
    in_paragraph: bool,
    active_heading: Option<u8>,
    quote_depth: u8,
    list_stack: Vec<Option<u64>>,
    item_stack: Vec<ItemState>,
    active_table: Option<TableState>,
    in_code_block: bool,
    code_lang: Option<String>,
    code_buf: String,
    pending_footnote_prefix: Option<String>,

    // Inline state
    current_spans: Vec<TextSpan>,
    pending_images: Vec<ActiveImage>,
    active_image: Option<ActiveImage>,
    strong_depth: u8,
    emphasis_depth: u8,
    strike_depth: u8,
    link_stack: Vec<String>,
}

impl DocBuilder {
    fn new(body_len: usize) -> Self {
        Self {
            blocks: Vec::with_capacity((body_len / 96).clamp(8, 16_384)),
            title: None,
            fallback_title: None,
            heading_count: 0,
            code_block_count: 0,
            slug_counts: HashMap::new(),
            in_paragraph: false,
            active_heading: None,
            quote_depth: 0,
            list_stack: Vec::new(),
            item_stack: Vec::new(),
            active_table: None,
            in_code_block: false,
            code_lang: None,
            code_buf: String::new(),
            pending_footnote_prefix: None,
            current_spans: Vec::new(),
            pending_images: Vec::new(),
            active_image: None,
            strong_depth: 0,
            emphasis_depth: 0,
            strike_depth: 0,
            link_stack: Vec::new(),
        }
    }

    fn handle_event(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => self.start_tag(tag),
            Event::End(tag) => self.end_tag(tag),
            Event::Text(text) => {
                if self.in_code_block {
                    self.code_buf.push_str(&text);
                } else if let Some(img) = self.active_image.as_mut() {
                    img.alt.push_str(&text);
                } else {
                    self.push_inline_text(&text, false);
                }
            }
            Event::Code(code) => {
                if let Some(img) = self.active_image.as_mut() {
                    img.alt.push_str(&code);
                } else {
                    self.push_inline_text(&code, true);
                }
            }
            Event::SoftBreak => {
                if self.in_code_block {
                    self.code_buf.push('\n');
                } else if let Some(img) = self.active_image.as_mut() {
                    img.alt.push(' ');
                } else {
                    self.push_inline_text(" ", false);
                }
            }
            Event::HardBreak => {
                if self.in_code_block {
                    self.code_buf.push('\n');
                } else if let Some(img) = self.active_image.as_mut() {
                    img.alt.push(' ');
                } else {
                    self.push_inline_text("\n", false);
                }
            }
            Event::Rule => {
                self.flush_pending_item_if_needed();
                self.blocks.push(Block::ThematicBreak);
            }
            Event::TaskListMarker(checked) => {
                if let Some(item) = self.item_stack.last_mut() {
                    item.checked = Some(checked);
                }
            }
            Event::FootnoteReference(label) => {
                let marker = format!("[{label}]");
                self.push_inline_text(&marker, false);
            }
            Event::Html(html) | Event::InlineHtml(html) => {
                self.handle_html(&html);
            }
            _ => {}
        }
    }

    fn start_tag(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Paragraph => {
                self.in_paragraph = true;
                self.apply_pending_footnote_prefix();
            }
            Tag::Heading { level, .. } => {
                self.flush_pending_item_if_needed();
                self.active_heading = Some(heading_level_u8(level));
            }
            Tag::BlockQuote(_) => {
                self.flush_pending_item_if_needed();
                self.quote_depth = self.quote_depth.saturating_add(1);
            }
            Tag::CodeBlock(kind) => {
                self.flush_pending_item_if_needed();
                self.in_code_block = true;
                self.code_buf.clear();
                self.code_lang = match kind {
                    CodeBlockKind::Fenced(info) => extract_fence_lang(&info),
                    CodeBlockKind::Indented => None,
                };
            }
            Tag::List(start) => {
                self.flush_pending_item_if_needed();
                self.list_stack.push(start);
            }
            Tag::Item => {
                let depth = self.list_stack.len().saturating_sub(1).min(u8::MAX as usize) as u8;
                let ordered = self.list_stack.last_mut().and_then(|counter| {
                    let current = (*counter)?;
                    *counter = Some(current.saturating_add(1));
                    Some(current)
                });
                self.item_stack.push(ItemState {
                    depth,
                    ordered,
                    checked: None,
                    emitted: false,
                });
            }
            Tag::Table(alignments) => {
                self.flush_pending_item_if_needed();
                self.active_table = Some(TableState {
                    alignments: alignments.into_iter().map(TableAlign::from).collect(),
                    headers: Vec::new(),
                    rows: Vec::new(),
                    in_head: false,
                    current_row: Vec::new(),
                    current_cell: Vec::new(),
                });
            }
            Tag::TableHead => {
                if let Some(table) = self.active_table.as_mut() {
                    table.in_head = true;
                    table.current_row.clear();
                }
            }
            Tag::TableRow => {
                if let Some(table) = self.active_table.as_mut() {
                    table.current_row.clear();
                }
            }
            Tag::TableCell => {
                if let Some(table) = self.active_table.as_mut() {
                    table.current_cell.clear();
                }
            }
            Tag::Emphasis => self.emphasis_depth = self.emphasis_depth.saturating_add(1),
            Tag::Strong => self.strong_depth = self.strong_depth.saturating_add(1),
            Tag::Strikethrough => self.strike_depth = self.strike_depth.saturating_add(1),
            Tag::Link { dest_url, .. } => {
                self.link_stack.push(dest_url.into_string());
            }
            Tag::Image {
                dest_url, title, ..
            } => {
                self.active_image = Some(ActiveImage {
                    url: dest_url.into_string(),
                    title: title.into_string(),
                    alt: String::new(),
                    link: self.link_stack.last().cloned(),
                });
            }
            Tag::FootnoteDefinition(label) => {
                self.flush_pending_item_if_needed();
                self.pending_footnote_prefix = Some(format!("[^{label}]: "));
            }
            _ => {}
        }
    }

    fn end_tag(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => {
                self.in_paragraph = false;
                self.flush_paragraph_like();
            }
            TagEnd::Heading(_) => {
                let level = self.active_heading.take().unwrap_or(1);
                self.materialize_pending_images_inline();
                let spans = std::mem::take(&mut self.current_spans);
                let text = plain_text(&spans);
                if level == 1 && self.title.is_none() && !text.trim().is_empty() {
                    self.title = Some(text.trim().to_string());
                } else if self.fallback_title.is_none() && !text.trim().is_empty() {
                    self.fallback_title = Some(text.trim().to_string());
                }
                let id = self.unique_heading_id(&text);
                self.heading_count += 1;
                self.blocks.push(Block::Heading { level, spans, id });
            }
            TagEnd::BlockQuote(_) => {
                self.quote_depth = self.quote_depth.saturating_sub(1);
            }
            TagEnd::CodeBlock => {
                self.in_code_block = false;
                let mut code = std::mem::take(&mut self.code_buf);
                if code.ends_with('\n') {
                    code.pop();
                    if code.ends_with('\r') {
                        code.pop();
                    }
                }
                let line_count = if code.is_empty() {
                    0
                } else {
                    code.bytes().filter(|&b| b == b'\n').count() + 1
                };
                self.code_block_count += 1;
                self.blocks.push(Block::CodeBlock {
                    language: self.code_lang.take(),
                    code,
                    line_count,
                });
            }
            TagEnd::List(_) => {
                self.list_stack.pop();
            }
            TagEnd::Item => {
                self.materialize_pending_images_inline();
                if let Some(item) = self.item_stack.pop() {
                    let spans = std::mem::take(&mut self.current_spans);
                    if !spans.is_empty() || (!item.emitted && item.checked.is_some()) {
                        if !item.emitted {
                            self.blocks.push(Block::ListItem {
                                depth: item.depth,
                                ordered: item.ordered,
                                checked: item.checked,
                                spans,
                            });
                        } else {
                            self.blocks.push(Block::Paragraph { spans });
                        }
                    }
                }
            }
            TagEnd::TableCell => {
                if let Some(table) = self.active_table.as_mut() {
                    let cell = std::mem::take(&mut table.current_cell);
                    table.current_row.push(cell);
                }
            }
            TagEnd::TableHead => {
                if let Some(table) = self.active_table.as_mut() {
                    table.headers = std::mem::take(&mut table.current_row);
                    table.in_head = false;
                }
            }
            TagEnd::TableRow => {
                if let Some(table) = self.active_table.as_mut() {
                    let row = std::mem::take(&mut table.current_row);
                    if !table.in_head {
                        table.rows.push(row);
                    }
                }
            }
            TagEnd::Table => {
                if let Some(table) = self.active_table.take() {
                    self.emit_table(table);
                }
            }
            TagEnd::Emphasis => self.emphasis_depth = self.emphasis_depth.saturating_sub(1),
            TagEnd::Strong => self.strong_depth = self.strong_depth.saturating_sub(1),
            TagEnd::Strikethrough => self.strike_depth = self.strike_depth.saturating_sub(1),
            TagEnd::Link => {
                self.link_stack.pop();
            }
            TagEnd::Image => {
                if let Some(img) = self.active_image.take() {
                    let can_be_standalone_block = self.in_paragraph
                        && self.active_heading.is_none()
                        && self.active_table.is_none()
                        && self.item_stack.is_empty()
                        && self.quote_depth == 0
                        && spans_only_whitespace(&self.current_spans);
                    if can_be_standalone_block {
                        self.pending_images.push(img);
                    } else {
                        self.push_image_as_inline(img);
                    }
                }
            }
            TagEnd::FootnoteDefinition => {
                self.pending_footnote_prefix = None;
            }
            _ => {}
        }
    }

    fn apply_pending_footnote_prefix(&mut self) {
        if let Some(prefix) = self.pending_footnote_prefix.take() {
            self.push_inline_text(&prefix, false);
        }
    }

    fn flush_pending_item_if_needed(&mut self) {
        if self.item_stack.is_empty() {
            return;
        }
        self.materialize_pending_images_inline();
        if self.current_spans.is_empty() {
            return;
        }
        let spans = std::mem::take(&mut self.current_spans);
        if let Some(item) = self.item_stack.last_mut() {
            if !item.emitted {
                item.emitted = true;
                self.blocks.push(Block::ListItem {
                    depth: item.depth,
                    ordered: item.ordered,
                    checked: item.checked,
                    spans,
                });
            } else {
                self.blocks.push(Block::Paragraph { spans });
            }
        }
    }

    fn flush_paragraph_like(&mut self) {
        if !self.pending_images.is_empty() && spans_only_whitespace(&self.current_spans) {
            self.current_spans.clear();
            for img in self.pending_images.drain(..) {
                self.blocks.push(Block::Image {
                    alt: img.alt,
                    url: img.url,
                    title: img.title,
                });
            }
            return;
        }

        self.materialize_pending_images_inline();
        let spans = std::mem::take(&mut self.current_spans);
        if spans.is_empty() {
            return;
        }

        if let Some(item) = self.item_stack.last_mut() {
            if !item.emitted {
                item.emitted = true;
                self.blocks.push(Block::ListItem {
                    depth: item.depth,
                    ordered: item.ordered,
                    checked: item.checked,
                    spans,
                });
            } else if self.quote_depth > 0 {
                self.blocks.push(Block::BlockQuote {
                    depth: self.quote_depth,
                    spans,
                });
            } else {
                self.blocks.push(Block::Paragraph { spans });
            }
        } else if self.quote_depth > 0 {
            self.blocks.push(Block::BlockQuote {
                depth: self.quote_depth,
                spans,
            });
        } else {
            self.blocks.push(Block::Paragraph { spans });
        }
    }

    fn emit_table(&mut self, table: TableState) {
        if table.rows.len() <= MAX_TABLE_ROWS_PER_BLOCK {
            self.blocks.push(Block::Table {
                headers: table.headers,
                alignments: table.alignments,
                rows: table.rows,
            });
            return;
        }

        let alignments = table.alignments;
        let mut headers = table.headers;
        let mut iter = table.rows.into_iter();
        loop {
            let chunk: Vec<Vec<Vec<TextSpan>>> =
                iter.by_ref().take(MAX_TABLE_ROWS_PER_BLOCK).collect();
            if chunk.is_empty() {
                break;
            }
            self.blocks.push(Block::Table {
                headers: std::mem::take(&mut headers),
                alignments: alignments.clone(),
                rows: chunk,
            });
        }
    }

    fn handle_html(&mut self, raw: &str) {
        let trimmed = raw.trim();
        let lower = trimmed.to_ascii_lowercase();
        if lower == "<br>" || lower == "<br/>" || lower == "<br />" {
            self.push_inline_text("\n", false);
        } else if lower == "<hr>" || lower == "<hr/>" || lower == "<hr />" {
            self.blocks.push(Block::ThematicBreak);
        } else if lower.starts_with("<img ") || lower.starts_with("<img\t") {
            if let Some((url, alt, title)) = parse_html_img_attrs(trimmed) {
                if self.active_table.is_none()
                    && self.active_heading.is_none()
                    && self.item_stack.is_empty()
                    && spans_only_whitespace(&self.current_spans)
                {
                    self.blocks.push(Block::Image { alt, url, title });
                } else {
                    self.push_image_as_inline(ActiveImage {
                        url,
                        title,
                        alt,
                        link: self.link_stack.last().cloned(),
                    });
                }
            }
        }
        // Ignore raw HTML wrapper tags / comments to keep GitHub README output clean.
    }

    fn materialize_pending_images_inline(&mut self) {
        if self.pending_images.is_empty() {
            return;
        }
        let images = std::mem::take(&mut self.pending_images);
        for img in images {
            self.push_image_as_inline(img);
        }
    }

    fn push_image_as_inline(&mut self, img: ActiveImage) {
        let label = if img.alt.is_empty() {
            format!("[image: {}]", img.url)
        } else {
            img.alt
        };
        let span = TextSpan {
            text: label,
            bold: self.strong_depth > 0,
            italic: self.emphasis_depth > 0,
            strikethrough: self.strike_depth > 0,
            code: false,
            link: img.link.or(Some(img.url)),
        };
        self.push_span(span);
    }

    fn push_inline_text(&mut self, text: &str, code: bool) {
        if text.is_empty() {
            return;
        }
        if !self.pending_images.is_empty() && !text.trim().is_empty() {
            self.materialize_pending_images_inline();
        }
        let bold = self.strong_depth > 0;
        let italic = self.emphasis_depth > 0;
        let strikethrough = self.strike_depth > 0;
        let link = self.link_stack.last().map(String::as_str);

        let target = if let Some(table) = self.active_table.as_mut() {
            &mut table.current_cell
        } else {
            &mut self.current_spans
        };
        if let Some(last) = target.last_mut() {
            if last.bold == bold
                && last.italic == italic
                && last.strikethrough == strikethrough
                && last.code == code
                && last.link.as_deref() == link
            {
                last.text.push_str(text);
                return;
            }
        }
        target.push(TextSpan {
            text: text.to_string(),
            bold,
            italic,
            strikethrough,
            code,
            link: link.map(str::to_string),
        });
    }

    fn push_span(&mut self, span: TextSpan) {
        let target = if let Some(table) = self.active_table.as_mut() {
            &mut table.current_cell
        } else {
            &mut self.current_spans
        };
        if let Some(last) = target.last_mut() {
            if last.same_style(&span) {
                last.text.push_str(&span.text);
                return;
            }
        }
        target.push(span);
    }

    fn unique_heading_id(&mut self, text: &str) -> String {
        let base = slugify_heading(text);
        let entry = self.slug_counts.entry(base.clone()).or_insert(0);
        let count = *entry;
        *entry += 1;
        if count == 0 {
            base
        } else {
            format!("{base}-{count}")
        }
    }

    fn finish(self, byte_len: usize, line_count: usize, word_count: usize) -> Document {
        let block_count = self.blocks.len();
        Document {
            blocks: self.blocks,
            title: self.title.or(self.fallback_title),
            stats: DocStats {
                byte_len,
                line_count,
                word_count,
                block_count,
                heading_count: self.heading_count,
                code_block_count: self.code_block_count,
            },
        }
    }
}

fn heading_level_u8(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

fn extract_fence_lang(info: &str) -> Option<String> {
    let token = info
        .trim()
        .split(|c: char| c.is_ascii_whitespace() || c == ',' || c == '{')
        .next()
        .unwrap_or("");
    if token.is_empty() {
        None
    } else {
        Some(token.to_string())
    }
}

fn spans_only_whitespace(spans: &[TextSpan]) -> bool {
    spans.iter().all(|s| s.text.trim().is_empty())
}

fn slugify_heading(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.trim().chars() {
        if ch.is_alphanumeric() {
            for lower in ch.to_lowercase() {
                out.push(lower);
            }
        } else if ch == ' ' || ch == '-' {
            out.push('-');
        } else if ch == '_' {
            out.push('_');
        }
    }
    if out.is_empty() {
        "section".to_string()
    } else {
        out
    }
}

fn parse_html_img_attrs(tag: &str) -> Option<(String, String, String)> {
    let src = extract_html_attr(tag, "src")?;
    let alt = extract_html_attr(tag, "alt").unwrap_or_default();
    let title = extract_html_attr(tag, "title").unwrap_or_default();
    Some((src, alt, title))
}

fn extract_html_attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let needle = format!("{name}=");
    let mut search_from = 0;
    while let Some(rel) = lower[search_from..].find(&needle) {
        let pos = search_from + rel;
        let preceded_ok = pos == 0
            || tag.as_bytes()[pos - 1].is_ascii_whitespace()
            || tag.as_bytes()[pos - 1] == b'<';
        let after = pos + needle.len();
        if preceded_ok && after < tag.len() {
            let rest = tag[after..].trim_start();
            if let Some(quote) = rest.bytes().next().filter(|&b| b == b'"' || b == b'\'') {
                if let Some(end) = rest[1..].find(quote as char) {
                    return Some(rest[1..1 + end].to_string());
                }
            }
        }
        search_from = after;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn strips_yaml_frontmatter_and_preserves_hr() {
        let with_fm = "---\ntitle: Demo\ntags: [rust, gpui]\n---\n# Hello\nBody\n";
        let doc = parse(with_fm);
        assert_eq!(doc.title.as_deref(), Some("Hello"));
        assert_eq!(doc.blocks.len(), 2);
        assert!(matches!(&doc.blocks[0], Block::Heading { level: 1, id, .. } if id == "hello"));

        let hr_only = "---\n\nJust a horizontal rule.\n";
        let doc2 = parse(hr_only);
        assert!(matches!(doc2.blocks[0], Block::ThematicBreak));
    }

    #[test]
    fn parses_gfm_headings_inline_styles_and_links() {
        let md = r#"# Main Title

Hello **bold**, *italic*, ~~strike~~, `code`, and [**bold link**](https://example.com).

## Main Title
"#;
        let doc = parse(md);
        assert_eq!(doc.title.as_deref(), Some("Main Title"));
        assert_eq!(doc.stats.heading_count, 2);

        // Duplicate heading IDs get deduplicated.
        assert!(matches!(&doc.blocks[0], Block::Heading { level: 1, id, .. } if id == "main-title"));
        assert!(matches!(&doc.blocks[2], Block::Heading { level: 2, id, .. } if id == "main-title-1"));

        let Block::Paragraph { spans } = &doc.blocks[1] else {
            panic!("expected paragraph");
        };
        let (flat, runs) = flatten_spans(spans);
        assert_eq!(flat, "Hello bold, italic, strike, code, and bold link.");

        // Ensure contiguous coverage and accurate style runs.
        let mut cursor = 0;
        for run in &runs {
            assert_eq!(run.start, cursor);
            assert!(flat.is_char_boundary(run.start));
            assert!(flat.is_char_boundary(run.end));
            cursor = run.end;
        }
        assert_eq!(cursor, flat.len());

        assert!(runs.iter().any(|r| &flat[r.range()] == "bold" && r.bold));
        assert!(runs.iter().any(|r| &flat[r.range()] == "italic" && r.italic));
        assert!(runs.iter().any(|r| &flat[r.range()] == "strike" && r.strikethrough));
        assert!(runs.iter().any(|r| &flat[r.range()] == "code" && r.code));
        assert!(runs.iter().any(|r| {
            &flat[r.range()] == "bold link"
                && r.bold
                && r.link.as_deref() == Some("https://example.com")
        }));
    }

    #[test]
    fn parses_lists_nested_lists_and_tasklists() {
        let md = r#"- [x] Done task
- [ ] Pending task
  - Nested bullet

3. Third
4. Fourth
"#;
        let doc = parse(md);
        assert_eq!(doc.blocks.len(), 5);
        assert!(matches!(
            &doc.blocks[0],
            Block::ListItem { depth: 0, ordered: None, checked: Some(true), .. }
        ));
        assert!(matches!(
            &doc.blocks[1],
            Block::ListItem { depth: 0, ordered: None, checked: Some(false), .. }
        ));
        assert!(matches!(
            &doc.blocks[2],
            Block::ListItem { depth: 1, ordered: None, checked: None, .. }
        ));
        assert!(matches!(
            &doc.blocks[3],
            Block::ListItem { depth: 0, ordered: Some(3), checked: None, .. }
        ));
        assert!(matches!(
            &doc.blocks[4],
            Block::ListItem { depth: 0, ordered: Some(4), checked: None, .. }
        ));
    }

    #[test]
    fn parses_tables_code_blocks_quotes_and_images() {
        let md = r#"| Col A | Col B | Col C |
| :--- | :---: | ---: |
| left | mid | right |

```rust
fn main() {
    println!("hi");
}
```

> Outer quote
>
> > Nested quote

![Architecture](./arch.png "Diagram")
"#;
        let doc = parse(md);

        let Block::Table {
            headers,
            alignments,
            rows,
        } = &doc.blocks[0]
        else {
            panic!("expected table");
        };
        assert_eq!(headers.len(), 3);
        assert_eq!(plain_text(&headers[0]), "Col A");
        assert_eq!(
            alignments,
            &[TableAlign::Left, TableAlign::Center, TableAlign::Right]
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(plain_text(&rows[0][2]), "right");

        let Block::CodeBlock {
            language,
            code,
            line_count,
        } = &doc.blocks[1]
        else {
            panic!("expected code block");
        };
        assert_eq!(language.as_deref(), Some("rust"));
        assert_eq!(*line_count, 3);
        assert!(code.contains("println!"));

        assert!(matches!(&doc.blocks[2], Block::BlockQuote { depth: 1, .. }));
        assert!(matches!(&doc.blocks[3], Block::BlockQuote { depth: 2, .. }));

        assert!(matches!(
            &doc.blocks[4],
            Block::Image { alt, url, title }
            if alt == "Architecture" && url == "./arch.png" && title == "Diagram"
        ));
    }

    #[test]
    fn splits_huge_table_into_virtualizable_chunks() {
        let mut md = String::from("| K | V |\n| - | - |\n");
        for i in 0..150 {
            md.push_str(&format!("| k{i} | v{i} |\n"));
        }
        let doc = parse(&md);
        assert_eq!(doc.blocks.len(), 3); // 64 + 64 + 22
        let Block::Table { headers, rows, .. } = &doc.blocks[0] else {
            panic!("expected first table chunk");
        };
        assert_eq!(headers.len(), 2);
        assert_eq!(rows.len(), MAX_TABLE_ROWS_PER_BLOCK);

        let Block::Table { headers, rows, .. } = &doc.blocks[1] else {
            panic!("expected second table chunk");
        };
        assert!(headers.is_empty());
        assert_eq!(rows.len(), MAX_TABLE_ROWS_PER_BLOCK);

        let Block::Table { headers, rows, .. } = &doc.blocks[2] else {
            panic!("expected third table chunk");
        };
        assert!(headers.is_empty());
        assert_eq!(rows.len(), 150 - 2 * MAX_TABLE_ROWS_PER_BLOCK);
    }

    #[test]
    fn large_two_megabyte_document_parses_fast() {
        // Generate a realistic ~2.1 MB Markdown document with headings, prose, lists, tables,
        // blockquotes, and fenced code blocks.
        let section = r#"## Section Overview

This is a realistic paragraph with **bold text**, *emphasized words*, `inline_code()`, and a [documentation link](https://example.com/docs) for benchmarking virtualized list parsing.

- [x] Fast flat block output
- [ ] Zero eager syntax highlighting at parse time
  - Nested detail item

> Blockquotes flatten cleanly into independent virtualized blocks so huge quotes stay responsive.

```rust
pub fn compute(x: usize) -> usize {
    (0..x).map(|i| i * 2).sum()
}
```

| Metric | Target | Notes |
| :--- | :---: | ---: |
| Idle CPU | 0% | Event-driven redraw |
| Parse | Fast | Linear scan |

---

"#;
        let repeats = (2 * 1024 * 1024) / section.len() + 1;
        let mut big_md = String::with_capacity(repeats * section.len() + 32);
        big_md.push_str("# Huge Benchmark Document\n\n");
        for _ in 0..repeats {
            big_md.push_str(section);
        }
        assert!(big_md.len() >= 2 * 1024 * 1024);

        let start = Instant::now();
        let doc = parse(&big_md);
        let elapsed = start.elapsed();
        println!(
            "parsed {:.2} MB ({} blocks, {} headings, {} code blocks) in {:?}",
            big_md.len() as f64 / (1024.0 * 1024.0),
            doc.blocks.len(),
            doc.stats.heading_count,
            doc.stats.code_block_count,
            elapsed
        );

        assert_eq!(doc.title.as_deref(), Some("Huge Benchmark Document"));
        assert!(doc.blocks.len() > 10_000, "expected 10,000+ blocks, got {}", doc.blocks.len());
        assert_eq!(doc.stats.byte_len, big_md.len());
        assert_eq!(doc.stats.block_count, doc.blocks.len());
        assert!(
            elapsed.as_millis() < 1000,
            "expected ~2MB Markdown to parse in <1000ms, took {elapsed:?} ({} blocks)",
            doc.blocks.len()
        );
    }
}
