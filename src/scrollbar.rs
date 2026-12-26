//! Minimal Zed-styled custom scrollbars for GPUI 0.3.0 (`ListState` and `ScrollHandle`).
//!
//! Provides three lightweight `Element`s sharing one pure, unit-tested thumb geometry
//! and drag/track-click engine:
//! - [`ListScrollbar`]: vertical scrollbar for GPUI's virtualized [`ListState`]
//! - [`HorizontalScrollbar`]: auto-hiding horizontal scrollbar for [`ScrollHandle`] (code blocks)
//! - [`VerticalScrollbar`]: vertical scrollbar for [`ScrollHandle`] (outline / settings panels)

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    fill, point, px, quad, rgb, rgba, size, transparent_black, AbsoluteLength, App, BorderStyle,
    Bounds, Corners, CursorStyle, DefiniteLength, DispatchPhase, Edges, Element, ElementId,
    GlobalElementId, Hitbox, HitboxBehavior, Hsla, InspectorElementId, LayoutId, Length, List,
    ListPrepaintState, ListState, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, ScrollHandle, Style, Window,
};
use mdview::theme::ChromePalette;

/// Hit-target thickness (width for vertical, height for horizontal) in logical pixels.
pub const SCROLLBAR_TRACK_SIZE: f32 = 10.0;
/// Visual pill thumb thickness in logical pixels (centered inside the track).
pub const SCROLLBAR_THUMB_THICKNESS: f32 = 6.0;
/// End-cap inset along the scrollable axis in logical pixels.
pub const SCROLLBAR_TRACK_PADDING: f32 = 2.0;
/// Minimum visual pill thumb length in logical pixels.
pub const SCROLLBAR_MIN_THUMB_LEN: f32 = 28.0;

/// Color palette for rendering a scrollbar's thumb and optional track.
#[derive(Clone, Copy, Debug)]
pub struct ScrollbarPalette {
    pub thumb: Hsla,
    pub thumb_hover: Hsla,
    pub track: Hsla,
}

impl ScrollbarPalette {
    /// Creates a scrollbar palette from explicit GPUI [`Hsla`] colors.
    #[allow(dead_code)]
    pub const fn new(thumb: Hsla, thumb_hover: Hsla, track: Hsla) -> Self {
        Self {
            thumb,
            thumb_hover,
            track,
        }
    }

    /// Derives a minimal Zed-style scrollbar palette from [`ChromePalette`].
    pub fn from_chrome(chrome: &ChromePalette) -> Self {
        Self {
            thumb: rgb(chrome.scrollbar_thumb.hex()).into(),
            thumb_hover: rgb(chrome.scrollbar_thumb_hover.hex()).into(),
            track: rgba(chrome.scrollbar_track.with_alpha(0x00)).into(),
        }
    }

    /// Returns a copy with a subtle visible track background (useful on hover or gutters).
    #[allow(dead_code)]
    pub fn with_track(mut self, track: Hsla) -> Self {
        self.track = track;
        self
    }
}

/// Computes `(thumb_offset, thumb_len)` along a track of length `track_len`.
///
/// Returns `None` when the content does not overflow (`max_offset <= 1.0`) or when any
/// geometric input is non-positive / non-finite.
pub fn compute_thumb_metrics(
    viewport: f32,
    max_offset: f32,
    scroll_pos: f32,
    track_len: f32,
    min_thumb: f32,
) -> Option<(f32, f32)> {
    if !viewport.is_finite()
        || !max_offset.is_finite()
        || !track_len.is_finite()
        || viewport <= 0.0
        || max_offset <= 1.0
        || track_len <= 0.0
    {
        return None;
    }

    let content_len = viewport + max_offset;
    let proportional = (viewport / content_len) * track_len;
    let min_clamped = if min_thumb.is_finite() {
        min_thumb.clamp(0.0, track_len)
    } else {
        0.0
    };
    let thumb_len = proportional.clamp(min_clamped, track_len);
    let travel = (track_len - thumb_len).max(0.0);

    let clamped_scroll = if scroll_pos.is_finite() {
        scroll_pos.clamp(0.0, max_offset)
    } else {
        0.0
    };
    let ratio = (clamped_scroll / max_offset).clamp(0.0, 1.0);
    let thumb_offset = ratio * travel;

    Some((thumb_offset, thumb_len))
}

