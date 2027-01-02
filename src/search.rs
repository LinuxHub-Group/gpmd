//! Literal search over the same UTF-8 text and element IDs as the virtualized reader.
use super::*;
use crate::render::{selectable_text_id, table_column_count, TABLE_SCROLL_KEY_BASE};
use crate::search_highlights::{Hit, SearchHighlights, MAX_HITS};
use gpui::{
    ElementInputHandler, EntityInputHandler, ShapedLine, TextAlign, TextRun, UTF16Selection,
};
use std::borrow::Cow;
use std::cell::Cell;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use unicode_segmentation::UnicodeSegmentation;

const MAX_QUERY_BYTES: usize = 4096;

#[derive(Default)]
struct Sources {
    math: bool,
    mermaid: bool,
    overrides: HashSet<usize>,
}

// KMP over lowercase scalars. The ring records *original* byte boundaries even if a
// lowercase mapping changes length (e.g. Kelvin sign) or expands to several scalars.
struct Matcher<'a> {
    needle: Vec<char>,
    prefix: Vec<usize>,
    starts: Vec<usize>,
    hits: Vec<Hit>,
    cancelled: &'a AtomicBool,
}

impl<'a> Matcher<'a> {
    fn new(query: &str, cancelled: &'a AtomicBool) -> Self {
        let needle: Vec<_> = query.chars().flat_map(char::to_lowercase).collect();
        let mut prefix = vec![0; needle.len()];
        for i in 1..needle.len() {
            let mut n = prefix[i - 1];
            while n > 0 && needle[n] != needle[i] {
                n = prefix[n - 1];
            }
            prefix[i] = n + usize::from(needle[n] == needle[i]);
        }
        Self {
            starts: vec![0; needle.len()],
            needle,
            prefix,
            hits: vec![],
            cancelled,
        }
    }

    fn text(&mut self, id: u64, text: &str) -> bool {
        self.chunks(id, std::iter::once(Cow::Borrowed(text)))
    }

    // Keep KMP state across formatting boundaries instead of concatenating every
    // styled paragraph and table cell into a temporary String on every query.
    fn chunks<'s>(&mut self, id: u64, chunks: impl Iterator<Item = Cow<'s, str>>) -> bool {
        let mut n = 0;
        let mut cursor = 0;
        let mut base = 0;
        for chunk in chunks {
            for (local, c) in chunk.char_indices() {
                let index = base + local;
                if index % 4096 < 4 && self.cancelled.load(Ordering::Relaxed) {
                    return false;
                }
                for ch in c.to_lowercase() {
                    self.starts[cursor] = index;
                    cursor += 1;
                    if cursor == self.needle.len() {
                        cursor = 0;
                    }
                    while n > 0 && ch != self.needle[n] {
                        n = self.prefix[n - 1];
                    }
                    n += usize::from(self.needle[n] == ch);
                    if n == self.needle.len() {
                        self.hits.push(Hit {
                            id,
                            start: self.starts[cursor] as u32,
                            end: (index + c.len_utf8()) as u32,
                        });
                        if self.hits.len() > MAX_HITS {
                            return false;
                        }
                        n = 0;
                        break;
                    }
                }
            }
            base += chunk.len();
        }
        true
    }

    fn spans(&mut self, id: u64, spans: &[markdown::TextSpan]) -> bool {
        self.chunks(
            id,
            spans.iter().map(|span| {
                if span.math {
                    Cow::Owned(markdown::format_inline_math(&span.text))
                } else {
                    Cow::Borrowed(span.text.as_ref())
                }
            }),
        )
    }

    fn scan(mut self, doc: &Document, sources: &Sources) -> Vec<Hit> {
        if self.needle.is_empty() {
            return vec![];
        }
        for (ix, block) in doc.blocks.iter().enumerate() {
            if self.cancelled.load(Ordering::Relaxed) {
                break;
            }
            let id = selectable_text_id(ix, 0);
            let more = match block {
                Block::Paragraph { spans }
                | Block::Heading { spans, .. }
                | Block::BlockQuote { spans, .. }
                | Block::ListItem { spans, .. } => self.spans(id, spans),
                Block::CodeBlock(data) => self.text(id, &data.code),
                Block::Table(table) => {
                    let width = table_column_count(table);
                    std::iter::once(&table.headers)
                        .chain(table.rows.iter())
                        .enumerate()
                        .all(|(row, cells)| {
                            cells.iter().enumerate().all(|(col, spans)| {
                                self.spans(
                                    selectable_text_id(ix, (row * width + col) as u32),
                                    spans,
                                )
                            })
                        })
                }
                Block::Math { source } if sources.math || sources.overrides.contains(&ix) => {
                    self.text(id, source)
                }
                Block::Mermaid { source } if sources.mermaid || sources.overrides.contains(&ix) => {
                    self.text(id, source)
                }
                _ => true,
            };
            if !more {
                break;
            }
        }
        self.hits
    }
}

