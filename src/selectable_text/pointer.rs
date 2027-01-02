//! One set of GPUI listeners per preview render, not one active drag handler per
//! list item. Only this frame's on-screen layouts participate in hit testing.

use super::{
    closest_index_for_position, find_link_range_index, word_range_at, LinkClickHandler, Position,
    Selection, SelectionChangeHandler, TextSelection,
};
use crate::inline_math::FlowLayout;
use crate::render::selectable_block_index;
use gpui::{
    px, App, Bounds, CursorStyle, DispatchPhase, FocusHandle, Hitbox, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, TextLayout, Window,
};
use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

/// Both kinds of painted layout report offsets in the document's formatted text.
pub(crate) enum Layout {
    Text(TextLayout),
    Flow(Rc<FlowLayout>),
}

impl Layout {
    fn len(&self) -> usize {
        match self {
            Self::Text(text) => text.len(),
            Self::Flow(flow) => flow.len(),
        }
    }

    fn closest_byte(&self, point: Point<Pixels>) -> usize {
        match self {
            Self::Text(text) => closest_index_for_position(text, point).min(text.len()),
            Self::Flow(flow) => flow.closest_byte(point),
        }
    }

    fn word_range(&self, point: Point<Pixels>, byte: usize) -> Range<usize> {
        match self {
            Self::Text(text) => word_range_at(&text.text(), byte),
            Self::Flow(flow) => flow.word_range(point, byte),
        }
    }

    // Link activation requires an exact hit, unlike a drag in the margins.
    fn link_byte(&self, point: Point<Pixels>) -> Option<usize> {
        match self {
            Self::Text(text) => text.index_for_position(point).ok(),
            Self::Flow(flow) => flow.link_byte(point),
        }
    }
}

pub(crate) struct Target {
    id: u64,
    layout: Layout,
    visible: Bounds<Pixels>,
    hitbox: Hitbox,
    links: Vec<Range<usize>>,
    on_click: Option<LinkClickHandler>,
}

impl Target {
    pub(crate) fn new(
        id: u64,
        layout: Layout,
        hitbox: &Hitbox,
        links: Vec<Range<usize>>,
        on_click: Option<LinkClickHandler>,
    ) -> Self {
        Self {
            id,
            layout,
            visible: hitbox.bounds.intersect(&hitbox.content_mask.bounds),
            hitbox: hitbox.clone(),
            links,
            on_click,
        }
    }

    fn position(&self, mut point: Point<Pixels>) -> Position {
        // A code chunk can be much taller/wider than its scroll viewport. Don't
        // select hidden lines just because the pointer moved onto adjacent chrome.
        let mask = self.hitbox.content_mask.bounds;
        point.x = point.x.clamp(mask.left(), mask.right());
        point.y = point
            .y
            .clamp(mask.top(), (mask.bottom() - px(0.01)).max(mask.top()));
        Position {
            id: self.id,
            byte: self.layout.closest_byte(point),
        }
    }

    fn link_at(&self, window: &Window) -> Option<usize> {
        if self.links.is_empty() || !self.hitbox.is_hovered(window) {
            return None;
        }
        let byte = self.layout.link_byte(window.mouse_position())?;
        find_link_range_index(&self.links, byte)
    }
}

pub(super) struct PreviewFrame {
    focus: FocusHandle,
    targets: RefCell<Vec<Target>>,
    links: RefCell<Vec<usize>>,
    hovered_link: Cell<Option<u64>>,
}

impl PreviewFrame {
    pub fn new(focus: FocusHandle) -> Self {
        Self {
            focus,
            targets: RefCell::default(),
            links: RefCell::default(),
            hovered_link: Cell::default(),
        }
    }

    fn update_cursor(&self, window: &mut Window) {
        let targets = self.targets.borrow();
        let hovered = self.links.borrow().iter().find_map(|&i| {
            let target = &targets[i];
            target.link_at(window).map(|_| target.id)
        });
        if self.hovered_link.replace(hovered) != hovered {
            window.refresh();
        }
    }