/// Inverse of [`compute_thumb_metrics`]: maps a desired `thumb_offset` along the track
/// back to a positive scroll position in `0.0..=max_offset`.
pub fn scroll_pos_for_thumb_offset(
    thumb_offset: f32,
    thumb_len: f32,
    track_len: f32,
    max_offset: f32,
) -> f32 {
    if !max_offset.is_finite() || max_offset <= 0.0 {
        return 0.0;
    }
    let travel = track_len - thumb_len;
    if !travel.is_finite() || travel <= 0.0 || !thumb_offset.is_finite() {
        return 0.0;
    }
    let ratio = (thumb_offset / travel).clamp(0.0, 1.0);
    ratio * max_offset
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Axis {
    Vertical,
    Horizontal,
}

#[derive(Default)]
struct DragInner {
    dragging: bool,
    grab_offset: f32,
    hovered: bool,
}

#[derive(Clone, Default)]
struct ScrollbarElementState {
    inner: Rc<RefCell<DragInner>>,
}

trait ScrollTarget: Clone + 'static {
    fn axis(&self) -> Axis;
    fn viewport_len(&self, fallback_track_bounds: Bounds<Pixels>) -> f32;
    fn max_scroll_offset(&self) -> f32;
    fn scroll_pos(&self) -> f32;
    fn set_scroll_pos(&self, new_pos: f32);
    fn on_drag_start(&self) {}
    fn on_drag_end(&self) {}
}

fn axis_request_layout(axis: Axis, window: &mut Window, cx: &mut App) -> LayoutId {
    let mut style = Style {
        flex_shrink: 0.0,
        ..Style::default()
    };
    let thickness = Length::Definite(DefiniteLength::Absolute(AbsoluteLength::Pixels(px(
        SCROLLBAR_TRACK_SIZE,
    ))));
    let full = Length::Definite(DefiniteLength::Fraction(1.0));
    match axis {
        Axis::Vertical => {
            style.size.width = thickness;
            style.size.height = full;
        }
        Axis::Horizontal => {
            style.size.width = full;
            style.size.height = thickness;
        }
    }
    window.request_layout(style, [], cx)
}

fn axis_prepaint<T: ScrollTarget>(
    target: &T,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) -> Option<Hitbox> {
    if target.max_scroll_offset() <= 1.0 {
        return None;
    }
    Some(window.insert_hitbox(bounds, HitboxBehavior::Normal))
}