struct Worker {
    cancelled: Arc<AtomicBool>,
    _task: Task<()>,
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

type InputLayout = Rc<RefCell<Option<(ShapedLine, Point<Pixels>)>>>;

#[derive(Default)]
pub(super) struct SearchState {
    pub(super) open: bool,
    pub(super) editing: bool,
    query: Query,
    layout: InputLayout,
    worker: Option<Worker>,
    hits: Arc<Vec<Hit>>,
    active: usize,
    reveal: Rc<Cell<bool>>,
}

impl SearchState {
    fn count(&self) -> usize {
        self.hits.len().min(MAX_HITS)
    }
    fn step(&mut self, backwards: bool) {
        let count = self.count();
        if count != 0 {
            self.active = (self.active + if backwards { count - 1 } else { 1 }) % count;
        }
    }
    pub(super) fn highlights(
        &self,
        mode: ThemeMode,
        app: WeakEntity<MdViewApp>,
    ) -> Option<SearchHighlights> {
        if self.hits.is_empty() {
            return None;
        }
        let highlights = SearchHighlights::new(Arc::clone(&self.hits), self.active, mode);
        if !self.reveal.get() {
            return Some(highlights);
        }
        let reveal = Rc::clone(&self.reveal);
        Some(highlights.on_reveal(move |rect, cx| {
            // A wrapped match may paint several quads. Reveal only the first, once per navigation.
            if !reveal.replace(false) {
                return;
            }
            let app = app.clone();
            let reveal = Rc::clone(&reveal);
            cx.defer(move |cx| {
                let _ = app.update(cx, |view, cx| {
                    if Rc::ptr_eq(&view.search.reveal, &reveal) {
                        view.reveal_search_rect(rect, cx);
                    }
                });
            });
        }))
    }
}

#[derive(Default, Clone)]
struct Query {
    text: String,
    anchor: usize,
    cursor: usize,
    marked: Option<Preedit>,
}

#[derive(Clone)]
struct Preedit {
    range: Range<usize>,
    removed: String,
    anchor: usize,
    cursor: usize,
}

enum QueryUnit {
    Grapheme,
    Word,
    Line,
}

// Like NoteInput, round an offset inside a surrogate pair up.
fn utf8_index(text: &str, units: usize) -> usize {
    let mut n = 0;
    for (i, c) in text.char_indices() {
        if n >= units {
            return i;
        }
        n += c.len_utf16();
    }
    text.len()
}
impl Query {
    fn selection(&self) -> Range<usize> {
        self.anchor.min(self.cursor)..self.anchor.max(self.cursor)
    }
    fn select_all(&mut self) {
        self.anchor = 0;
        self.cursor = self.text.len();
        self.marked = None;
    }
    fn utf16(&self, r: Range<usize>) -> Range<usize> {
        self.text[..r.start].encode_utf16().count()..self.text[..r.end].encode_utf16().count()
    }
    fn bytes(&self, r: Range<usize>) -> Range<usize> {
        utf8_index(&self.text, r.start)..utf8_index(&self.text, r.end.max(r.start))
    }
    fn marked_range(&self) -> Option<Range<usize>> {
        self.marked.as_ref().map(|mark| mark.range.clone())
    }
    fn select_utf16(&mut self, range: Range<usize>) {
        self.anchor = utf8_index(&self.text, range.start);
        self.cursor = utf8_index(&self.text, range.end);
        self.reconcile_preedit();
    }
    // Moving the caret inside an active composition is not a commit. Use
    // the same boundary check for clicks, Shift-clicks and native selection.
    fn reconcile_preedit(&mut self) {
        let sel = self.selection();
        if self
            .marked
            .as_ref()
            .is_some_and(|mark| sel.start < mark.range.start || sel.end > mark.range.end)
        {
            self.marked = None;
        }
    }
    fn cancel_preedit(&mut self) -> bool {
        let Some(mark) = self.marked.take() else {
            return false;
        };
        self.anchor = mark.anchor;
        self.cursor = mark.cursor;
        let changed = self.text[mark.range.clone()] != mark.removed;
        self.text.replace_range(mark.range, &mark.removed);
        changed
    }
    // Report text changes separately: moving the IME caret or confirming the
    // displayed preedit must not restart the search and jump to the first hit.
    fn replace(
        &mut self,
        range: Option<Range<usize>>,
        raw: &str,
        mark: bool,
        selected: Option<Range<usize>>,
    ) -> bool {
        let r = range
            .map(|r| self.bytes(r))
            .or_else(|| self.marked_range())
            .unwrap_or_else(|| self.selection());
        let updating = self.marked_range().as_ref() == Some(&r);
        if raw.is_empty() {
            // Linux also cancels via an empty commit over the entire mark.
            if updating {
                return self.cancel_preedit();
            }
            if mark {
                return false;
            }
        }
        let available = MAX_QUERY_BYTES - (self.text.len() - r.len());
        // Even if every CRLF shrinks to one space, one more scalar suffices
        // to tell whether truncating here would split a grapheme.
        let raw = &raw[..raw.floor_char_boundary(2 * available + 4)];
        let mut text = raw.replace("\r\n", " ").replace(['\n', '\r', '\t'], " ");
        if text.len() > available {
            let end = text
                .grapheme_indices(true)
                .find(|(i, g)| i + g.len() > available)
                .unwrap()
                .0;
            if end == 0 {
                return false;
            }
            text.truncate(end);
        }
        if text.chars().any(char::is_control) {
            return false;
        }
        let start = r.start;
        let end = start + text.len();
        if !mark || !updating {
            self.marked = None;
        }
        if mark {
            let preedit = self.marked.get_or_insert_with(|| Preedit {
                range: start..end,
                removed: self.text[r.clone()].to_owned(),
                anchor: self.anchor,
                cursor: self.cursor,
            });
            preedit.range.end = end;
        }
        let changed = self.text[r.clone()] != text;
        self.text.replace_range(r, &text);
        self.anchor = end;
        self.cursor = end;
        if let Some(sel) = selected.filter(|_| mark) {
            // Unlike the replacement range, this is relative to the incoming
            // UTF-16 string, before CRLF normalization and truncation.
            let offset = |units| {
                let i = utf8_index(raw, units);
                start + (i - raw[..i].matches("\r\n").count()).min(text.len())
            };
            self.anchor = offset(sel.start);
            self.cursor = offset(sel.end);
        }
        changed
    }
    fn move_to(&mut self, position: usize, extend: bool) {
        self.cursor = position;
        if !extend {
            self.anchor = position;
        }
        self.reconcile_preedit();
    }
    fn adjacent(&self, forward: bool, unit: QueryUnit) -> Range<usize> {
        let at = self.cursor;
        let scope = self.marked_range().unwrap_or(0..self.text.len());
        match unit {
            QueryUnit::Line => {
                return if forward {
                    at..scope.end
                } else {
                    scope.start..at
                }
            }
            QueryUnit::Word if forward => {
                let next = self.text[at..scope.end].unicode_word_indices().next();
                return at..next.map_or(scope.end, |(i, w)| at + i + w.len());
            }
            QueryUnit::Word => {
                let prev = self.text[scope.start..at]
                    .unicode_word_indices()
                    .next_back();
                return scope.start + prev.map_or(0, |(i, _)| i)..at;
            }
            QueryUnit::Grapheme => (),
        }
        // A native caret can be inside a cluster. Find the whole grapheme,
        // but never include a base character outside the composition.
        let mut graphemes = self.text[scope.clone()].grapheme_indices(true);
        let g = if forward {
            graphemes.find(|(i, g)| scope.start + i + g.len() > at)
        } else {
            graphemes.rfind(|(i, _)| scope.start + i < at)
        };
        g.map_or(at..at, |(i, g)| scope.start + i..scope.start + i + g.len())
    }
    fn delete(&mut self, forward: bool, unit: QueryUnit) -> bool {
        let mut remove = self.selection();
        if remove.is_empty() {
            remove = self.adjacent(forward, unit);
        }
        if remove.is_empty() {
            return false;
        }
        if let Some(mark) = &mut self.marked {
            if remove == mark.range {
                return self.cancel_preedit();
            }
            mark.range.end -= remove.len();
        }
        self.cursor = remove.start;
        self.anchor = remove.start;
        self.text.replace_range(remove, "");
        true
    }
    // Only residual keys not already consumed by the platform IME.
    fn composition_key(&mut self, key: &str) -> Option<bool> {
        let end = self.marked.as_ref()?.range.end;
        match key {
            "enter" | "return" => {
                self.marked = None;
                self.move_to(end, false);
                Some(false)
            }
            "escape" => Some(self.cancel_preedit()),
            "backspace" | "delete" => Some(self.delete(key == "delete", QueryUnit::Grapheme)),
            "f3" => Some(false),
            _ => None,
        }
    }
    fn commit(&mut self, range: Option<Range<usize>>, text: &str) -> bool {
        if matches!(text, "\n" | "\r" | "\r\n") {
            // Only a key event outside composition should navigate.
            return self.composition_key("enter").unwrap_or(false);
        }
        self.replace(range, text, false, None)
    }
}

impl EntityInputHandler for MdViewApp {
    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.search.query.text.encode_utf16().count())
    }
    fn set_selected_text_range(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editing_search() {
            self.search.query.select_utf16(range);
            window.notify_text_selection_changed(&self.focus_handle);
            cx.notify();
        }
    }
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let q = &self.search.query;
        let bytes = q.bytes(range);
        *adjusted = Some(q.utf16(bytes.clone()));
        Some(q.text[bytes].to_owned())
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let q = &self.search.query;
        Some(UTF16Selection {
            range: q.utf16(q.selection()),
            reversed: q.anchor > q.cursor,
        })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let q = &self.search.query;
        q.marked_range().map(|r| q.utf16(r))
    }
    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.query.marked = None;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }
    fn paste(&mut self, item: ClipboardItem, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing_search() {
            if let Some(text) = item.text().filter(|s| !s.is_empty()) {
                let changed = self.search.query.replace(None, &text, false, None);
                window.notify_text_input_changed(&self.focus_handle);
                self.query_edited(changed, cx);
            }
        }
    }
    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editing_search() {
            let changed = self.search.query.commit(range, text);
            window.notify_text_input_changed(&self.focus_handle);
            self.query_edited(changed, cx);
        }
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editing_search() {
            let changed = self.search.query.replace(range, text, true, selected);
            window.notify_text_input_changed(&self.focus_handle);
            self.query_edited(changed, cx);
        }
    }
    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let bytes = self.search.query.bytes(range);
        let layout = self.search.layout.borrow();
        let (line, origin) = layout.as_ref()?;
        let x = line.x_for_index(bytes.start);
        Some(Bounds::new(
            point(origin.x + x, origin.y),
            size(
                (line.x_for_index(bytes.end) - x).max(px(1.)),
                bounds.size.height,
            ),
        ))
    }
    fn character_index_for_point(
        &mut self,
        pos: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let layout = self.search.layout.borrow();
        let (line, origin) = layout.as_ref()?;
        let ix = line.closest_index_for_x(pos.x - origin.x);
        Some(self.search.query.text.get(..ix)?.encode_utf16().count())
    }
}

