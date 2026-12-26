//! Fast GFM Markdown parser producing a flat, memory-compact, virtualization-friendly [`Document`].
//!
//! Blocks are emitted in display order so GPUI's `ListState` / `list()` can render only the
//! visible viewport even for multi-megabyte documents with 10,000+ blocks. Huge GFM tables and
//! huge fenced code blocks are automatically split into seamless continuation chunks, and syntax
//! highlighting is intentionally deferred to [`crate::highlight`] at render time.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

/// Maximum number of body rows kept inside a single [`Block::Table`] before splitting into
/// continuation chunks (with empty `headers`) so huge tables still virtualize smoothly.
pub const MAX_TABLE_ROWS_PER_BLOCK: usize = 32;

/// Maximum number of lines kept inside a single [`Block::CodeBlock`] before splitting into
/// seamless continuation chunks so multi-thousand-line code blocks scroll at 60fps.
pub const MAX_CODE_LINES_PER_BLOCK: usize = 128;

/// Position of a virtualized chunk within a potentially split code block or table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChunkPosition {
    /// Standalone unsplit block.
    Single,
    /// First chunk of a multi-chunk block (renders header bar / table header and top corners).
    First,
    /// Interior chunk of a multi-chunk block (square corners, seamless side borders).
    Middle,
    /// Final chunk of a multi-chunk block (bottom rounded corners and trailing margin).
    Last,
}

impl ChunkPosition {
    /// Returns `true` for the first (or only) chunk of a block.
    #[inline]
    pub const fn is_first(self) -> bool {
        matches!(self, Self::Single | Self::First)
    }

    /// Returns `true` for the last (or only) chunk of a block.
    #[inline]
    pub const fn is_last(self) -> bool {
        matches!(self, Self::Single | Self::Last)
    }
}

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

impl Document {
    /// Estimates the mean rendered pixel height per block for the current `font_size` and
    /// `content_max_width`, used to seed GPUI's `ListState` height hints on frame 1 so the
    /// scrollbar thumb and drag range match the true document length immediately.
    pub fn estimate_mean_block_height(&self, font_size: f32, content_max_width: f32) -> f32 {
        if self.blocks.is_empty() {
            return 48.0;
        }

        // Usable text column width after horizontal padding (36px each side).
        let text_col_w = (content_max_width - 72.0).max(200.0);
        // Approximate average character advance for proportional body text.
        let chars_per_line = (text_col_w / (font_size * 0.54)).max(24.0);
        let body_lh = (font_size * 1.62).round();
        let list_lh = (font_size * 1.58).round();
        let code_size = (font_size * 0.88).clamp(11.0, 24.0);
        let code_lh = (code_size * 1.52).round();
        let cell_lh = ((font_size * 0.93).clamp(11.0, 24.0) * 1.48).round();

        let mut total_h = 0.0f64;
        for block in &self.blocks {
            let h = match block {
                Block::Heading { level, spans, .. } => {
                    let (scale, mt, mb, border) = match level {
                        1 => (1.95, 22.0, 14.0, 10.0),
                        2 => (1.50, 22.0, 12.0, 8.0),
                        3 => (1.25, 18.0, 8.0, 0.0),
                        4 => (1.05, 14.0, 6.0, 0.0),
                        5 => (0.92, 12.0, 6.0, 0.0),
                        _ => (0.85, 12.0, 6.0, 0.0),
                    };
                    let size_px = (font_size * scale).round();
                    let lh = (size_px * 1.3).round();
                    let chars = spans_char_estimate(spans);
                    let heading_cpl = (text_col_w / (size_px * 0.56)).max(12.0);
                    let lines = ((chars as f32 / heading_cpl).ceil()).max(1.0);
                    mt + mb + border + lines * lh
                }
                Block::Paragraph { spans } => {
                    let lines = estimate_wrapped_lines(spans, chars_per_line);
                    lines * body_lh + 14.0
                }
                Block::CodeBlock(code) => {
                    let header = if code.chunk.is_first() { 27.0 } else { 0.0 };
                    let pad = if code.chunk == ChunkPosition::Single {
                        22.0
                    } else if code.chunk.is_first() || code.chunk.is_last() {
                        12.0
                    } else {
                        2.0
                    };
                    let margin = if code.chunk.is_last() { 16.0 } else { 0.0 };
                    let lines = code.line_count.max(1) as f32;
                    header + pad + margin + lines * code_lh
                }
                Block::BlockQuote { spans, .. } => {
                    let lines = estimate_wrapped_lines(spans, (chars_per_line - 4.0).max(18.0));
                    lines * list_lh + 18.0
                }
                Block::ListItem { spans, depth, .. } => {
                    let indent_chars = f32::from(*depth) * 3.0 + 3.0;
                    let lines =
                        estimate_wrapped_lines(spans, (chars_per_line - indent_chars).max(18.0));
                    lines * list_lh + 6.0
                }
                Block::Table(table) => {
                    let header_h = if table.headers.is_empty() {
                        0.0
                    } else {
                        cell_lh + 17.0
                    };
                    let row_h = cell_lh + 15.0;
                    let margin = if table.chunk.is_last() { 16.0 } else { 0.0 };
                    header_h + (table.rows.len() as f32) * row_h + margin
                }
                Block::ThematicBreak => 42.0,
                Block::Image(_) => 220.0,
            };
            total_h += f64::from(h);
        }

        ((total_h / self.blocks.len() as f64) as f32).clamp(24.0, 2000.0)
    }
}