    fn nearest(&self, point: Point<Pixels>) -> Option<Position> {
        let targets = self.targets.borrow();
        // Prefer the actual hit (including a shared edge between code chunks)
        // before projecting whitespace onto the nearest row.
        if let Some(hit) = targets.iter().rev().find(|t| t.visible.contains(&point)) {
            return Some(hit.position(point));
        }
        // Vertical distance takes priority in the margins: moving to the right
        // of a short line should select that line's end, not the next paragraph.
        let nearest = targets.iter().min_by_key(|t| distance(t.visible, point))?;
        let block = selectable_block_index(nearest.id);
        // A row can have one wrapped cell and several short ones. Over the blank
        // area under a short cell, stay in its column instead of jumping sideways.
        let target = targets
            .iter()
            .filter(|t| {
                selectable_block_index(t.id) == block && t.visible.top() == nearest.visible.top()
            })
            .min_by_key(|t| distance(t.visible, point).1)?;
        Some(target.position(point))
    }
}

fn edge_speed(bounds: Bounds<Pixels>, y: Pixels) -> Option<Pixels> {
    if bounds.size.height < px(48.) {
        return None;
    }
    let distance = if y < bounds.top() + px(20.) {
        y - bounds.top() - px(20.)
    } else if y > bounds.bottom() - px(20.) {
        y - bounds.bottom() + px(20.)
    } else {
        return None;
    };
    Some((distance * 0.45).clamp(px(-24.), px(24.)))
}

fn distance(bounds: Bounds<Pixels>, point: Point<Pixels>) -> (Pixels, Pixels) {
    let dy = (bounds.top() - point.y).max(point.y - bounds.bottom());
    let dx = (bounds.left() - point.x).max(point.x - bounds.right());
    (dy.max(Pixels::ZERO), dx.max(Pixels::ZERO))
}

fn notify(callback: &Option<SelectionChangeHandler>, window: &mut Window, cx: &mut App) {
    if let Some(callback) = callback {
        callback(window, cx);
    } else {
        window.refresh();
    }
}

impl TextSelection {
    /// Called after the latest visible rows have registered their hit boxes.
    /// Never start scrolling for a click or after release. A held pointer at
    /// the edge can advance even without mouse moves.
    pub fn edge_scroll(&self, window: &Window, list: &gpui::ListState) -> Option<Pixels> {
        let frame = self.frame.as_ref()?;
        if !self.dragging_preview() || !window.is_window_active() {
            return None;
        }
        let point = window.mouse_position();
        let bounds = list.viewport_bounds();
        let delta = edge_speed(bounds, point.y)?;
        let top = list.logical_scroll_top();
        if delta < px(0.) && top.item_ix == 0 && top.offset_in_item <= px(0.)
            || delta > px(0.) && list.is_scrolled_to_end() == Some(true)
            || list.max_offset_for_scrollbar().y <= px(0.)
        {
            return None;
        }
        if let Some(head) = frame.nearest(point) {
            self.move_head(head);
        }
        Some(delta)
    }

    pub fn dragging_preview(&self) -> bool {
        let inner = self.inner.borrow();
        inner.dragging && inner.moved
    }

    pub(super) fn press(
        &self,
        range: Selection,
        shift: bool,
        dragging: bool,
        link: Option<(usize, Point<Pixels>)>,
    ) {
        let mut inner = self.inner.borrow_mut();
        let mut next = range;
        if shift && dragging {
            if let Some(previous) = inner.selection {
                next.anchor = previous.anchor;
            }
        }
        inner.selection = Some(next);
        inner.dragging = dragging;
        inner.moved = false;
        inner.pressed_link = if dragging && !shift { link } else { None };
    }

    /// A wide formula has only two caret stops. A drag can therefore travel
    /// a long way without ever changing the selection head. Allow a little
    /// click jitter, but never re-arm a link after leaving the click radius.
    fn track_link(&self, point: Point<Pixels>) -> Option<usize> {
        let mut inner = self.inner.borrow_mut();
        let (link, start) = inner.pressed_link?;
        let delta = point - start;
        if f32::from(delta.x).abs().max(f32::from(delta.y).abs()) > 3.0 {
            inner.pressed_link = None;
            return None;
        }
        Some(link)
    }

    pub(crate) fn register(
        &self,
        target: Target,
        callback: Option<SelectionChangeHandler>,
        window: &mut Window,
    ) {
        let Some(frame) = self.frame.as_ref() else {
            // A detached paint (without a preview document) has no hit map.
            return;
        };
        // Retain only painted, visible targets for this frame. A drag anchor
        // itself need not be visible, or even laid out, in the next frame.
        if target.visible.is_empty() {
            return;
        }
        let mut targets = frame.targets.borrow_mut();
        if targets.is_empty() {
            self.listen(frame, callback, window);
        }
        if !target.links.is_empty() {
            frame.links.borrow_mut().push(targets.len());
        }
        let cursor = if !self.inner.borrow().dragging && target.link_at(window).is_some() {
            frame.hovered_link.set(Some(target.id));
            CursorStyle::PointingHand
        } else {
            CursorStyle::IBeam
        };
        window.set_cursor_style(cursor, &target.hitbox);
        targets.push(target);
    }