impl MdViewApp {
    fn query_edited(&mut self, changed: bool, cx: &mut Context<Self>) {
        if changed {
            self.run_search(true, cx);
        } else {
            cx.notify();
        }
    }
    pub(super) fn search_key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        let mods = ks.modifiers;
        let key = ks.key.to_ascii_lowercase();
        let key = key.as_str();
        let primary = mods.secondary(cx);
        let mac = cx.platform_info().is_mac();
        if event.prefer_character_input
            || (mods.alt && (!mac || primary || mods.control))
            || (!mac && mods.platform)
        {
            return;
        }
        let plain = !(mods.alt || mods.control || mods.platform);
        let q = &mut self.search.query;
        if q.marked.is_some() {
            if plain {
                if let Some(changed) = q.composition_key(key) {
                    cx.stop_propagation();
                    self.query_edited(changed, cx);
                }
            }
            return;
        }
        let unit = if mac && primary {
            QueryUnit::Line
        } else if (mac && mods.alt) || (!mac && mods.control) {
            QueryUnit::Word
        } else if plain {
            QueryUnit::Grapheme
        } else {
            return;
        };
        let selection = q.selection();
        let mut changed = false;
        match key {
            "escape" if plain => self.close_search(cx),
            "enter" | "return" | "f3" if plain => self.navigate_search(mods.shift, cx),
            "a" if primary && !mods.shift => q.select_all(),
            "v" if primary => {
                if let Some(text) = cx
                    .read_from_clipboard()
                    .and_then(|item| item.text())
                    .filter(|s| !s.is_empty())
                {
                    changed = q.replace(None, &text, false, None);
                }
            }
            "c" | "x" if primary && !mods.shift => {
                if !selection.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(q.text[selection].into()));
                    if key == "x" {
                        changed = q.delete(false, QueryUnit::Grapheme);
                    }
                }
            }
            "left" | "right" => {
                let forward = key == "right";
                let range = if matches!(unit, QueryUnit::Line) || mods.shift || selection.is_empty()
                {
                    q.adjacent(forward, unit)
                } else {
                    selection
                };
                q.move_to(if forward { range.end } else { range.start }, mods.shift);
            }
            "home" if plain || primary => q.move_to(0, mods.shift),
            "end" if plain || primary => q.move_to(q.text.len(), mods.shift),
            "backspace" | "delete" => changed = q.delete(key == "delete", unit),
            // Printable keys are delivered by the platform input handler, including IME commits.
            _ => return,
        }
        cx.stop_propagation();
        self.query_edited(changed, cx);
    }

    pub(super) fn render_search(&self, cx: &mut Context<Self>) -> AnyElement {
        let chrome = self.theme.chrome;
        let editing = self.editing_search();
        let q = self.search.query.clone();
        let layout = self.search.layout.clone();
        let focus = self.focus_handle.clone();
        let entity = cx.entity();
        let field = canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                if editing {
                    window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx);
                }
                let color = hsla_from_rgb(chrome.text);
                let run = TextRun {
                    len: q.text.len(),
                    font: window.text_style().font(),
                    color,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let line =
                    window
                        .text_system()
                        .shape_line(q.text.clone().into(), px(13.), &[run], None);
                let cursor = line.x_for_index(q.cursor);
                let origin = point(
                    bounds.left() - (cursor - bounds.size.width + px(2.)).max(px(0.)),
                    bounds.top(),
                );
                let height = bounds.size.height;
                let rect = |r: Range<usize>| {
                    let a = line.x_for_index(r.start);
                    Bounds::new(
                        point(origin.x + a, origin.y),
                        size((line.x_for_index(r.end) - a).max(px(1.)), height),
                    )
                };
                if editing {
                    let selection = q.selection();
                    window.paint_quad(fill(
                        rect(selection.clone()),
                        hsla_from_rgb(if selection.is_empty() {
                            chrome.accent
                        } else {
                            chrome.selection_bg
                        }),
                    ));
                    if let Some(r) = q.marked_range() {
                        let mut underline = rect(r);
                        underline.origin.y = underline.bottom() - px(1.);
                        underline.size.height = px(1.);
                        window.paint_quad(fill(underline, color));
                    }
                }
                let _ = line.paint(origin, height, TextAlign::Left, None, window, cx);
                *layout.borrow_mut() = Some((line, origin));
            },
        )
        .w_full()
        .h(px(20.));
        let count = self.search.count();
        let label = if self.search.worker.is_some() {
            "Searching…".to_string()
        } else if self.search.query.text.is_empty() {
            String::new()
        } else if count == 0 {
            "No matches".into()
        } else {
            format!(
                "{} / {}{}",
                self.search.active + 1,
                count,
                if self.search.hits.len() > count {
                    "+"
                } else {
                    ""
                }
            )
        };
        let button = |id: &'static str| {
            div()
                .id(id)
                .flex_none()
                .rounded(px(4.))
                .px(px(7.))
                .h(px(24.))
                .flex()
                .items_center()
                .cursor_pointer()
                .hover(move |s| s.bg(hsla_from_rgb(chrome.hover_bg)))
        };
        div()
            .id("find-bar")
            .w_full()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(12.))
            .py(px(6.))
            .bg(hsla_from_rgb(chrome.panel_bg))
            .border_b_1()
            .border_color(hsla_from_rgb(chrome.border))
            .text_size(px(12.))
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                if std::mem::take(&mut this.search.editing) {
                    this.search.query.marked = None;
                    cx.notify();
                }
            }))
            .child("Find")
            .child(
                div()
                    .id("find-field")
                    .flex_1()
                    .min_w_0()
                    .px(px(6.))
                    .py(px(2.))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(hsla_from_rgb(if editing {
                        chrome.accent
                    } else {
                        chrome.border
                    }))
                    .bg(hsla_from_rgb(chrome.window_bg))
                    .cursor_text()
                    .overflow_hidden()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                            this.focus_handle.focus(window, cx);
                            this.search.editing = true;
                            if ev.click_count > 1 {
                                this.search.query.select_all();
                            } else if let Some((line, origin)) =
                                this.search.layout.borrow().as_ref()
                            {
                                let ix = line.closest_index_for_x(ev.position.x - origin.x);
                                if this.search.query.text.is_char_boundary(ix) {
                                    this.search.query.move_to(ix, ev.modifiers.shift);
                                }
                            }
                            window.notify_text_selection_changed(&this.focus_handle);
                            cx.notify();
                        }),
                    )
                    .child(field),
            )
            .child(
                div()
                    .flex_none()
                    .text_color(hsla_from_rgb(chrome.text_muted))
                    .child(label),
            )
            .child(
                button("find-prev")
                    .child("Prev")
                    .on_click(cx.listener(|this, _, _, cx| this.navigate_search(true, cx))),
            )
            .child(
                button("find-next")
                    .child("Next")
                    .on_click(cx.listener(|this, _, _, cx| this.navigate_search(false, cx))),
            )
            .child(
                button("find-close")
                    .child(icon_svg(Icon::WindowClose, 11., hsla_from_rgb(chrome.text)))
                    .on_click(cx.listener(|this, _, _, cx| this.close_search(cx))),
            )
            .into_any_element()
    }
    pub(super) fn editing_search(&self) -> bool {
        self.search.editing
            && !self.show_settings
            && self.active_help_modal.is_none()
            && self.open_menu.is_none()
            && self.context_menu.is_none()
            && !self.show_font_popover
    }
    pub(super) fn open_search(&mut self, cx: &mut Context<Self>) {
        if self.show_settings || self.active_help_modal.is_some() || !self.has_text_canvas() {
            return;
        }
        self.dismiss_menus();
        self.search.open = true;
        self.search.editing = true;
        self.search.query.select_all();
        cx.notify();
    }
    pub(super) fn close_search(&mut self, cx: &mut Context<Self>) {
        self.search = SearchState::default();
        cx.notify();
    }
    pub(super) fn run_search(&mut self, reveal: bool, cx: &mut Context<Self>) {
        if !self.search.open {
            return;
        }
        self.search.worker = None;
        self.search.reveal = Rc::default();
        self.search.hits = Arc::default();
        if reveal {
            self.search.active = 0;
        }
        cx.notify();
        if self.search.query.text.is_empty() {
            return;
        }
        let doc = self.document.clone();
        let query = self.search.query.text.clone();
        let sources = Sources {
            math: !self.config.render_math,
            mermaid: !self.config.render_mermaid,
            overrides: self.rich_source_overrides.borrow().clone(),
        };
        let cancelled = Arc::new(AtomicBool::new(false));
        let flag = cancelled.clone();
        let task = cx.spawn(async move |this, cx| {
            if doc.blocks.len() > 512 {
                cx.background_executor()
                    .timer(Duration::from_millis(65))
                    .await;
            }
            let stop = flag.clone();
            let hits = cx
                .background_executor()
                .spawn(async move { Matcher::new(&query, &stop).scan(&doc, &sources) })
                .await;
            let _ = this.update(cx, |view, cx| {
                if flag.load(Ordering::Relaxed) {
                    return;
                }
                view.search.worker = None;
                view.search.hits = Arc::new(hits);
                view.search.active = view
                    .search
                    .active
                    .min(view.search.count().saturating_sub(1));
                if reveal {
                    view.reveal_search_hit(cx);
                }
                cx.notify();
            });
        });
        self.search.worker = Some(Worker {
            cancelled,
            _task: task,
        });
    }
    fn navigate_search(&mut self, backwards: bool, cx: &mut Context<Self>) {
        self.search.step(backwards);
        self.reveal_search_hit(cx);
        cx.notify();
    }
    fn reveal_search_hit(&mut self, cx: &mut Context<Self>) {
        self.preview_scrolled(cx);
        if let Some(hit) = self.search.hits.get(self.search.active) {
            self.search.reveal = Rc::new(Cell::new(true));
            let ix = hit.block();
            let vp = self.list_state.viewport_bounds();
            if !self
                .list_state
                .bounds_for_item(ix)
                .is_some_and(|b| b.bottom() > vp.top() && b.top() < vp.bottom())
            {
                self.list_state.scroll_to(ListOffset {
                    item_ix: ix,
                    offset_in_item: px(0.),
                });
            }
        }
    }
    fn reveal_search_rect(&mut self, rect: Bounds<Pixels>, cx: &mut Context<Self>) {
        let vp = self.list_state.viewport_bounds();
        if rect.top() < vp.top() || rect.bottom() > vp.bottom() {
            self.list_state
                .scroll_by(rect.top() - vp.top() - vp.size.height * 0.35);
            self.preview_scrolled(cx);
            cx.notify();
        }
        let Some(hit) = self.search.hits.get(self.search.active) else {
            return;
        };
        let ix = hit.block();
        let key = match self.document.blocks.get(ix) {
            Some(Block::Table(t)) => TABLE_SCROLL_KEY_BASE | t.group_id,
            Some(Block::CodeBlock(_) | Block::Math { .. } | Block::Mermaid { .. }) => ix,
            _ => return,
        };
        let handle = self.code_scroll_handles.borrow_mut().get_or_insert(key);
        let bounds = handle.bounds();
        if handle.max_offset().x > px(0.)
            && (rect.left() < bounds.left() || rect.right() > bounds.right())
        {
            let offset = handle.offset();
            let x = offset.x - (rect.left() - bounds.left()) + bounds.size.width * 0.25;
            handle.set_offset(point(x.clamp(-handle.max_offset().x, px(0.)), offset.y));
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn search(md: &str, q: &str) -> Vec<Hit> {
        Matcher::new(q, &AtomicBool::new(false)).scan(&markdown::parse(md), &Sources::default())
    }
    #[test]
    fn rendered_spans_code_and_tables_share_ids_in_document_order() {
        let md = "\u{feff}# 中文**Need**[le](https://needle)\r\n\r\n```rust\r\nlet needle = 1;\r\n```\r\n\r\n| A | Needle |\r\n|---|---|\r\n| `NEED`le | no |\r\n";
        let hits = search(md, "needle");
        assert_eq!(
            hits.iter().map(|h| h.id).collect::<Vec<_>>(),
            vec![
                selectable_text_id(0, 0),
                selectable_text_id(1, 0),
                selectable_text_id(2, 1),
                selectable_text_id(2, 2)
            ]
        );
        assert_eq!(hits[0].range(), 6..12);
        assert_eq!(hits[1].range(), 4..10);
    }
    #[test]
    fn virtualized_continuations_search_visible_chunks_once() {
        let code = "needle\n".repeat(markdown::MAX_CODE_LINES_PER_BLOCK + 1);
        let rows = "| a | needle |\n".repeat(markdown::MAX_TABLE_ROWS_PER_BLOCK + 1);
        let hits = search(
            &format!("```\n{code}```\n\n| a | b |\n|---|---|\n{rows}"),
            "needle",
        );
        assert_eq!(
            hits.len(),
            markdown::MAX_CODE_LINES_PER_BLOCK + markdown::MAX_TABLE_ROWS_PER_BLOCK + 2
        );
        assert_eq!(
            hits[markdown::MAX_CODE_LINES_PER_BLOCK].id,
            selectable_text_id(1, 0)
        );
        // The renderer reserves row zero for headers even in headerless continuations.
        assert_eq!(hits.last().unwrap().id, selectable_text_id(3, 3));
    }
    #[test]
    fn unicode_case_changes_return_original_byte_ranges() {
        let text = "K界İo 中文中文";
        let matches = search(text, "k界i");
        assert_eq!(&text[matches[0].range()], "K界İ");
        let chinese = search(text, "中文");
        assert_eq!(chinese.len(), 2);
        for h in chinese {
            assert_eq!(&text[h.range()], "中文");
        }
        assert_eq!(search("aaaaa", "aa").len(), 2);
        assert_eq!(search("aaaab", "aaab")[0].range(), 1..5);
    }
    #[test]
    fn common_query_keeps_only_one_overflow_marker() {
        let hits = search(&"x".repeat(MAX_HITS + 100), "x");
        assert_eq!(hits.len(), MAX_HITS + 1);
        let state = SearchState {
            hits: Arc::new(hits),
            ..Default::default()
        };
        assert_eq!(state.count(), MAX_HITS);
        let highlights = SearchHighlights::new(state.hits, 0, ThemeMode::Light);
        assert_eq!(
            highlights.ranges(selectable_text_id(0, 0)).count(),
            MAX_HITS
        );
    }

    #[test]
    fn navigation_wraps_and_handles_empty_and_cancelled_queries() {
        let mut state = SearchState::default();
        state.step(true);
        assert_eq!(state.active, 0);
        state.hits = Arc::new(search("中中中", "中"));
        state.step(true);
        assert_eq!(state.active, 2);
        state.step(false);
        assert_eq!(state.active, 0);
        assert!(search("text", "").is_empty());
        let stop = AtomicBool::new(true);
        assert!(Matcher::new("x", &stop)
            .scan(&markdown::parse("x"), &Sources::default())
            .is_empty());
    }
    #[test]
    fn ime_composition_and_paste_respect_utf16_and_utf8_boundaries() {
        let mut q = Query::default();
        q.replace(None, "😄a", false, None);
        q.replace(Some(2..3), "zhong", true, Some(5..5));
        assert_eq!(q.marked_range(), Some(4..9));
        q.replace(None, "中", false, None);
        assert_eq!(q.text, "😄中");
        assert_eq!(q.utf16(q.selection()), 3..3);
        q.select_all();
        q.replace(None, "汉字\ntext", false, None);
        assert_eq!(q.text, "汉字 text");
        q.select_all();
        q.replace(None, &"界".repeat(MAX_QUERY_BYTES), false, None);
        assert_eq!(q.text.len(), MAX_QUERY_BYTES / 3 * 3);
    }

    #[test]
    fn cancelling_updated_preedit_restores_text_and_reversed_selection() {
        for cancel in ["escape", "empty preedit", "empty commit", "explicit commit"] {
            let mut q = Query::default();
            q.commit(None, "甲🙂乙");
            q.select_utf16(Range { start: 3, end: 1 });
            let original = (q.anchor, q.cursor);
            assert!(!q.replace(None, "", true, None));
            q.replace(None, "ni", true, None);
            q.replace(Some(1..3), "にほん", true, Some(1..2));
            assert!(!q.replace(Some(0..1), "", true, None));
            match cancel {
                "escape" => assert_eq!(q.composition_key(cancel), Some(true)),
                "empty preedit" => assert!(q.replace(None, "", true, None)),
                "empty commit" => assert!(q.commit(None, "")),
                _ => assert!(q.commit(Some(1..4), "")),
            }
            assert_eq!(q.text, "甲🙂乙");
            assert_eq!((q.anchor, q.cursor), original);
            assert!(q.marked.is_none());
            assert!(q.commit(None, "")); // ordinary selected-text deletion
            assert_eq!(q.text, "甲乙");
        }
    }

    #[test]
    fn native_selection_is_relative_to_raw_preedit_and_can_leave_the_mark() {
        let mut q = Query::default();
        q.commit(None, "🙂後");
        q.replace(Some(1..2), "日\r\n🙂한", true, Some(3..5));
        assert_eq!(q.text, "🙂日 🙂한後");
        assert_eq!(q.utf16(q.selection()), 4..6);
        assert_eq!(q.utf16(q.marked_range().unwrap()), 2..7);
        q.select_utf16(5..7);
        assert_eq!(&q.text[q.selection()], "한");
        assert!(q.marked.is_some());
        q.select_utf16(7..usize::MAX);
        assert!(q.marked.is_none());
        q.commit(None, "前");
        assert_eq!(q.text, "🙂日 🙂한前");
    }

    #[test]
    fn moving_inside_preedit_keeps_the_replacement_and_cancel_target() {
        let mut q = Query::default();
        q.replace(None, "A温度B", false, None);
        q.move_to(7, false);
        q.move_to(1, true);
        q.replace(None, "ni", true, None);
        q.move_to(2, false);
        q.move_to(3, true);
        assert_eq!(q.marked_range(), Some(1..3));
        q.replace(None, "你", true, None);
        assert_eq!(q.text, "A你B");
        assert_eq!(q.composition_key("escape"), Some(true));
        assert_eq!((q.text.as_str(), q.anchor, q.cursor), ("A温度B", 7, 1));
        q.replace(None, "ni", true, None);
        q.move_to(0, false);
        assert_eq!(q.composition_key("escape"), None);
        assert_eq!(q.text, "AniB");
    }

    #[test]
    fn composition_deletion_stays_inside_mark_and_last_grapheme_cancels() {
        let mut q = Query::default();
        q.commit(None, "a原Z");
        q.select_utf16(1..2);
        q.replace(None, "\u{301}👩‍💻かな", true, Some(6..8));
        assert_eq!(q.composition_key("delete"), Some(true));
        assert_eq!(q.text, "a\u{301}👩‍💻Z");
        assert_eq!(q.composition_key("delete"), Some(false));
        assert_eq!(q.composition_key("backspace"), Some(true));
        assert_eq!(q.text, "a\u{301}Z");
        q.select_utf16(1..1);
        assert_eq!(q.composition_key("backspace"), Some(false));
        assert_eq!(q.composition_key("delete"), Some(true));
        assert_eq!(q.text, "a原Z");
        assert_eq!(&q.text[q.selection()], "原");
        assert!(q.marked.is_none());
    }

    #[test]
    fn only_enter_confirms_preedit_without_restarting_search() {
        for enter in ["enter", "return", "\n", "\r", "\r\n"] {
            let mut q = Query::default();
            q.commit(None, "前後");
            q.replace(Some(1..1), "漢字", true, Some(0..1));
            assert_eq!(q.composition_key("f3"), Some(false));
            assert_eq!(q.composition_key("a"), None);
            assert!(q.marked.is_some());
            if enter == "enter" || enter == "return" {
                assert_eq!(q.composition_key(enter), Some(false));
            } else {
                assert!(!q.commit(None, enter));
            }
            assert_eq!(q.text, "前漢字後");
            assert_eq!(q.utf16(q.selection()), 3..3);
            assert_eq!(q.composition_key("enter"), None);
        }
    }

    #[test]
    fn query_navigation_and_deletion_use_whole_graphemes() {
        let mut q = Query::default();
        q.commit(None, "e\u{301}👩‍💻word");
        q.move_to(0, false);
        let next = q.adjacent(true, QueryUnit::Grapheme).end;
        assert_eq!(&q.text[..next], "e\u{301}");
        q.move_to(next, false);
        assert_eq!(q.adjacent(false, QueryUnit::Grapheme).start, 0);
        assert_eq!(q.adjacent(true, QueryUnit::Line).end, q.text.len());
        q.select_utf16(4..4); // native caret inside the ZWJ sequence
        assert!(q.delete(true, QueryUnit::Grapheme));
        assert!(q.delete(false, QueryUnit::Grapheme));
        assert_eq!(q.text, "word");
        assert!(q.delete(true, QueryUnit::Word));
        assert!(q.text.is_empty());
    }

    #[test]
    fn bounded_query_never_erases_a_selection_for_a_clipped_cluster() {
        let mut q = Query::default();
        let prefix = "a".repeat(MAX_QUERY_BYTES - 5);
        q.commit(None, &prefix);
        q.replace(None, "\r\n\te\u{301}👩‍💻", true, Some(3..usize::MAX));
        assert_eq!(q.text.len(), MAX_QUERY_BYTES);
        assert_eq!(&q.text[prefix.len()..], "  e\u{301}");
        assert_eq!(&q.text[q.selection()], "e\u{301}");
        assert!(!q.commit(None, "👩‍💻"));
        assert_eq!(q.composition_key("escape"), Some(true));
        assert_eq!(q.text, prefix);
        q.commit(None, "x👩‍💻");
        assert_eq!(&q.text[prefix.len()..], "x");
    }
}
