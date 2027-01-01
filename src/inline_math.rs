//! Single-element GPUI inline-flow renderer for paragraphs, headings, lists, blockquotes, and
//! table cells that contain inline LaTeX math (`$...$`).
//!
//! Normal prose blocks without inline math stay on [`crate::selectable_text::SelectableText`]
//! with zero overhead. When a block contains at least one inline math span and `render_math` is
//! enabled, [`InlineMathFlow`] shapes surrounding prose tokens with GPUI's native text shaper and
//! interleaves `RaTeX` (`MathStyle::Text`) rasterized formulas aligned to the **exact typographic
//! baseline** using `DisplayList.{height, depth}` metrics, while sharing the global
//! [`TextSelection`] controller so users can drag-select, double/triple-click, Shift+click, copy
//! (`Ctrl+C` / `Cmd+C`), and click links seamlessly.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    fill, point, px, size, App, AvailableSpace, Bounds, Corners, Element, ElementId, Font,
    FontFeatures, FontStyle, FontWeight, GlobalElementId, Hitbox, HitboxBehavior, Hsla,
    InspectorElementId, LayoutId, Pixels, Point, RenderImage, ShapedLine, SharedString,
    StrikethroughStyle, Style, TextAlign, TextRun, UnderlineStyle, Window,
};
use mdview::markdown::{format_inline_math, TextSpan};
use mdview::theme::Theme;

use crate::diagram::{RichKind, RichRenderEntry, RichRenderKey};
use crate::render::{hsla_from_rgb, hsla_from_rgba, RenderAction, RenderContext};
use crate::search_highlights::SearchHighlights;
use crate::selectable_text::{
    word_range_at, Layout, LinkClickHandler, SelectionChangeHandler, Target, TextSelection,
};

/// Horizontal breathing room (logical px) placed on each side of an inline `RaTeX` formula so
/// equations never collide with adjacent Latin or CJK glyphs.
const MATH_H_PAD: f32 = 2.0;

/// Maximum ASCII characters in a single unbreakable prose token before we allow a soft split
/// (prevents very long URLs or hashes from overflowing past the column edge).
const MAX_UNBROKEN_WORD_CHARS: usize = 32;

/// One atomic inline item laid out by [`InlineMathFlow`].
#[derive(Clone)]
enum FlowToken {
    Text {
        text: SharedString,
        run: TextRun,
        is_whitespace: bool,
        is_math: bool,
        byte_range: Range<usize>,
    },
    MathImage {
        image: Arc<RenderImage>,
        logical_w: f32,
        logical_h: f32,
        baseline_px: f32,
        byte_range: Range<usize>,
    },
    LineBreak {
        byte_offset: usize,
    },
}

enum PlacedItem {
    Text {
        shaped: Box<ShapedLine>,
        x: f32,
        is_math: bool,
        byte_range: Range<usize>,
    },
    MathImage {
        image: Arc<RenderImage>,
        x: f32,
        w: f32,
        h: f32,
        baseline_px: f32,
        byte_range: Range<usize>,
    },
}

impl PlacedItem {
    /// Identical ink boxes for painting and link hit testing. Padding, line
    /// leading and the extra height of neighboring fractions aren't links.
    fn bounds(&self, baseline: Point<Pixels>) -> Bounds<Pixels> {
        match self {
            Self::Text { shaped, x, .. } => Bounds::new(
                point(baseline.x + px(*x), baseline.y - shaped.ascent),
                size(shaped.width, shaped.ascent + shaped.descent),
            ),
            Self::MathImage {
                x,
                w,
                h,
                baseline_px,
                ..
            } => Bounds::new(
                point(baseline.x + px(*x), baseline.y - px(*baseline_px)),
                size(px(*w), px(*h)),
            ),
        }
    }

    fn byte_range(&self) -> Range<usize> {
        match self {
            Self::Text { byte_range, .. } | Self::MathImage { byte_range, .. } => {
                byte_range.clone()
            }
        }
    }
}

struct PlacedLine {
    top_y: f32,
    height: f32,
    baseline_offset: f32,
    byte_start: usize,
    byte_end: usize,
    items: Vec<PlacedItem>,
}

struct ComputedFlow {
    max_width: f32,
    width: f32,
    height: f32,
    lines: Vec<PlacedLine>,
}

