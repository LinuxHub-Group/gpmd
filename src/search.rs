//! Literal search over the same UTF-8 text and element IDs as the virtualized reader.
use super::*;
use crate::render::{selectable_text_id, table_column_count, TABLE_SCROLL_KEY_BASE};
use gpui::{
    ElementInputHandler, EntityInputHandler, ShapedLine, TextAlign, TextRun, UTF16Selection,
};
use std::borrow::Cow;
use std::cell::Cell;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};

// Keep a pathological single-character search from allocating more than 4 MiB of hits.
const MAX_HITS: usize = 250_000;
const MAX_QUERY_BYTES: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Hit {
    id: u64,
    start: u32,
    end: u32,
}

impl Hit {
    fn block(self) -> usize {
        (self.id >> 24) as usize
    }
    fn range(self) -> Range<usize> {
        self.start as usize..self.end as usize
    }
}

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
        let (normal, active) = match mode {
            ThemeMode::Light => (0xffda4488, 0xff9133cc),
            ThemeMode::Dark => (0xffdd443f, 0xff953580),
        };
        Some(SearchHighlights {
            hits: self.hits.clone(),
            active: self.active,
            reveal: self.reveal.clone(),
            app,
            normal: rgba(normal).into(),
            selected: rgba(active).into(),
        })
    }
}

/// Immutable per-frame snapshot, independent of syntax and inline style caches.
#[derive(Clone)]
pub(crate) struct SearchHighlights {
    hits: Arc<Vec<Hit>>,
    active: usize,
    reveal: Rc<Cell<bool>>,
    app: WeakEntity<MdViewApp>,
    normal: Hsla,
    selected: Hsla,
}
impl SearchHighlights {
    pub(crate) fn ranges(&self, id: u64) -> impl Iterator<Item = (Range<usize>, bool)> + '_ {
        let first = self.hits.partition_point(|h| h.id < id);
        self.hits
            .iter()
            .enumerate()
            .take(MAX_HITS)
            .skip(first)
            .take_while(move |(_, h)| h.id == id)
            .map(|(i, h)| (h.range(), i == self.active))
    }
    pub(crate) fn paint(
        &self,
        rect: Bounds<Pixels>,
        active: bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.paint_quad(fill(rect, if active { self.selected } else { self.normal }));
        // Only reveal on an explicit navigation, never pin the user's scroll on repaint.
        if active && self.reveal.replace(false) {
            let app = self.app.clone();
            let reveal = self.reveal.clone();
            cx.defer(move |cx| {
                let _ = app.update(cx, |view, cx| {
                    if Rc::ptr_eq(&view.search.reveal, &reveal) {
                        view.reveal_search_rect(rect, cx);
                    }
                });
            });
        }
    }
}

#[derive(Default, Clone)]
struct Query {
    text: String,
    anchor: usize,
    cursor: usize,
    marked: Option<Range<usize>>,
}

fn utf8_index(text: &str, units: usize) -> usize {
    let mut n = 0;
    for (i, c) in text.char_indices() {
        n += c.len_utf16();
        if n > units {
            return i;
        }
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
    fn replace(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        mark: bool,
        selected: Option<Range<usize>>,
    ) {
        let r = range
            .map(|r| self.bytes(r))
            .or(self.marked.take())
            .unwrap_or_else(|| self.selection());
        let available = MAX_QUERY_BYTES - (self.text.len() - r.len());
        let text = text[..text.floor_char_boundary(available.min(text.len()))]
            .replace(['\n', '\r', '\t'], " ");
        let start = r.start;
        self.text.replace_range(r, &text);
        self.cursor = start + text.len();
        self.anchor = self.cursor;
        if mark && !text.is_empty() {
            self.marked = Some(start..self.cursor);
            if let Some(sel) = selected {
                self.anchor = start + utf8_index(&text, sel.start);
                self.cursor = start + utf8_index(&text, sel.end);
            }
        }
    }
    fn move_to(&mut self, position: usize, extend: bool) {
        self.cursor = position;
        if !extend {
            self.anchor = position;
        }
    }
}

impl EntityInputHandler for MdViewApp {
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
        q.marked.clone().map(|r| q.utf16(r))
    }
    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.search.query.marked = None;
        cx.notify();
    }
    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editing_search() {
            self.search.query.replace(range, text, false, None);
            self.run_search(true, cx);
        }
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editing_search() {
            self.search.query.replace(range, text, true, selected);
            self.run_search(true, cx);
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
    pub(super) fn search_key_down(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        let mods = ks.modifiers;
        let primary = (mods.control || mods.platform) && !mods.alt && !event.prefer_character_input;
        let q = &mut self.search.query;
        if q.marked.is_some() {
            return;
        }
        let prev = q.text[..q.cursor]
            .char_indices()
            .next_back()
            .map_or(0, |(i, _)| i);
        let next = q.text[q.cursor..]
            .chars()
            .next()
            .map_or(q.cursor, |c| q.cursor + c.len_utf8());
        let selection = q.selection();
        match ks.key.to_ascii_lowercase().as_str() {
            "escape" => self.close_search(cx),
            "enter" | "return" | "f3" => self.navigate_search(mods.shift, cx),
            "a" if primary => q.select_all(),
            "v" if primary => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    q.replace(None, &text, false, None);
                    self.run_search(true, cx);
                }
            }
            "c" | "x" if primary => {
                if !selection.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(q.text[selection].into()));
                    if ks.key.eq_ignore_ascii_case("x") {
                        q.replace(None, "", false, None);
                        self.run_search(true, cx);
                    }
                }
            }
            "left" => q.move_to(
                if !mods.shift && !selection.is_empty() {
                    selection.start
                } else {
                    prev
                },
                mods.shift,
            ),
            "right" => q.move_to(
                if !mods.shift && !selection.is_empty() {
                    selection.end
                } else {
                    next
                },
                mods.shift,
            ),
            "home" => q.move_to(0, mods.shift),
            "end" => q.move_to(q.text.len(), mods.shift),
            "backspace" | "delete" => {
                if selection.is_empty() {
                    q.anchor = if ks.key.eq_ignore_ascii_case("delete") {
                        next
                    } else {
                        prev
                    };
                }
                q.replace(None, "", false, None);
                self.run_search(true, cx);
            }
            // Printable keys are delivered by the platform input handler, including IME commits.
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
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
                    if let Some(r) = q.marked {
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
        let t = self.i18n();
        let count = self.search.count();
        let label = if self.search.worker.is_some() {
            t.find_searching.to_string()
        } else if self.search.query.text.is_empty() {
            String::new()
        } else if count == 0 {
            t.find_no_matches.into()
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
            .child(t.find_label)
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
                        cx.listener(|this, ev: &MouseDownEvent, _, cx| {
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
                    .child(t.find_prev)
                    .on_click(cx.listener(|this, _, _, cx| this.navigate_search(true, cx))),
            )
            .child(
                button("find-next")
                    .child(t.find_next)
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
        if self.show_settings || self.active_help_modal.is_some() || self.unsupported_file.is_some()
        {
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
                    view.reveal_search_hit();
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
        self.reveal_search_hit();
        cx.notify();
    }
    fn reveal_search_hit(&mut self) {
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
    fn reveal_search_rect(&self, rect: Bounds<Pixels>, cx: &mut Context<Self>) {
        let vp = self.list_state.viewport_bounds();
        if rect.top() < vp.top() || rect.bottom() > vp.bottom() {
            self.list_state
                .scroll_by(rect.top() - vp.top() - vp.size.height * 0.35);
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
        assert_eq!(q.marked, Some(4..9));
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
}
