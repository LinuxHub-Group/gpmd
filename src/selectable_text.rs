//! Selectable rich-text GPUI element with mouse drag selection, double/triple-click,
//! Shift-click extension, clickable link ranges, and zero idle redraws.

use crate::app::SearchHighlights;
use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    fill, point, px, size, App, Bounds, CursorStyle, DispatchPhase, Element, ElementId,
    GlobalElementId, Hitbox, HitboxBehavior, Hsla, InspectorElementId, LayoutId, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, SharedString, StyledText,
    TextLayout, Window,
};

#[derive(Debug, Default)]
struct SelectionInner {
    active_id: Option<u64>,
    text: SharedString,
    anchor: usize,
    head: usize,
    dragging: bool,
    mouse_down_exact_index: Option<usize>,
}

/// Shared, cheaply cloneable selection controller decoupled from the parent view.
///
/// Store one `TextSelection` on the root application state (e.g. `MdViewApp`) and pass
/// clones to every [`SelectableText`] element. Only one selectable text block holds an
/// active selection at a time; starting a new selection in another block clears the old one.
#[derive(Clone, Debug, Default)]
pub struct TextSelection(Rc<RefCell<SelectionInner>>);

impl TextSelection {
    /// Creates an empty text selection state.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the currently selected UTF-8 slice if non-empty (for `Ctrl+C` / `Cmd+C`).
    pub fn selected_text(&self) -> Option<String> {
        let inner = self.0.borrow();
        inner.active_id?;
        let range = normalized_clamped_range(&inner.text, inner.anchor, inner.head);
        if range.is_empty() {
            None
        } else {
            Some(inner.text[range].to_string())
        }
    }

    /// Clears any active selection.
    ///
    /// Returns `true` if a visible (non-empty) selection was cleared so callers can
    /// trigger `cx.notify()` only when visual state actually changed.
    pub fn clear(&self) -> bool {
        let mut inner = self.0.borrow_mut();
        let had_visible_selection = inner.active_id.is_some()
            && !normalized_clamped_range(&inner.text, inner.anchor, inner.head).is_empty();
        inner.active_id = None;
        inner.text = SharedString::default();
        inner.anchor = 0;
        inner.head = 0;
        inner.dragging = false;
        inner.mouse_down_exact_index = None;
        had_visible_selection
    }

    /// Returns `true` when there is a non-empty text selection.
    pub fn has_selection(&self) -> bool {
        let inner = self.0.borrow();
        inner.active_id.is_some()
            && !normalized_clamped_range(&inner.text, inner.anchor, inner.head).is_empty()
    }

    /// Returns the ID of the currently active selectable element, if any.
    pub fn active_id(&self) -> Option<u64> {
        self.0.borrow().active_id
    }

    /// Returns the normalized `start..end` UTF-8 byte range for `id` if it owns a
    /// non-empty selection.
    pub fn selection_for(&self, id: u64) -> Option<Range<usize>> {
        let inner = self.0.borrow();
        if inner.active_id != Some(id) {
            return None;
        }
        let range = normalized_clamped_range(&inner.text, inner.anchor, inner.head);
        if range.is_empty() {
            None
        } else {
            Some(range)
        }
    }

    /// Returns `true` while a left-mouse drag is actively in progress for `id`.
    pub fn is_dragging(&self, id: u64) -> bool {
        let inner = self.0.borrow();
        inner.dragging && inner.active_id == Some(id)
    }

    /// Starts a drag selection on `id` with initial `anchor` and `head` byte offsets.
    #[allow(dead_code)]
    pub fn begin_drag(&self, id: u64, full_text: SharedString, anchor: usize, head: usize) {
        self.begin_drag_internal(id, full_text, anchor, head, None);
    }