/// Immutable geometry shared by paint and the current frame's hit map only.
pub(crate) struct FlowLayout {
    flow: ComputedFlow,
    origin: Point<Pixels>,
    text: SharedString,
}

/// Custom GPUI [`Element`] that wraps prose (Latin + CJK) and baseline-aligned `RaTeX` inline
/// math formulas inside one layout pass with full text selection and link click support.
pub struct InlineMathFlow {
    id: ElementId,
    text_id: u64,
    plain_text: SharedString,
    tokens: Rc<Vec<FlowToken>>,
    base_font: Font,
    font_size: f32,
    min_line_height: f32,
    selection: TextSelection,
    selection_bg: Hsla,
    search: Option<SearchHighlights>,
    link_ranges: Vec<Range<usize>>,
    on_link_click: Option<LinkClickHandler>,
    on_selection_change: SelectionChangeHandler,
    computed: Rc<RefCell<Option<ComputedFlow>>>,
}

impl InlineMathFlow {
    /// Builds an [`InlineMathFlow`] from Markdown [`TextSpan`]s, queueing any cache-missed inline
    /// LaTeX expressions via [`RenderAction::RequestInlineMath`].
    #[allow(clippy::too_many_arguments)]
    pub fn from_spans(
        id: ElementId,
        block_ix: usize,
        text_id: u64,
        spans: &[TextSpan],
        font_size: f32,
        min_line_height: f32,
        base_weight: Option<FontWeight>,
        muted: bool,
        ctx: &RenderContext,
        gpui_cx: &mut App,
    ) -> Self {
        let FlowContent {
            tokens,
            plain_text,
            link_ranges,
            link_urls,
        } = build_flow_tokens(
            spans,
            ctx.theme,
            &ctx.body_font,
            &ctx.mono_font,
            base_weight,
            muted,
            |latex| {
                let key =
                    RichRenderKey::new(RichKind::InlineMath, latex, ctx.theme.mode, font_size);
                ctx.rich_entry(key, gpui_cx, |key| {
                    RenderAction::RequestInlineMath(block_ix, key, Arc::from(latex), font_size)
                })
            },
        );
        let on_link_click: Option<LinkClickHandler> = if link_urls.is_empty() {
            None
        } else {
            let on_action = Rc::clone(&ctx.on_action);
            Some(Rc::new(move |index, window, cx| {
                if let Some(url) = link_urls.get(index) {
                    on_action(RenderAction::OpenLink(url, window), cx);
                }
            }))
        };
        let base_font = Font {
            family: ctx.body_font.clone(),
            features: FontFeatures::default(),
            fallbacks: None,
            weight: base_weight.unwrap_or(FontWeight::NORMAL),
            style: FontStyle::Normal,
        };
        Self {
            id,
            text_id,
            plain_text,
            tokens: Rc::new(tokens),
            base_font,
            font_size,
            min_line_height,
            selection: ctx.text_selection.clone(),
            selection_bg: hsla_from_rgb(ctx.theme.chrome.selection_bg),
            search: ctx.search.clone(),
            link_ranges,
            on_link_click,
            on_selection_change: Rc::clone(&ctx.on_selection_change),
            computed: Rc::new(RefCell::new(None)),
        }
    }
}

pub struct InlineMathPrepaintState {
    hitbox: Hitbox,
    layout: Rc<FlowLayout>,
}

impl Element for InlineMathFlow {
    type RequestLayoutState = ();
    type PrepaintState = InlineMathPrepaintState;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        _cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let tokens = Rc::clone(&self.tokens);
        let base_font = self.base_font.clone();
        let font_size = self.font_size;
        let min_line_height = self.min_line_height;
        let computed_slot = Rc::clone(&self.computed);

        let mut style = Style::default();
        style.size.width = gpui::relative(1.0).into();
        style.min_size.width = gpui::px(0.0).into();

        let layout_id = window.request_measured_layout(
            style,
            move |known_dimensions, available_space, window, _cx| {
                let max_width = if let Some(w) = known_dimensions.width {
                    f32::from(w).max(1.0)
                } else {
                    match available_space.width {
                        AvailableSpace::Definite(w) => f32::from(w).max(1.0),
                        AvailableSpace::MaxContent => f32::INFINITY,
                        AvailableSpace::MinContent => 1.0,
                    }
                };

                let flow = layout_flow_tokens(
                    &tokens,
                    &base_font,
                    font_size,
                    min_line_height,
                    max_width,
                    window,
                );
                let out_w = if max_width.is_finite() {
                    flow.width.min(max_width)
                } else {
                    flow.width
                };
                let out_h = flow.height.max(min_line_height);
                *computed_slot.borrow_mut() = Some(flow);
                size(px(out_w), px(out_h))
            },
        );