fn spans_char_estimate(spans: &[TextSpan]) -> usize {
    // Fast byte-based approximation that handles CJK (~3 bytes ≈ 1.8 Latin chars) smoothly.
    spans.iter().map(|s| s.text.len()).sum()
}

fn estimate_wrapped_lines(spans: &[TextSpan], chars_per_line: f32) -> f32 {
    let mut chars = 0usize;
    let mut hard_breaks = 0usize;
    for s in spans {
        chars += s.text.len();
        hard_breaks += s.text.bytes().filter(|&b| b == b'\n').count();
    }
    let wrapped = (chars as f32 / chars_per_line).ceil().max(1.0);
    wrapped + hard_breaks as f32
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

/// Compact inline styled text fragment (40 bytes, zero spare String capacity).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextSpan {
    pub text: Box<str>,
    pub link: Option<Arc<str>>,
    pub bold: bool,
    pub italic: bool,
    pub strikethrough: bool,
    pub code: bool,
}

impl TextSpan {
    /// Creates an unstyled plain text span.
    pub fn plain(text: impl Into<Box<str>>) -> Self {
        Self {
            text: text.into(),
            link: None,
            bold: false,
            italic: false,
            strikethrough: false,
            code: false,
        }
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
    pub link: Option<Arc<str>>,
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
            && self.link.as_deref() == span.link.as_deref()
    }
}

/// Boxed payload for [`Block::CodeBlock`] so small blocks do not pay for code metadata size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeBlockData {
    pub language: Option<Box<str>>,
    /// Displayed text for this chunk (shared zero-copy into GPUI `SharedString`).
    pub code: Arc<str>,
    /// Full original code text for the `Copy` button when a giant block was split into chunks
    /// (`None` when `chunk == ChunkPosition::Single`, where `code` already holds the full text).
    pub full_code: Option<Arc<str>>,
    /// Logical code block group index shared across chunks of the same fenced code block
    /// so per-block `Wrap` and `Copy` feedback stay synchronized across chunks.
    pub group_id: usize,
    /// Line count of this displayed chunk.
    pub line_count: usize,
    /// Total line count of the entire fenced code block.
    pub total_line_count: usize,
    /// Chunk position for seamless border/corner/header rendering.
    pub chunk: ChunkPosition,
}

impl CodeBlockData {
    /// Returns the complete code text to copy when the user clicks the block's `Copy` button.
    #[inline]
    pub fn copy_text(&self) -> &Arc<str> {
        self.full_code.as_ref().unwrap_or(&self.code)
    }
}

/// Inline spans belonging to a single GFM table cell.
pub type TableCell = Box<[TextSpan]>;

/// Cells belonging to a single GFM table row.
pub type TableRow = Box<[TableCell]>;

/// Boxed payload for [`Block::Table`] so `size_of::<Block>()` stays compact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableBlock {
    pub headers: Box<[TableCell]>,
    pub alignments: Box<[TableAlign]>,
    pub rows: Box<[TableRow]>,
    pub chunk: ChunkPosition,
    /// Zero-based index of the first body row in this chunk (preserves zebra striping across chunks).
    pub row_offset: usize,
}

/// Boxed payload for [`Block::Image`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageBlock {
    pub alt: Box<str>,
    pub url: Box<str>,
    pub title: Box<str>,
}

