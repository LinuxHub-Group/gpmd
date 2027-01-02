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
    fill, point, px, size, App, AvailableSpace, Bounds, Corners, CursorStyle, DispatchPhase,
    Element, ElementId, Font, FontFeatures, FontStyle, FontWeight, GlobalElementId, Hitbox,
    HitboxBehavior, Hsla, InspectorElementId, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, RenderImage, ShapedLine, SharedString,
    StrikethroughStyle, Style, TextAlign, TextRun, UnderlineStyle, WeakEntity, Window,
};
use mdview::markdown::{format_inline_math, TextSpan};
use mdview::theme::Theme;

use crate::app::{MdViewApp, SearchHighlights};
use crate::diagram::{RichKind, RichRenderEntry, RichRenderKey};
use crate::render::{hsla_from_rgb, hsla_from_rgba, RenderContext};
use crate::selectable_text::{word_range_at, SelectionChangeHandler, TextSelection};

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
        link: Option<Arc<str>>,
        byte_range: Range<usize>,
    },
    MathImage {
        image: Arc<RenderImage>,
        logical_w: f32,
        logical_h: f32,
        baseline_px: f32,
        link: Option<Arc<str>>,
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
        link: Option<Arc<str>>,
        byte_range: Range<usize>,
    },
    MathImage {
        image: Arc<RenderImage>,
        x: f32,
        w: f32,
        h: f32,
        baseline_px: f32,
        link: Option<Arc<str>>,
        byte_range: Range<usize>,
    },
}

impl PlacedItem {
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

struct LinkHit {
    bounds: Bounds<Pixels>,
    url: Arc<str>,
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
    search_offsets: Vec<(Range<usize>, Range<usize>)>,
    on_selection_change: SelectionChangeHandler,
    app: WeakEntity<MdViewApp>,
    computed: Rc<RefCell<Option<ComputedFlow>>>,
}

impl InlineMathFlow {
    /// Builds an [`InlineMathFlow`] from Markdown [`TextSpan`]s, queueing any cache-missed inline
    /// LaTeX expressions on the background executor via [`MdViewApp::request_rich_render_sized`].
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
        let mut search_offsets = Vec::new();
        let (tokens, plain_text) = build_flow_tokens(
            &mut search_offsets,
            block_ix,
            spans,
            font_size,
            base_weight,
            muted,
            ctx,
            gpui_cx,
        );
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
            search_offsets,
            on_selection_change: Rc::clone(&ctx.on_selection_change),
            app: ctx.app.clone(),
            computed: Rc::new(RefCell::new(None)),
        }
    }
}

pub struct InlineMathPrepaintState {
    hitbox: Hitbox,
    links: Vec<LinkHit>,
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
        let needs_relayout = self
            .computed
            .borrow()
            .as_ref()
            .map(|c| !c.max_width.is_finite() || (c.max_width - target_w).abs() > 0.5)
            .unwrap_or(true);
        if needs_relayout {
            let flow = layout_flow_tokens(
                &self.tokens,
                &self.base_font,
                self.font_size,
                self.min_line_height,
                target_w,
                window,
            );
            *self.computed.borrow_mut() = Some(flow);
        }