        (layout_id, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        _cx: &mut App,
    ) -> Self::PrepaintState {
        let target_w = f32::from(bounds.size.width).max(1.0);
        let flow = self
            .computed
            .borrow_mut()
            .take()
            .filter(|flow| (flow.max_width - target_w).abs() <= 0.5)
            .unwrap_or_else(|| {
                layout_flow_tokens(
                    &self.tokens,
                    &self.base_font,
                    self.font_size,
                    self.min_line_height,
                    target_w,
                    window,
                )
            });
        InlineMathPrepaintState {
            hitbox: window.insert_hitbox(bounds, HitboxBehavior::Normal),
            layout: Rc::new(FlowLayout {
                flow,
                origin: bounds.origin,
                text: self.plain_text.clone(),
            }),
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let layout = &prepaint.layout;

        // 1. Search and selection share formatted bytes and highlight geometry.
        if let Some(search) = &self.search {
            for (range, active) in search.ranges(self.text_id) {
                for rect in layout.highlight_rects(range) {
                    search.paint(rect, active, window, cx);
                }
            }
        }
        if let Some(range) = self.selection.selection_for(self.text_id, layout.len()) {
            for rect in layout.highlight_rects(range) {
                window.paint_quad(fill(rect, self.selection_bg));
            }
        }

        // 2. Paint prose lines and inline RaTeX images aligned to the shared baseline.
        for line in &layout.flow.lines {
            let baseline = layout.baseline(line);
            for item in &line.items {
                let rect = item.bounds(baseline);
                match item {
                    PlacedItem::Text { shaped, .. } => {
                        let _ = shaped.paint(
                            rect.origin,
                            rect.size.height,
                            TextAlign::Left,
                            None,
                            window,
                            cx,
                        );
                    }
                    PlacedItem::MathImage { image, .. } => {
                        let _ = window.paint_image(
                            rect,
                            rect,
                            Corners::default(),
                            Arc::clone(image),
                            0,
                            false,
                        );
                    }
                }
            }
        }

        // 3. Share the preview's drag, focus, multi-click and link handling.
        let target = Target::new(
            self.text_id,
            Layout::Flow(Rc::clone(layout)),
            &prepaint.hitbox,
            std::mem::take(&mut self.link_ranges),
            self.on_link_click.take(),
        );
        self.selection
            .register(target, Some(Rc::clone(&self.on_selection_change)), window);
    }
}

/// Computes the horizontal pixel interval `[start_x, end_x]` highlighted by `sel` on `line`.
fn line_selection_x_span(line: &PlacedLine, sel: &Range<usize>) -> Option<(f32, f32)> {
    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;

    for item in &line.items {
        let r = item.byte_range();
        let overlap_start = r.start.max(sel.start);
        let overlap_end = r.end.min(sel.end);
        if overlap_start >= overlap_end {
            continue;
        }
        match item {
            PlacedItem::Text { shaped, x, .. } => {
                let local_start = overlap_start - r.start;
                let local_end = overlap_end - r.start;
                let x0 = *x + f32::from(shaped.x_for_index(local_start));
                let x1 = *x + f32::from(shaped.x_for_index(local_end));
                min_x = min_x.min(x0.min(x1));
                max_x = max_x.max(x0.max(x1));
            }
            PlacedItem::MathImage { x, w, .. } => {
                min_x = min_x.min(*x);
                max_x = max_x.max(*x + *w);
            }
        }
    }

    if min_x.is_finite() && max_x > min_x {
        Some((min_x, max_x))
    } else {
        None
    }
}

impl FlowLayout {
    pub(crate) fn len(&self) -> usize {
        self.text.len()
    }