/// Flattened, memory-compact, virtualizable Markdown block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    Heading {
        level: u8,
        spans: Box<[TextSpan]>,
        id: Box<str>,
    },
    Paragraph {
        spans: Box<[TextSpan]>,
    },
    CodeBlock(Box<CodeBlockData>),
    BlockQuote {
        depth: u8,
        spans: Box<[TextSpan]>,
    },
    ListItem {
        depth: u8,
        ordered: Option<u64>,
        checked: Option<bool>,
        spans: Box<[TextSpan]>,
    },
    Table(Box<TableBlock>),
    ThematicBreak,
    Image(Box<ImageBlock>),
}

/// Flattens a slice of [`TextSpan`]s into a single UTF-8 string and contiguous byte-range
/// [`InlineRun`]s ready for GPUI `StyledText` / `TextRun`.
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

/// Mutable span buffer used while accumulating inline events before freezing into [`TextSpan`].
struct SpanBuf {
    text: String,
    link: Option<Arc<str>>,
    bold: bool,
    italic: bool,
    strikethrough: bool,
    code: bool,
}

impl SpanBuf {
    #[inline]
    fn same_style(&self, other: &Self) -> bool {
        self.bold == other.bold
            && self.italic == other.italic
            && self.strikethrough == other.strikethrough
            && self.code == other.code
            && self.link.as_deref() == other.link.as_deref()
    }

    #[inline]
    fn freeze(self) -> TextSpan {
        TextSpan {
            text: self.text.into_boxed_str(),
            link: self.link,
            bold: self.bold,
            italic: self.italic,
            strikethrough: self.strikethrough,
            code: self.code,
        }
    }
}

#[inline]
fn freeze_spans(bufs: &mut Vec<SpanBuf>) -> Box<[TextSpan]> {
    bufs.drain(..)
        .map(SpanBuf::freeze)
        .collect::<Vec<_>>()
        .into_boxed_slice()
}

struct ActiveImage {
    url: String,
    title: String,
    alt: String,
    link: Option<Arc<str>>,
}

struct ItemState {
    depth: u8,
    ordered: Option<u64>,
    checked: Option<bool>,
    emitted: bool,
}

struct TableState {
    alignments: Vec<TableAlign>,
    headers: Vec<TableCell>,
    rows: Vec<TableRow>,
    in_head: bool,
    current_row: Vec<TableCell>,
    current_cell: Vec<SpanBuf>,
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
    current_spans: Vec<SpanBuf>,
    pending_images: Vec<ActiveImage>,
    active_image: Option<ActiveImage>,
    strong_depth: u8,
    emphasis_depth: u8,
    strike_depth: u8,
    link_stack: Vec<Arc<str>>,
}