        let mut links = Vec::new();
        if let Some(flow) = self.computed.borrow().as_ref() {
            let ox = f32::from(bounds.origin.x);
            let oy = f32::from(bounds.origin.y);
            for line in &flow.lines {
                let baseline_y = oy + line.top_y + line.baseline_offset;
                for item in &line.items {
                    match item {
                        PlacedItem::Text {
                            shaped,
                            x,
                            link: Some(url),
                            ..
                        } => {
                            let h = f32::from(shaped.ascent + shaped.descent).max(1.0);
                            let y = baseline_y - f32::from(shaped.ascent);
                            links.push(LinkHit {
                                bounds: Bounds {
                                    origin: point(px(ox + *x), px(y)),
                                    size: size(shaped.width, px(h)),
                                },
                                url: Arc::clone(url),
                            });
                        }
                        PlacedItem::MathImage {
                            x,
                            w,
                            h,
                            baseline_px,
                            link: Some(url),
                            ..
                        } => {
                            let y = baseline_y - *baseline_px;
                            links.push(LinkHit {
                                bounds: Bounds {
                                    origin: point(px(ox + *x), px(y)),
                                    size: size(px(*w), px(*h)),
                                },
                                url: Arc::clone(url),
                            });
                        }
                        _ => {}
                    }
                }
            }
        }

        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);

        InlineMathPrepaintState { hitbox, links }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let mouse_pos = window.mouse_position();
        if prepaint.hitbox.is_hovered(window) {
            let over_link = prepaint.links.iter().any(|l| l.bounds.contains(&mouse_pos));
            window.set_cursor_style(
                if over_link {
                    CursorStyle::PointingHand
                } else {
                    CursorStyle::IBeam
                },
                &prepaint.hitbox,
            );
        }

        if let Some(flow) = self.computed.borrow().as_ref() {
            let ox = f32::from(bounds.origin.x);
            let oy = f32::from(bounds.origin.y);

            // 1. Paint selection highlight quads behind text and math formulas.
            if let Some(search) = &self.search {
                for (range, active) in search.ranges(self.text_id) {
                    let mapped = map_search_range(range, &self.search_offsets);
                    let first = flow
                        .lines
                        .partition_point(|line| line.byte_end <= mapped.start);
                    for line in flow.lines[first..]
                        .iter()
                        .take_while(|line| line.byte_start < mapped.end)
                    {
                        if let Some((left, right)) = line_selection_x_span(line, &mapped) {
                            let rect = Bounds::new(
                                point(px(ox + left), px(oy + line.top_y)),
                                size(px(right - left), px(line.height)),
                            );
                            search.paint(rect, active, window, cx);
                        }
                    }
                }
            }
            if let Some(sel) = self.selection.selection_for(self.text_id) {
                for line in &flow.lines {
                    if let Some((start_x, end_x)) = line_selection_x_span(line, &sel) {
                        if end_x > start_x {
                            let rect = Bounds {
                                origin: point(px(ox + start_x), px(oy + line.top_y)),
                                size: size(px(end_x - start_x), px(line.height)),
                            };
                            window.paint_quad(fill(rect, self.selection_bg));
                        }
                    }
                }
            }

            // 2. Paint prose lines and inline RaTeX images aligned to the shared baseline.
            for line in &flow.lines {
                let baseline_y = oy + line.top_y + line.baseline_offset;
                for item in &line.items {
                    match item {
                        PlacedItem::Text { shaped, x, .. } => {
                            let lh = shaped.ascent + shaped.descent;
                            let origin = point(px(ox + *x), px(baseline_y) - shaped.ascent);
                            let _ = shaped.paint(origin, lh, TextAlign::Left, None, window, cx);
                        }
                        PlacedItem::MathImage {
                            image,
                            x,
                            w,
                            h,
                            baseline_px,
                            ..
                        } => {
                            let img_bounds = Bounds {
                                origin: point(px(ox + *x), px(baseline_y - *baseline_px)),
                                size: size(px(*w), px(*h)),
                            };
                            let _ = window.paint_image(
                                img_bounds,
                                img_bounds,
                                Corners::default(),
                                Arc::clone(image),
                                0,
                                false,
                            );
                        }
                    }
                }
            }
        }

        // 3. Mouse interaction: drag selection, Shift+click, double/triple click, and link clicks.
        let text_id = self.text_id;
        let plain_text = self.plain_text.clone();
        let selection_down = self.selection.clone();
        let computed_down = Rc::clone(&self.computed);
        let notify_down = Rc::clone(&self.on_selection_change);
        let hitbox_down = prepaint.hitbox.clone();

        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble
                || event.button != MouseButton::Left
                || !hitbox_down.is_hovered(window)
            {
                return;
            }
            let flow_ref = computed_down.borrow();
            let Some(flow) = flow_ref.as_ref() else {
                return;
            };
            let hit_idx = position_to_byte_index(event.position, bounds, flow, plain_text.len());
            let prev_visible = selection_down.has_selection();

            if event.click_count >= 3 {
                selection_down.set_selection(text_id, plain_text.clone(), 0, plain_text.len());
                notify_down(window, cx);
            } else if event.click_count == 2 {
                let range = math_item_range_at(event.position, bounds, flow)
                    .unwrap_or_else(|| word_range_at(&plain_text, hit_idx));
                selection_down.set_selection(text_id, plain_text.clone(), range.start, range.end);
                notify_down(window, cx);
            } else if event.modifiers.shift && selection_down.active_id() == Some(text_id) {
                if selection_down.extend_from_anchor(text_id, hit_idx) {
                    notify_down(window, cx);
                }
            } else {
                selection_down.begin_drag(text_id, plain_text.clone(), hit_idx, hit_idx);
                if prev_visible {
                    notify_down(window, cx);
                }
            }
            cx.stop_propagation();
        });

        let selection_move = self.selection.clone();
        let computed_move = Rc::clone(&self.computed);
        let notify_move = Rc::clone(&self.on_selection_change);
        let total_len_move = self.plain_text.len();

        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || !selection_move.is_dragging(text_id) {
                return;
            }
            if event.pressed_button != Some(MouseButton::Left) {
                selection_move.end_drag();
                return;
            }
            let flow_ref = computed_move.borrow();
            let Some(flow) = flow_ref.as_ref() else {
                return;
            };
            let idx = position_to_byte_index(event.position, bounds, flow, total_len_move);
            if selection_move.update_drag(text_id, idx) {
                notify_move(window, cx);
            }
        });

        let selection_up = self.selection.clone();
        let links: Vec<(Bounds<Pixels>, Arc<str>)> = prepaint
            .links
            .iter()
            .map(|l| (l.bounds, Arc::clone(&l.url)))
            .collect();
        let app_up = self.app.clone();

        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || event.button != MouseButton::Left {
                return;
            }
            let was_dragging_me = selection_up.is_dragging(text_id);
            let is_click_without_drag =
                was_dragging_me && selection_up.selection_for(text_id).is_none();
            if was_dragging_me {
                selection_up.end_drag();
            }
            if is_click_without_drag {
                if let Some((_, url)) = links.iter().find(|(b, _)| b.contains(&event.position)) {
                    let target = url.to_string();
                    let _ = app_up.update(cx, |view, cx| {
                        view.handle_link(&target, window, cx);
                    });
                    cx.stop_propagation();
                }
            }
        });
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