    fn highlight_rects(&self, range: Range<usize>) -> impl Iterator<Item = Bounds<Pixels>> + '_ {
        let lines = &self.flow.lines;
        let first = lines.partition_point(|line| line.byte_end <= range.start);
        let end = range.end;
        lines[first..]
            .iter()
            .take_while(move |line| line.byte_start < end)
            .filter_map(move |line| {
                let (left, right) = line_selection_x_span(line, &range)?;
                Some(Bounds::new(
                    point(self.origin.x + px(left), self.origin.y + px(line.top_y)),
                    size(px(right - left), px(line.height)),
                ))
            })
    }

    fn baseline(&self, line: &PlacedLine) -> Point<Pixels> {
        point(
            self.origin.x,
            self.origin.y + px(line.top_y + line.baseline_offset),
        )
    }

    fn line_at(&self, y: Pixels) -> Option<&PlacedLine> {
        let y = f32::from(y - self.origin.y);
        let lines = &self.flow.lines;
        let i = lines.partition_point(|l| l.top_y + l.height <= y);
        lines.get(i).filter(|l| l.top_y <= y)
    }

    /// Tokens never straddle spans, so the first byte identifies the link
    /// even on the right half of a formula where the caret snaps to its end.
    pub(crate) fn link_byte(&self, pos: Point<Pixels>) -> Option<usize> {
        let line = self.line_at(pos.y)?;
        let baseline = self.baseline(line);
        let range = line
            .items
            .iter()
            .find(|item| item.bounds(baseline).contains(&pos))?
            .byte_range();
        (!range.is_empty()).then_some(range.start)
    }

    /// Maps a window-space pointer coordinate to the nearest formatted byte.
    pub(crate) fn closest_byte(&self, pos: Point<Pixels>) -> usize {
        let Some(line) = self.line_at(pos.y) else {
            return if pos.y < self.origin.y { 0 } else { self.len() };
        };
        let rel_x = f32::from(pos.x - self.origin.x);

        if line.items.is_empty() {
            return line.byte_start;
        }

        for item in &line.items {
            match item {
                PlacedItem::Text {
                    shaped,
                    x,
                    byte_range,
                    ..
                } => {
                    let w = f32::from(shaped.width);
                    if rel_x < *x {
                        return byte_range.start;
                    }
                    if rel_x <= *x + w {
                        let local = shaped.closest_index_for_x(px(rel_x - *x));
                        return byte_range.start + local.min(byte_range.len());
                    }
                }
                PlacedItem::MathImage {
                    x, w, byte_range, ..
                } => {
                    if rel_x < *x {
                        return byte_range.start;
                    }
                    if rel_x <= *x + *w {
                        return if rel_x < *x + *w * 0.5 {
                            byte_range.start
                        } else {
                            byte_range.end
                        };
                    }
                }
            }
        }

        line.byte_end
    }

    /// A double-click selects a whole formula (including its text fallback).
    /// Don't let an adjacent identifier swallow it when there are no spaces.
    pub(crate) fn word_range(&self, pos: Point<Pixels>, byte: usize) -> Range<usize> {
        let mut prose = 0..self.len();
        let y = f32::from(pos.y - self.origin.y);
        'lines: for line in &self.flow.lines {
            for item in &line.items {
                if matches!(item, PlacedItem::Text { is_math: false, .. }) {
                    continue;
                }
                let range = item.byte_range();
                if (range.start..=range.end).contains(&byte)
                    && (line.top_y..line.top_y + line.height).contains(&y)
                {
                    let rect = item.bounds(self.baseline(line));
                    if (rect.left()..=rect.right()).contains(&pos.x) {
                        return range;
                    }
                }
                if range.end <= byte {
                    prose.start = range.end;
                } else if range.start >= byte {
                    prose.end = range.start;
                    break 'lines;
                }
            }
        }
        let word = word_range_at(&self.text[prose.clone()], byte - prose.start);
        prose.start + word.start..prose.start + word.end
    }
}

struct FlowContent {
    tokens: Vec<FlowToken>,
    plain_text: SharedString,
    link_ranges: Vec<Range<usize>>,
    link_urls: Vec<Arc<str>>,
}