fn axis_paint<T: ScrollTarget>(
    global_id: Option<&GlobalElementId>,
    bounds: Bounds<Pixels>,
    hitbox: Option<&Hitbox>,
    target: T,
    palette: ScrollbarPalette,
    window: &mut Window,
) {
    let Some(hitbox) = hitbox else {
        return;
    };

    let axis = target.axis();
    let (track_origin, raw_track_len) = match axis {
        Axis::Vertical => (
            f32::from(bounds.origin.y) + SCROLLBAR_TRACK_PADDING,
            (f32::from(bounds.size.height) - SCROLLBAR_TRACK_PADDING * 2.0).max(0.0),
        ),
        Axis::Horizontal => (
            f32::from(bounds.origin.x) + SCROLLBAR_TRACK_PADDING,
            (f32::from(bounds.size.width) - SCROLLBAR_TRACK_PADDING * 2.0).max(0.0),
        ),
    };

    let viewport = target.viewport_len(bounds);
    let max_offset = target.max_scroll_offset();
    let scroll_pos = target.scroll_pos();

    let Some((thumb_offset, thumb_len)) = compute_thumb_metrics(
        viewport,
        max_offset,
        scroll_pos,
        raw_track_len,
        SCROLLBAR_MIN_THUMB_LEN,
    ) else {
        return;
    };

    let state = if let Some(global_id) = global_id {
        window.with_element_state::<ScrollbarElementState, _>(global_id, |prev, _| {
            let s = prev.unwrap_or_default();
            (s.clone(), s)
        })
    } else {
        ScrollbarElementState::default()
    };

    let is_hovered = hitbox.is_hovered(window);
    let is_dragging = {
        let mut inner = state.inner.borrow_mut();
        inner.hovered = is_hovered;
        inner.dragging
    };

    window.set_cursor_style(CursorStyle::Arrow, hitbox);

    // Optional subtle track fill (invisible if alpha == 0).
    if palette.track.a > 0.0 {
        window.paint_quad(fill(bounds, palette.track));
    }

    // Centered pill thumb with rounded ends.
    let cross_inset = ((SCROLLBAR_TRACK_SIZE - SCROLLBAR_THUMB_THICKNESS) * 0.5).max(0.0);
    let thumb_bounds = match axis {
        Axis::Vertical => Bounds::new(
            point(
                bounds.origin.x + px(cross_inset),
                px(track_origin + thumb_offset),
            ),
            size(px(SCROLLBAR_THUMB_THICKNESS), px(thumb_len)),
        ),
        Axis::Horizontal => Bounds::new(
            point(
                px(track_origin + thumb_offset),
                bounds.origin.y + px(cross_inset),
            ),
            size(px(thumb_len), px(SCROLLBAR_THUMB_THICKNESS)),
        ),
    };

    let thumb_color = if is_hovered || is_dragging {
        palette.thumb_hover
    } else {
        palette.thumb
    };
    let radius = px(SCROLLBAR_THUMB_THICKNESS * 0.5);
    window.paint_quad(quad(
        thumb_bounds,
        Corners::all(radius),
        thumb_color,
        Edges::default(),
        transparent_black(),
        BorderStyle::default(),
    ));

    // MouseDown: thumb drag (preserving grab offset) or track click-to-jump.
    {
        let hitbox = hitbox.clone();
        let state = state.clone();
        let target = target.clone();
        window.on_mouse_event(
            move |ev: &MouseDownEvent, phase, window: &mut Window, cx: &mut App| {
                if phase != DispatchPhase::Bubble
                    || ev.button != MouseButton::Left
                    || !hitbox.is_hovered(window)
                {
                    return;
                }

                let pointer = match axis {
                    Axis::Vertical => f32::from(ev.position.y),
                    Axis::Horizontal => f32::from(ev.position.x),
                };
                let rel = pointer - track_origin;

                target.on_drag_start();

                let mut inner = state.inner.borrow_mut();
                inner.dragging = true;
                if rel >= thumb_offset && rel <= thumb_offset + thumb_len {
                    // Clicked inside the thumb: preserve exact grab point.
                    inner.grab_offset = rel - thumb_offset;
                } else {
                    // Clicked on the track: jump so thumb centers on click and allow continuing drag.
                    let target_thumb_offset =
                        (rel - thumb_len * 0.5).clamp(0.0, (raw_track_len - thumb_len).max(0.0));
                    inner.grab_offset = thumb_len * 0.5;
                    let new_pos = scroll_pos_for_thumb_offset(
                        target_thumb_offset,
                        thumb_len,
                        raw_track_len,
                        target.max_scroll_offset(),
                    );
                    target.set_scroll_pos(new_pos);
                }
                drop(inner);

                cx.stop_propagation();
                window.refresh();
            },
        );
    }

    // MouseMove: update scroll offset while dragging, or refresh on hover enter/leave.
    {
        let hitbox = hitbox.clone();
        let state = state.clone();
        let target = target.clone();
        window.on_mouse_event(
            move |ev: &MouseMoveEvent, phase, window: &mut Window, _cx: &mut App| {
                if phase != DispatchPhase::Bubble {
                    return;
                }

                let (dragging, grab_offset, prev_hovered) = {
                    let inner = state.inner.borrow();
                    (inner.dragging, inner.grab_offset, inner.hovered)
                };

                if dragging {
                    if ev.pressed_button == Some(MouseButton::Left) {
                        let pointer = match axis {
                            Axis::Vertical => f32::from(ev.position.y),
                            Axis::Horizontal => f32::from(ev.position.x),
                        };
                        let cur_max = target.max_scroll_offset();
                        let cur_vp = target.viewport_len(bounds);
                        let cur_thumb_len = compute_thumb_metrics(
                            cur_vp,
                            cur_max,
                            target.scroll_pos(),
                            raw_track_len,
                            SCROLLBAR_MIN_THUMB_LEN,
                        )
                        .map(|(_, len)| len)
                        .unwrap_or(thumb_len);
                        let desired_offset = (pointer - track_origin - grab_offset)
                            .clamp(0.0, (raw_track_len - cur_thumb_len).max(0.0));
                        let new_pos = scroll_pos_for_thumb_offset(
                            desired_offset,
                            cur_thumb_len,
                            raw_track_len,
                            cur_max,
                        );
                        target.set_scroll_pos(new_pos);
                        window.refresh();
                    } else {
                        state.inner.borrow_mut().dragging = false;
                        target.on_drag_end();
                        window.refresh();
                    }
                    return;
                }

                let now_hovered = hitbox.is_hovered(window);
                if now_hovered != prev_hovered {
                    state.inner.borrow_mut().hovered = now_hovered;
                    window.refresh();
                }
            },
        );
    }

    // MouseUp: release drag cleanly.
    {
        let state = state.clone();
        let target = target.clone();
        window.on_mouse_event(
            move |ev: &MouseUpEvent, phase, window: &mut Window, _cx: &mut App| {
                if phase != DispatchPhase::Bubble || ev.button != MouseButton::Left {
                    return;
                }
                let was_dragging = {
                    let mut inner = state.inner.borrow_mut();
                    let prev = inner.dragging;
                    inner.dragging = false;
                    prev
                };
                if was_dragging {
                    target.on_drag_end();
                    window.refresh();
                }
            },
        );
    }
}