/// Maps a window-space pointer coordinate to the nearest UTF-8 byte index in `plain_text`.
fn position_to_byte_index(
    pos: Point<Pixels>,
    bounds: Bounds<Pixels>,
    flow: &ComputedFlow,
    total_len: usize,
) -> usize {
    if flow.lines.is_empty() {
        return 0;
    }
    let rel_x = f32::from(pos.x - bounds.origin.x);
    let rel_y = f32::from(pos.y - bounds.origin.y);

    if rel_y < 0.0 {
        return 0;
    }
    if rel_y >= flow.height {
        return total_len;
    }

    let line = flow
        .lines
        .iter()
        .find(|l| rel_y >= l.top_y && rel_y < l.top_y + l.height)
        .unwrap_or_else(|| flow.lines.last().unwrap());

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

/// If the pointer is directly over a rendered inline `MathImage`, returns its full byte range so
/// double-clicking an inline formula selects the entire `$...$` expression cleanly.
fn math_item_range_at(
    pos: Point<Pixels>,
    bounds: Bounds<Pixels>,
    flow: &ComputedFlow,
) -> Option<Range<usize>> {
    let rel_x = f32::from(pos.x - bounds.origin.x);
    let rel_y = f32::from(pos.y - bounds.origin.y);
    let line = flow
        .lines
        .iter()
        .find(|l| rel_y >= l.top_y && rel_y < l.top_y + l.height)?;
    for item in &line.items {
        if let PlacedItem::MathImage {
            x, w, byte_range, ..
        } = item
        {
            if rel_x >= *x && rel_x <= *x + *w {
                return Some(byte_range.clone());
            }
        }
    }
    None
}

#[test]
fn search_offsets_preserve_prose_after_rendered_formulas() {
    let offsets = [(3..6, 3..10), (9..12, 13..22)];
    assert_eq!(map_search_range(0..3, &offsets), 0..3);
    assert_eq!(map_search_range(4..5, &offsets), 3..10);
    assert_eq!(map_search_range(6..9, &offsets), 10..13);
    assert_eq!(map_search_range(8..14, &offsets), 12..24);
}

fn map_search_range(range: Range<usize>, offsets: &[(Range<usize>, Range<usize>)]) -> Range<usize> {
    let map = |index, end| {
        let count = offsets.partition_point(|(src, _)| src.start < index);
        if count == 0 {
            return index;
        }
        let (src, dst) = &offsets[count - 1];
        if index >= src.end {
            dst.end + (index - src.end)
        } else if end {
            dst.end
        } else {
            dst.start
        }
    };
    map(range.start, false)..map(range.end, true)
}

#[allow(clippy::too_many_arguments)]
fn build_flow_tokens(
    search_offsets: &mut Vec<(Range<usize>, Range<usize>)>,
    block_ix: usize,
    spans: &[TextSpan],
    font_size: f32,
    base_weight: Option<FontWeight>,
    muted: bool,
    ctx: &RenderContext,
    gpui_cx: &mut App,
) -> (Vec<FlowToken>, SharedString) {
    let mut tokens = Vec::with_capacity(spans.len() * 4);
    let mut plain = String::new();

    for span in spans {
        if span.text.is_empty() {
            continue;
        }
        if span.math {
            let key = RichRenderKey::new(
                RichKind::InlineMath,
                &span.text,
                ctx.theme.mode,
                font_size,
            );
            let entry = {
                let mut cache = ctx.rich_render_cache.borrow_mut();
                match cache.get(&key) {
                    Some(existing) => existing,
                    None => {
                        if cache.mark_pending(key.clone()) {
                            let app = ctx.app.clone();
                            let src: Arc<str> = Arc::from(span.text.as_ref());
                            let key_for_task = key.clone();
                            gpui_cx.defer(move |cx| {
                                let _ = app.update(cx, |view, cx| {
                                    view.request_rich_render_sized(
                                        block_ix,
                                        key_for_task,
                                        src,
                                        font_size,
                                        cx,
                                    );
                                });
                            });
                        }
                        RichRenderEntry::Pending
                    }
                }
            };

            match entry {
                RichRenderEntry::Ready {
                    image,
                    logical_w,
                    logical_h,
                    baseline_px,
                    ..
                } => {
                    let start = plain.len();
                    plain.push('$');
                    plain.push_str(&span.text);
                    plain.push('$');
                    let end = plain.len();
                    // Search indexes formatted math, but selection copies the original LaTeX.
                    if ctx.search.is_some() {
                        let pos = search_offsets
                            .last()
                            .map_or(start, |(src, dst)| src.end + (start - dst.end));
                        search_offsets
                            .push((pos..pos + format_inline_math(&span.text).len(), start..end));
                    }
                    tokens.push(FlowToken::MathImage {
                        image,
                        logical_w,
                        logical_h,
                        baseline_px,
                        link: span.link.clone(),
                        byte_range: start..end,
                    });
                }
                RichRenderEntry::Pending | RichRenderEntry::Error(_) => {
                    // Clean borderless italic Unicode math fallback (never a grey code box).
                    let formatted = format_inline_math(&span.text);
                    if !formatted.is_empty() {
                        let start = plain.len();
                        plain.push_str(&formatted);
                        let end = plain.len();
                        let run = make_text_run(
                            formatted.len(),
                            span,
                            true,
                            ctx.theme,
                            &ctx.body_font,
                            ctx.body_font_fallbacks.as_ref(),
                            &ctx.mono_font,
                            ctx.mono_font_fallbacks.as_ref(),
                            base_weight,
                            muted,
                        );
                        tokens.push(FlowToken::Text {
                            text: SharedString::from(formatted),
                            run,
                            is_whitespace: false,
                            link: span.link.clone(),
                            byte_range: start..end,
                        });
                    }
                }
            }
            continue;
        }

        push_prose_tokens(
            &span.text,
            span,
            ctx.theme,
            &ctx.body_font,
            ctx.body_font_fallbacks.as_ref(),
            &ctx.mono_font,
            ctx.mono_font_fallbacks.as_ref(),
            base_weight,
            muted,
            &mut plain,
            &mut tokens,
        );
    }

    (tokens, SharedString::from(plain))
}

#[allow(clippy::too_many_arguments)]
fn make_text_run(
    byte_len: usize,
    span: &TextSpan,
    math_fallback: bool,
    theme: Theme,
    body_font: &SharedString,
    body_font_fallbacks: Option<&gpui::FontFallbacks>,
    mono_font: &SharedString,
    mono_font_fallbacks: Option<&gpui::FontFallbacks>,
    base_weight: Option<FontWeight>,
    muted: bool,
) -> TextRun {
    let md = theme.markdown;
    let (family, fallbacks) = if span.code {
        (mono_font.clone(), mono_font_fallbacks.cloned())
    } else {
        (body_font.clone(), body_font_fallbacks.cloned())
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
            fallbacks,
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
    body_font_fallbacks: Option<&gpui::FontFallbacks>,
    mono_font: &SharedString,
    mono_font_fallbacks: Option<&gpui::FontFallbacks>,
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
            body_font_fallbacks,
            mono_font,
            mono_font_fallbacks,
            base_weight,
            muted,
        );
        out.push(FlowToken::Text {
            text: SharedString::from(slice.to_string()),
            run,
            is_whitespace: is_ws,
            link: span.link.clone(),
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
                link,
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
                    link: link.clone(),
                    byte_range: byte_range.clone(),
                });
            }
            FlowToken::MathImage {
                image,
                logical_w,
                logical_h,
                baseline_px,
                link,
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
                let lead_pad = if cur.items.is_empty() { 0.0 } else { MATH_H_PAD };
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
                let actual_lead = if cur.items.is_empty() { 0.0 } else { MATH_H_PAD };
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
                    link: link.clone(),
                    byte_range: byte_range.clone(),
                });
            }
        }
    }

    if !cur.items.is_empty() || lines.is_empty() {
        let end_off = cur.fallback_offset;
        finish_line(&mut cur, &mut lines, &mut cursor_y, &mut widest_line, end_off);
    }

    ComputedFlow {
        max_width,
        width: widest_line,
        height: cursor_y,
        lines,
    }
}