fn build_flow_tokens(
    spans: &[TextSpan],
    theme: Theme,
    body_font: &SharedString,
    mono_font: &SharedString,
    base_weight: Option<FontWeight>,
    muted: bool,
    mut entry_for: impl FnMut(&str) -> RichRenderEntry,
) -> FlowContent {
    let mut tokens = Vec::with_capacity(spans.len() * 4);
    let mut plain = String::new();
    let mut link_ranges = Vec::new();
    let mut link_urls = Vec::new();

    for span in spans {
        if span.text.is_empty() {
            continue;
        }
        let start = plain.len();
        if span.math {
            // Match markdown::plain_text and search regardless of raster state.
            // Selection converts complete formulas back to LaTeX only on copy.
            let formatted = format_inline_math(&span.text);
            plain.push_str(&formatted);
            let byte_range = start..plain.len();
            match entry_for(&span.text) {
                RichRenderEntry::Ready {
                    image,
                    logical_w,
                    logical_h,
                    baseline_px,
                    ..
                } => {
                    tokens.push(FlowToken::MathImage {
                        image,
                        logical_w,
                        logical_h,
                        baseline_px,
                        byte_range,
                    });
                }
                RichRenderEntry::Pending | RichRenderEntry::Error(_) => {
                    // Clean borderless italic Unicode math fallback (never a grey code box).
                    if !formatted.is_empty() {
                        let run = make_text_run(
                            formatted.len(),
                            span,
                            true,
                            theme,
                            body_font,
                            mono_font,
                            base_weight,
                            muted,
                        );
                        tokens.push(FlowToken::Text {
                            text: SharedString::from(formatted),
                            run,
                            is_whitespace: false,
                            is_math: true,
                            byte_range,
                        });
                    }
                }
            }
        } else {
            push_prose_tokens(
                &span.text,
                span,
                theme,
                body_font,
                mono_font,
                base_weight,
                muted,
                &mut plain,
                &mut tokens,
            );
        }
        if let Some(url) = &span.link {
            link_ranges.push(start..plain.len());
            link_urls.push(Arc::clone(url));
        }
    }

    FlowContent {
        tokens,
        plain_text: SharedString::from(plain),
        link_ranges,
        link_urls,
    }
}

#[allow(clippy::too_many_arguments)]
fn make_text_run(
    byte_len: usize,
    span: &TextSpan,
    math_fallback: bool,
    theme: Theme,
    body_font: &SharedString,
    mono_font: &SharedString,
    base_weight: Option<FontWeight>,
    muted: bool,
) -> TextRun {
    let md = theme.markdown;
    let family = if span.code {
        mono_font.clone()
    } else {
        body_font.clone()
    };
    let weight = if span.bold {
        FontWeight::BOLD
    } else {
        base_weight.unwrap_or(FontWeight::NORMAL)
    };
    let style = if span.italic || math_fallback {
        FontStyle::Italic
    } else {
        FontStyle::Normal
    };
    let color = if span.link.is_some() {
        hsla_from_rgb(md.link)
    } else if span.code {
        hsla_from_rgb(md.inline_code_text)
    } else if muted {
        hsla_from_rgb(md.blockquote_text)
    } else {
        hsla_from_rgb(md.text)
    };
    let background_color = if span.code {
        Some(hsla_from_rgb(md.inline_code_bg))
    } else {
        None
    };
    let underline = span.link.as_ref().map(|_| UnderlineStyle {
        thickness: px(1.),
        color: Some(hsla_from_rgba(md.link, 0x99)),
        wavy: false,
    });
    let strikethrough = span.strikethrough.then(|| StrikethroughStyle {
        thickness: px(1.),
        color: Some(hsla_from_rgb(md.text_muted)),
    });

    TextRun {
        len: byte_len,
        font: Font {
            family,
            features: FontFeatures::default(),
            fallbacks: None,
            weight,
            style,
        },
        color,
        background_color,
        underline,
        strikethrough,
    }
}

