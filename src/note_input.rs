//! Native source editor and single-line field. Printable keystrokes are always
//! delivered via EntityInputHandler, never reconstructed from KeyDownEvent.
mod buffer;
mod viewport;
pub(crate) use buffer::MAX_EDITOR_BYTES;

use buffer::{clean, Buffer, Selection};
use gpui::{
    canvas, div, point, prelude::*, px, App, Bounds, ClipboardItem, Context, CursorStyle,
    DispatchPhase, ElementInputHandler, EntityInputHandler, EventEmitter, FocusHandle, Focusable,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    ScrollEvent, SharedString, TextInputAction, TextInputConfiguration, UTF16Selection, Window,
};
use mdview::theme::Theme;
use std::ops::Range;
use viewport::{Bar, Caret, Viewport};

pub enum InputEvent {
    Changed,
    Submit,
    Escape,
    PasteImage(gpui::Image),
    Rejected(&'static str),
}

/// Source coordinate shared with the preview. The fraction is progress through
/// a single (possibly soft-wrapped) one-based line, not a document percentage.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum ReadingTop {
    Line(usize, f32),
    End,
}

pub(crate) struct Scrolled;
impl EventEmitter<Scrolled> for NoteInput {}

struct Style {
    theme: Theme,
    font: SharedString,
    size: f32,
    multiline: bool,
    line_numbers: bool,
    wrap: bool,
    read_only: bool,
}

#[derive(Clone, Copy)]
enum Drag {
    Selection,
    Scroll(Bar, Pixels),
}

pub struct NoteInput {
    focus: FocusHandle,
    blur: Option<gpui::Subscription>,
    doc: Buffer,
    content_revision: u64,
    style: Style,
    view: Viewport,
    drag: Option<Drag>,
    release_tab: bool,
    native_change: Option<NativeChange>,
}

// Public editing methods can be called without a Window. Flush the native
// invalidation on render if it was not already delivered by an event handler.
enum NativeChange {
    Selection,
    Content,
}