    fn begin_drag_internal(
        &self,
        id: u64,
        full_text: SharedString,
        anchor: usize,
        head: usize,
        mouse_down_exact_index: Option<usize>,
    ) {
        let anchor = clamp_to_char_boundary(&full_text, anchor);
        let head = clamp_to_char_boundary(&full_text, head);
        let mut inner = self.0.borrow_mut();
        inner.active_id = Some(id);
        inner.text = full_text;
        inner.anchor = anchor;
        inner.head = head;
        inner.dragging = true;
        inner.mouse_down_exact_index = mouse_down_exact_index;
    }

    /// Sets a completed (non-dragging) selection on `id`, returning `true` if the
    /// active element or byte range changed.
    pub fn set_selection(
        &self,
        id: u64,
        full_text: SharedString,
        anchor: usize,
        head: usize,
    ) -> bool {
        let anchor = clamp_to_char_boundary(&full_text, anchor);
        let head = clamp_to_char_boundary(&full_text, head);
        let mut inner = self.0.borrow_mut();
        let changed = inner.active_id != Some(id)
            || inner.anchor != anchor
            || inner.head != head
            || inner.dragging;
        inner.active_id = Some(id);
        inner.text = full_text;
        inner.anchor = anchor;
        inner.head = head;
        inner.dragging = false;
        inner.mouse_down_exact_index = None;
        changed
    }

    /// Extends an existing selection on `id` (e.g. via Shift+click), preserving the
    /// original anchor and entering drag mode so Shift+drag also works smoothly.
    pub fn extend_from_anchor(&self, id: u64, head: usize) -> bool {
        let mut inner = self.0.borrow_mut();
        if inner.active_id != Some(id) {
            return false;
        }
        let clamped = clamp_to_char_boundary(&inner.text, head);
        let changed = inner.head != clamped;
        inner.head = clamped;
        inner.dragging = true;
        inner.mouse_down_exact_index = None;
        changed
    }

    /// Updates the drag head for `id`, returning `true` if the clamped byte offset changed.
    pub fn update_drag(&self, id: u64, head: usize) -> bool {
        let mut inner = self.0.borrow_mut();
        if !inner.dragging || inner.active_id != Some(id) {
            return false;
        }
        let clamped = clamp_to_char_boundary(&inner.text, head);
        if inner.head == clamped {
            return false;
        }
        inner.head = clamped;
        true
    }

    /// Ends any active drag gesture while keeping the resulting selection highlighted.
    pub fn end_drag(&self) {
        let mut inner = self.0.borrow_mut();
        inner.dragging = false;
        inner.mouse_down_exact_index = None;
    }

    fn mouse_down_exact_index(&self, id: u64) -> Option<usize> {
        let inner = self.0.borrow();
        if inner.active_id == Some(id) {
            inner.mouse_down_exact_index
        } else {
            None
        }
    }
}

/// Clamps `idx` to a valid UTF-8 character boundary within `text` (never panics).
pub fn clamp_to_char_boundary(text: &str, idx: usize) -> usize {
    let mut pos = idx.min(text.len());
    while pos > 0 && !text.is_char_boundary(pos) {
        pos -= 1;
    }
    pos
}