/// Splits a prose string into wrappable tokens (whitespace runs, CJK characters, and Latin words
/// capped at [`MAX_UNBROKEN_WORD_CHARS`]) while preserving `\n` hard breaks and exact byte offsets.
#[allow(clippy::too_many_arguments)]
fn push_prose_tokens(
    text: &str,
    span: &TextSpan,
    theme: Theme,
    body_font: &SharedString,
    mono_font: &SharedString,
    base_weight: Option<FontWeight>,
    muted: bool,
    plain: &mut String,
    out: &mut Vec<FlowToken>,
) {
    let mut start = 0usize;
    let mut mode: u8 = 0; // 0 = empty, 1 = whitespace, 2 = word
    let mut word_chars = 0usize;

    let flush = |slice: &str, is_ws: bool, plain: &mut String, out: &mut Vec<FlowToken>| {
        if slice.is_empty() {
            return;
        }
        let b_start = plain.len();
        plain.push_str(slice);
        let b_end = plain.len();
        let run = make_text_run(
            slice.len(),
            span,
            false,
            theme,
            body_font,
            mono_font,
            base_weight,
            muted,
        );
        out.push(FlowToken::Text {
            text: SharedString::from(slice.to_string()),
            run,
            is_whitespace: is_ws,
            is_math: false,
            byte_range: b_start..b_end,
        });
    };

    for (idx, ch) in text.char_indices() {
        if ch == '\n' {
            if mode != 0 {
                flush(&text[start..idx], mode == 1, plain, out);
                mode = 0;
                word_chars = 0;
            }
            let byte_offset = plain.len();
            plain.push('\n');
            out.push(FlowToken::LineBreak { byte_offset });
            start = idx + 1;
            continue;
        }

        if ch.is_whitespace() {
            if mode == 2 {
                flush(&text[start..idx], false, plain, out);
                start = idx;
                word_chars = 0;
            }
            if mode == 0 {
                start = idx;
            }
            mode = 1;
        } else if is_cjk_breakable(ch) {
            if mode != 0 {
                flush(&text[start..idx], mode == 1, plain, out);
                mode = 0;
                word_chars = 0;
            }
            let end = idx + ch.len_utf8();
            flush(&text[idx..end], false, plain, out);
            start = end;
        } else {
            if mode == 1 {
                flush(&text[start..idx], true, plain, out);
                start = idx;
                word_chars = 0;
            } else if mode == 0 {
                start = idx;
                word_chars = 0;
            } else if word_chars >= MAX_UNBROKEN_WORD_CHARS {
                flush(&text[start..idx], false, plain, out);
                start = idx;
                word_chars = 0;
            }
            mode = 2;
            word_chars += 1;
        }
    }

    if mode != 0 && start < text.len() {
        flush(&text[start..], mode == 1, plain, out);
    }
}

#[inline]
fn is_cjk_breakable(ch: char) -> bool {
    let cp = ch as u32;
    (0x2E80..=0x9FFF).contains(&cp)
        || (0xF900..=0xFAFF).contains(&cp)
        || (0xFE30..=0xFE6F).contains(&cp)
        || (0xFF00..=0xFFEF).contains(&cp)
        || (0x3000..=0x303F).contains(&cp)
        || (0x20000..=0x2FA1F).contains(&cp)
}