// ---------------------------------------------------------------------------
// 1. ListScrollbar (vertical, backed by GPUI ListState)
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct ListTarget(ListState);

impl ScrollTarget for ListTarget {
    fn axis(&self) -> Axis {
        Axis::Vertical
    }

    fn viewport_len(&self, fallback_track_bounds: Bounds<Pixels>) -> f32 {
        let vp = f32::from(self.0.viewport_bounds().size.height);
        if vp > 0.0 {
            vp
        } else {
            f32::from(fallback_track_bounds.size.height)
        }
    }

    fn max_scroll_offset(&self) -> f32 {
        f32::from(self.0.max_offset_for_scrollbar().y)
    }

    fn scroll_pos(&self) -> f32 {
        // `scroll_px_offset_for_scrollbar().y` is negative when scrolled down.
        -f32::from(self.0.scroll_px_offset_for_scrollbar().y)
    }

    fn set_scroll_pos(&self, new_pos: f32) {
        // `set_offset_from_scrollbar` expects negative `y`.
        self.0
            .set_offset_from_scrollbar(point(Pixels::ZERO, px(-new_pos.max(0.0))));
    }

    fn on_drag_start(&self) {
        self.0.scrollbar_drag_started();
    }

    fn on_drag_end(&self) {
        self.0.scrollbar_drag_ended();
    }
}

/// Vertical Zed-styled scrollbar for GPUI's virtualized [`ListState`].
pub struct ListScrollbar {
    id: ElementId,
    list_state: ListState,
    palette: ScrollbarPalette,
}

impl ListScrollbar {
    /// Creates a vertical scrollbar bound to `list_state`.
    pub fn new(id: impl Into<ElementId>, list_state: ListState, palette: ScrollbarPalette) -> Self {
        Self {
            id: id.into(),
            list_state,
            palette,
        }
    }
}

