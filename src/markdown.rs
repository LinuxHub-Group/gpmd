//! Fast GFM Markdown parser producing a flat, memory-compact, virtualization-friendly [`Document`].
//!
//! Blocks are emitted in display order so GPUI's `ListState` / `list()` can render only the
//! visible viewport even for multi-megabyte documents with 10,000+ blocks. Huge GFM tables and
//! huge fenced code blocks are automatically split into seamless continuation chunks, and syntax
//! highlighting is intentionally deferred to [`crate::highlight`] at render time.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use pulldown_cmark::{
    Alignment, BlockQuoteKind, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd,
};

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
                Block::BlockQuote {
                    spans, alert_title, ..
                } => {
                    let lines = estimate_wrapped_lines(spans, (chars_per_line - 4.0).max(18.0));
                    lines * list_lh + if *alert_title { 6.0 } else { 18.0 }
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
                Block::Math { .. } => 96.0,
                Block::Mermaid { .. } => 260.0,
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
    pub math: bool,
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
            math: false,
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
    pub math: bool,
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
            && self.math == span.math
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
    /// Logical table group index shared across split continuation chunks so horizontal scrolling stays synchronized.
    pub group_id: usize,
    /// Estimated character display width (half-width units) per column across the entire table.
    pub col_char_widths: Box<[u16]>,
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
        /// A standalone GFM alert marker, kept selectable on its own source line.
        alert_title: bool,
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
    /// Display LaTeX math block (`$$...$$` or fenced ```` ```math ````).
    Math {
        source: Arc<str>,
    },
    /// Fenced Mermaid diagram block (```` ```mermaid ````).
    Mermaid {
        source: Arc<str>,
    },
}