fn layout_flow_tokens(
    tokens: &[FlowToken],
    base_font: &Font,
    font_size: f32,
    min_line_height: f32,
    max_width: f32,
    window: &Window,
) -> ComputedFlow {
    let text_system = window.text_system();
    let probe_run = TextRun {
        len: 2,
        font: base_font.clone(),
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let probe = text_system.shape_line(SharedString::from("Hg"), px(font_size), &[probe_run], None);
    let base_ascent = f32::from(probe.ascent).max(font_size * 0.8);
    let base_descent = f32::from(probe.descent).max(font_size * 0.2);

    struct BuildingLine {
        items: Vec<PlacedItem>,
        cursor_x: f32,
        ascent: f32,
        descent: f32,
        fallback_offset: usize,
    }

    impl BuildingLine {
        fn new(base_ascent: f32, base_descent: f32, fallback_offset: usize) -> Self {
            Self {
                items: Vec::new(),
                cursor_x: 0.0,
                ascent: base_ascent,
                descent: base_descent,
                fallback_offset,
            }
        }
    }

    let mut lines: Vec<PlacedLine> = Vec::new();
    let mut cur = BuildingLine::new(base_ascent, base_descent, 0);
    let mut cursor_y = 0.0_f32;
    let mut widest_line = 0.0_f32;

    let finish_line = |cur: &mut BuildingLine,
                       lines: &mut Vec<PlacedLine>,
                       cursor_y: &mut f32,
                       widest_line: &mut f32,
                       next_fallback: usize| {
        let natural_h = cur.ascent + cur.descent;
        let extra = (min_line_height - natural_h).max(0.0);
        let line_h = natural_h + extra;
        let baseline_offset = extra * 0.5 + cur.ascent;
        *widest_line = widest_line.max(cur.cursor_x);
        let items = std::mem::take(&mut cur.items);
        let byte_start = items
            .first()
            .map(|i| i.byte_range().start)
            .unwrap_or(cur.fallback_offset);
        let byte_end = items
            .last()
            .map(|i| i.byte_range().end)
            .unwrap_or(byte_start);
        lines.push(PlacedLine {
            top_y: *cursor_y,
            height: line_h,
            baseline_offset,
            byte_start,
            byte_end,
            items,
        });
        *cursor_y += line_h;
        cur.cursor_x = 0.0;
        cur.ascent = base_ascent;
        cur.descent = base_descent;
        cur.fallback_offset = next_fallback;
    };

    for token in tokens {
        match token {
            FlowToken::LineBreak { byte_offset } => {
                finish_line(
                    &mut cur,
                    &mut lines,
                    &mut cursor_y,
                    &mut widest_line,
                    byte_offset + 1,
                );
            }
            FlowToken::Text {
                text,
                run,
                is_whitespace,
                is_math,
                byte_range,
            } => {
                // Trim leading spaces at the start of a wrapped line.
                if *is_whitespace && cur.items.is_empty() && !lines.is_empty() {
                    cur.fallback_offset = byte_range.end;
                    continue;
                }
                let shaped = text_system.shape_line(
                    text.clone(),
                    px(font_size),
                    std::slice::from_ref(run),
                    None,
                );
                let w = f32::from(shaped.width);
                if !cur.items.is_empty() && !*is_whitespace && cur.cursor_x + w > max_width {
                    finish_line(
                        &mut cur,
                        &mut lines,
                        &mut cursor_y,
                        &mut widest_line,
                        byte_range.start,
                    );
                }
                let x = cur.cursor_x;
                cur.ascent = cur.ascent.max(f32::from(shaped.ascent));
                cur.descent = cur.descent.max(f32::from(shaped.descent));
                cur.cursor_x += w;
                cur.items.push(PlacedItem::Text {
                    shaped: Box::new(shaped),
                    x,
                    is_math: *is_math,
                    byte_range: byte_range.clone(),
                });
            }
            FlowToken::MathImage {
                image,
                logical_w,
                logical_h,
                baseline_px,
                byte_range,
            } => {
                let avail_for_math = if max_width.is_finite() {
                    (max_width - MATH_H_PAD * 2.0).max(16.0)
                } else {
                    f32::INFINITY
                };
                let scale = if *logical_w > avail_for_math {
                    (avail_for_math / *logical_w).clamp(0.35, 1.0)
                } else {
                    1.0
                };
                let w = *logical_w * scale;
                let h = *logical_h * scale;
                let base = *baseline_px * scale;
                let lead_pad = if cur.items.is_empty() {
                    0.0
                } else {
                    MATH_H_PAD
                };
                let total_advance = lead_pad + w + MATH_H_PAD;

                if !cur.items.is_empty() && cur.cursor_x + total_advance > max_width {
                    finish_line(
                        &mut cur,
                        &mut lines,
                        &mut cursor_y,
                        &mut widest_line,
                        byte_range.start,
                    );
                }
                let actual_lead = if cur.items.is_empty() {
                    0.0
                } else {
                    MATH_H_PAD
                };
                let x = cur.cursor_x + actual_lead;
                cur.ascent = cur.ascent.max(base);
                cur.descent = cur.descent.max((h - base).max(0.0));
                cur.cursor_x = x + w + MATH_H_PAD;
                cur.items.push(PlacedItem::MathImage {
                    image: Arc::clone(image),
                    x,
                    w,
                    h,
                    baseline_px: base,
                    byte_range: byte_range.clone(),
                });
            }
        }
    }

    if !cur.items.is_empty() || lines.is_empty() {
        let end_off = cur.fallback_offset;
        finish_line(
            &mut cur,
            &mut lines,
            &mut cursor_y,
            &mut widest_line,
            end_off,
        );
    }

    ComputedFlow {
        max_width,
        width: widest_line,
        height: cursor_y,
        lines,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mdview::markdown::plain_text;

    fn image() -> Arc<RenderImage> {
        let frame = image::Frame::new(image::RgbaImage::new(1, 1));
        Arc::new(RenderImage::new(smallvec::smallvec![frame]))
    }

    #[test]
    fn search_selection_and_link_ranges_never_depend_on_raster_state() {
        let spans = [
            TextSpan::plain("前"),
            TextSpan {
                math: true,
                link: Some(Arc::from("one")),
                ..TextSpan::plain(r"\sqrt{\pi}")
            },
            TextSpan::plain("and"),
            TextSpan {
                math: true,
                ..TextSpan::plain("x^2")
            },
            TextSpan {
                link: Some(Arc::from("two")),
                ..TextSpan::plain("after")
            },
        ];
        let expected = plain_text(&spans);
        let font = SharedString::new_static("test");
        let ready = RichRenderEntry::Ready {
            image: image(),
            logical_w: 20.,
            logical_h: 10.,
            baseline_px: 8.,
            pixel_bytes: 4,
        };
        for entry in [
            RichRenderEntry::Pending,
            RichRenderEntry::Error("test".into()),
            ready,
        ] {
            let flow = build_flow_tokens(&spans, Theme::light(), &font, &font, None, false, |_| {
                entry.clone()
            });
            assert_eq!(&*flow.plain_text, expected.as_str());
            assert_eq!(flow.tokens.len(), 5);
            assert_eq!(
                matches!(&flow.tokens[1], FlowToken::MathImage { .. }),
                matches!(entry, RichRenderEntry::Ready { .. })
            );
            let parts: Vec<_> = flow
                .tokens
                .iter()
                .map(|token| match token {
                    FlowToken::Text {
                        byte_range,
                        is_math,
                        text,
                        ..
                    } => {
                        assert_eq!(&expected[byte_range.clone()], &**text);
                        (&expected[byte_range.clone()], *is_math)
                    }
                    FlowToken::MathImage { byte_range, .. } => {
                        (&expected[byte_range.clone()], true)
                    }
                    FlowToken::LineBreak { .. } => unreachable!(),
                })
                .collect();
            assert_eq!(
                parts,
                [
                    ("前", false),
                    ("√π", true),
                    ("and", false),
                    ("x²", true),
                    ("after", false)
                ]
            );
            assert_eq!(&expected[flow.link_ranges[0].clone()], "√π");
            assert_eq!(&expected[flow.link_ranges[1].clone()], "after");
            assert_eq!(&*flow.link_urls[1], "two");
        }
    }

    #[test]
    fn rendered_math_snaps_to_edges_but_double_click_and_search_use_whole_box() {
        let text = "prex²post";
        let formula = "pre".len().."prex²".len();
        let line = PlacedLine {
            top_y: 0.,
            height: 24.,
            baseline_offset: 16.,
            byte_start: 0,
            byte_end: text.len(),
            items: vec![PlacedItem::MathImage {
                image: image(),
                x: 20.,
                w: 30.,
                h: 12.,
                baseline_px: 10.,
                byte_range: formula.clone(),
            }],
        };
        let layout = FlowLayout {
            origin: point(px(100.), px(40.)),
            text: text.into(),
            flow: ComputedFlow {
                max_width: 90.,
                width: 90.,
                height: 24.,
                lines: vec![line],
            },
        };
        let left = point(px(121.), px(51.));
        let right = point(px(149.), px(51.));
        assert_eq!(layout.closest_byte(left), formula.start);
        assert_eq!(layout.closest_byte(right), formula.end);
        assert_eq!(layout.closest_byte(point(px(125.), px(39.))), 0);
        assert_eq!(layout.closest_byte(point(px(125.), px(65.))), text.len());
        for pos in [left, right] {
            assert_eq!(layout.word_range(pos, layout.closest_byte(pos)), formula);
            assert_eq!(layout.link_byte(pos), Some(formula.start));
        }
        assert_eq!(layout.link_byte(point(px(130.), px(41.))), None);
        assert_eq!(layout.link_byte(point(px(119.), px(51.))), None);
        assert_eq!(
            layout.word_range(point(px(119.), px(51.)), formula.start),
            0..formula.start
        );
        assert_eq!(
            layout.word_range(point(px(151.), px(51.)), formula.end),
            formula.end..text.len()
        );
        let rect = Bounds::new(point(px(120.), px(40.)), size(px(30.), px(24.)));
        assert_eq!(
            layout
                .highlight_rects(formula.start + 1..formula.end)
                .next(),
            Some(rect)
        );
        assert_eq!(layout.highlight_rects(formula.end..text.len()).next(), None);
    }
}