impl Element for ListScrollbar {
    type RequestLayoutState = ();
    type PrepaintState = Option<Hitbox>;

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
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        (axis_request_layout(Axis::Vertical, window, cx), ())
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
        let target = ListTarget(self.list_state.clone());
        axis_prepaint(&target, bounds, window)
    }

    fn paint(
        &mut self,
        global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        _cx: &mut App,
    ) {
        axis_paint(
            global_id,
            bounds,
            prepaint.as_ref(),
            ListTarget(self.list_state.clone()),
            self.palette,
            window,
        );
    }
}

// ---------------------------------------------------------------------------
// 2. HorizontalScrollbar (horizontal, backed by GPUI ScrollHandle)
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct HorizontalHandleTarget(ScrollHandle);

impl ScrollTarget for HorizontalHandleTarget {
    fn axis(&self) -> Axis {
        Axis::Horizontal
    }

    fn viewport_len(&self, fallback_track_bounds: Bounds<Pixels>) -> f32 {
        let vp = f32::from(self.0.bounds().size.width);
        if vp > 0.0 {
            vp
        } else {
            f32::from(fallback_track_bounds.size.width)
        }
    }

    fn max_scroll_offset(&self) -> f32 {
        f32::from(self.0.max_offset().x)
    }

    fn scroll_pos(&self) -> f32 {
        // `offset().x` is negative when scrolled right.
        -f32::from(self.0.offset().x)
    }

    fn set_scroll_pos(&self, new_pos: f32) {
        let current = self.0.offset();
        self.0
            .set_offset(point(px(-new_pos.max(0.0)), current.y));
    }
}

/// Auto-hiding horizontal Zed-styled scrollbar for a [`ScrollHandle`] (e.g. code blocks).
///
/// Paints nothing and inserts no hitbox when `scroll_handle.max_offset().x <= px(1.0)`.
pub struct HorizontalScrollbar {
    id: ElementId,
    scroll_handle: ScrollHandle,
    palette: ScrollbarPalette,
}

impl HorizontalScrollbar {
    /// Creates a horizontal scrollbar bound to `scroll_handle`.
    pub fn new(
        id: impl Into<ElementId>,
        scroll_handle: ScrollHandle,
        palette: ScrollbarPalette,
    ) -> Self {
        Self {
            id: id.into(),
            scroll_handle,
            palette,
        }
    }
}

impl Element for HorizontalScrollbar {
    type RequestLayoutState = ();
    type PrepaintState = Option<Hitbox>;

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
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        (axis_request_layout(Axis::Horizontal, window, cx), ())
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
        let target = HorizontalHandleTarget(self.scroll_handle.clone());
        axis_prepaint(&target, bounds, window)
    }

    fn paint(
        &mut self,
        global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        _cx: &mut App,
    ) {
        axis_paint(
            global_id,
            bounds,
            prepaint.as_ref(),
            HorizontalHandleTarget(self.scroll_handle.clone()),
            self.palette,
            window,
        );
    }
}

// ---------------------------------------------------------------------------
// 3. VerticalScrollbar (vertical, backed by GPUI ScrollHandle)
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct VerticalHandleTarget(ScrollHandle);

impl ScrollTarget for VerticalHandleTarget {
    fn axis(&self) -> Axis {
        Axis::Vertical
    }

    fn viewport_len(&self, fallback_track_bounds: Bounds<Pixels>) -> f32 {
        let vp = f32::from(self.0.bounds().size.height);
        if vp > 0.0 {
            vp
        } else {
            f32::from(fallback_track_bounds.size.height)
        }
    }

    fn max_scroll_offset(&self) -> f32 {
        f32::from(self.0.max_offset().y)
    }

    fn scroll_pos(&self) -> f32 {
        // `offset().y` is negative when scrolled down.
        -f32::from(self.0.offset().y)
    }

    fn set_scroll_pos(&self, new_pos: f32) {
        let current = self.0.offset();
        self.0
            .set_offset(point(current.x, px(-new_pos.max(0.0))));
    }
}