impl EventEmitter<InputEvent> for NoteInput {}
impl Focusable for NoteInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl NoteInput {
    pub fn new(text: String, multiline: bool, cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle().tab_stop(true),
            blur: None,
            doc: Buffer::new(if multiline { text } else { clean(&text, false) }),
            content_revision: 0,
            style: Style {
                theme: Theme::light(),
                font: ".SystemUIFont".into(),
                size: 14.,
                multiline,
                line_numbers: multiline,
                wrap: multiline,
                read_only: false,
            },
            view: Viewport::default(),
            drag: None,
            release_tab: false,
            native_change: None,
        }
    }
    pub fn text(&self) -> &str {
        &self.doc.text
    }
    /// Changes only with the editor text, never with draft bookkeeping or Save.
    pub fn content_revision(&self) -> u64 {
        self.content_revision
    }
    pub fn set_text(&mut self, text: String, cx: &mut Context<Self>) {
        self.content_revision = self.content_revision.wrapping_add(1);
        self.doc = Buffer::new(if self.style.multiline {
            text
        } else {
            clean(&text, false)
        });
        self.view = Viewport::default();
        self.drag = None;
        self.release_tab = false;
        self.native_change = Some(NativeChange::Content);
        cx.notify();
    }
    pub fn set_style(
        &mut self,
        theme: Theme,
        font: SharedString,
        size: f32,
        wrap: bool,
        read_only: bool,
    ) {
        let size = size.clamp(8., 96.);
        let wrap = self.style.multiline && wrap;
        if self.style.font != font || self.style.size != size || self.style.wrap != wrap {
            self.view.restyle(&self.doc);
        }
        if read_only && !self.style.read_only {
            self.doc.unmark();
        }
        self.style = Style {
            theme,
            font,
            size,
            wrap,
            read_only,
            ..self.style
        };
    }
    pub fn set_line_numbers(&mut self, enabled: bool) {
        self.style.line_numbers = self.style.multiline && enabled;
    }
    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        self.doc.select(Selection {
            anchor: 0,
            head: self.text().len(),
        });
        self.selection_changed(Caret::new(self.doc.sel.head), cx);
    }
    pub fn insert(&mut self, text: &str, cx: &mut Context<Self>) {
        self.try_insert(text, cx);
    }
    pub fn try_insert(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        if self.style.read_only {
            return false;
        }
        let text = clean(text, self.style.multiline);
        let changed = self.doc.insert(self.doc.target(None), &text, false);
        self.edited(changed, cx);
        changed
    }
    pub fn contains(&self, pt: Point<Pixels>) -> bool {
        self.view.contains(pt)
    }
    /// Only for a newly created editor: a resumed view has no prior selection.
    pub fn place_initial_caret(&mut self, top: ReadingTop, cx: &mut Context<Self>) {
        match top {
            ReadingTop::Line(line, _) => self.go_to_line(line, cx),
            ReadingTop::End => self.move_to(Caret::new(self.text().len()), false, cx),
        }
    }

    pub fn go_to_line(&mut self, one_based: usize, cx: &mut Context<Self>) {
        let line = one_based
            .saturating_sub(1)
            .min(self.doc.line(self.doc.count() - 1));
        let byte = self.doc.start(self.doc.first(line));
        self.move_to(Caret::new(byte), false, cx);
    }
    pub fn line(&self) -> usize {
        1 + self.doc.line(self.doc.part(self.doc.sel.head))
    }
    pub fn line_count(&self) -> usize {
        self.doc.line(self.doc.count() - 1) + 1
            - usize::from(self.text().ends_with('\n') || self.text().is_empty())
    }
    pub fn reading_top(&self) -> ReadingTop {
        self.view.reading_top(&self.doc)
    }
    pub fn scroll_to_top(&mut self, top: ReadingTop, cx: &mut Context<Self>) {
        self.view.follow(&self.doc, top);
        cx.notify();
    }

    fn edited(&mut self, changed: bool, cx: &mut Context<Self>) {
        if let Some(reason) = self.doc.rejected.take() {
            cx.emit(InputEvent::Rejected(reason));
        }
        self.view.invalidate();
        self.native_change = Some(NativeChange::Content);
        if changed {
            self.content_revision = self.content_revision.wrapping_add(1);
            cx.emit(InputEvent::Changed);
        }
        cx.notify();
    }
    fn selection_changed(&mut self, caret: Caret, cx: &mut Context<Self>) {
        self.view.upstream = caret.upstream;
        self.view.request_reveal();
        self.view.goal = None;
        self.native_change.get_or_insert(NativeChange::Selection);
        cx.notify();
    }
    fn move_to(&mut self, caret: Caret, extend: bool, cx: &mut Context<Self>) {
        let anchor = if extend {
            self.doc.sel.anchor
        } else {
            caret.byte
        };
        self.doc.select(Selection {
            anchor,
            head: caret.byte,
        });
        self.selection_changed(caret, cx);
    }
    fn notify_platform(&mut self, window: &Window) {
        match self.native_change.take() {
            Some(NativeChange::Content) => window.notify_text_input_changed(&self.focus),
            Some(NativeChange::Selection) => window.notify_text_selection_changed(&self.focus),
            None => (),
        }
    }
    fn paste_item(&mut self, item: Option<ClipboardItem>, plain: bool, cx: &mut Context<Self>) {
        if self.style.read_only {
            return;
        }
        use crate::paste::{self, Paste};
        let plain = plain || !self.style.multiline;
        let value = match item {
            Some(item) => paste::clipboard(item, plain),
            None => paste::read_clipboard(cx, plain),
        };
        match value {
            Some(Paste::Text(text)) => self.insert(&text, cx),
            Some(Paste::Image(image)) => cx.emit(InputEvent::PasteImage(image)),
            None => (),
        }
    }
    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let mods = event.keystroke.modifiers;
        let key = event.keystroke.key.to_ascii_lowercase();
        let key = key.as_str();
        let primary = mods.secondary(cx);
        let mac = cx.platform_info().is_mac();
        let word = if mac { mods.alt } else { mods.control };
        // Do not steal AltGr, navigation history or application shortcuts.
        if (mods.alt && (!mac || primary || mods.control)) || (!mac && mods.platform) {
            return;
        }
        let plain = !(mods.alt || mods.control || mods.platform);
        if self.doc.marked.is_some() && !primary {
            // Native IMEs normally consume these keys first. Don't let a
            // residual Escape bubble to the dialog or Enter submit it.
            if plain {
                if let Some(changed) = self.doc.composition_key(key) {
                    self.release_tab = false;
                    self.edited(changed, cx);
                    self.notify_platform(window);
                    cx.stop_propagation();
                }
            }
            return;
        }
        let selection = self.doc.sel.range();
        let head = self.doc.sel.head;
        let writable = !self.style.read_only;
        let released = self.release_tab;
        self.release_tab = false;
        match key {
            "escape" if plain => {
                self.release_tab = true;
                cx.emit(InputEvent::Escape);
            }
            "a" if primary && !mods.shift => self.select_all(cx),
            "c" | "x" if primary && !mods.shift => {
                if !selection.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        self.doc.text[selection].to_owned(),
                    ));
                    if key == "x" && writable {
                        self.insert("", cx);
                    }
                }
            }
            "v" if primary => self.paste_item(None, mods.shift, cx),
            "z" | "y" if primary => {
                if writable && self.doc.undo(mods.shift || key == "y") {
                    self.edited(true, cx);
                }
            }
            "enter" | "return" if plain => {
                if self.style.multiline {
                    if writable {
                        let line = self.doc.line_range(selection.start);
                        let prefix = &self.text()[line.start..selection.start];
                        let indent =
                            &prefix[..prefix.len() - prefix.trim_start_matches([' ', '\t']).len()];
                        self.insert(&format!("\n{indent}"), cx);
                    }
                } else {
                    cx.emit(InputEvent::Submit);
                }
            }
            "tab" if plain => {
                if self.style.multiline && writable && !released {
                    let changed = self.doc.indent(mods.shift);
                    self.edited(changed, cx);
                } else if mods.shift {
                    window.focus_prev(cx);
                } else {
                    window.focus_next(cx);
                }
            }
            "backspace" | "delete" if plain || word || primary => {
                if writable {
                    let forward = key == "delete";
                    let range = if selection.is_empty() {
                        let to = if mac && primary {
                            let edge = if forward { "end" } else { "home" };
                            self.view
                                .navigate(&self.doc, &self.style, window.text_system(), edge)
                                .byte
                        } else {
                            self.doc.adjacent(head, forward, word)
                        };
                        head.min(to)..head.max(to)
                    } else {
                        selection
                    };
                    if !range.is_empty() {
                        let changed = self.doc.insert(range, "", false);
                        self.edited(changed, cx);
                    }
                }
            }
            "left" | "right" if plain || word || primary => {
                let forward = key == "right";
                let target = if mac && primary {
                    self.view.navigate(
                        &self.doc,
                        &self.style,
                        window.text_system(),
                        if forward { "end" } else { "home" },
                    )
                } else if !mods.shift && !selection.is_empty() {
                    Caret::new(if forward {
                        selection.end
                    } else {
                        selection.start
                    })
                } else {
                    Caret::new(self.doc.adjacent(head, forward, word))
                };
                self.move_to(target, mods.shift, cx);
            }
            "home" | "end" | "up" | "down" | "pageup" | "pagedown" if plain || primary => {
                let vertical = !matches!(key, "home" | "end");
                if !self.style.multiline && vertical {
                    return;
                }
                let target = if primary || !self.style.multiline {
                    Caret::new(if matches!(key, "end" | "down" | "pagedown") {
                        self.text().len()
                    } else {
                        0
                    })
                } else {
                    self.view
                        .navigate(&self.doc, &self.style, window.text_system(), key)
                };
                let goal = self.view.goal;
                self.move_to(target, mods.shift, cx);
                if vertical && !primary {
                    self.view.goal = goal;
                }
            }
            _ => return,
        }
        self.notify_platform(window);
        cx.stop_propagation();
    }
    fn mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        window.focus(&self.focus, cx);
        self.release_tab = false;
        if let Some(bar) = self.view.bar(ev.position) {
            let grab = bar.grab(ev.position);
            self.drag = Some(Drag::Scroll(bar, grab));
            self.view
                .drag_bar(bar, ev.position, grab, &self.doc, &self.style, window);
            cx.notify();
            return;
        }
        if !self.style.read_only {
            window.request_virtual_keyboard();
        }
        let Some(caret) = self.view.hit(ev.position, &self.doc) else {
            return;
        };
        if ev.click_count >= 2 || self.view.in_gutter(ev.position) {
            let range = if ev.click_count == 2 && !self.view.in_gutter(ev.position) {
                self.doc.word_at(caret.byte)
            } else {
                self.doc.line_range(caret.byte)
            };
            self.doc.select(Selection {
                anchor: range.start,
                head: range.end,
            });
            self.selection_changed(Caret::new(range.end), cx);
            self.drag = None;
        } else {
            self.drag = Some(Drag::Selection);
            self.move_to(caret, ev.modifiers.shift, cx);
        }
        self.notify_platform(window);
    }
    fn mouse_move(&mut self, ev: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if ev.pressed_button != Some(MouseButton::Left) {
            self.drag = None;
            return;
        }
        match self.drag {
            Some(Drag::Scroll(bar, grab)) => {
                self.view
                    .drag_bar(bar, ev.position, grab, &self.doc, &self.style, window);
                cx.notify();
            }
            Some(Drag::Selection) => {
                let Some(caret) = self.view.hit(ev.position, &self.doc) else {
                    return;
                };
                self.move_to(caret, true, cx);
                let outside = self.view.outside(ev.position);
                if outside != Point::default() {
                    self.view.scroll(point(-outside.x, -outside.y));
                }
                self.notify_platform(window);
            }
            None => return,
        }
        cx.stop_propagation();
    }
    fn mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.drag = None;
    }
    fn scroll(&mut self, ev: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.style.multiline || ev.modifiers.secondary(cx) {
            return;
        }
        let mut delta = ev.delta.pixel_delta(px((self.style.size * 1.55).ceil()));
        if ev.modifiers.shift && delta.x == px(0.) {
            delta = point(delta.y, px(0.));
        }
        self.view.scroll(delta);
        cx.stop_propagation();
        cx.notify();
    }
}