/// Flattens a slice of [`TextSpan`]s into a single UTF-8 string and contiguous byte-range
/// [`InlineRun`]s ready for GPUI `StyledText` / `TextRun`.
///
/// Adjacent spans with identical styling and link target are coalesced automatically.
/// Inline math spans (`span.math == true`) store raw LaTeX in `span.text` and are formatted
/// through [`format_inline_math`] when flattened to text.
pub fn flatten_spans(spans: &[TextSpan]) -> (String, Vec<InlineRun>) {
    let total_bytes: usize = spans.iter().map(|s| s.text.len()).sum();
    let mut text = String::with_capacity(total_bytes);
    let mut runs: Vec<InlineRun> = Vec::with_capacity(spans.len());

    for span in spans {
        if span.text.is_empty() {
            continue;
        }
        let start = text.len();
        if span.math {
            let formatted = format_inline_math(&span.text);
            text.push_str(&formatted);
        } else {
            text.push_str(&span.text);
        }
        let end = text.len();
        if start == end {
            continue;
        }

        if let Some(last) = runs.last_mut() {
            if !span.math && last.end == start && last.same_style_as_span(span) {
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
            math: span.math,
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
        if span.math {
            out.push_str(&format_inline_math(&span.text));
        } else {
            out.push_str(&span.text);
        }
    }
    out
}

/// Strips an optional leading YAML frontmatter block (`--- ... ---` or `--- ... ...`) and
/// returns the remaining Markdown body slice.
pub fn strip_frontmatter(input: &str) -> &str {
    split_frontmatter(input).1
}

fn split_frontmatter(input: &str) -> (Option<&str>, &str) {
    let s = input.strip_prefix('\u{FEFF}').unwrap_or(input);
    let after_open = if let Some(rest) = s.strip_prefix("---\r\n") {
        rest
    } else if let Some(rest) = s.strip_prefix("---\n") {
        rest
    } else {
        return (None, s);
    };

    let mut offset = 0usize;
    for line in after_open.split_inclusive('\n') {
        let trimmed = line.trim_end_matches(['\r', '\n']).trim();
        if trimmed == "---" || trimmed == "..." {
            return (
                Some(&after_open[..offset]),
                &after_open[offset + line.len()..],
            );
        }
        offset += line.len();
    }

    // No closing delimiter found: leave input intact (e.g. starts with a thematic break).
    (None, s)
}

/// Parses GitHub Flavored Markdown into a flat [`Document`] suitable for virtualized scrolling.
pub fn parse(input: &str) -> Document {
    parse_document(input, false).0
}

/// Like [`parse`], but preview leading YAML as searchable literal text and return
/// one 1-based original source line per virtual block, in nondecreasing order.
/// First chunks point at the opening fence or header, continuations at their first row.
pub fn parse_with_lines(input: &str) -> (Document, Vec<usize>) {
    parse_document(input, true)
}

/// Build a literal source view without interpreting fences, links, HTML or directives.
/// The caller supplies normalized LF text and a trusted language label, if any.
pub fn literal_text(input: String, language: Option<&str>) -> (Document, Vec<usize>) {
    let byte_len = input.len();
    let (lines, words) = count_lines_and_words(&input, 0);
    let mut builder = DocBuilder::new(0, true);
    if !input.is_empty() {
        builder.emit_code_block(language.map(Into::into), input, 64 * 1024);
    }
    builder.finish(byte_len, lines, words)
}

fn parse_document(input: &str, with_lines: bool) -> (Document, Vec<usize>) {
    let byte_len = input.len();
    let (frontmatter, body) = split_frontmatter(input);
    let frontmatter_len = input.len() - body.len();
    let (line_count, word_count) = count_lines_and_words(input, frontmatter_len);

    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_GFM
        | Options::ENABLE_MATH;

    let parser = Parser::new_ext(body, options);
    let mut builder = DocBuilder::new(body.len(), with_lines);
    if with_lines {
        if let Some(yaml) = frontmatter {
            builder.preview_frontmatter(yaml);
        }
        // End events repeat the opening range. Only advance through the original
        // bytes, never rescan a prefix or allocate an index for every source line.
        let mut newlines = input.match_indices('\n').peekable();
        for (event, range) in parser.into_offset_iter() {
            let start = frontmatter_len + range.start;
            while newlines.next_if(|&(i, _)| i < start).is_some() {
                builder.event_line += 1;
            }
            if builder.blocks.start_line == 0
                && !matches!(event, Event::SoftBreak | Event::HardBreak | Event::End(_))
            {
                builder.blocks.start_line = builder.event_line;
            }
            builder.handle_event(event);
        }
    } else {
        for event in parser {
            builder.handle_event(event);
        }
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
    math: bool,
}

impl SpanBuf {
    #[inline]
    fn same_style(&self, other: &Self) -> bool {
        !self.math
            && self.bold == other.bold
            && self.italic == other.italic
            && self.strikethrough == other.strikethrough
            && self.code == other.code
            && self.math == other.math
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
            math: self.math,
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

/// Track whether the paragraph can still be a standalone image gallery. Rescanning
/// all the accumulated soft breaks at each image makes a long gallery quadratic.
#[derive(Default)]
struct ParagraphSpans {
    bufs: Vec<SpanBuf>,
    has_text: bool,
}

impl ParagraphSpans {
    fn append_target(&mut self, text: &str) -> &mut Vec<SpanBuf> {
        self.has_text = self.has_text || !text.trim_start().is_empty();
        &mut self.bufs
    }

    fn clear(&mut self) {
        self.has_text = false;
        self.bufs.clear();
    }

    fn freeze(&mut self) -> Box<[TextSpan]> {
        self.has_text = false;
        freeze_spans(&mut self.bufs)
    }
}

struct ActiveImage {
    line: usize,
    url: String,
    title: String,
    alt: String,
    link: Option<Arc<str>>,
}

struct ItemState {
    first_block: usize,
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

/// Record source positions at emission, not per parser event: tight lists may
/// flush on the next tag, and a single event can emit an entire gallery or table.
struct BlockOutput {
    values: Vec<Block>,
    lines: Option<Vec<usize>>,
    // Zero between a display-math block and the next inline content.
    start_line: usize,
}

impl BlockOutput {
    fn push(&mut self, block: Block) {
        self.push_at(self.start_line, block);
    }

    fn push_at(&mut self, line: usize, block: Block) {
        if let Some(lines) = &mut self.lines {
            // A standalone inline HTML rule can precede the paragraph containing it
            // in display order. Keep the map sorted for source-line binary search.
            lines.push(line.max(lines.last().copied().unwrap_or(1)));
        }
        self.values.push(block);
    }
}

// A raw HTML block can swallow several lines up to a blank line. Only opt in
// when the block itself starts with a disclosure, never inside e.g. a comment.
enum HtmlBlockMode {
    Outside,
    FirstLine,
    Other,
    Ignored,
    Disclosure,
    HiddenUntil(&'static str),
}

// Style only a complete, short, text-only inline pair. Buffering the label
// rather than toggling Markdown style depths makes mismatches fail closed.
struct InlineHtmlLabel {
    close: &'static str,
    text: String,
}

impl InlineHtmlLabel {
    const MAX_BYTES: usize = 256;

    fn open(tag: &str) -> Option<Self> {
        let (_, close) = [
            ("<kbd>", "</kbd>"),
            ("<mark>", "</mark>"),
            ("<summary>", "</summary>"),
            ("<sup>", "</sup>"),
            ("<sub>", "</sub>"),
        ]
        .into_iter()
        .find(|(open, _)| tag.eq_ignore_ascii_case(open))?;
        Some(Self {
            close,
            text: String::new(),
        })
    }
}

enum InlineStyle {
    Plain,
    Code,
    Math,
    Strong,
}

struct DocBuilder {
    blocks: BlockOutput,
    event_line: usize,
    title: Option<String>,
    fallback_title: Option<String>,
    heading_count: usize,
    code_block_count: usize,
    table_count: usize,
    slug_counts: HashMap<String, usize>,

    // Block state
    in_paragraph: bool,
    active_heading: Option<u8>,
    quote_depth: u8,
    list_stack: Vec<Option<u64>>,
    item_stack: Vec<ItemState>,
    active_table: Option<TableState>,
    in_code_block: bool,
    code_fenced: bool,
    code_lang: Option<String>,
    code_buf: String,
    pending_footnote_prefix: Option<String>,
    html_block: HtmlBlockMode,

    // Inline state
    html_label: Option<InlineHtmlLabel>,
    current_spans: ParagraphSpans,
    pending_images: Vec<ActiveImage>,
    active_image: Option<ActiveImage>,
    strong_depth: u8,
    emphasis_depth: u8,
    strike_depth: u8,
    link_stack: Vec<Arc<str>>,
}

impl DocBuilder {
    fn new(body_len: usize, with_lines: bool) -> Self {
        let capacity = (body_len / 96).clamp(8, 32_768);
        Self {
            blocks: BlockOutput {
                values: Vec::with_capacity(capacity),
                lines: with_lines.then(|| Vec::with_capacity(capacity)),
                start_line: 1,
            },
            event_line: 1,
            title: None,
            fallback_title: None,
            heading_count: 0,
            code_block_count: 0,
            table_count: 0,
            slug_counts: HashMap::new(),
            in_paragraph: false,
            active_heading: None,
            quote_depth: 0,
            list_stack: Vec::new(),
            item_stack: Vec::new(),
            active_table: None,
            in_code_block: false,
            code_fenced: false,
            code_lang: None,
            code_buf: String::new(),
            pending_footnote_prefix: None,
            html_block: HtmlBlockMode::Outside,
            html_label: None,
            current_spans: ParagraphSpans::default(),
            pending_images: Vec::new(),
            active_image: None,
            strong_depth: 0,
            emphasis_depth: 0,
            strike_depth: 0,
            link_stack: Vec::new(),
        }
    }

    fn preview_frontmatter(&mut self, yaml: &str) {
        // Keep arbitrary nested YAML literal (never parse links or HTML here).
        // Bound the amount of text laid out at once, even for long metadata lists.
        let mut rows = yaml.lines().peekable();
        let mut line = 1;
        loop {
            let mut spans = Vec::new();
            let mut text = String::new();
            if line == 1 {
                let mut label = TextSpan::plain("Frontmatter");
                label.bold = true;
                spans.push(label);
            }
            for (i, row) in rows.by_ref().take(MAX_TABLE_ROWS_PER_BLOCK).enumerate() {
                if line == 1 || i > 0 {
                    text.push('\n');
                }
                text.push_str(row);
            }
            if !text.is_empty() {
                spans.push(TextSpan::plain(text));
            }
            self.blocks.push_at(
                line,
                Block::BlockQuote {
                    depth: 1,
                    alert_title: false,
                    spans: spans.into_boxed_slice(),
                },
            );
            if rows.peek().is_none() {
                break;
            }
            line += MAX_TABLE_ROWS_PER_BLOCK + usize::from(line == 1);
        }
    }

    fn handle_event(&mut self, event: Event<'_>) {
        if let Some(mut label) = self.html_label.take() {
            match &event {
                Event::Text(text)
                    if text.len() <= InlineHtmlLabel::MAX_BYTES - label.text.len() =>
                {
                    label.text.push_str(text);
                    self.html_label = Some(label);
                    return;
                }
                Event::InlineHtml(tag) if tag.eq_ignore_ascii_case(label.close) => {
                    match label.close {
                        "</kbd>" => self.push_inline_styled(&label.text, InlineStyle::Code),
                        "</mark>" | "</summary>" => {
                            self.push_inline_styled(&label.text, InlineStyle::Strong);
                        }
                        _ => {
                            let mapped = map_script_str(&label.text, label.close == "</sup>");
                            self.push_inline_text(mapped.as_deref().unwrap_or(&label.text));
                        }
                    }
                    return;
                }
                _ => self.push_inline_text(&label.text),
            }
        }
        match event {
            Event::Start(tag) => self.start_tag(tag),
            Event::End(tag) => self.end_tag(tag),
            Event::Text(text) => {
                // pulldown can report a raw block's leading indentation separately.
                if !matches!(self.html_block, HtmlBlockMode::Outside) && text.trim().is_empty() {
                    return;
                }
                if self.in_code_block {
                    self.code_buf.push_str(&text);
                } else if let Some(img) = self.active_image.as_mut() {
                    img.alt.push_str(&text);
                } else {
                    self.push_inline_text(&text);
                }
            }
            Event::Code(code) => {
                if let Some(img) = self.active_image.as_mut() {
                    img.alt.push_str(&code);
                } else {
                    self.push_inline_styled(&code, InlineStyle::Code);
                }
            }
            Event::InlineMath(latex) => {
                let trimmed = latex.trim();
                if trimmed.is_empty() {
                    return;
                }
                if let Some(img) = self.active_image.as_mut() {
                    img.alt.push_str(&format_inline_math(trimmed));
                } else {
                    self.push_inline_math(trimmed);
                }
            }
            Event::DisplayMath(latex) => {
                let trimmed = latex.trim();
                if trimmed.is_empty() {
                    return;
                }
                if self.active_table.is_some() || self.active_heading.is_some() {
                    self.push_inline_math(trimmed);
                } else {
                    if !self.current_spans.has_text {
                        self.current_spans.clear();
                    } else {
                        self.flush_paragraph_like();
                    }
                    self.blocks.push_at(
                        self.event_line,
                        Block::Math {
                            source: Arc::<str>::from(trimmed),
                        },
                    );
                    // The next text in this same paragraph begins a new block.
                    self.blocks.start_line = 0;
                }
            }
            Event::SoftBreak => {
                if self.in_code_block {
                    self.code_buf.push('\n');
                } else if let Some(img) = self.active_image.as_mut() {
                    img.alt.push(' ');
                } else {
                    self.push_inline_text(" ");
                }
            }
            Event::HardBreak => {
                if self.in_code_block {
                    self.code_buf.push('\n');
                } else if let Some(img) = self.active_image.as_mut() {
                    img.alt.push(' ');
                } else {
                    self.push_inline_text("\n");
                }
            }
            Event::Rule => {
                self.flush_pending_item_if_needed();
                self.blocks.push_at(self.event_line, Block::ThematicBreak);
            }
            Event::TaskListMarker(checked) => {
                if let Some(item) = self.item_stack.last_mut() {
                    item.checked = Some(checked);
                }
            }
            Event::FootnoteReference(label) => {
                let marker = format!("[{label}]");
                self.push_inline_text(&marker);
            }
            Event::Html(html) => self.handle_html_block_line(&html),
            Event::InlineHtml(html) => {
                if self.active_image.is_none() {
                    self.html_label = InlineHtmlLabel::open(&html);
                }
                if self.html_label.is_none() {
                    self.handle_html(&html);
                }
            }
        }
    }

    fn start_tag(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::HtmlBlock => self.html_block = HtmlBlockMode::FirstLine,
            Tag::Paragraph => {
                self.start_paragraph_line();
                self.in_paragraph = true;
                self.apply_pending_footnote_prefix();
            }
            Tag::Heading { level, .. } => {
                self.flush_pending_item_if_needed();
                self.blocks.start_line = self.event_line;
                self.active_heading = Some(heading_level_u8(level));
            }
            Tag::BlockQuote(kind) => {
                self.flush_pending_item_if_needed();
                self.quote_depth = self.quote_depth.saturating_add(1);
                if let Some(kind) = kind {
                    // Keep the label independent of the body: a quote may
                    // begin with a list, code fence or image, or be empty.
                    let mut label = TextSpan::plain(match kind {
                        BlockQuoteKind::Note => "Note",
                        BlockQuoteKind::Tip => "Tip",
                        BlockQuoteKind::Important => "Important",
                        BlockQuoteKind::Warning => "Warning",
                        BlockQuoteKind::Caution => "Caution",
                    });
                    label.bold = true;
                    self.blocks.push_at(
                        self.event_line,
                        Block::BlockQuote {
                            depth: self.quote_depth,
                            alert_title: true,
                            spans: Box::new([label]),
                        },
                    );
                }
            }
            Tag::CodeBlock(kind) => {
                self.flush_pending_item_if_needed();
                self.blocks.start_line = self.event_line;
                self.in_code_block = true;
                self.code_fenced = matches!(kind, CodeBlockKind::Fenced(_));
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
                self.blocks.start_line = self.event_line;
                let depth = self.list_stack.len().saturating_sub(1).min(u8::MAX as usize) as u8;
                let ordered = self.list_stack.last_mut().and_then(|counter| {
                    let current = (*counter)?;
                    *counter = Some(current.saturating_add(1));
                    Some(current)
                });
                self.item_stack.push(ItemState {
                    first_block: self.blocks.values.len(),
                    depth,
                    ordered,
                    checked: None,
                    emitted: false,
                });
            }
            Tag::Table(alignments) => {
                self.flush_pending_item_if_needed();
                self.blocks.start_line = self.event_line;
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
                    line: self.event_line,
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
            TagEnd::HtmlBlock => self.html_block = HtmlBlockMode::Outside,
            TagEnd::Paragraph => {
                self.in_paragraph = false;
                self.flush_paragraph_like();
            }
            TagEnd::Heading(_) => {
                let level = self.active_heading.take().unwrap_or(1);
                self.materialize_pending_images_inline();
                let spans = self.current_spans.freeze();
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
                let language = self.code_lang.take();
                if let Some(ref lang) = language {
                    if lang.eq_ignore_ascii_case("math") {
                        let trimmed = code.trim();
                        if !trimmed.is_empty() {
                            self.blocks.push(Block::Math {
                                source: Arc::<str>::from(trimmed),
                            });
                            return;
                        }
                    } else if lang.eq_ignore_ascii_case("mermaid") {
                        let trimmed = code.trim();
                        if !trimmed.is_empty() {
                            self.blocks.push(Block::Mermaid {
                                source: Arc::<str>::from(trimmed),
                            });
                            return;
                        }
                    }
                }
                self.emit_code_block(language.map(String::into_boxed_str), code, usize::MAX);
            }
            TagEnd::List(_) => {
                self.list_stack.pop();
            }
            TagEnd::Item => {
                self.materialize_pending_images_inline();
                if let Some(item) = self.item_stack.pop() {
                    let spans = self.current_spans.freeze();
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
                        && !self.current_spans.has_text;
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

    fn emit_code_block(&mut self, language: Option<Box<str>>, code: String, chunk_bytes: usize) {
        let group_id = self.code_block_count;
        self.code_block_count += 1;

        let total_line_count = if code.is_empty() {
            0
        } else {
            code.bytes().filter(|&b| b == b'\n').count() + 1
        };

        // Also bound shaping work for dense literal files (e.g. CSV rows).
        if total_line_count <= MAX_CODE_LINES_PER_BLOCK && code.len() <= chunk_bytes {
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
                if lines_in_chunk >= MAX_CODE_LINES_PER_BLOCK || idx - start >= chunk_bytes {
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
            self.blocks.start_line += chunk_lines + usize::from(ix == 0 && self.code_fenced);
        }
    }

    fn apply_pending_footnote_prefix(&mut self) {
        if let Some(prefix) = self.pending_footnote_prefix.take() {
            self.push_inline_text(&prefix);
        }
    }

    fn flush_pending_item_if_needed(&mut self) {
        if self.item_stack.is_empty() {
            return;
        }
        self.materialize_pending_images_inline();
        if self.current_spans.bufs.is_empty() {
            return;
        }
        let spans = self.current_spans.freeze();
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

    fn start_paragraph_line(&mut self) {
        // Retain the list marker's line only for an item's first block;
        // a heading or code block may already have appeared in this item.
        if self
            .item_stack
            .last()
            .is_none_or(|item| item.first_block != self.blocks.values.len())
        {
            self.blocks.start_line = self.event_line;
        }
    }

    fn flush_paragraph_like(&mut self) {
        if !self.pending_images.is_empty() && !self.current_spans.has_text {
            self.current_spans.clear();
            for img in self.pending_images.drain(..) {
                self.blocks.push_at(
                    img.line,
                    Block::Image(Box::new(ImageBlock {
                        alt: img.alt.into_boxed_str(),
                        url: img.url.into_boxed_str(),
                        title: img.title.into_boxed_str(),
                    })),
                );
            }
            return;
        }

        self.materialize_pending_images_inline();
        let spans = self.current_spans.freeze();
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
                    alert_title: false,
                    spans,
                });
            } else {
                self.blocks.push(Block::Paragraph { spans });
            }
        } else if self.quote_depth > 0 {
            self.blocks.push(Block::BlockQuote {
                depth: self.quote_depth,
                alert_title: false,
                spans,
            });
        } else {
            self.blocks.push(Block::Paragraph { spans });
        }
    }

    fn emit_table(&mut self, table: TableState) {
        let group_id = self.table_count;
        self.table_count += 1;

        let col_count = table
            .alignments
            .len()
            .max(table.headers.len())
            .max(table.rows.iter().map(|r| r.len()).max().unwrap_or(0));
        let mut widths = vec![6u16; col_count];
        for (ix, cell) in table.headers.iter().enumerate() {
            if ix < col_count {
                let w = cell_display_width(cell).clamp(6, 44) as u16;
                widths[ix] = widths[ix].max(w);
            }
        }
        for row in &table.rows {
            for (ix, cell) in row.iter().enumerate() {
                if ix < col_count {
                    let w = cell_display_width(cell).clamp(6, 44) as u16;
                    widths[ix] = widths[ix].max(w);
                }
            }
        }
        let col_char_widths: Box<[u16]> = widths.into_boxed_slice();

        let total_rows = table.rows.len();
        if total_rows <= MAX_TABLE_ROWS_PER_BLOCK {
            self.blocks.push(Block::Table(Box::new(TableBlock {
                headers: table.headers.into_boxed_slice(),
                alignments: table.alignments.into_boxed_slice(),
                rows: table.rows.into_boxed_slice(),
                chunk: ChunkPosition::Single,
                row_offset: 0,
                group_id,
                col_char_widths,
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
                group_id,
                col_char_widths: col_char_widths.clone(),
            })));
            // Only the first GFM chunk includes the header and alignment rows.
            self.blocks.start_line += count + if chunk_ix == 0 { 2 } else { 0 };
            row_offset += count;
            chunk_ix += 1;
        }
    }

    fn handle_html_block_line(&mut self, raw: &str) {
        let raw = raw.trim();
        if raw.is_empty() {
            // CRLF can produce a separate Html("\n") event.
            return;
        }
        if matches!(self.html_block, HtmlBlockMode::FirstLine) {
            let name = html_tag(raw).map_or("", |(name, _)| name);
            self.html_block = if disclosure_tag(name) {
                self.flush_pending_item_if_needed();
                HtmlBlockMode::Disclosure
            } else if raw.starts_with("<!--")
                || name.eq_ignore_ascii_case("script")
                || name.eq_ignore_ascii_case("style")
            {
                HtmlBlockMode::Ignored
            } else {
                HtmlBlockMode::Other
            };
        }
        match self.html_block {
            HtmlBlockMode::Other => self.handle_html(raw),
            HtmlBlockMode::Disclosure if !raw.contains(['<', '&']) => {
                self.emit_disclosure_text(raw, false);
            }
            HtmlBlockMode::Disclosure | HtmlBlockMode::HiddenUntil(_) => {
                self.handle_disclosure_line(raw);
            }
            _ => {}
        }
    }

    // Keep raw contents inert: don't recursively parse Markdown, create
    // links from attributes or turn embedded markup into image requests.
    // Emit each source line separately so long disclosures stay virtual.
    fn handle_disclosure_line(&mut self, raw: &str) {
        let mut line = raw;
        let mut text = String::new();
        let mut summary = false;
        while !line.is_empty() {
            if let HtmlBlockMode::HiddenUntil(end) = self.html_block {
                let Some(i) = line
                    .as_bytes()
                    .windows(end.len())
                    .position(|s| s.eq_ignore_ascii_case(end.as_bytes()))
                else {
                    break;
                };
                line = &line[i + end.len()..];
                self.html_block = HtmlBlockMode::Disclosure;
                continue;
            }
            let Some(i) = line.find(['<', '&']) else {
                text.push_str(line);
                break;
            };
            text.push_str(&line[..i]);
            line = &line[i..];
            if let Some(rest) = line.strip_prefix('&') {
                // Decode common escapes once, as text, never as new markup.
                let (escaped, ch) = [
                    ("amp;", '&'),
                    ("lt;", '<'),
                    ("gt;", '>'),
                    ("quot;", '"'),
                    ("apos;", '\''),
                    ("#39;", '\''),
                ]
                .into_iter()
                .find(|(escaped, _)| rest.starts_with(escaped))
                .unwrap_or(("", '&'));
                text.push(ch);
                line = &rest[escaped.len()..];
                continue;
            }
            if let Some(rest) = line.strip_prefix("<!--") {
                self.html_block = HtmlBlockMode::HiddenUntil("-->");
                line = rest;
                continue;
            }
            let Some((name, rest)) = html_tag(line) else {
                text.push('<');
                line = &line[1..];
                continue;
            };
            if disclosure_tag(name)
                || ["p", "li", "div"]
                    .iter()
                    .any(|tag| name.trim_start_matches('/').eq_ignore_ascii_case(tag))
            {
                self.emit_disclosure_text(&text, summary && name.eq_ignore_ascii_case("/summary"));
                text.clear();
                summary = name.eq_ignore_ascii_case("summary");
            } else if name.eq_ignore_ascii_case("script") {
                self.html_block = HtmlBlockMode::HiddenUntil("</script>");
            } else if name.eq_ignore_ascii_case("style") {
                self.html_block = HtmlBlockMode::HiddenUntil("</style>");
            } else if name.eq_ignore_ascii_case("br") {
                text.push('\n');
            } else if name.eq_ignore_ascii_case("img") || name.eq_ignore_ascii_case("hr") {
                if rest.is_empty() && line.len() == raw.len() {
                    // Preserve the existing standalone image/rule path.
                    self.start_paragraph_line();
                    self.handle_html(line);
                    self.flush_paragraph_like();
                } else if name.eq_ignore_ascii_case("img") {
                    let tag = &line[..line.len() - rest.len()];
                    if let Some(alt) = extract_html_attr(tag, &tag.to_ascii_lowercase(), "alt=") {
                        text.push_str(&alt);
                    }
                }
            }
            line = rest;
        }
        self.emit_disclosure_text(&text, false);
    }

    fn emit_disclosure_text(&mut self, text: &str, summary: bool) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        self.start_paragraph_line();
        let style = if summary {
            InlineStyle::Strong
        } else {
            InlineStyle::Plain
        };
        self.push_inline_styled(text, style);
        self.flush_paragraph_like();
    }

    fn handle_html(&mut self, raw: &str) {
        let trimmed = raw.trim();
        if trimmed.eq_ignore_ascii_case("<br>")
            || trimmed.eq_ignore_ascii_case("<br/>")
            || trimmed.eq_ignore_ascii_case("<br />")
        {
            self.push_inline_text("\n");
        } else if trimmed.eq_ignore_ascii_case("<hr>")
            || trimmed.eq_ignore_ascii_case("<hr/>")
            || trimmed.eq_ignore_ascii_case("<hr />")
        {
            self.blocks.push_at(self.event_line, Block::ThematicBreak);
        } else if trimmed.get(..4).is_some_and(|s| s.eq_ignore_ascii_case("<img"))
            && matches!(trimmed.as_bytes().get(4), Some(b' ' | b'\t'))
        {
            if let Some((url, alt, title)) = parse_html_img_attrs(trimmed) {
                if self.active_table.is_none()
                    && self.active_heading.is_none()
                    && self.item_stack.is_empty()
                    && !self.current_spans.has_text
                {
                    self.blocks.push_at(
                        self.event_line,
                        Block::Image(Box::new(ImageBlock {
                            alt: alt.into_boxed_str(),
                            url: url.into_boxed_str(),
                            title: title.into_boxed_str(),
                        })),
                    );
                } else {
                    self.push_image_as_inline(ActiveImage {
                        line: self.event_line,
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
            math: false,
        };
        self.push_span(span);
    }

    fn push_inline_text(&mut self, text: &str) {
        self.push_inline_styled(text, InlineStyle::Plain);
    }

    fn push_inline_math(&mut self, text: &str) {
        self.push_inline_styled(text, InlineStyle::Math);
    }

    fn push_inline_styled(&mut self, text: &str, style: InlineStyle) {
        if text.is_empty() {
            return;
        }
        if !self.pending_images.is_empty() && !text.trim().is_empty() {
            self.materialize_pending_images_inline();
        }
        let bold = self.strong_depth > 0 || matches!(style, InlineStyle::Strong);
        let code = matches!(style, InlineStyle::Code);
        let math = matches!(style, InlineStyle::Math);
        let italic = self.emphasis_depth > 0;
        let strikethrough = self.strike_depth > 0;
        let link = self.link_stack.last();

        let target = if let Some(table) = self.active_table.as_mut() {
            &mut table.current_cell
        } else {
            self.current_spans.append_target(text)
        };
        if !math {
            if let Some(last) = target.last_mut() {
                if last.bold == bold
                    && last.italic == italic
                    && last.strikethrough == strikethrough
                    && last.code == code
                    && !last.math
                    && last.link.as_deref() == link.map(Arc::as_ref)
                {
                    last.text.push_str(text);
                    return;
                }
            }
        }
        target.push(SpanBuf {
            text: text.to_string(),
            link: link.cloned(),
            bold,
            italic,
            strikethrough,
            code,
            math,
        });
    }

    fn push_span(&mut self, span: SpanBuf) {
        let target = if let Some(table) = self.active_table.as_mut() {
            &mut table.current_cell
        } else {
            self.current_spans.append_target(&span.text)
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

    fn finish(
        mut self,
        byte_len: usize,
        line_count: usize,
        word_count: usize,
    ) -> (Document, Vec<usize>) {
        self.blocks.values.shrink_to_fit();
        let block_count = self.blocks.values.len();
        let mut lines = self.blocks.lines.unwrap_or_default();
        lines.shrink_to_fit();
        let document = Document {
            blocks: self.blocks.values,
            title: self.title.or(self.fallback_title),
            stats: DocStats {
                byte_len,
                line_count,
                word_count,
                block_count,
                heading_count: self.heading_count,
                code_block_count: self.code_block_count,
            },
        };
        (document, lines)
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

fn disclosure_tag(name: &str) -> bool {
    let name = name.trim_start_matches('/');
    name.eq_ignore_ascii_case("details") || name.eq_ignore_ascii_case("summary")
}

/// Split one tag from the start of a raw disclosure line. Retain the slash
/// on closing names. Cap lookahead on malformed attributes and respect quoted
/// `>` so attribute values never become part of the displayed label.
fn html_tag(line: &str) -> Option<(&str, &str)> {
    let tag = line.strip_prefix('<')?;
    let name = tag.strip_prefix('/').unwrap_or(tag);
    if !name.as_bytes().first()?.is_ascii_alphabetic() {
        return None;
    }
    let mut quote = None;
    let mut name_end = None;
    for (i, b) in tag.bytes().take(1024).enumerate() {
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
        } else if b == b'>' {
            return Some((&tag[..name_end.unwrap_or(i)], &tag[i + 1..]));
        } else if name_end.is_none() {
            if b.is_ascii_whitespace() || (b == b'/' && tag.as_bytes().get(i + 1) == Some(&b'>')) {
                name_end = Some(i);
            } else if !(b.is_ascii_alphanumeric() || b == b'-' || (i == 0 && b == b'/')) {
                return None;
            }
        } else if b == b'<' {
            return None;
        } else if b == b'\'' || b == b'"' {
            quote = Some(b);
        }
    }
    None
}

fn parse_html_img_attrs(tag: &str) -> Option<(String, String, String)> {
    // ASCII folding preserves byte offsets into the original, case-sensitive values.
    let lower = tag.to_ascii_lowercase();
    let src = extract_html_attr(tag, &lower, "src=")?;
    let alt = extract_html_attr(tag, &lower, "alt=").unwrap_or_default();
    let title = extract_html_attr(tag, &lower, "title=").unwrap_or_default();
    Some((src, alt, title))
}

fn extract_html_attr(tag: &str, lower: &str, needle: &str) -> Option<String> {
    let mut search_from = 0;
    while let Some(rel) = lower[search_from..].find(needle) {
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

/// Formats an inline LaTeX expression (`$...$`) into crisp, selectable Unicode text
/// (Greek letters, operators, arrows, sets, superscripts/subscripts, `\sqrt`, `\frac`, `\text`, etc.)
/// so inline math wraps naturally inside paragraphs and remains fully selectable/copyable.
pub fn format_inline_math(latex: &str) -> String {
    let trimmed = latex.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(trimmed.len() + 16);
    format_math_slice(trimmed, 0, &mut out);
    normalize_math_spaces(&out)
}

const MAX_INLINE_MATH_DEPTH: u8 = 12;

fn format_math_slice(input: &str, depth: u8, out: &mut String) {
    if depth >= MAX_INLINE_MATH_DEPTH {
        out.push_str(input);
        return;
    }

    let bytes = input.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        let ch = input[i..].chars().next().unwrap();
        match ch {
            '\\' => {
                i += 1;
                if i >= bytes.len() {
                    break;
                }
                let next = input[i..].chars().next().unwrap();
                if !next.is_ascii_alphabetic() {
                    i += next.len_utf8();
                    match next {
                        ',' | ';' | ':' | ' ' => out.push(' '),
                        '!' => {}
                        '{' | '}' | '%' | '_' | '$' | '&' | '#' => out.push(next),
                        '\\' => out.push(' '),
                        '|' => out.push('‖'),
                        _ => out.push(next),
                    }
                    continue;
                }

                let start = i;
                while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                    i += 1;
                }
                let cmd = &input[start..i];
                handle_math_command(cmd, input, &mut i, depth, out);
            }
            '^' | '_' => {
                let is_sup = ch == '^';
                i += 1;
                skip_ascii_ws(input, &mut i);
                if let Some(arg) = take_math_arg(input, &mut i) {
                    let mut rendered = String::new();
                    format_math_slice(arg, depth + 1, &mut rendered);
                    let rendered = rendered.trim();
                    if !rendered.is_empty() {
                        if let Some(mapped) = map_script_str(rendered, is_sup) {
                            out.push_str(&mapped);
                        } else {
                            out.push(if is_sup { '^' } else { '_' });
                            if rendered.chars().count() == 1 {
                                out.push_str(rendered);
                            } else {
                                out.push('(');
                                out.push_str(rendered);
                                out.push(')');
                            }
                        }
                    }
                }
            }
            '{' => {
                if let Some(inner) = take_braced_group(input, &mut i) {
                    format_math_slice(inner, depth + 1, out);
                }
            }
            '}' => {
                i += 1;
            }
            '~' => {
                i += 1;
                out.push(' ');
            }
            '-' => {
                i += 1;
                out.push('−');
            }
            _ => {
                i += ch.len_utf8();
                out.push(ch);
            }
        }
    }
}

fn handle_math_command(cmd: &str, input: &str, i: &mut usize, depth: u8, out: &mut String) {
    match cmd {
        "frac" | "dfrac" | "tfrac" | "cfrac" => {
            skip_ascii_ws(input, i);
            let num = take_math_arg(input, i).unwrap_or("");
            skip_ascii_ws(input, i);
            let den = take_math_arg(input, i).unwrap_or("");
            let mut num_s = String::new();
            let mut den_s = String::new();
            format_math_slice(num, depth + 1, &mut num_s);
            format_math_slice(den, depth + 1, &mut den_s);
            let num_t = num_s.trim();
            let den_t = den_s.trim();
            if is_simple_math_atom(num_t) {
                out.push_str(num_t);
            } else {
                out.push('(');
                out.push_str(num_t);
                out.push(')');
            }
            out.push('/');
            if is_simple_math_atom(den_t) {
                out.push_str(den_t);
            } else {
                out.push('(');
                out.push_str(den_t);
                out.push(')');
            }
        }
        "sqrt" => {
            skip_ascii_ws(input, i);
            if *i < input.len() && input.as_bytes()[*i] == b'[' {
                if let Some(root_idx) = take_bracket_group(input, i) {
                    let mut root_s = String::new();
                    format_math_slice(root_idx, depth + 1, &mut root_s);
                    let root_t = root_s.trim();
                    if let Some(sup) = map_script_str(root_t, true) {
                        out.push_str(&sup);
                    } else if !root_t.is_empty() {
                        out.push_str(root_t);
                    }
                }
                skip_ascii_ws(input, i);
            }
            let rad = take_math_arg(input, i).unwrap_or("");
            let mut rad_s = String::new();
            format_math_slice(rad, depth + 1, &mut rad_s);
            let rad_t = rad_s.trim();
            out.push('√');
            if is_simple_math_atom(rad_t) {
                out.push_str(rad_t);
            } else {
                out.push('(');
                out.push_str(rad_t);
                out.push(')');
            }
        }
        "text" | "textrm" | "textbf" | "textit" | "mathrm" | "mathbf" | "mathit" | "mathsf"
        | "mathtt" | "mathcal" | "operatorname" | "mbox" => {
            skip_ascii_ws(input, i);
            if let Some(arg) = take_math_arg(input, i) {
                out.push_str(arg);
            }
        }
        "mathbb" => {
            skip_ascii_ws(input, i);
            if let Some(arg) = take_math_arg(input, i) {
                for ch in arg.chars() {
                    out.push(blackboard_char(ch).unwrap_or(ch));
                }
            }
        }
        "hat" | "bar" | "overline" | "vec" | "tilde" | "dot" | "ddot" => {
            skip_ascii_ws(input, i);
            if let Some(arg) = take_math_arg(input, i) {
                let mut inner = String::new();
                format_math_slice(arg, depth + 1, &mut inner);
                out.push_str(inner.trim());
                let combining = match cmd {
                    "hat" => '\u{0302}',
                    "bar" | "overline" => '\u{0304}',
                    "vec" => '\u{20D7}',
                    "tilde" => '\u{0303}',
                    "dot" => '\u{0307}',
                    "ddot" => '\u{0308}',
                    _ => '\0',
                };
                if combining != '\0' && inner.trim().chars().count() == 1 {
                    out.push(combining);
                }
            }
        }
        "left" | "right" | "big" | "Big" | "bigg" | "Bigg" | "bigl" | "bigr" | "Bigl"
        | "Bigr" => {
            skip_ascii_ws(input, i);
            if *i < input.len() && input.as_bytes()[*i] == b'.' {
                *i += 1; // Invisible delimiter `\left.` / `\right.`
            }
        }
        "quad" | "qquad" | "enspace" | "thinspace" => out.push(' '),
        "displaystyle" | "textstyle" | "scriptstyle" | "limits" | "nolimits" => {}
        _ => {
            if let Some(sym) = lookup_math_symbol(cmd) {
                out.push_str(sym);
            } else if is_math_function_name(cmd) {
                out.push_str(cmd);
            } else {
                out.push('\\');
                out.push_str(cmd);
            }
        }
    }
}

fn skip_ascii_ws(input: &str, i: &mut usize) {
    let bytes = input.as_bytes();
    while *i < bytes.len() && bytes[*i].is_ascii_whitespace() {
        *i += 1;
    }
}

fn take_braced_group<'a>(input: &'a str, i: &mut usize) -> Option<&'a str> {
    let bytes = input.as_bytes();
    if *i >= bytes.len() || bytes[*i] != b'{' {
        return None;
    }
    let content_start = *i + 1;
    let mut depth = 1usize;
    let mut pos = content_start;
    while pos < bytes.len() {
        match bytes[pos] {
            b'\\' => {
                pos = (pos + 2).min(bytes.len());
                continue;
            }
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    *i = pos + 1;
                    return Some(&input[content_start..pos]);
                }
            }
            _ => {}
        }
        pos += 1;
    }
    *i = bytes.len();
    Some(&input[content_start..])
}

fn take_bracket_group<'a>(input: &'a str, i: &mut usize) -> Option<&'a str> {
    let bytes = input.as_bytes();
    if *i >= bytes.len() || bytes[*i] != b'[' {
        return None;
    }
    let content_start = *i + 1;
    let mut pos = content_start;
    while pos < bytes.len() {
        if bytes[pos] == b']' {
            *i = pos + 1;
            return Some(&input[content_start..pos]);
        }
        pos += 1;
    }
    *i = bytes.len();
    Some(&input[content_start..])
}

fn take_math_arg<'a>(input: &'a str, i: &mut usize) -> Option<&'a str> {
    if *i >= input.len() {
        return None;
    }
    let bytes = input.as_bytes();
    if bytes[*i] == b'{' {
        return take_braced_group(input, i);
    }
    if bytes[*i] == b'\\' {
        let start = *i;
        *i += 1;
        if *i < bytes.len() {
            let next = input[*i..].chars().next().unwrap();
            if next.is_ascii_alphabetic() {
                while *i < bytes.len() && bytes[*i].is_ascii_alphabetic() {
                    *i += 1;
                }
            } else {
                *i += next.len_utf8();
            }
        }
        return Some(&input[start..*i]);
    }
    let start = *i;
    let ch = input[start..].chars().next()?;
    *i += ch.len_utf8();
    Some(&input[start..*i])
}

fn is_simple_math_atom(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return true;
    };
    if chars.next().is_none() {
        return true;
    }
    // Pure alphanumeric or single symbol with super/subscripts without binary operators/spaces.
    !s.contains(' ')
        && !s.contains('+')
        && !s.contains('−')
        && !s.contains('-')
        && !s.contains('/')
        && !s.contains('=')
        && first != '('
}

fn blackboard_char(ch: char) -> Option<char> {
    match ch {
        'C' => Some('ℂ'),
        'H' => Some('ℍ'),
        'N' => Some('ℕ'),
        'P' => Some('ℙ'),
        'Q' => Some('ℚ'),
        'R' => Some('ℝ'),
        'Z' => Some('ℤ'),
        'E' => Some('𝔼'),
        _ => None,
    }
}

fn map_script_str(s: &str, superscript: bool) -> Option<String> {
    let mut out = String::with_capacity(s.len() * 3);
    for ch in s.chars() {
        let mapped = if superscript {
            superscript_char(ch)?
        } else {
            subscript_char(ch)?
        };
        out.push(mapped);
    }
    Some(out)
}

fn superscript_char(ch: char) -> Option<char> {
    match ch {
        '0' => Some('⁰'),
        '1' => Some('¹'),
        '2' => Some('²'),
        '3' => Some('³'),
        '4' => Some('⁴'),
        '5' => Some('⁵'),
        '6' => Some('⁶'),
        '7' => Some('⁷'),
        '8' => Some('⁸'),
        '9' => Some('⁹'),
        '+' => Some('⁺'),
        '-' | '−' => Some('⁻'),
        '=' => Some('⁼'),
        '(' => Some('⁽'),
        ')' => Some('⁾'),
        'n' => Some('ⁿ'),
        'i' => Some('ⁱ'),
        'a' => Some('ᵃ'),
        'b' => Some('ᵇ'),
        'c' => Some('ᶜ'),
        'd' => Some('ᵈ'),
        'e' => Some('ᵉ'),
        'f' => Some('ᶠ'),
        'g' => Some('ᵍ'),
        'h' => Some('ʰ'),
        'j' => Some('ʲ'),
        'k' => Some('ᵏ'),
        'l' => Some('ˡ'),
        'm' => Some('ᵐ'),
        'o' => Some('ᵒ'),
        'p' => Some('ᵖ'),
        'r' => Some('ʳ'),
        's' => Some('ˢ'),
        't' => Some('ᵗ'),
        'u' => Some('ᵘ'),
        'v' => Some('ᵛ'),
        'w' => Some('ʷ'),
        'x' => Some('ˣ'),
        'y' => Some('ʸ'),
        'z' => Some('ᶻ'),
        'T' => Some('ᵀ'),
        _ => None,
    }
}

fn subscript_char(ch: char) -> Option<char> {
    match ch {
        '0' => Some('₀'),
        '1' => Some('₁'),
        '2' => Some('₂'),
        '3' => Some('₃'),
        '4' => Some('₄'),
        '5' => Some('₅'),
        '6' => Some('₆'),
        '7' => Some('₇'),
        '8' => Some('₈'),
        '9' => Some('₉'),
        '+' => Some('₊'),
        '-' | '−' => Some('₋'),
        '=' => Some('₌'),
        '(' => Some('₍'),
        ')' => Some('₎'),
        'a' => Some('ₐ'),
        'e' => Some('ₑ'),
        'h' => Some('ₕ'),
        'i' => Some('ᵢ'),
        'j' => Some('ⱼ'),
        'k' => Some('ₖ'),
        'l' => Some('ₗ'),
        'm' => Some('ₘ'),
        'n' => Some('ₙ'),
        'o' => Some('ₒ'),
        'p' => Some('ₚ'),
        'r' => Some('ᵣ'),
        's' => Some('ₛ'),
        't' => Some('ₜ'),
        'u' => Some('ᵤ'),
        'v' => Some('ᵥ'),
        'x' => Some('ₓ'),
        _ => None,
    }
}

fn is_math_function_name(cmd: &str) -> bool {
    matches!(
        cmd,
        "sin"
            | "cos"
            | "tan"
            | "cot"
            | "sec"
            | "csc"
            | "arcsin"
            | "arccos"
            | "arctan"
            | "sinh"
            | "cosh"
            | "tanh"
            | "log"
            | "ln"
            | "exp"
            | "lim"
            | "limsup"
            | "liminf"
            | "max"
            | "min"
            | "sup"
            | "inf"
            | "det"
            | "dim"
            | "ker"
            | "arg"
            | "deg"
            | "gcd"
            | "lcm"
            | "mod"
            | "bmod"
            | "pmod"
            | "Pr"
    )
}

fn lookup_math_symbol(cmd: &str) -> Option<&'static str> {
    match cmd {
        // Lowercase Greek
        "alpha" => Some("α"),
        "beta" => Some("β"),
        "gamma" => Some("γ"),
        "delta" => Some("δ"),
        "epsilon" => Some("ϵ"),
        "varepsilon" => Some("ε"),
        "zeta" => Some("ζ"),
        "eta" => Some("η"),
        "theta" => Some("θ"),
        "vartheta" => Some("ϑ"),
        "iota" => Some("ι"),
        "kappa" => Some("κ"),
        "lambda" => Some("λ"),
        "mu" => Some("μ"),
        "nu" => Some("ν"),
        "xi" => Some("ξ"),
        "pi" => Some("π"),
        "varpi" => Some("ϖ"),
        "rho" => Some("ρ"),
        "varrho" => Some("ϱ"),
        "sigma" => Some("σ"),
        "varsigma" => Some("ς"),
        "tau" => Some("τ"),
        "upsilon" => Some("υ"),
        "phi" => Some("ϕ"),
        "varphi" => Some("φ"),
        "chi" => Some("χ"),
        "psi" => Some("ψ"),
        "omega" => Some("ω"),
        // Uppercase Greek
        "Gamma" => Some("Γ"),
        "Delta" => Some("Δ"),
        "Theta" => Some("Θ"),
        "Lambda" => Some("Λ"),
        "Xi" => Some("Ξ"),
        "Pi" => Some("Π"),
        "Sigma" => Some("Σ"),
        "Upsilon" => Some("Υ"),
        "Phi" => Some("Φ"),
        "Psi" => Some("Ψ"),
        "Omega" => Some("Ω"),
        // Operators & relations
        "times" => Some("×"),
        "cdot" => Some("·"),
        "div" => Some("÷"),
        "pm" => Some("±"),
        "mp" => Some("∓"),
        "ast" => Some("∗"),
        "star" => Some("⋆"),
        "circ" => Some("∘"),
        "bullet" => Some("•"),
        "oplus" => Some("⊕"),
        "otimes" => Some("⊗"),
        "le" | "leq" => Some("≤"),
        "ge" | "geq" => Some("≥"),
        "ne" | "neq" => Some("≠"),
        "approx" => Some("≈"),
        "equiv" => Some("≡"),
        "sim" => Some("∼"),
        "simeq" => Some("≃"),
        "cong" => Some("≅"),
        "propto" => Some("∝"),
        "ll" => Some("≪"),
        "gg" => Some("≫"),
        "mid" => Some("∣"),
        "parallel" => Some("∥"),
        "perp" => Some("⊥"),
        // Arrows
        "to" | "rightarrow" => Some("→"),
        "leftarrow" | "gets" => Some("←"),
        "leftrightarrow" => Some("↔"),
        "Rightarrow" | "implies" => Some("⇒"),
        "Leftarrow" => Some("⇐"),
        "Leftrightarrow" | "iff" => Some("⇔"),
        "mapsto" => Some("↦"),
        "uparrow" => Some("↑"),
        "downarrow" => Some("↓"),
        // Sets & logic
        "in" => Some("∈"),
        "notin" => Some("∉"),
        "ni" => Some("∋"),
        "subset" => Some("⊂"),
        "subseteq" => Some("⊆"),
        "supset" => Some("⊃"),
        "supseteq" => Some("⊇"),
        "cup" => Some("∪"),
        "cap" => Some("∩"),
        "setminus" => Some("∖"),
        "emptyset" | "varnothing" => Some("∅"),
        "forall" => Some("∀"),
        "exists" => Some("∃"),
        "nexists" => Some("∄"),
        "neg" | "lnot" => Some("¬"),
        "land" | "wedge" => Some("∧"),
        "lor" | "vee" => Some("∨"),
        "top" => Some("⊤"),
        "bot" => Some("⊥"),
        "vdash" => Some("⊢"),
        "models" => Some("⊨"),
        // Calculus & miscellaneous
        "infty" => Some("∞"),
        "partial" => Some("∂"),
        "nabla" => Some("∇"),
        "sum" => Some("∑"),
        "prod" => Some("∏"),
        "coprod" => Some("∐"),
        "int" => Some("∫"),
        "iint" => Some("∬"),
        "iiint" => Some("∭"),
        "oint" => Some("∮"),
        "dots" | "ldots" => Some("…"),
        "cdots" => Some("⋯"),
        "vdots" => Some("⋮"),
        "ddots" => Some("⋱"),
        "angle" => Some("∠"),
        "degree" => Some("°"),
        "prime" => Some("′"),
        "hbar" => Some("ℏ"),
        "ell" => Some("ℓ"),
        "Re" => Some("ℜ"),
        "Im" => Some("ℑ"),
        "aleph" => Some("ℵ"),
        "wp" => Some("℘"),
        "langle" => Some("⟨"),
        "rangle" => Some("⟩"),
        "lfloor" => Some("⌊"),
        "rfloor" => Some("⌋"),
        "lceil" => Some("⌈"),
        "rceil" => Some("⌉"),
        _ => None,
    }
}

fn normalize_math_spaces(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = false;
    for ch in s.trim().chars() {
        if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    out
}

/// Estimates visual width of a table cell in narrow-character units (CJK/wide chars = 2).
fn cell_display_width(cell: &TableCell) -> usize {
    let mut total = 0usize;
    for span in cell.iter() {
        if span.math {
            let formatted = format_inline_math(&span.text);
            total += formatted.chars().map(char_display_width).sum::<usize>();
        } else {
            total += span.text.chars().map(char_display_width).sum::<usize>();
        }
    }
    total
}

#[inline]
fn char_display_width(ch: char) -> usize {
    let cp = ch as u32;
    if (0x1100..=0x115F).contains(&cp)
        || (0x2E80..=0xA4CF).contains(&cp)
        || (0xAC00..=0xD7A3).contains(&cp)
        || (0xF900..=0xFAFF).contains(&cp)
        || (0xFE10..=0xFE19).contains(&cp)
        || (0xFE30..=0xFE6F).contains(&cp)
        || (0xFF00..=0xFF60).contains(&cp)
        || (0xFFE0..=0xFFE6).contains(&cp)
        || (0x20000..=0x2FFFD).contains(&cp)
        || (0x30000..=0x3FFFD).contains(&cp)
    {
        2
    } else {
        1
    }
}

#[cfg(test)]
#[path = "markdown/html_tests.rs"]
mod html_tests;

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
    fn original_lines_include_literal_frontmatter_bom_crlf_and_display_math() {
        let md = concat!(
            "\u{FEFF}---\r\ntitle: 東京\r\ntags: [**測試**, 자료]\r\n...\r\n\r\n",
            "# 正文\r\n\r\n说明\r\n$$\r\na^2 + b^2\r\n$$\r\n后续\r\n\r\n",
            "```math\r\nx = 2\r\n```\r\n\r\n结论",
        );
        let (doc, lines) = parse_with_lines(md);
        assert_eq!(lines, [1, 6, 8, 9, 12, 14, 18]);
        assert_eq!(lines.len(), doc.stats.block_count);
        assert_eq!(doc.title.as_deref(), Some("正文"));
        let Block::BlockQuote { spans, .. } = &doc.blocks[0] else {
            panic!("expected native frontmatter preview");
        };
        assert_eq!(
            plain_text(spans),
            "Frontmatter\ntitle: 東京\ntags: [**測試**, 자료]"
        );
        let old = parse(md);
        assert_eq!(doc.blocks[1..], old.blocks);
        assert_eq!(doc.stats.word_count, old.stats.word_count);
        assert_eq!(doc.stats.line_count, 18);
        assert_eq!(doc.stats.byte_len, md.len());
    }

    #[test]
    fn frontmatter_requires_a_closed_leading_fence_and_virtualizes_long_metadata() {
        for md in [
            "",
            "\u{FEFF}\n",
            "---\n\n未关闭",
            "# 标题\n\n---\n\nx: 1\n\n---",
        ] {
            let (doc, lines) = parse_with_lines(md);
            assert_eq!(doc, parse(md));
            assert_eq!(doc.blocks.len(), lines.len());
        }
        let rows = MAX_TABLE_ROWS_PER_BLOCK;
        let md = format!("---\n{}last: 末行\n---\n# 正文", "tag: 标签\n".repeat(rows));
        let (doc, lines) = parse_with_lines(&md);
        assert_eq!(lines, [1, rows + 2, rows + 4]);
        assert!(matches!(
            &doc.blocks[1], Block::BlockQuote { spans, .. } if plain_text(spans) == "last: 末行"
        ));
        assert_eq!(parse_with_lines("---\n---").1, [1]);
    }

    #[test]
    fn original_lines_follow_deferred_list_items_galleries_and_html() {
        let md = concat!(
            "\u{FEFF}\n- [x] 父\n  下一行\n  - 子\n- 末\n\n",
            "> 外\n>\n> > 内\n\n",
            "![东京](a.png)\n![首尔](b.png) ![台北](c.png)\n\n",
            "<hr>\n<img src=\"d.png\">\n\n---\n\n",
            "```mermaid\nflowchart LR\nA --> B\n```\n\n",
            "[ref]: a.png\n\n尾注[^1]\n\n[^1]: 结束\n",
        );
        let (doc, lines) = parse_with_lines(md);
        assert_eq!(doc, parse(md));
        assert_eq!(lines.len(), doc.blocks.len());
        assert_eq!(lines, [2, 4, 5, 7, 9, 11, 12, 12, 14, 15, 17, 19, 26, 28]);
        let loose = "- [x]\n  第一项\n\n- 第二项\n\n  另一段";
        assert_eq!(parse_with_lines(loose).1, [1, 4, 6]);
        let mixed = "- # 首行\n\n  body\n\n  second\n\n- ```\n  code\n  ```\n\n  tail";
        assert_eq!(parse_with_lines(mixed).1, [1, 3, 5, 7, 11]);
    }

    #[test]
    fn continuation_lines_skip_only_the_table_header_or_opening_code_fence() {
        let rows = MAX_TABLE_ROWS_PER_BLOCK;
        let code = MAX_CODE_LINES_PER_BLOCK;
        let md = format!(
            "\u{FEFF}---\r\nx: 值\r\n---\r\n| 名 | 值 |\r\n| - | - |\r\n{}\r\n~~~\r\n{}~~~\r\n\r\n{}",
            "| 東京 | 正常 |\r\n".repeat(rows * 2 + 1),
            "例\r\n".repeat(code * 2 + 1),
            "    例\r\n".repeat(code + 1),
        );
        let (doc, lines) = parse_with_lines(&md);
        let fence = 8 + rows * 2;
        let indented = fence + code * 2 + 4;
        assert_eq!(doc.blocks.len(), lines.len());
        assert_eq!(
            lines,
            [
                1,
                4,
                6 + rows,
                6 + rows * 2,
                fence,
                fence + 1 + code,
                fence + 1 + code * 2,
                indented,
                indented + code,
            ]
        );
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
    fn gfm_alerts_keep_selectable_titles_and_independent_body_lines() {
        for name in ["Note", "Tip", "Important", "Warning", "Caution"] {
            let source = format!(
                "> [!{}]\r\n> 采样 `ADC_DR`\r\n\r\n正常",
                name.to_uppercase()
            );
            let (doc, lines) = parse_with_lines(&source);
            assert_eq!(lines, [1, 2, 4]);
            assert_eq!(parse(&source).blocks, doc.blocks);
            assert!(matches!(&doc.blocks[0], Block::BlockQuote {
                alert_title: true, spans, depth: 1
            } if spans[0].bold && plain_text(spans) == name));
            assert!(matches!(&doc.blocks[1], Block::BlockQuote {
                alert_title: false, spans, depth: 1
            } if plain_text(spans) == "采样 ADC_DR"));
        }
        let source = "> [!tip]\n> ```c\n> int x;\n> ```\n\n> [!NOTE]\n> ![图](a.png)";
        let (doc, lines) = parse_with_lines(source);
        assert_eq!(lines, [1, 2, 6, 7]);
        assert!(matches!(doc.blocks[1], Block::CodeBlock(_)));
        // Quoted images still use the usual linked alt text.
        assert!(matches!(&doc.blocks[3], Block::BlockQuote { spans, .. }
            if plain_text(spans) == "图" && spans[0].link.as_deref() == Some("a.png")));
    }

    #[test]
    fn alert_like_text_stays_literal_outside_a_marker_line() {
        for text in ["[!TIP] inline", "[!TODO]", "[!NOTE", "`[!NOTE]`"] {
            let doc = parse(&format!("> {text}"));
            assert!(matches!(&doc.blocks[..], [Block::BlockQuote {
                alert_title: false, spans, ..
            }] if plain_text(spans) == text.trim_matches('`')));
        }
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
    fn gallery_whitespace_and_inline_images_do_not_leak_across_paragraphs() {
        let doc = parse(concat!(
            "# 相册\r\n\r\n",
            "![東京](a.jpg)\r\n![京都](b.jpg)  \r\n\u{3000}![大阪](c.jpg)\r\n\r\n",
            "![先](d.jpg) **本文** ![後](e.jpg)\r\n\r\n",
            "![最後](f.jpg)\r\n",
        ));
        assert_eq!(doc.blocks.len(), 6);
        for (i, alt) in [(1, "東京"), (2, "京都"), (3, "大阪"), (5, "最後")] {
            assert!(matches!(&doc.blocks[i], Block::Image(img) if img.alt.as_ref() == alt));
        }
        let Block::Paragraph { spans } = &doc.blocks[4] else {
            panic!("expected inline images");
        };
        assert!(spans.iter().any(|s| s.link.as_deref() == Some("d.jpg")));
        assert!(spans.iter().any(|s| s.bold && s.text.as_ref() == "本文"));
        assert!(spans.iter().any(|s| s.link.as_deref() == Some("e.jpg")));
    }

    #[test]
    fn html_tag_matching_preserves_case_and_unicode_in_image_values() {
        let doc = parse(concat!(
            "<ImG\tdata-src='ignore' AlT='東京 Photo' SrC=\"Assets/東京.PNG\" TITLE='旅 A'>\n\n",
            "日本語<Br />English\n\n<HR/>\n",
        ));
        let Block::Image(img) = &doc.blocks[0] else {
            panic!("expected HTML image");
        };
        assert_eq!(img.url.as_ref(), "Assets/東京.PNG");
        assert_eq!(img.alt.as_ref(), "東京 Photo");
        assert_eq!(img.title.as_ref(), "旅 A");
        assert!(matches!(&doc.blocks[1], Block::Paragraph { spans } if plain_text(spans) == "日本語\nEnglish"));
        assert_eq!(doc.blocks[2], Block::ThematicBreak);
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

    // cargo test --release --lib benchmark_markdown_parse -- --ignored --nocapture
    #[test]
    #[ignore = "manual parser benchmark; timing depends on the host"]
    fn benchmark_markdown_parse() {
        use std::hint::black_box;

        fn measure(name: &str, input: &str) {
            let warmup = parse(black_box(input));
            let blocks = warmup.blocks.len();
            drop(warmup);
            let mut times = [std::time::Duration::ZERO; 9];
            for elapsed in &mut times {
                let start = Instant::now();
                let doc = black_box(parse(black_box(input)));
                *elapsed = start.elapsed(); // Exclude dropping the document.
                assert_eq!(doc.blocks.len(), blocks);
            }
            times.sort_unstable();
            println!(
                "{name}: {} bytes, {blocks} blocks, median of {} parses: {:?}",
                input.len(), times.len(), times[times.len() / 2]
            );
        }

        let section = r#"## 部署指南 / Deployment

Use `mdview` to open **開発メモ**. Consultez [le guide](guide.md) pour la configuration.
右側のグラフは $y = \sqrt{x^2 + 1}$ を示します。<br>Check the logs before restarting.

- [x] Проверить журнал
- [ ] 更新本地缓存

| Region | 待機時間 | 状態 |
| :--- | ---: | --- |
| 東京 | 12 ms | 正常 |
| München | 87 ms | *prüfen* |

```sh
printf '更新完毕\n'
```

"#;
        let mut mixed = String::from("\u{feff}---\r\ntitle: 示例\r\n---\r\n# 開発メモ\r\n\r\n");
        mixed.push_str(&section.replace('\n', "\r\n").repeat(4096));
        measure("mixed", &mixed);
        let html = r#"<p align="center">
<img src="assets/東京.png" alt="東京の街並み" width="720" title="Tokyo at night">
</p>

"#;
        measure("html", &html.repeat(8192));
        for n in [2048, 8192] {
            let gallery = "![東京の街並み](photos/tokyo.jpg)\n".repeat(n);
            measure(&format!("gallery-{n}"), &gallery);
        }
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

    #[test]
    fn parses_display_math_inline_math_mermaid_and_keeps_latex_code_block() {
        let md = r#"Inline $E = mc^2$ and $\alpha_0 + \beta \leq \gamma \in \mathbb{R}$.

$$
\int_0^\infty e^{-x^2}\,dx = \frac{\sqrt{\pi}}{2}
$$

```math
a^2 + b^2 = c^2
```

```latex
\documentclass{article}
```

```mermaid
flowchart LR
    A[Markdown] --> B[GPUI]
```
"#;
        let doc = parse(md);
        assert_eq!(doc.blocks.len(), 5);

        let Block::Paragraph { spans } = &doc.blocks[0] else {
            panic!("expected paragraph with inline math");
        };
        assert!(
            spans
                .iter()
                .any(|s| s.math && s.text.as_ref() == "E = mc^2"),
            "raw LaTeX should be preserved in TextSpan for RaTeX rendering"
        );
        let (flat, runs) = flatten_spans(spans);
        assert!(flat.contains("E = mc²"), "got: {flat}");
        assert!(flat.contains("α₀ + β ≤ γ ∈ ℝ"), "got: {flat}");
        assert!(runs.iter().any(|r| r.math));

        assert!(matches!(
            &doc.blocks[1],
            Block::Math { source } if source.contains(r"\int_0^\infty")
        ));
        assert!(matches!(
            &doc.blocks[2],
            Block::Math { source } if source.as_ref() == "a^2 + b^2 = c^2"
        ));
        assert!(matches!(
            &doc.blocks[3],
            Block::CodeBlock(code) if code.language.as_deref() == Some("latex")
        ));
        assert!(matches!(
            &doc.blocks[4],
            Block::Mermaid { source } if source.contains("flowchart LR")
        ));

        let mean_h = doc.estimate_mean_block_height(15.0, 880.0);
        assert!(mean_h > 40.0 && mean_h < 500.0);
    }

    #[test]
    fn format_inline_math_handles_greek_scripts_frac_sqrt_and_text() {
        assert_eq!(format_inline_math(r"x^2 + y_1 = z^{n+1}"), "x² + y₁ = zⁿ⁺¹");
        assert_eq!(format_inline_math(r"\frac{\sqrt{\pi}}{2}"), "√π/2");
        assert_eq!(format_inline_math(r"\frac{a + b}{c - d}"), "(a + b)/(c − d)");
        assert_eq!(format_inline_math(r"\sqrt[3]{x + 1}"), "³√(x + 1)");
        assert_eq!(
            format_inline_math(r"\forall x \in \mathbb{N},\; x \geq 0 \implies \text{ok}"),
            "∀ x ∈ ℕ, x ≥ 0 ⇒ ok"
        );
        assert_eq!(format_inline_math(r"\sum_{i=1}^{n} x_i"), "∑ᵢ₌₁ⁿ xᵢ");
    }
}