/// Auto-hiding vertical Zed-styled scrollbar for a [`ScrollHandle`] (e.g. Outline / Settings).
pub struct VerticalScrollbar {
    id: ElementId,
    scroll_handle: ScrollHandle,
    palette: ScrollbarPalette,
}

impl VerticalScrollbar {
    /// Creates a vertical scrollbar bound to `scroll_handle`.
    pub fn new(
        id: impl Into<ElementId>,
        scroll_handle: ScrollHandle,
        palette: ScrollbarPalette,
    ) -> Self {
        Self {
            id: id.into(),
            scroll_handle,
            palette,
        }
    }
}

impl Element for VerticalScrollbar {
    type RequestLayoutState = ();
    type PrepaintState = Option<Hitbox>;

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
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        (axis_request_layout(Axis::Vertical, window, cx), ())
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
        let target = VerticalHandleTarget(self.scroll_handle.clone());
        axis_prepaint(&target, bounds, window)
    }

    fn paint(
        &mut self,
        global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        _cx: &mut App,
    ) {
        axis_paint(
            global_id,
            bounds,
            prepaint.as_ref(),
            VerticalHandleTarget(self.scroll_handle.clone()),
            self.palette,
            window,
        );
    }
}

// ---------------------------------------------------------------------------
// 4. HintedList (keeps ListState uniform height hints intact across frame 1 & resize)
// ---------------------------------------------------------------------------

#[derive(Default)]
struct ListHintInner {
    seeded_generation: u64,
    seeded_width: Option<Pixels>,
}

/// Tracks whether GPUI's [`ListState`] has been seeded with estimated off-screen item heights
/// for the current `(layout_generation, viewport_width)`.
///
/// GPUI 0.3.0's `List::prepaint` resets all unmeasured items' `size_hint` back to `None` (`0px`)
/// on the very first frame (`last_layout_bounds == None`) and whenever the viewport width changes.
/// Pairing [`List`] with [`HintedList`] re-seeds estimated heights immediately after `List::prepaint`
/// (before [`ListScrollbar`] paints in the same frame), keeping the scrollbar thumb accurate,
/// fast wheel flings unclamped, and drag-to-bottom smooth across 10,000+ blocks.
#[derive(Clone, Default)]
pub struct ListHintTracker(Rc<RefCell<ListHintInner>>);

impl ListHintTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Forces a re-seed on the next prepaint pass (call after document switch or layout reset).
    pub fn invalidate(&self) {
        let mut inner = self.0.borrow_mut();
        inner.seeded_width = None;
    }

    fn needs_seed(&self, generation: u64, width: Pixels) -> bool {
        let inner = self.0.borrow();
        inner.seeded_generation != generation || inner.seeded_width != Some(width)
    }

    fn mark_seeded(&self, generation: u64, width: Pixels) {
        let mut inner = self.0.borrow_mut();
        inner.seeded_generation = generation;
        inner.seeded_width = Some(width);
    }
}

/// Thin wrapper around GPUI's [`List`] that re-applies uniform height hints to unmeasured
/// off-screen items whenever the document layout generation or viewport width changes.
pub struct HintedList {
    inner: List,
    list_state: ListState,
    tracker: ListHintTracker,
    generation: u64,
    estimated_item_height: Pixels,
}

impl HintedList {
    pub fn new(
        inner: List,
        list_state: ListState,
        tracker: ListHintTracker,
        generation: u64,
        estimated_item_height: Pixels,
    ) -> Self {
        Self {
            inner,
            list_state,
            tracker,
            generation,
            estimated_item_height,
        }
    }
}

impl Element for HintedList {
    type RequestLayoutState = ();
    type PrepaintState = ListPrepaintState;