fn normalized_clamped_range(text: &str, anchor: usize, head: usize) -> Range<usize> {
    let a = clamp_to_char_boundary(text, anchor);
    let b = clamp_to_char_boundary(text, head);
    if a <= b {
        a..b
    } else {
        b..a
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CharClass {
    Identifier,
    Cjk,
    Whitespace,
    Punctuation,
}

fn is_cjk(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x3040..=0x309F // Hiragana
            | 0x30A0..=0x30FF // Katakana
            | 0x3400..=0x4DBF // CJK Unified Ideographs Extension A
            | 0x4E00..=0x9FFF // CJK Unified Ideographs
            | 0xAC00..=0xD7AF // Hangul Syllables
            | 0xF900..=0xFAFF // CJK Compatibility Ideographs
            | 0x20000..=0x2A6DF // CJK Extension B
    )
}

fn classify_char(ch: char) -> CharClass {
    if ch.is_whitespace() {
        CharClass::Whitespace
    } else if is_cjk(ch) {
        CharClass::Cjk
    } else if ch.is_ascii_alphanumeric() || ch == '_' || ch.is_alphanumeric() {
        CharClass::Identifier
    } else {
        CharClass::Punctuation
    }
}

/// Computes the word/token byte range around `byte_idx` for double-click selection.
///
/// Groups contiguous ASCII/Unicode identifiers (including `_`), CJK runs, whitespace,
/// or punctuation separately, and always returns valid UTF-8 char-boundary offsets.
pub fn word_range_at(text: &str, byte_idx: usize) -> Range<usize> {
    if text.is_empty() {
        return 0..0;
    }

    let mut pos = clamp_to_char_boundary(text, byte_idx);
    if pos == text.len() {
        // Double-clicking at the very end of the string targets the final character.
        if let Some((last_idx, _)) = text.char_indices().next_back() {
            pos = last_idx;
        }
    }

    let Some(target_char) = text[pos..].chars().next() else {
        return text.len()..text.len();
    };
    let target_class = classify_char(target_char);

    let mut start = pos;
    for (idx, ch) in text[..pos].char_indices().rev() {
        if classify_char(ch) == target_class {
            start = idx;
        } else {
            break;
        }
    }

    let mut end = pos + target_char.len_utf8();
    for (rel_idx, ch) in text[end..].char_indices() {
        if classify_char(ch) == target_class {
            end = pos + target_char.len_utf8() + rel_idx + ch.len_utf8();
        } else {
            break;
        }
    }

    start..end
}

#[derive(Default)]
struct SelectableTextState {
    hovering_link: Rc<Cell<bool>>,
}

type LinkClickHandler = Rc<dyn Fn(usize, &mut Window, &mut App)>;
/// Shared callback invoked when a [`SelectableText`] selection starts, updates, or clears.
pub type SelectionChangeHandler = Rc<dyn Fn(&mut Window, &mut App)>;

/// A GPUI [`Element`] wrapping [`StyledText`] with native-feeling mouse selection,
/// double-click word selection, triple-click block selection, Shift+click extension,
/// and clickable link ranges.
pub struct SelectableText {
    id: u64,
    styled: StyledText,
    selection: TextSelection,
    selection_color: Hsla,
    search: Option<SearchHighlights>,
    link_ranges: Vec<Range<usize>>,
    on_link_click: Option<LinkClickHandler>,
    on_selection_change: Option<SelectionChangeHandler>,
}

impl SelectableText {
    /// Creates a new selectable rich-text element wrapping `styled`.
    pub fn new(
        id: u64,
        styled: StyledText,
        selection: TextSelection,
        selection_color: Hsla,
    ) -> Self {
        Self {
            id,
            styled,
            selection,
            selection_color,
            search: None,
            link_ranges: Vec::new(),
            on_link_click: None,
            on_selection_change: None,
        }
    }

    pub(crate) fn with_search(mut self, search: Option<SearchHighlights>) -> Self {
        self.search = search;
        self
    }

    /// Registers clickable byte ranges (e.g. Markdown links). Clicking a link without
    /// dragging invokes `handler` with the index into `ranges`.
    pub fn on_link_click(
        mut self,
        ranges: Vec<Range<usize>>,
        handler: impl Fn(usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.link_ranges = ranges;
        self.on_link_click = Some(Rc::new(handler));
        self
    }

    /// Registers a callback invoked only when selection actually starts, updates, or clears
    /// (typically calling `cx.notify()` on the parent view for zero idle redraws).
    #[allow(dead_code)]
    pub fn on_selection_change(
        mut self,
        handler: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_selection_change = Some(Rc::new(handler));
        self
    }

    /// Registers an already-shared selection-change callback (avoids allocating a fresh `Rc`
    /// closure for every visible text block / table cell on each frame).
    pub fn on_selection_change_shared(mut self, handler: SelectionChangeHandler) -> Self {
        self.on_selection_change = Some(handler);
        self
    }
}

/// Computes the nearest UTF-8 byte index in `layout` for `position`, snapping to the
/// closest character boundary on each wrapped line.
fn closest_index_for_position(layout: &TextLayout, position: Point<Pixels>) -> usize {
    let bounds = layout.bounds();
    if position.y < bounds.top() {
        return 0;
    }

    let line_height = layout.line_height();
    let lines = layout.line_layouts();
    let mut line_origin = bounds.origin;
    let mut line_start_ix = 0usize;

    for line in &lines {
        let line_bottom = line_origin.y + line.size(line_height).height;
        if position.y > line_bottom {
            line_origin.y = line_bottom;
            line_start_ix += line.len() + 1;
        } else {
            let local_pos = position - line_origin;
            let idx_within_line = line
                .closest_index_for_position(local_pos, line_height)
                .unwrap_or_else(|i| i);
            return line_start_ix + idx_within_line;
        }
    }

    layout.len()
}

/// Paints per-wrapped-line selection highlight rectangles behind text foreground glyphs.
fn paint_selection_quads(
    layout: &TextLayout,
    ranges: impl Iterator<Item = (Range<usize>, bool)>,
    mut paint: impl FnMut(Bounds<Pixels>, bool),
) {
    let mut ranges = ranges.peekable();
    if ranges.peek().is_none() {
        return;
    }

    let line_layouts = layout.line_layouts();
    let bounds = layout.bounds();
    let line_height = layout.line_height();
    let mut line_origin = bounds.origin;
    let mut line_start_ix = 0usize;

    for line in &line_layouts {
        let line_len = line.len();
        let line_end_ix = line_start_ix + line_len;
        // Both ranges and wrap breaks are ordered. Scan glyphs once (assumes monotonic LTR
        // glyph byte indices within a line) rather than restarting GPUI's linear x_for_index
        // lookup for every hit in a long line.
        let mut glyphs = line
            .unwrapped_layout
            .runs
            .iter()
            .flat_map(|run| &run.glyphs)
            .peekable();
        let mut x_for_index = |index: usize| {
            while glyphs.peek().is_some_and(|g| g.index < index) {
                glyphs.next();
            }
            glyphs
                .peek()
                .map_or(line.unwrapped_layout.width, |g| g.position.x)
        };
        let wrap_count = line.wrap_boundaries.len();
        let mut sub_start = 0usize;
        let mut sub_ix = 0;
        let mut sub_origin_x = x_for_index(0);

        while let Some((selection, active)) = ranges.peek() {
            if selection.start > line_end_ix {
                break;
            }
            let local_sel_start = selection.start.saturating_sub(line_start_ix).min(line_len);
            let local_sel_end = selection.end.saturating_sub(line_start_ix).min(line_len);
            let includes_newline = selection.end > line_end_ix;

            while sub_ix <= wrap_count {
                let sub_end = if sub_ix < wrap_count {
                    let wb = line.wrap_boundaries[sub_ix];
                    line.unwrapped_layout
                        .runs
                        .get(wb.run_ix)
                        .and_then(|run| run.glyphs.get(wb.glyph_ix))
                        .map(|g| g.index)
                        .unwrap_or(line_len)
                } else {
                    line_len
                };

                let is_last_subline = sub_ix == wrap_count;
                let seg_start = local_sel_start.max(sub_start);
                let seg_end = local_sel_end.min(sub_end);

                let has_segment = seg_start < seg_end
                    || (is_last_subline && includes_newline && local_sel_start <= sub_end);

                if has_segment {
                    let x0 = (x_for_index(seg_start) - sub_origin_x).max(Pixels::ZERO);
                    let mut x1 = (x_for_index(seg_end) - sub_origin_x).max(x0);

                    if is_last_subline && includes_newline {
                        let newline_sliver = (line_height * 0.35).max(px(6.0));
                        x1 += newline_sliver;
                    }

                    let width = (x1 - x0).max(Pixels::ZERO);
                    if width > Pixels::ZERO {
                        let y = line_origin.y + line_height * sub_ix as f32;
                        let rect =
                            Bounds::new(point(line_origin.x + x0, y), size(width, line_height));
                        paint(rect, *active);
                    }
                }

                if sub_end >= local_sel_end {
                    break;
                }
                sub_start = sub_end;
                sub_origin_x = x_for_index(sub_start);
                sub_ix += 1;
            }
            if selection.end > line_end_ix + 1 {
                break;
            }
            ranges.next();
        }
        if ranges.peek().is_none() {
            break;
        }

        line_origin.y += line.size(line_height).height;
        line_start_ix = line_end_ix + 1;
    }
}

fn find_link_range_index(ranges: &[Range<usize>], byte_idx: usize) -> Option<usize> {
    ranges.iter().position(|r| r.contains(&byte_idx))
}

impl Element for SelectableText {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        Some(ElementId::NamedInteger(
            SharedString::new_static("selectable-text"),
            self.id,
        ))
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        self.styled.request_layout(None, inspector_id, window, cx)
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.styled
            .prepaint(None, inspector_id, bounds, state, window, cx);
        window.insert_hitbox(bounds, HitboxBehavior::Normal)
    }

    fn paint(
        &mut self,
        global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        hitbox: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let layout = self.styled.layout().clone();

        // 1. Paint text run backgrounds (e.g. inline code pills).
        let _ = layout.paint_background(window, cx);

        // 2. Paint per-wrapped-line selection highlights beneath glyphs.
        if let Some(search) = &self.search {
            paint_selection_quads(&layout, search.ranges(self.id), |rect, active| {
                search.paint(rect, active, window, cx);
            });
        }
        if let Some(range) = self.selection.selection_for(self.id) {
            paint_selection_quads(&layout, std::iter::once((range, false)), |rect, _| {
                window.paint_quad(fill(rect, self.selection_color));
            });
        }

        // 3. Paint foreground glyphs and decorations.
        let _ = layout.paint_foreground(window, cx);

        // 4. Cursor style: PointingHand over clickable links, IBeam over text.
        let mouse_pos = window.mouse_position();
        let hovering_link_now = !self.link_ranges.is_empty()
            && !self.selection.is_dragging(self.id)
            && hitbox.is_hovered(window)
            && layout
                .index_for_position(mouse_pos)
                .ok()
                .is_some_and(|ix| find_link_range_index(&self.link_ranges, ix).is_some());

        window.set_cursor_style(
            if hovering_link_now {
                CursorStyle::PointingHand
            } else {
                CursorStyle::IBeam
            },
            hitbox,
        );

        let hovering_link_cell = if let Some(global_id) = global_id {
            window.with_element_state::<SelectableTextState, _>(global_id, |state, _| {
                let state = state.unwrap_or_default();
                state.hovering_link.set(hovering_link_now);
                (state.hovering_link.clone(), state)
            })
        } else {
            Rc::new(Cell::new(hovering_link_now))
        };

        let id = self.id;
        let is_dragging_now = self.selection.is_dragging(id);
        let has_links = !self.link_ranges.is_empty();
        let selection = self.selection.clone();
        let on_selection_change = self.on_selection_change.clone();
        let link_ranges = if has_links {
            Some(Rc::new(std::mem::take(&mut self.link_ranges)))
        } else {
            None
        };
        let on_link_click = self.on_link_click.take();

        // 5a. MouseDown: single click (drag / Shift-extend), double click (word), triple click (block).
        {
            let layout = layout.clone();
            let hitbox = hitbox.clone();
            let selection = selection.clone();
            let on_selection_change = on_selection_change.clone();
            window.on_mouse_event(
                move |ev: &MouseDownEvent, phase, window: &mut Window, cx: &mut App| {
                    if phase != DispatchPhase::Bubble
                        || ev.button != MouseButton::Left
                        || !hitbox.is_hovered(window)
                    {
                        return;
                    }

                    let full_text: SharedString = layout.text().into();
                    let raw_idx = closest_index_for_position(&layout, ev.position);
                    let idx = clamp_to_char_boundary(&full_text, raw_idx);

                    let mut started_drag = false;
                    let should_notify = if ev.click_count >= 3 {
                        selection.set_selection(id, full_text.clone(), 0, full_text.len())
                    } else if ev.click_count == 2 {
                        let range = word_range_at(&full_text, idx);
                        selection.set_selection(id, full_text, range.start, range.end)
                    } else if ev.modifiers.shift && selection.active_id() == Some(id) {
                        started_drag = true;
                        selection.extend_from_anchor(id, idx)
                    } else {
                        let had_prev = selection.has_selection();
                        let exact_idx = layout.index_for_position(ev.position).ok();
                        selection.begin_drag_internal(id, full_text, idx, idx, exact_idx);
                        started_drag = true;
                        had_prev
                    };

                    cx.stop_propagation();

                    if should_notify {
                        if let Some(cb) = on_selection_change.as_ref() {
                            cb(window, cx);
                        } else {
                            window.refresh();
                        }
                    } else if started_drag {
                        // Refresh once on drag start so the next frame attaches the active
                        // MouseMove/MouseUp handlers while idle text elements register none.
                        window.refresh();
                    }
                },
            );
        }

        // 5b. MouseMove: attach ONLY while actively dragging this element OR when links exist.
        // Idle plain-text paragraphs, code blocks, and table cells register zero MouseMove listeners.
        if is_dragging_now || has_links {
            let layout = layout.clone();
            let hitbox = hitbox.clone();
            let selection = selection.clone();
            let on_selection_change = on_selection_change.clone();
            let link_ranges = link_ranges.clone();
            window.on_mouse_event(
                move |ev: &MouseMoveEvent, phase, window: &mut Window, cx: &mut App| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }

                    if selection.is_dragging(id) {
                        if ev.pressed_button == Some(MouseButton::Left) {
                            let idx = closest_index_for_position(&layout, ev.position);
                            if selection.update_drag(id, idx) {
                                if let Some(cb) = on_selection_change.as_ref() {
                                    cb(window, cx);
                                } else {
                                    window.refresh();
                                }
                            }
                        } else {
                            // Button released outside window.
                            selection.end_drag();
                        }
                        return;
                    }

                    if let Some(link_ranges) = link_ranges.as_ref() {
                        let now_hovering = hitbox.is_hovered(window)
                            && layout
                                .index_for_position(ev.position)
                                .ok()
                                .is_some_and(|ix| find_link_range_index(link_ranges, ix).is_some());
                        if now_hovering != hovering_link_cell.get() {
                            hovering_link_cell.set(now_hovering);
                            window.refresh();
                        }
                    }
                },
            );
        }

        // 5c. MouseUp: attach ONLY while dragging or when clickable links are present.
        if is_dragging_now || has_links {
            let layout = layout.clone();
            let hitbox = hitbox.clone();
            let selection = selection.clone();
            window.on_mouse_event(
                move |ev: &MouseUpEvent, phase, window: &mut Window, cx: &mut App| {
                    if phase != DispatchPhase::Bubble
                        || ev.button != MouseButton::Left
                        || !selection.is_dragging(id)
                    {
                        return;
                    }

                    let was_plain_click = !selection.has_selection();
                    let down_exact = selection.mouse_down_exact_index(id);
                    selection.end_drag();

                    if was_plain_click && hitbox.is_hovered(window) {
                        if let (Some(handler), Some(ranges), Some(up_idx)) = (
                            on_link_click.as_ref(),
                            link_ranges.as_ref(),
                            layout.index_for_position(ev.position).ok(),
                        ) {
                            if let Some(up_range_ix) = find_link_range_index(ranges, up_idx) {
                                let down_matches = down_exact
                                    .is_none_or(|down_idx| ranges[up_range_ix].contains(&down_idx));
                                if down_matches {
                                    handler(up_range_ix, window, cx);
                                }
                            }
                        }
                    }
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clamp_to_char_boundary_handles_multibyte_utf8() {
        let s = "a🦀中b";
        // 'a': 0..1, '🦀': 1..5, '中': 5..8, 'b': 8..9
        assert_eq!(clamp_to_char_boundary(s, 0), 0);
        assert_eq!(clamp_to_char_boundary(s, 1), 1);
        assert_eq!(clamp_to_char_boundary(s, 2), 1);
        assert_eq!(clamp_to_char_boundary(s, 4), 1);
        assert_eq!(clamp_to_char_boundary(s, 5), 5);
        assert_eq!(clamp_to_char_boundary(s, 6), 5);
        assert_eq!(clamp_to_char_boundary(s, 8), 8);
        assert_eq!(clamp_to_char_boundary(s, 9), 9);
        assert_eq!(clamp_to_char_boundary(s, 999), 9);
    }

    #[test]
    fn word_range_at_ascii_identifiers_and_punctuation() {
        let text = "fn hello_world(arg_1: usize) -> bool";
        assert_eq!(&text[word_range_at(text, 0)], "fn");
        assert_eq!(&text[word_range_at(text, 2)], " ");
        assert_eq!(&text[word_range_at(text, 5)], "hello_world");
        assert_eq!(&text[word_range_at(text, 14)], "(");
        assert_eq!(&text[word_range_at(text, 17)], "arg_1");
        assert_eq!(&text[word_range_at(text, 29)], "->");
        assert_eq!(&text[word_range_at(text, text.len())], "bool");
    }

    #[test]
    fn word_range_at_cjk_and_mixed_text() {
        let text = "hello世界，测试123!";
        assert_eq!(&text[word_range_at(text, 0)], "hello");
        // '世' starts at byte 5, '界' is 8..11
        assert_eq!(&text[word_range_at(text, 5)], "世界");
        // Mid-character byte index inside '世' safely clamps to byte 5
        assert_eq!(&text[word_range_at(text, 6)], "世界");
        // Full-width comma '，' starts at byte 11 (3 bytes)
        assert_eq!(&text[word_range_at(text, 11)], "，");
        // '测试' starts at byte 14
        assert_eq!(&text[word_range_at(text, 14)], "测试");
        assert_eq!(&text[word_range_at(text, 20)], "123");
        assert_eq!(&text[word_range_at(text, text.len())], "!");
    }

    #[test]
    fn word_range_at_empty_string() {
        assert_eq!(word_range_at("", 0), 0..0);
        assert_eq!(word_range_at("", 5), 0..0);
    }

    #[test]
    fn text_selection_lifecycle_and_utf8_safety() {
        let sel = TextSelection::new();
        assert!(!sel.has_selection());
        assert_eq!(sel.selected_text(), None);
        assert!(!sel.clear());

        let sample: SharedString = "Hi 🦀 世界".into();
        // Reverse drag from end to byte 4 (mid-emoji -> clamps to 3)
        sel.begin_drag(42, sample.clone(), sample.len(), 4);
        assert!(sel.is_dragging(42));
        assert!(!sel.is_dragging(99));
        assert!(sel.has_selection());
        assert_eq!(sel.selection_for(42), Some(3..sample.len()));
        assert_eq!(sel.selection_for(99), None);
        assert_eq!(sel.selected_text().as_deref(), Some("🦀 世界"));

        // Updating drag to same clamped offset returns false (no redundant redraw)
        assert!(!sel.update_drag(42, 4));
        // Updating drag to 0 returns true
        assert!(sel.update_drag(42, 0));
        assert_eq!(sel.selected_text().as_deref(), Some("Hi 🦀 世界"));

        sel.end_drag();
        assert!(!sel.is_dragging(42));
        assert!(sel.has_selection());

        // Clear returns true once, then false
        assert!(sel.clear());
        assert!(!sel.has_selection());
        assert!(!sel.clear());
    }
}