impl EntityInputHandler for NoteInput {
    fn accepts_text_input(&self, _: &mut Window, _: &mut Context<Self>) -> bool {
        !self.style.read_only
    }
    fn text_input_configuration(
        &mut self,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> TextInputConfiguration {
        TextInputConfiguration {
            input_action: if self.style.multiline {
                TextInputAction::Enter
            } else {
                TextInputAction::Done
            },
            ..Default::default()
        }
    }
    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.doc.utf16(self.text().len()))
    }
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.doc.bytes(range);
        *actual = Some(self.doc.units(range.clone()));
        Some(self.text()[range].to_string())
    }
    fn selected_text_range(
        &mut self,
        ignore_disabled_input: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        if self.style.read_only && !ignore_disabled_input {
            return None;
        }
        Some(UTF16Selection {
            range: self.doc.units(self.doc.sel.range()),
            reversed: self.doc.sel.head < self.doc.sel.anchor,
        })
    }
    fn set_selected_text_range(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.doc.select_utf16(range);
        self.selection_changed(Caret::new(self.doc.sel.head), cx);
        self.notify_platform(window);
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.doc.marked.clone().map(|range| self.doc.units(range))
    }
    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.doc.unmark();
        window.notify_text_input_changed(&self.focus);
        cx.notify();
    }
    fn paste(&mut self, item: ClipboardItem, window: &mut Window, cx: &mut Context<Self>) {
        self.paste_item(Some(item), false, cx);
        self.notify_platform(window);
    }
    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.style.read_only {
            return;
        }
        if matches!(text, "\r" | "\n" | "\r\n") {
            if let Some(changed) = self.doc.composition_key("enter") {
                self.edited(changed, cx);
                self.notify_platform(window);
                return;
            }
            if !self.style.multiline {
                cx.emit(InputEvent::Submit);
                return;
            }
        }
        let text = clean(text, self.style.multiline);
        let changed = self.doc.insert(self.doc.target(range), &text, true);
        self.edited(changed, cx);
        self.notify_platform(window);
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selection: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.style.read_only {
            return;
        }
        let changed = self
            .doc
            .preedit(range, text, selection, self.style.multiline);
        self.edited(changed, cx);
        self.notify_platform(window);
    }
    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        self.view
            .ensure_layout(Some(bounds), &self.doc, &self.style, window.text_system());
        self.view.native_bounds(range, &self.doc)
    }
    fn selection_bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        _: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        self.view
            .ensure_layout(Some(bounds), &self.doc, &self.style, window.text_system());
        self.view.native_selection(range, &self.doc)
    }
    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        window: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        self.view
            .ensure_layout(None, &self.doc, &self.style, window.text_system());
        self.view.native_hit(point, &self.doc)
    }
}

