//! Selectable rich-text GPUI element with mouse drag selection, double/triple-click,
//! Shift-click extension, clickable link ranges, and zero idle redraws.

mod document;
mod pointer;

use crate::search_highlights::SearchHighlights;
use document::{Position, Selection};
use mdview::markdown::Document;
use pointer::{PreviewFrame, Target};
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::{Arc, Weak};

use gpui::{
    fill, point, px, size, App, Bounds, Element, ElementId, FocusHandle, GlobalElementId, Hitbox,
    HitboxBehavior, Hsla, InspectorElementId, LayoutId, Pixels, Point, SharedString, StyledText,
    TextLayout, Window,
};

#[derive(Default)]
struct SelectionInner {
    document: Weak<Document>,
    selection: Option<Selection>,
    dragging: bool,
    moved: bool,
    pressed_link: Option<usize>,
    // InlineMathFlow has a separate hit tester and copies rendered math as $LaTeX$.
    // Its private offsets need the exact string it supplied, not flattened spans.
    inline_text: Option<SharedString>,
}

/// The app owns only logical endpoints and a weak reference to its immutable document.
/// `for_preview` additionally supplies a short-lived hit map to this render's elements.
#[derive(Clone, Default)]
pub struct TextSelection {
    inner: Rc<RefCell<SelectionInner>>,
    frame: Option<Rc<PreviewFrame>>,
}

impl TextSelection {
    /// Creates an empty text selection state.
    pub fn new() -> Self {
        Self::default()
    }

    /// Called once per render, not once per list item. Never retain an obsolete
    /// document (the host may be dropping a large previous snapshot on a worker).
    pub fn for_preview(&self, doc: &Arc<Document>, focus: FocusHandle) -> Self {
        self.bind_document(doc);
        Self {
            inner: Rc::clone(&self.inner),
            frame: Some(Rc::new(PreviewFrame::new(focus))),
        }
    }

    fn bind_document(&self, doc: &Arc<Document>) {
        let document = Arc::downgrade(doc);
        let mut inner = self.inner.borrow_mut();
        if !inner.document.ptr_eq(&document) {
            *inner = SelectionInner {
                document,
                ..Default::default()
            };
        }
    }

    pub fn selected_text(&self) -> Option<String> {
        let inner = self.inner.borrow();
        let selection = inner.selection?;
        if let Some(text) = &inner.inline_text {
            let range = selection.range_for(selection.anchor.id, text.len())?;
            return Some(text[range].to_owned());
        }
        selection.copy(inner.document.upgrade()?.as_ref())
    }

    pub fn clear(&self) -> bool {
        let visible = self.has_selection();
        let mut inner = self.inner.borrow_mut();
        inner.selection = None;
        inner.dragging = false;
        inner.pressed_link = None;
        inner.inline_text = None;
        visible
    }

    pub fn has_selection(&self) -> bool {
        self.inner
            .borrow()
            .selection
            .is_some_and(|s| s.anchor != s.head)
    }

    pub fn active_id(&self) -> Option<u64> {
        self.inner.borrow().selection.map(|s| s.anchor.id)
    }

    // InlineMathFlow clips the range against each of its laid-out items. For an
    // intermediate flow the whole run is selected, regardless of math image state.
    pub fn selection_for(&self, id: u64) -> Option<Range<usize>> {
        let inner = self.inner.borrow();
        let len = inner.inline_text.as_ref().map_or(usize::MAX, |s| s.len());
        inner.selection?.range_for(id, len)
    }

    fn move_head(&self, head: Position) -> bool {
        let mut inner = self.inner.borrow_mut();
        let Some(selection) = inner.selection.as_mut() else {
            return false;
        };
        if selection.head == head {
            return false;
        }
        selection.head = head;
        // A drag that happens to return to its start is not a link click.
        inner.pressed_link = None;
        true
    }

    pub fn end_drag(&self) {
        let mut inner = self.inner.borrow_mut();
        inner.dragging = false;
        inner.pressed_link = None;
    }

    // InlineMathFlow drives its own single-element gestures. Keep them independent
    // from the frame-wide StyledText listener to avoid competing drag updates.
    pub fn is_dragging(&self, id: u64) -> bool {
        let inner = self.inner.borrow();
        inner.dragging
            && inner.inline_text.is_some()
            && inner.selection.is_some_and(|s| s.anchor.id == id)
    }

    pub fn begin_drag(&self, id: u64, text: SharedString, anchor: usize, head: usize) {
        self.set_selection(id, text, anchor, head);
        self.inner.borrow_mut().dragging = true;
    }

    pub fn set_selection(&self, id: u64, text: SharedString, anchor: usize, head: usize) {
        let pos = |byte| Position {
            id,
            byte: clamp_to_char_boundary(&text, byte),
        };
        let mut inner = self.inner.borrow_mut();
        inner.selection = Some(Selection {
            anchor: pos(anchor),
            head: pos(head),
        });
        inner.inline_text = Some(text);
        inner.dragging = false;
        inner.pressed_link = None;
    }

    pub fn extend_from_anchor(&self, id: u64, head: usize) -> bool {
        if self.active_id() != Some(id) || self.inner.borrow().inline_text.is_none() {
            return false;
        }
        self.inner.borrow_mut().dragging = true;
        self.update_drag(id, head)
    }

    pub fn update_drag(&self, id: u64, head: usize) -> bool {
        if !self.is_dragging(id) {
            return false;
        }
        let byte = clamp_to_char_boundary(self.inner.borrow().inline_text.as_ref().unwrap(), head);
        self.move_head(Position { id, byte })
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
        if position.y >= line_bottom {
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
        _global_id: Option<&GlobalElementId>,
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
        let selected = self.selection.inner.borrow().selection;
        if let Some(range) = selected.and_then(|s| s.range_for(self.id, layout.len())) {
            paint_selection_quads(&layout, std::iter::once((range, false)), |rect, _| {
                window.paint_quad(fill(rect, self.selection_color));
            });
        }

        // 3. Paint foreground glyphs and decorations.
        let _ = layout.paint_foreground(window, cx);

        // Register only painted, unclipped text. The frame listener outlives an
        // individual list item even when the drag anchor scrolls out of view.
        let visible = hitbox.bounds.intersect(&hitbox.content_mask.bounds);
        if !visible.is_empty() {
            let target = Target {
                id: self.id,
                layout,
                visible,
                hitbox: hitbox.clone(),
                links: std::mem::take(&mut self.link_ranges),
                on_click: self.on_link_click.take(),
            };
            self.selection
                .register(target, self.on_selection_change.take(), window);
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