    fn id(&self) -> Option<ElementId> {
        self.inner.id()
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        self.inner.request_layout(id, inspector_id, window, cx)
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let prepaint = self
            .inner
            .prepaint(id, inspector_id, bounds, request_layout, window, cx);

        if self.list_state.item_count() > 0
            && self.estimated_item_height > Pixels::ZERO
            && self.tracker.needs_seed(self.generation, bounds.size.width)
        {
            let _ = self
                .list_state
                .clone()
                .with_uniform_item_height(self.estimated_item_height);
            self.tracker.mark_seeded(self.generation, bounds.size.width);
        }

        prepaint
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.inner
            .paint(id, inspector_id, bounds, request_layout, prepaint, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_thumb_metrics_hides_when_not_overflowing() {
        assert_eq!(compute_thumb_metrics(500.0, 0.0, 0.0, 500.0, 28.0), None);
        assert_eq!(compute_thumb_metrics(500.0, 1.0, 0.0, 500.0, 28.0), None);
        assert_eq!(compute_thumb_metrics(0.0, 200.0, 0.0, 500.0, 28.0), None);
        assert_eq!(compute_thumb_metrics(500.0, 200.0, 0.0, 0.0, 28.0), None);
        assert_eq!(
            compute_thumb_metrics(f32::NAN, 200.0, 0.0, 500.0, 28.0),
            None
        );
    }

    #[test]
    fn compute_thumb_metrics_proportional_and_clamped() {
        // viewport=500, max_offset=500 -> content=1000 -> thumb is 50% of 400 = 200
        let (off0, len0) = compute_thumb_metrics(500.0, 500.0, 0.0, 400.0, 28.0).unwrap();
        assert!((len0 - 200.0).abs() < 1e-4);
        assert!((off0 - 0.0).abs() < 1e-4);

        let (off_mid, len_mid) = compute_thumb_metrics(500.0, 500.0, 250.0, 400.0, 28.0).unwrap();
        assert!((len_mid - 200.0).abs() < 1e-4);
        assert!((off_mid - 100.0).abs() < 1e-4);

        let (off_end, len_end) = compute_thumb_metrics(500.0, 500.0, 500.0, 400.0, 28.0).unwrap();
        assert!((len_end - 200.0).abs() < 1e-4);
        assert!((off_end - 200.0).abs() < 1e-4);

        // Huge content clamps thumb to min_thumb
        let (off_huge, len_huge) =
            compute_thumb_metrics(500.0, 100_000.0, 50_000.0, 400.0, 28.0).unwrap();
        assert!((len_huge - 28.0).abs() < 1e-4);
        assert!((off_huge - 186.0).abs() < 1e-4);
    }

    #[test]
    fn scroll_pos_for_thumb_offset_roundtrips_cleanly() {
        let viewport = 400.0;
        let max_offset = 1600.0;
        let track_len = 380.0;
        let min_thumb = 28.0;

        for &pos in &[0.0_f32, 123.5, 800.0, 1599.0, 1600.0] {
            let (offset, len) =
                compute_thumb_metrics(viewport, max_offset, pos, track_len, min_thumb).unwrap();
            let recovered = scroll_pos_for_thumb_offset(offset, len, track_len, max_offset);
            assert!(
                (recovered - pos).abs() < 1e-3,
                "expected {pos}, got {recovered}"
            );
        }

        // Out-of-range offsets clamp cleanly
        assert_eq!(scroll_pos_for_thumb_offset(-50.0, 50.0, 300.0, 1000.0), 0.0);
        assert_eq!(
            scroll_pos_for_thumb_offset(999.0, 50.0, 300.0, 1000.0),
            1000.0
        );
    }

    #[test]
    fn list_hint_tracker_tracks_generation_and_width_changes() {
        let tracker = ListHintTracker::new();
        assert!(tracker.needs_seed(1, px(1060.0)));
        tracker.mark_seeded(1, px(1060.0));
        assert!(!tracker.needs_seed(1, px(1060.0)));
        // Resizing width triggers re-seeding
        assert!(tracker.needs_seed(1, px(900.0)));
        // Bumping layout generation triggers re-seeding
        assert!(tracker.needs_seed(2, px(1060.0)));
        // Explicit invalidation triggers re-seeding
        tracker.invalidate();
        assert!(tracker.needs_seed(1, px(1060.0)));
    }
}