impl Render for NoteInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.notify_platform(window);
        if self.blur.is_none() {
            self.blur = Some(cx.on_blur(&self.focus, window, |input, _, cx| {
                input.drag = None;
                // Not all platforms send unmark when focus moves to another
                // GPUI field. Never replace a stale preedit on the next visit.
                if input.doc.marked.is_some() {
                    input.doc.unmark();
                    cx.notify();
                }
            }));
        }
        let entity = cx.entity();
        let focus = self.focus.clone();
        let field = canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                window.handle_input(&focus, ElementInputHandler::new(bounds, entity.clone()), cx);
                entity.update(cx, |input, cx| {
                    input
                        .view
                        .layout(bounds, &input.doc, &input.style, window.text_system());
                    if input.style.multiline && input.view.take_scroll() {
                        cx.emit(Scrolled);
                    }
                    input.view.paint(
                        &input.doc,
                        &input.style,
                        focus.is_focused(window),
                        window,
                        cx,
                    );
                });
                // Keep tracking a drag beyond the canvas (including split pane edges).
                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture && entity.read(cx).drag.is_some() {
                        entity.update(cx, |input, cx| input.mouse_move(ev, window, cx));
                    }
                });
            },
        )
        .size_full();
        div()
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .track_focus(&self.focus)
            .key_context("NoteInput")
            .cursor(CursorStyle::IBeam)
            .on_key_down(cx.listener(Self::key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_scroll(cx.listener(Self::scroll))
            .child(field)
    }
}