impl DocBuilder {
    fn new(body_len: usize) -> Self {
        Self {
            blocks: Vec::with_capacity((body_len / 96).clamp(8, 32_768)),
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
                self.link_stack.push(Arc::<str>::from(dest_url.as_ref()));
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
                let spans = freeze_spans(&mut self.current_spans);
                let text = plain_text(&spans);
                let trimmed = text.trim();
                if level == 1 && self.title.is_none() && !trimmed.is_empty() {
                    self.title = Some(trimmed.to_string());
                } else if self.fallback_title.is_none() && !trimmed.is_empty() {
                    self.fallback_title = Some(trimmed.to_string());
                }
                let id = self.unique_heading_id(&text).into_boxed_str();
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
                let language = self.code_lang.take().map(String::into_boxed_str);
                self.emit_code_block(language, code);
            }
            TagEnd::List(_) => {
                self.list_stack.pop();
            }
            TagEnd::Item => {
                self.materialize_pending_images_inline();
                if let Some(item) = self.item_stack.pop() {
                    let spans = freeze_spans(&mut self.current_spans);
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
                    let cell = freeze_spans(&mut table.current_cell);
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
                    let row = std::mem::take(&mut table.current_row).into_boxed_slice();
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
                        && span_bufs_only_whitespace(&self.current_spans);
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

    fn emit_code_block(&mut self, language: Option<Box<str>>, code: String) {
        let group_id = self.code_block_count;
        self.code_block_count += 1;

        let total_line_count = if code.is_empty() {
            0
        } else {
            code.bytes().filter(|&b| b == b'\n').count() + 1
        };

        if total_line_count <= MAX_CODE_LINES_PER_BLOCK {
            self.blocks.push(Block::CodeBlock(Box::new(CodeBlockData {
                language,
                code: Arc::<str>::from(code),
                full_code: None,
                group_id,
                line_count: total_line_count,
                total_line_count,
                chunk: ChunkPosition::Single,
            })));
            return;
        }

        // Split giant code blocks into `MAX_CODE_LINES_PER_BLOCK`-line chunks so GPUI only
        // shapes and syntax-highlights the visible portion while `Copy` still copies all lines.
        let full_code: Arc<str> = Arc::from(code);
        let bytes = full_code.as_bytes();
        let mut chunk_ranges: Vec<(usize, usize, usize)> = Vec::new();
        let mut start = 0usize;
        let mut lines_in_chunk = 0usize;

        for (idx, &b) in bytes.iter().enumerate() {
            if b == b'\n' {
                lines_in_chunk += 1;
                if lines_in_chunk >= MAX_CODE_LINES_PER_BLOCK {
                    // Strip trailing `\r` if CRLF so chunks don't leave dangling carriage returns.
                    let end = if idx > start && bytes[idx - 1] == b'\r' {
                        idx - 1
                    } else {
                        idx
                    };
                    chunk_ranges.push((start, end, lines_in_chunk));
                    start = idx + 1;
                    lines_in_chunk = 0;
                }
            }
        }
        if start < bytes.len() {
            chunk_ranges.push((start, bytes.len(), lines_in_chunk + 1));
        } else if bytes.last() == Some(&b'\n') && start == bytes.len() && chunk_ranges.is_empty() {
            chunk_ranges.push((0, 0, 0));
        }

        let num_chunks = chunk_ranges.len();
        for (ix, (s, e, chunk_lines)) in chunk_ranges.into_iter().enumerate() {
            let chunk = if num_chunks <= 1 {
                ChunkPosition::Single
            } else if ix == 0 {
                ChunkPosition::First
            } else if ix + 1 == num_chunks {
                ChunkPosition::Last
            } else {
                ChunkPosition::Middle
            };
            let chunk_code = Arc::<str>::from(&full_code[s..e]);
            self.blocks.push(Block::CodeBlock(Box::new(CodeBlockData {
                language: language.clone(),
                code: chunk_code,
                full_code: if chunk.is_first() {
                    Some(Arc::clone(&full_code))
                } else {
                    None
                },
                group_id,
                line_count: chunk_lines,
                total_line_count,
                chunk,
            })));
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
        let spans = freeze_spans(&mut self.current_spans);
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
        if !self.pending_images.is_empty() && span_bufs_only_whitespace(&self.current_spans) {
            self.current_spans.clear();
            for img in self.pending_images.drain(..) {
                self.blocks.push(Block::Image(Box::new(ImageBlock {
                    alt: img.alt.into_boxed_str(),
                    url: img.url.into_boxed_str(),
                    title: img.title.into_boxed_str(),
                })));
            }
            return;
        }

        self.materialize_pending_images_inline();
        let spans = freeze_spans(&mut self.current_spans);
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
        let total_rows = table.rows.len();
        if total_rows <= MAX_TABLE_ROWS_PER_BLOCK {
            self.blocks.push(Block::Table(Box::new(TableBlock {
                headers: table.headers.into_boxed_slice(),
                alignments: table.alignments.into_boxed_slice(),
                rows: table.rows.into_boxed_slice(),
                chunk: ChunkPosition::Single,
                row_offset: 0,
            })));
            return;
        }

        let alignments: Box<[TableAlign]> = table.alignments.into_boxed_slice();
        let mut headers: Box<[TableCell]> = table.headers.into_boxed_slice();
        let num_chunks = total_rows.div_ceil(MAX_TABLE_ROWS_PER_BLOCK);
        let mut iter = table.rows.into_iter();
        let mut chunk_ix = 0usize;
        let mut row_offset = 0usize;

        loop {
            let chunk_rows: Box<[TableRow]> = iter
                .by_ref()
                .take(MAX_TABLE_ROWS_PER_BLOCK)
                .collect::<Vec<_>>()
                .into_boxed_slice();
            if chunk_rows.is_empty() {
                break;
            }
            let chunk = if chunk_ix == 0 {
                ChunkPosition::First
            } else if chunk_ix + 1 >= num_chunks {
                ChunkPosition::Last
            } else {
                ChunkPosition::Middle
            };
            let count = chunk_rows.len();
            self.blocks.push(Block::Table(Box::new(TableBlock {
                headers: std::mem::take(&mut headers),
                alignments: alignments.clone(),
                rows: chunk_rows,
                chunk,
                row_offset,
            })));
            row_offset += count;
            chunk_ix += 1;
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
                    && span_bufs_only_whitespace(&self.current_spans)
                {
                    self.blocks.push(Block::Image(Box::new(ImageBlock {
                        alt: alt.into_boxed_str(),
                        url: url.into_boxed_str(),
                        title: title.into_boxed_str(),
                    })));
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
        let span = SpanBuf {
            text: label,
            link: img.link.or_else(|| Some(Arc::<str>::from(img.url))),
            bold: self.strong_depth > 0,
            italic: self.emphasis_depth > 0,
            strikethrough: self.strike_depth > 0,
            code: false,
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
        let link = self.link_stack.last();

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
                && last.link.as_deref() == link.map(Arc::as_ref)
            {
                last.text.push_str(text);
                return;
            }
        }
        target.push(SpanBuf {
            text: text.to_string(),
            link: link.cloned(),
            bold,
            italic,
            strikethrough,
            code,
        });
    }

    fn push_span(&mut self, span: SpanBuf) {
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
        if let Some(count) = self.slug_counts.get_mut(&base) {
            let suffix = *count;
            *count += 1;
            format!("{base}-{suffix}")
        } else {
            self.slug_counts.insert(base.clone(), 1);
            base
        }
    }

    fn finish(mut self, byte_len: usize, line_count: usize, word_count: usize) -> Document {
        self.blocks.shrink_to_fit();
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

fn span_bufs_only_whitespace(spans: &[SpanBuf]) -> bool {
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
    fn block_and_span_sizes_stay_memory_compact() {
        assert!(
            std::mem::size_of::<Block>() <= 48,
            "Block enum grew too large: {} bytes",
            std::mem::size_of::<Block>()
        );
        assert!(
            std::mem::size_of::<TextSpan>() <= 48,
            "TextSpan grew too large: {} bytes",
            std::mem::size_of::<TextSpan>()
        );
    }

    #[test]
    fn strips_yaml_frontmatter_and_preserves_hr() {
        let with_fm = "---\ntitle: Demo\ntags: [rust, gpui]\n---\n# Hello\nBody\n";
        let doc = parse(with_fm);
        assert_eq!(doc.title.as_deref(), Some("Hello"));
        assert_eq!(doc.blocks.len(), 2);
        assert!(matches!(&doc.blocks[0], Block::Heading { level: 1, id, .. } if id.as_ref() == "hello"));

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
        assert!(matches!(&doc.blocks[0], Block::Heading { level: 1, id, .. } if id.as_ref() == "main-title"));
        assert!(matches!(&doc.blocks[2], Block::Heading { level: 2, id, .. } if id.as_ref() == "main-title-1"));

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

        let Block::Table(table) = &doc.blocks[0] else {
            panic!("expected table");
        };
        assert_eq!(table.headers.len(), 3);
        assert_eq!(plain_text(&table.headers[0]), "Col A");
        assert_eq!(
            table.alignments.as_ref(),
            &[TableAlign::Left, TableAlign::Center, TableAlign::Right]
        );
        assert_eq!(table.rows.len(), 1);
        assert_eq!(plain_text(&table.rows[0][2]), "right");
        assert_eq!(table.chunk, ChunkPosition::Single);

        let Block::CodeBlock(code) = &doc.blocks[1] else {
            panic!("expected code block");
        };
        assert_eq!(code.language.as_deref(), Some("rust"));
        assert_eq!(code.line_count, 3);
        assert_eq!(code.total_line_count, 3);
        assert_eq!(code.chunk, ChunkPosition::Single);
        assert!(code.code.contains("println!"));

        assert!(matches!(&doc.blocks[2], Block::BlockQuote { depth: 1, .. }));
        assert!(matches!(&doc.blocks[3], Block::BlockQuote { depth: 2, .. }));

        let Block::Image(img) = &doc.blocks[4] else {
            panic!("expected image");
        };
        assert_eq!(img.alt.as_ref(), "Architecture");
        assert_eq!(img.url.as_ref(), "./arch.png");
        assert_eq!(img.title.as_ref(), "Diagram");
    }

    #[test]
    fn splits_huge_table_into_virtualizable_chunks() {
        let mut md = String::from("| K | V |\n| - | - |\n");
        let total = MAX_TABLE_ROWS_PER_BLOCK * 2 + 17;
        for i in 0..total {
            md.push_str(&format!("| k{i} | v{i} |\n"));
        }
        let doc = parse(&md);
        assert_eq!(doc.blocks.len(), 3);

        let Block::Table(t0) = &doc.blocks[0] else {
            panic!("expected first table chunk");
        };
        assert_eq!(t0.headers.len(), 2);
        assert_eq!(t0.rows.len(), MAX_TABLE_ROWS_PER_BLOCK);
        assert_eq!(t0.chunk, ChunkPosition::First);
        assert_eq!(t0.row_offset, 0);

        let Block::Table(t1) = &doc.blocks[1] else {
            panic!("expected second table chunk");
        };
        assert!(t1.headers.is_empty());
        assert_eq!(t1.rows.len(), MAX_TABLE_ROWS_PER_BLOCK);
        assert_eq!(t1.chunk, ChunkPosition::Middle);
        assert_eq!(t1.row_offset, MAX_TABLE_ROWS_PER_BLOCK);

        let Block::Table(t2) = &doc.blocks[2] else {
            panic!("expected third table chunk");
        };
        assert!(t2.headers.is_empty());
        assert_eq!(t2.rows.len(), 17);
        assert_eq!(t2.chunk, ChunkPosition::Last);
        assert_eq!(t2.row_offset, MAX_TABLE_ROWS_PER_BLOCK * 2);
    }

    #[test]
    fn splits_huge_code_block_into_seamless_chunks_with_full_copy() {
        let total_lines = MAX_CODE_LINES_PER_BLOCK * 2 + 15;
        let mut md = String::from("```rust\n");
        for i in 1..=total_lines {
            md.push_str(&format!("let v_{i} = {i};\n"));
        }
        md.push_str("```\n");

        let doc = parse(&md);
        assert_eq!(doc.stats.code_block_count, 1);
        assert_eq!(doc.blocks.len(), 3);

        let Block::CodeBlock(c0) = &doc.blocks[0] else {
            panic!("expected first code chunk");
        };
        assert_eq!(c0.chunk, ChunkPosition::First);
        assert_eq!(c0.line_count, MAX_CODE_LINES_PER_BLOCK);
        assert_eq!(c0.total_line_count, total_lines);
        assert!(c0.full_code.is_some());
        assert!(c0.copy_text().contains(&format!("let v_{total_lines}")));

        let Block::CodeBlock(c1) = &doc.blocks[1] else {
            panic!("expected middle code chunk");
        };
        assert_eq!(c1.chunk, ChunkPosition::Middle);
        assert_eq!(c1.group_id, c0.group_id);
        assert_eq!(c1.line_count, MAX_CODE_LINES_PER_BLOCK);
        assert!(c1.full_code.is_none());

        let Block::CodeBlock(c2) = &doc.blocks[2] else {
            panic!("expected last code chunk");
        };
        assert_eq!(c2.chunk, ChunkPosition::Last);
        assert_eq!(c2.group_id, c0.group_id);
        assert_eq!(c2.line_count, 15);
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
        let mean_h = doc.estimate_mean_block_height(15.0, 880.0);
        println!(
            "parsed {:.2} MB ({} blocks, {} headings, {} code blocks, est mean height {:.1}px) in {:?}",
            big_md.len() as f64 / (1024.0 * 1024.0),
            doc.blocks.len(),
            doc.stats.heading_count,
            doc.stats.code_block_count,
            mean_h,
            elapsed
        );

        assert_eq!(doc.title.as_deref(), Some("Huge Benchmark Document"));
        assert!(doc.blocks.len() > 10_000, "expected 10,000+ blocks, got {}", doc.blocks.len());
        assert_eq!(doc.stats.byte_len, big_md.len());
        assert_eq!(doc.stats.block_count, doc.blocks.len());
        assert!(mean_h > 30.0 && mean_h < 300.0);
        assert!(
            elapsed.as_millis() < 1000,
            "expected ~2MB Markdown to parse in <1000ms, took {elapsed:?} ({} blocks)",
            doc.blocks.len()
        );
    }
}