    fn listen(
        &self,
        frame: &Rc<PreviewFrame>,
        callback: Option<SelectionChangeHandler>,
        window: &mut Window,
    ) {
        {
            let selection = self.clone();
            let frame = Rc::clone(frame);
            let callback = callback.clone();
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble || event.button != MouseButton::Left {
                    return;
                }
                let targets = frame.targets.borrow();
                let Some(target) = targets.iter().rev().find(|t| t.hitbox.is_hovered(window))
                else {
                    return;
                };
                let hit = target.position(event.position);
                let bytes = match event.click_count {
                    3.. => 0..target.layout.len(),
                    2 => target.layout.word_range(event.position, hit.byte),
                    _ => hit.byte..hit.byte,
                };
                let range = Selection {
                    anchor: Position {
                        byte: bytes.start,
                        ..hit
                    },
                    head: Position {
                        byte: bytes.end,
                        ..hit
                    },
                };
                selection.press(
                    range,
                    event.modifiers.shift,
                    event.click_count < 2,
                    target.link_at(window).map(|link| (link, event.position)),
                );
                // The canvas bubble handler clears selections on whitespace; it
                // won't run here. Explicitly return Ctrl+C to preview in split mode.
                cx.stop_propagation();
                frame.focus.focus(window, cx);
                notify(&callback, window, cx);
            });
        }
        {
            let selection = self.clone();
            let frame = Rc::clone(frame);
            let callback = callback.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                if !selection.inner.borrow().dragging {
                    frame.update_cursor(window);
                    return;
                }
                if event.pressed_button != Some(MouseButton::Left) {
                    selection.end_drag();
                    frame.update_cursor(window);
                } else {
                    selection.inner.borrow_mut().moved = true;
                    let _ = selection.track_link(event.position);
                    if let Some(p) = frame.nearest(event.position) {
                        selection.move_head(p);
                    }
                    // Entering an edge band may not change a text endpoint.
                    notify(&callback, window, cx);
                }
            });
        }
        let selection = self.clone();
        let frame = Rc::clone(frame);
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
            if phase != DispatchPhase::Capture
                || event.button != MouseButton::Left
                || !selection.inner.borrow().dragging
            {
                return;
            }
            // A fast press/release may arrive without an intervening move event.
            let changed = frame
                .nearest(event.position)
                .is_some_and(|p| selection.move_head(p));
            let link = selection.track_link(event.position);
            selection.end_drag();
            if changed {
                notify(&callback, window, cx);
            }
            frame.update_cursor(window);
            if let (Some(link), Some(id)) = (link, selection.active_id()) {
                let targets = frame.targets.borrow();
                if let Some(target) = targets.iter().find(|t| t.id == id) {
                    if target.link_at(window) == Some(link) {
                        if let Some(click) = &target.on_click {
                            click(link, window, cx);
                        }
                    }
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::selectable_text_id;
    use gpui::{point, size};
    use mdview::markdown::parse;
    use std::sync::Arc;

    #[test]
    fn document_selection_survives_repaints_but_not_replacement() {
        let doc = Arc::new(parse("# title\n\nbody **中**"));
        let selection = TextSelection::new();
        selection.bind_document(&doc);
        let anchor = Position {
            id: selectable_text_id(1, 0),
            byte: "body 中".len(),
        };
        let head = Position {
            id: selectable_text_id(0, 0),
            byte: 2,
        };
        selection.press(
            Selection {
                anchor,
                head: anchor,
            },
            false,
            true,
            Some((0, Point::default())),
        );
        assert!(selection.move_head(head));
        assert!(!selection.move_head(head));
        assert!(selection.inner.borrow().pressed_link.is_none());
        selection.end_drag();
        selection.bind_document(&doc);
        assert_eq!(selection.selected_text().as_deref(), Some("tle\n\nbody 中"));
        let second = Position { byte: 0, ..head };
        selection.press(
            Selection {
                anchor: second,
                head: second,
            },
            true,
            true,
            Some((0, Point::default())),
        );
        assert_eq!(
            selection.selected_text().as_deref(),
            Some("title\n\nbody 中")
        );
        assert!(selection.inner.borrow().pressed_link.is_none());
        assert_eq!(Arc::strong_count(&doc), 1);
        selection.bind_document(&Arc::new(parse("other")));
        assert_eq!(selection.selected_text(), None);
        assert!(!selection.inner.borrow().dragging);
    }

    #[test]
    fn reverse_and_shift_extension_share_formatted_math_endpoints() {
        let doc = Arc::new(parse("Top\n\nSee $x^2$ now\n\nBottom"));
        let selection = TextSelection::new();
        selection.bind_document(&doc);
        let at = |block, byte| Position {
            id: selectable_text_id(block, 0),
            byte,
        };
        let start = at(1, "See ".len());
        let end = at(1, "See x²".len());
        let click = |anchor, shift| {
            selection.press(
                Selection {
                    anchor,
                    head: anchor,
                },
                shift,
                true,
                None,
            );
        };
        click(end, false);
        assert!(selection.move_head(at(0, 1)));
        assert_eq!(
            selection.selected_text().as_deref(),
            Some("op\n\nSee $x^2$")
        );
        selection.end_drag();
        click(at(2, 3), true);
        assert_eq!(selection.selected_text().as_deref(), Some(" now\n\nBot"));
        selection.end_drag();
        click(at(0, 1), false);
        click(end, true);
        assert_eq!(
            selection.selected_text().as_deref(),
            Some("op\n\nSee $x^2$")
        );
        click(start, false);
        assert!(selection.move_head(at(2, 3)));
        assert_eq!(
            selection.selected_text().as_deref(),
            Some("$x^2$ now\n\nBot")
        );
        selection.press(
            Selection {
                anchor: start,
                head: end,
            },
            false,
            false,
            Some((1, Point::default())),
        );
        assert_eq!(selection.selected_text().as_deref(), Some("$x^2$"));
        assert!(!selection.inner.borrow().dragging);
        assert!(selection.inner.borrow().pressed_link.is_none());
    }

    #[test]
    fn link_drag_within_one_formula_half_is_not_a_click() {
        let selection = TextSelection::new();
        let anchor = Position { id: 0, byte: 2 };
        let start = point(px(40.), px(20.));
        selection.press(
            Selection {
                anchor,
                head: anchor,
            },
            false,
            true,
            Some((3, start)),
        );
        assert_eq!(selection.track_link(point(px(41.), px(20.))), Some(3));
        assert_eq!(selection.track_link(point(px(51.), px(20.))), None);
        assert_eq!(selection.track_link(start), None);
        assert!(!selection.has_selection());
    }

    #[test]
    fn returning_to_pressed_link_after_drag_does_not_reactivate_it() {
        let selection = TextSelection::new();
        let anchor = Position { id: 0, byte: 2 };
        selection.press(
            Selection {
                anchor,
                head: anchor,
            },
            false,
            true,
            Some((3, Point::default())),
        );
        assert_eq!(selection.track_link(Point::default()), Some(3));
        assert!(!selection.move_head(anchor));
        assert_eq!(selection.track_link(Point::default()), Some(3));
        selection.move_head(Position {
            id: selectable_text_id(1, 0),
            byte: 0,
        });
        selection.move_head(anchor);
        assert!(!selection.has_selection());
        assert!(selection.inner.borrow().pressed_link.is_none());
    }

    #[test]
    fn auto_scroll_is_bounded_and_stops_away_from_edges() {
        let bounds = Bounds::new(
            gpui::point(px(30.), px(50.)),
            gpui::size(px(400.), px(200.)),
        );
        assert_eq!(edge_speed(bounds, px(110.)), None);
        assert_eq!(edge_speed(bounds, px(50.)), Some(px(-9.)));
        assert_eq!(edge_speed(bounds, px(250.)), Some(px(9.)));
        assert_eq!(edge_speed(bounds, px(1000.)), Some(px(24.)));
        assert_eq!(edge_speed(Bounds::default(), px(0.)), None);
    }

    #[test]
    fn gaps_prioritize_line_then_column() {
        let rect = |x, y| Bounds::new(point(px(x), px(y)), size(px(40.), px(20.)));
        let mouse = point(px(97.), px(23.));
        assert!(distance(rect(0., 0.), mouse) < distance(rect(60., 30.), mouse));
        assert!(distance(rect(60., 0.), mouse) < distance(rect(0., 0.), mouse));
    }
}
