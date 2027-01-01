//! Byte-anchored viewport. Only shape visible parts and the destinations of
//! navigation commands. A wrap, resize or font change never reflows the file.
use super::{buffer::Buffer, ReadingTop, Style};
use gpui::{
    fill, font, point, px, rgb, size, App, Bounds, ContentMask, Pixels, Point, TextAlign, TextRun,
    Window, WindowTextSystem, WrappedLine,
};
use std::{ops::Range, rc::Rc};
use unicode_segmentation::UnicodeSegmentation;

const TAB: &str = "    ";
const MAX_ROWS: usize = 512;

// A soft break has two visual caret positions for one document offset.
#[derive(Clone, Copy, Default)]
pub(super) struct Caret {
    pub byte: usize,
    pub upstream: bool,
}
impl Caret {
    pub fn new(byte: usize) -> Self {
        Self {
            byte,
            upstream: false,
        }
    }
}

struct Part {
    id: usize,
    start: usize,
    end: usize,
    line: WrappedLine,
    // (document byte, expanded part byte) for each tab. Row starts are
    // document bytes, never offsets in the expanded display text.
    tabs: Vec<(usize, usize)>,
    starts: Vec<usize>,
    continuation: bool,
    continued: bool,
}

impl Part {
    fn display(&self, byte: usize) -> usize {
        byte - self.start + self.tabs.partition_point(|&(t, _)| t < byte) * (TAB.len() - 1)
    }
    fn source(&self, index: usize) -> usize {
        let count = self.tabs.partition_point(|&(_, i)| i < index);
        if count > 0 {
            let (byte, i) = self.tabs[count - 1];
            if index < i + TAB.len() {
                return byte + usize::from(index - i >= TAB.len() / 2);
            }
        }
        (self.start + index - count * (TAB.len() - 1)).min(self.end)
    }
}

#[derive(Clone)]
struct Row {
    part: Rc<Part>,
    index: usize,
}
impl Row {
    fn start(&self) -> usize {
        self.part.starts[self.index]
    }
    fn end(&self) -> usize {
        self.part
            .starts
            .get(self.index + 1)
            .copied()
            .unwrap_or(self.part.end)
    }
    fn soft_end(&self) -> bool {
        self.index + 1 < self.part.starts.len() || self.part.continued
    }
    fn end_caret(&self) -> Caret {
        Caret {
            byte: self.end(),
            upstream: self.soft_end(),
        }
    }
    fn contains(&self, caret: Caret) -> bool {
        if caret.upstream && self.start() == caret.byte && self.soft_start() {
            return false;
        }
        self.start() <= caret.byte
            && (caret.byte < self.end()
                || (caret.byte == self.end() && (!self.soft_end() || caret.upstream)))
    }
    fn soft_start(&self) -> bool {
        self.index > 0 || self.part.continuation
    }
    fn position(&self) -> f32 {
        self.part.id as f32 + self.index as f32 / self.part.starts.len() as f32
    }
    fn x(&self, byte: usize) -> Pixels {
        let line = &self.part.line.unwrapped_layout;
        line.x_for_index(self.part.display(byte.clamp(self.start(), self.end())))
            - line.x_for_index(self.part.display(self.start()))
    }
    fn hit(&self, x: Pixels, doc: &Buffer) -> Caret {
        if x <= px(0.) {
            return Caret::new(self.start());
        }
        if x >= self.x(self.end()) {
            return self.end_caret();
        }
        let line = &self.part.line.unwrapped_layout;
        let target = x + line.x_for_index(self.part.display(self.start()));
        let index = line.closest_index_for_x(target);
        let mut byte = self.part.source(index).clamp(self.start(), self.end());
        // GPUI's closest_index_for_x returns len throughout the final glyph.
        // Compare both adjacent grapheme edges, including the last one.
        let slice = &doc.text[self.start()..self.end()];
        if !slice.is_ascii() {
            byte = self.start()
                + slice
                    .grapheme_indices(true)
                    .map(|(i, _)| i)
                    .find(|i| self.start() + i >= byte)
                    .unwrap_or(slice.len());
        }
        if byte > self.start() {
            let prev = doc.adjacent(byte, false, false);
            if prev >= self.start() && x < (self.x(prev) + self.x(byte)) / 2. {
                byte = prev;
            }
        }
        if byte == self.end() {
            self.end_caret()
        } else {
            Caret::new(byte)
        }
    }
}

// A layout pass has no document-wide cache. Adjacent rows in the same part
// share one GPUI layout, which is dropped as it leaves the viewport.
struct Layout<'a> {
    doc: &'a Buffer,
    style: &'a Style,
    width: Pixels,
    system: &'a WindowTextSystem,
}
impl Layout<'_> {
    fn part(&self, id: usize) -> Rc<Part> {
        let src = self.doc.part_text(id);
        let start = self.doc.start(id);
        let text = src.replace('\t', TAB);
        let run = self.style.run(text.len());
        // Reserve room for the insertion bar at a completely full row end.
        let width = self.style.wrap.then_some((self.width - px(2.)).max(px(1.)));
        let line = self
            .system
            .shape_text(text.into(), px(self.style.size), &[run], width, None)
            .expect("single run covers the part")
            .pop()
            .expect("one part");
        let mut part = Part {
            id,
            start,
            end: start + src.len(),
            line,
            tabs: src
                .match_indices('\t')
                .enumerate()
                .map(|(n, (i, _))| (start + i, i + n * (TAB.len() - 1)))
                .collect(),
            starts: vec![start],
            continuation: id > 0 && self.doc.line(id - 1) == self.doc.line(id),
            continued: id + 1 < self.doc.count() && self.doc.line(id + 1) == self.doc.line(id),
        };
        for boundary in part.line.wrap_boundaries() {
            let glyph = &part.line.runs()[boundary.run_ix].glyphs[boundary.glyph_ix];
            let byte = part.source(glyph.index);
            if byte > *part.starts.last().unwrap()
                && byte < part.end
                && self.doc.text.is_char_boundary(byte)
            {
                part.starts.push(byte);
            }
        }
        Rc::new(part)
    }
    fn locate(&self, caret: Caret) -> Row {
        let byte = caret.byte.min(self.doc.text.len());
        let mut id = self.doc.part(byte);
        if caret.upstream
            && id > 0
            && byte == self.doc.start(id)
            && self.doc.line(id - 1) == self.doc.line(id)
        {
            id -= 1;
        }
        let part = self.part(id);
        let index = part
            .starts
            .partition_point(|&i| i < byte || (!caret.upstream && i == byte))
            .saturating_sub(1);
        Row { part, index }
    }
    fn step(&self, row: &Row, down: bool) -> Option<Row> {
        let mut row = row.clone();
        if down {
            if row.index + 1 < row.part.starts.len() {
                row.index += 1;
            } else if row.part.id + 1 < self.doc.count() {
                row.part = self.part(row.part.id + 1);
                row.index = 0;
            } else {
                return None;
            }
        } else if row.index > 0 {
            row.index -= 1;
        } else if row.part.id > 0 {
            row.part = self.part(row.part.id - 1);
            row.index = row.part.starts.len() - 1;
        } else {
            return None;
        }
        Some(row)
    }
    fn walk(&self, mut row: Row, delta: isize) -> Row {
        for _ in 0..delta.unsigned_abs().min(MAX_ROWS) {
            let Some(next) = self.step(&row, delta > 0) else {
                break;
            };
            row = next;
        }
        row
    }
    fn visible(&self, mut top: Row, count: usize) -> Vec<Row> {
        let mut rows = vec![top.clone()];
        while rows.len() < count {
            let Some(next) = self.step(rows.last().unwrap(), true) else {
                break;
            };
            rows.push(next);
        }
        // Clamp to the final full page without measuring rows above the viewport.
        if rows.len() < count {
            let mut prefix = Vec::new();
            while prefix.len() + rows.len() < count {
                let Some(prev) = self.step(&top, false) else {
                    break;
                };
                top = prev;
                prefix.push(top.clone());
            }
            prefix.reverse();
            prefix.extend(rows);
            return prefix;
        }
        rows
    }
}

#[derive(Clone, Copy)]
pub(super) struct Bar {
    track: Bounds<Pixels>,
    thumb: Bounds<Pixels>,
    vertical: bool,
    visible_fraction: f32,
}
impl Bar {
    fn new(track: Bounds<Pixels>, vertical: bool, fraction: f32, position: f32) -> Option<Self> {
        if fraction >= 1. {
            return None;
        }
        let len = if vertical {
            track.size.height
        } else {
            track.size.width
        };
        if len < px(32.) {
            return None;
        }
        let extent = (len * fraction).max(px(24.));
        let offset = (len - extent) * position.clamp(0., 1.);
        let mut thumb = track;
        if vertical {
            thumb.origin.y += offset;
            thumb.size.height = extent;
        } else {
            thumb.origin.x += offset;
            thumb.size.width = extent;
        }
        Some(Self {
            track,
            thumb,
            vertical,
            visible_fraction: fraction,
        })
    }
    fn axis(self, pt: Point<Pixels>) -> Pixels {
        if self.vertical {
            pt.y
        } else {
            pt.x
        }
    }
    fn extent(self, b: Bounds<Pixels>) -> Pixels {
        if self.vertical {
            b.size.height
        } else {
            b.size.width
        }
    }
    pub fn grab(self, pt: Point<Pixels>) -> Pixels {
        if self.thumb.contains(&pt) {
            self.axis(pt) - self.axis(self.thumb.origin)
        } else {
            self.extent(self.thumb) / 2.
        }
    }
    fn fraction(self, pt: Point<Pixels>, grab: Pixels) -> f32 {
        ((self.axis(pt) - self.axis(self.track.origin) - grab)
            / (self.extent(self.track) - self.extent(self.thumb)))
        .clamp(0., 1.)
    }
}

#[derive(Default)]
pub(super) struct Viewport {
    top: usize,
    numbered: bool,
    gutter_anchor: Option<usize>,
    following: Option<ReadingTop>,
    scrolled: bool,
    x: Pixels,
    width: Pixels,
    remainder: Pixels,
    pending: isize,
    pub reveal: bool,
    pub upstream: bool,
    pub goal: Option<Pixels>,
    bounds: Bounds<Pixels>,
    area: Bounds<Pixels>,
    height: Pixels,
    rows: Vec<Row>,
    bars: [Option<Bar>; 2],
}

impl Viewport {
    pub fn reading_top(&self, doc: &Buffer) -> ReadingTop {
        if let Some(top) = self.following {
            return top;
        }
        let byte = self.top.min(doc.text.len());
        if byte > 0
            && self
                .rows
                .last()
                .is_some_and(|row| row.end() == doc.text.len())
        {
            return ReadingTop::End;
        }
        let line = doc.line(doc.part(byte));
        let range = doc.line_range(byte);
        ReadingTop::Line(
            line + 1,
            (byte - range.start) as f32 / range.len().max(1) as f32,
        )
    }

    /// Leave text, selection, horizontal position and IME state alone. Defer
    /// resolving the byte until layout knows the new pane width and wrap mode.
    pub fn follow(&mut self, doc: &Buffer, top: ReadingTop) {
        self.top = match top {
            ReadingTop::End => doc.text.len(),
            ReadingTop::Line(line, fraction) => {
                let line = line.saturating_sub(1).min(doc.line(doc.count() - 1));
                let start = doc.start(doc.first(line));
                let len = doc.start(doc.first(line + 1)) - start;
                let offset = ((fraction * len as f32).round() as usize).min(len.saturating_sub(1));
                doc.text.floor_char_boundary(start + offset)
            }
        };
        self.following = Some(top);
        self.scrolled = false;
        self.pending = 0;
        self.remainder = px(0.);
        self.reveal = false;
    }

    pub fn take_scroll(&mut self) -> bool {
        std::mem::take(&mut self.scrolled)
    }

    pub fn request_reveal(&mut self) {
        self.following = None;
        self.reveal = true;
    }

    pub fn restyle(&mut self, doc: &Buffer) {
        // Changing the wrap setting while reading far from the caret must not
        // jump back to the insertion point. Keep the top source byte anchored.
        let reveal = self.reveal || self.rows.iter().any(|r| r.contains(self.caret(doc)));
        let following = self.following;
        self.invalidate();
        self.following = following;
        self.reveal = reveal && following.is_none();
    }
    pub fn invalidate(&mut self) {
        self.rows.clear();
        self.bars = [None, None];
        self.width = px(0.);
        self.upstream = false;
        self.goal = None;
        self.request_reveal();
    }
    pub fn caret(&self, doc: &Buffer) -> Caret {
        Caret {
            byte: doc.sel.head,
            upstream: self.upstream,
        }
    }
    pub fn navigate(
        &mut self,
        doc: &Buffer,
        style: &Style,
        system: &WindowTextSystem,
        key: &str,
    ) -> Caret {
        let layout = Layout {
            doc,
            style,
            system,
            width: self.area.size.width.max(px(1.)),
        };
        let row = layout.locate(self.caret(doc));
        let page = self.rows.len().saturating_sub(1).max(1) as isize;
        let delta = match key {
            "home" => return Caret::new(row.start()),
            "end" => return row.end_caret(),
            "up" => -1,
            "down" => 1,
            "pageup" => -page,
            "pagedown" => page,
            _ => unreachable!(),
        };
        let x = *self.goal.get_or_insert_with(|| row.x(doc.sel.head));
        let target = layout.walk(row.clone(), delta);
        if target.start() == row.start() {
            return if delta > 0 {
                row.end_caret()
            } else {
                Caret::new(row.start())
            };
        }
        target.hit(x, doc)
    }
    pub fn scroll(&mut self, delta: Point<Pixels>) {
        self.reveal = false;
        self.x = (self.x - delta.x).max(px(0.));
        self.remainder -= delta.y;
        if delta.y != px(0.) {
            self.following = None;
        }
        let rows = (self.remainder / self.height.max(px(1.))).trunc() as isize;
        self.pending = self
            .pending
            .saturating_add(rows)
            .clamp(-(MAX_ROWS as isize), MAX_ROWS as isize);
        self.remainder -= self.height * rows as f32;
    }
    pub fn bar(&self, pt: Point<Pixels>) -> Option<Bar> {
        self.bars
            .iter()
            .flatten()
            .find(|bar| bar.track.contains(&pt))
            .copied()
    }
    pub fn drag_bar(
        &mut self,
        bar: Bar,
        pt: Point<Pixels>,
        grab: Pixels,
        doc: &Buffer,
        style: &Style,
        window: &Window,
    ) {
        self.reveal = false;
        let fraction = bar.fraction(pt, grab);
        if bar.vertical {
            self.following = None;
            self.scrolled = true;
            let layout = Layout {
                doc,
                style,
                system: window.text_system(),
                width: self.area.size.width,
            };
            let target = fraction * doc.count() as f32 * (1. - bar.visible_fraction);
            let part = layout.part((target as usize).min(doc.count() - 1));
            let index =
                ((target.fract() * part.starts.len() as f32) as usize).min(part.starts.len() - 1);
            self.top = if fraction >= 1. {
                doc.text.len()
            } else {
                part.starts[index]
            };
        } else {
            self.x = (self.width - self.area.size.width).max(px(0.)) * fraction;
        }
    }
    pub fn contains(&self, pt: Point<Pixels>) -> bool {
        self.bounds.contains(&pt)
    }
    pub fn native_hit(&self, pt: Point<Pixels>, doc: &Buffer) -> Option<usize> {
        if !self.contains(pt) {
            return None;
        }
        self.hit(pt, doc).map(|caret| doc.utf16(caret.byte))
    }
    pub fn hit(&self, pt: Point<Pixels>, doc: &Buffer) -> Option<Caret> {
        if self.rows.is_empty() {
            return None;
        }
        let i = ((pt.y - self.area.top()) / self.height) as usize;
        let Some(row) = self.rows.get(i) else {
            return Some(self.rows.last()?.end_caret());
        };
        Some(row.hit(pt.x - self.area.left() + self.x, doc))
    }
    pub fn in_gutter(&self, pt: Point<Pixels>) -> bool {
        self.numbered && pt.x < self.area.left() - px(4.)
    }
    pub fn outside(&self, pt: Point<Pixels>) -> Point<Pixels> {
        let x = pt.x - pt.x.clamp(self.area.left(), self.area.right());
        let y = if pt.y < self.bounds.top() {
            -self.height
        } else if pt.y > self.bounds.bottom() {
            self.height
        } else {
            px(0.)
        };
        point(x, y)
    }
    fn origin(&self, i: usize) -> Point<Pixels> {
        point(self.area.left() - self.x, self.area.top() + self.height * i)
    }
    fn rect(&self, i: usize, range: &Range<usize>) -> Bounds<Pixels> {
        let row = &self.rows[i];
        let x = row.x(range.start);
        let extra = if range.end > row.end() && !row.soft_end() {
            px(5.)
        } else {
            px(0.)
        };
        Bounds::new(
            self.origin(i) + point(x, px(0.)),
            size((row.x(range.end) - x + extra).max(px(1.5)), self.height),
        )
    }
    fn fragments(
        &self,
        range: Range<usize>,
        upstream: bool,
    ) -> impl Iterator<Item = Bounds<Pixels>> + '_ {
        let caret = Caret {
            byte: range.start,
            upstream,
        };
        let query = range.clone();
        self.rows
            .iter()
            .enumerate()
            .filter(move |(_, row)| {
                if query.is_empty() {
                    row.contains(caret)
                } else {
                    query.end > row.start()
                        && (query.start < row.end()
                            || (query.start == row.end() && !row.soft_end()))
                }
            })
            .map(move |(i, _)| self.rect(i, &range))
    }
    fn rectangles(&self, range: Range<usize>) -> Vec<Bounds<Pixels>> {
        self.fragments(range, self.upstream).collect()
    }

    // Native queries can arrive between a preedit/scroll/resize and paint.
    pub fn ensure_layout(
        &mut self,
        bounds: Option<Bounds<Pixels>>,
        doc: &Buffer,
        style: &Style,
        system: &WindowTextSystem,
    ) {
        let bounds = bounds.unwrap_or(self.bounds);
        if !bounds.is_empty()
            && (self.reveal
                || self.following.is_some()
                || self.rows.is_empty()
                || self.pending != 0
                || self.numbered != style.line_numbers
                || self.bounds != bounds)
        {
            self.layout(bounds, doc, style, system);
        }
    }

    pub fn native_selection(&self, units: Range<usize>, doc: &Buffer) -> Vec<Bounds<Pixels>> {
        let range = doc.bytes(units);
        let clip = self.area.intersect(&self.bounds);
        let upstream = self.upstream && range.start == doc.sel.head;
        self.fragments(range, upstream)
            .map(|rect| rect.intersect(&clip))
            .filter(|rect| !rect.is_empty())
            .collect()
    }

    pub fn native_bounds(&self, units: Range<usize>, doc: &Buffer) -> Option<Bounds<Pixels>> {
        let mut range = doc.bytes(units);
        let clip = self.area.intersect(&self.bounds);
        if clip.is_empty() {
            return None;
        }
        // GPUI probes empty UTF-16 ranges backwards from the caret to find
        // the first preedit glyph on its visual line. At a soft break use
        // upstream affinity only for the actual caret, not unrelated probes.
        let upstream = self.upstream && range.start == doc.sel.head;
        let composing = doc
            .marked
            .as_ref()
            .is_some_and(|mark| range.start >= mark.start && range.start <= mark.end);
        if composing && range.is_empty() && range.start < self.rows.first()?.start() {
            let start = self.rows[0].start();
            range = start..start;
        }
        let caret = range.is_empty();
        let mut rect = self.fragments(range, upstream).next()?;
        if composing && caret {
            // A long unwrapped preedit can start left of the scrolled pane.
            rect.origin.x = rect
                .left()
                .clamp(clip.left(), (clip.right() - px(1.5)).max(clip.left()));
        }
        let rect = rect.intersect(&clip);
        (!rect.is_empty()).then_some(rect)
    }

    pub fn layout(
        &mut self,
        bounds: Bounds<Pixels>,
        doc: &Buffer,
        style: &Style,
        system: &WindowTextSystem,
    ) {
        let gutter_changed = self.numbered != style.line_numbers && !self.rows.is_empty();
        self.numbered = style.line_numbers;
        let (inset, padding, edge) = if style.multiline {
            let inset = if self.numbered {
                let digits = (doc.line(doc.count() - 1) + 1).ilog10() + 1;
                px(24. + style.size * 0.7 * digits.max(2) as f32)
            } else {
                px(8.)
            };
            (inset, px(8.), px(10.))
        } else {
            (px(2.), px(0.), px(2.))
        };
        self.height = px((style.size * 1.55).ceil());
        let width = (bounds.size.width - inset - edge).max(px(1.));
        let available = (bounds.size.height - padding * 2.).max(px(1.));
        let count = if style.multiline {
            ((available / self.height) as usize).clamp(1, MAX_ROWS)
        } else {
            1
        };
        let y = if style.multiline {
            padding
        } else {
            (bounds.size.height - self.height) / 2.
        };
        self.area = Bounds::new(
            bounds.origin + point(inset, y),
            size(width, self.height * count),
        );
        let following = self.following.take().is_some();
        let report_scroll = !following && (self.pending != 0 || self.reveal);
        if self.bounds != bounds && !following && !gutter_changed {
            self.reveal |=
                self.rows.is_empty() || self.rows.iter().any(|row| row.contains(self.caret(doc)));
        }
        // Rewrap around the original top byte, not the caret. Keep that byte
        // across repeated toggles so rounding to row starts cannot drift up.
        if following
            || report_scroll
            || self.scrolled
            || self.rows.is_empty()
            || self.bounds != bounds
        {
            self.gutter_anchor = None;
        } else if gutter_changed {
            self.gutter_anchor.get_or_insert(self.top);
        }
        self.bounds = bounds;
        let layout = Layout {
            doc,
            style,
            system,
            width,
        };
        let top = layout.locate(Caret::new(self.gutter_anchor.unwrap_or(self.top)));
        let top = layout.walk(top, std::mem::take(&mut self.pending));
        self.rows = layout.visible(top, count);
        let caret = self.caret(doc);
        if self.reveal && !self.rows.iter().any(|row| row.contains(caret)) {
            let row = layout.locate(caret);
            let top = if caret.byte <= self.rows[0].start() {
                row
            } else {
                layout.walk(row, 1 - count as isize)
            };
            self.rows = layout.visible(top, count);
        }
        self.scrolled |= report_scroll && self.top != self.rows[0].start();
        self.top = self.rows[0].start();
        if style.wrap {
            self.width = width;
            self.x = px(0.);
        } else {
            for row in &self.rows {
                self.width = self.width.max(row.part.line.width() + px(4.));
            }
            if self.reveal {
                if let Some(row) = self.rows.iter().find(|r| r.contains(caret)) {
                    let x = row.x(caret.byte);
                    self.x = self.x.min(x).max(x - width + px(3.));
                }
            }
            self.x = self.x.clamp(px(0.), (self.width - width).max(px(0.)));
        }
        self.reveal = false;
        self.bars = [None, None];
        if style.multiline {
            let first = self.rows[0].position();
            let last = self.rows.last().unwrap();
            let visible = last.position() + 1. / last.part.starts.len() as f32 - first;
            let total = doc.count() as f32;
            let v = Bounds::new(
                point(bounds.right() - px(8.), bounds.top()),
                size(px(6.), available),
            );
            self.bars[0] = Bar::new(
                v,
                true,
                visible / total,
                first / (total - visible).max(0.001),
            );
            let h = Bounds::new(
                point(self.area.left(), bounds.bottom() - px(7.)),
                size(width, px(5.)),
            );
            self.bars[1] = Bar::new(
                h,
                false,
                width / self.width,
                self.x / (self.width - width).max(px(1.)),
            );
        }
    }
    pub fn paint(
        &self,
        doc: &Buffer,
        style: &Style,
        focused: bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        let chrome = style.theme.chrome;
        if self.numbered {
            for (i, row) in self.rows.iter().enumerate() {
                let id = row.part.id;
                if row.soft_start() {
                    continue;
                }
                let number = (doc.line(id) + 1).to_string();
                let color = if focused && doc.line(id) == doc.line(doc.part(doc.sel.head)) {
                    chrome.accent
                } else {
                    chrome.text_muted
                };
                let run = TextRun {
                    color: rgb(color.hex()).into(),
                    ..style.run(number.len())
                };
                let label = window.text_system().shape_line(
                    number.into(),
                    px(style.size * 0.85),
                    &[run],
                    None,
                );
                let origin = point(self.area.left() - px(12.) - label.width(), self.origin(i).y);
                let _ = label.paint(origin, self.height, TextAlign::Left, None, window, cx);
            }
        }
        window.with_content_mask(Some(ContentMask { bounds: self.area }), |window| {
            let selection = doc.sel.range();
            if !selection.is_empty() {
                for bounds in self.rectangles(selection.clone()) {
                    window.paint_quad(fill(bounds, rgb(chrome.selection_bg.hex())));
                }
            }
            for (i, row) in self.rows.iter().enumerate() {
                if row.index != 0 && i != 0 {
                    continue;
                }
                let origin = self.origin(i) - point(px(0.), self.height * row.index);
                let _ = row
                    .part
                    .line
                    .paint(origin, self.height, TextAlign::Left, None, window, cx);
            }
            if let Some(marked) = &doc.marked {
                // The IME's selected conversion clause gets a thicker line.
                // Keep both strokes inside the same row mask as the text.
                let clause = marked.start.max(selection.start)..marked.end.min(selection.end);
                for (range, thickness) in [(marked.clone(), px(1.)), (clause, px(2.))] {
                    if range.is_empty() {
                        continue;
                    }
                    for mut bounds in self.fragments(range, false) {
                        bounds.origin.y = bounds.bottom() - px(1.) - thickness;
                        bounds.size.height = thickness;
                        window.paint_quad(fill(bounds, rgb(chrome.accent.hex())));
                    }
                }
            }
            if focused && selection.is_empty() {
                for bounds in self.rectangles(selection) {
                    window.paint_quad(fill(bounds, rgb(chrome.accent.hex())));
                }
            }
        });
        for bar in self.bars.iter().flatten() {
            window.paint_quad(fill(bar.thumb, rgb(chrome.scrollbar_thumb.hex())));
        }
    }
}

impl Style {
    fn run(&self, len: usize) -> TextRun {
        TextRun {
            len,
            font: input_font(self.font.clone(), cfg!(target_os = "windows")),
            color: rgb(self.theme.chrome.text.hex()).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        }
    }
}

fn input_font(family: gpui::SharedString, windows: bool) -> gpui::Font {
    let mut face = font(family);
    if windows {
        // Keep the chosen code font for Latin text; don't leave CJK fallback
        // entirely to DirectWrite. Reuse the list across all shaped rows.
        static FALLBACKS: std::sync::OnceLock<gpui::FontFallbacks> = std::sync::OnceLock::new();
        if face.family.as_ref() == ".SystemUIFont" || face.family.is_empty() {
            face.family = "Microsoft YaHei UI".into();
        }
        face.fallbacks = Some(
            FALLBACKS
                .get_or_init(|| {
                    gpui::FontFallbacks::from_fonts(vec![
                        "Microsoft YaHei UI".into(),
                        "Yu Gothic UI".into(),
                        "Malgun Gothic".into(),
                        "Microsoft JhengHei UI".into(),
                    ])
                })
                .clone(),
        );
    }
    face
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_fallback_keeps_explicit_monospace_family() {
        let ui = input_font(".SystemUIFont".into(), true);
        assert_eq!(ui.family.as_ref(), "Microsoft YaHei UI");
        let code = input_font("Consolas".into(), true);
        assert_eq!(code.family.as_ref(), "Consolas");
        assert_eq!(
            code.fallbacks.unwrap().fallback_list()[0],
            "Microsoft YaHei UI"
        );
        assert_eq!(
            input_font(".SystemUIFont".into(), false),
            gpui::Font::default()
        );
    }

    #[test]
    fn tab_expansion_round_trips_document_offsets() {
        // One column of source per tab, four spaces in the shaped run.
        let part = Part {
            id: 1,
            start: 7,
            end: 14,
            line: WrappedLine::default(),
            tabs: vec![(7, 0), (11, 7)],
            starts: vec![7],
            continuation: false,
            continued: false,
        };
        for byte in 7..=14 {
            assert_eq!(part.source(part.display(byte)), byte);
        }
        assert_eq!(part.source(1), 7);
        assert_eq!(part.source(3), 8);
        assert_eq!(part.source(10), 12);
    }

    #[test]
    fn scrollbar_uses_thumb_offset_and_clamps_at_both_edges() {
        let bar = Bar::new(
            Bounds::new(point(px(0.), px(5.)), size(px(6.), px(100.))),
            true,
            0.25,
            0.5,
        )
        .unwrap();
        let pt = point(px(1.), px(47.));
        let grab = bar.grab(pt);
        assert_eq!(bar.fraction(pt, grab), 0.5);
        assert_eq!(bar.fraction(point(px(1.), px(-5.)), grab), 0.);
        assert_eq!(bar.fraction(point(px(1.), px(120.)), grab), 1.);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn source_line_numbers_reclaim_width_and_preserve_the_wrapped_top() {
        use super::super::buffer::Selection;
        let system = WindowTextSystem::new(std::sync::Arc::new(gpui::TextSystem::new(
            gpui_platform::current_platform(true).text_system(),
        )));
        let mut style = Style {
            theme: mdview::theme::Theme::light(),
            font: ".SystemUIFont".into(),
            size: 14.,
            multiline: true,
            line_numbers: true,
            wrap: true,
            read_only: false,
        };
        let mut doc = Buffer::new(format!(
            "{}{}",
            "row\n".repeat(120),
            "中文 🙂 source text ".repeat(100)
        ));
        let selection = Selection { anchor: 3, head: 0 };
        doc.select(selection);
        let mut view = Viewport::default();
        let bounds = Bounds::new(point(px(15.), px(20.)), size(px(240.), px(120.)));
        view.follow(&doc, ReadingTop::Line(121, 0.5));
        view.layout(bounds, &doc, &style, &system);
        let numbered = view.area;
        let margin = point(bounds.left() + px(1.), numbered.top() + px(1.));
        let anchor = view.top;
        assert!(view.rows[0].soft_start());
        assert!(view.in_gutter(margin));

        // Native IME queries may arrive before the next paint.
        style.line_numbers = false;
        view.ensure_layout(None, &doc, &style, &system);
        assert_eq!(view.area.left(), bounds.left() + px(8.));
        assert!(view.area.size.width > numbered.size.width);
        assert!(!view.in_gutter(margin));
        assert_eq!(view.native_hit(margin, &doc), Some(doc.utf16(view.top)));
        assert!(view.rows[0].contains(Caret::new(anchor)));
        view.layout(bounds, &doc, &style, &system);
        style.line_numbers = true;
        view.ensure_layout(None, &doc, &style, &system);
        assert_eq!(view.area, numbered);
        assert!(view.in_gutter(margin));
        assert_eq!(view.top, anchor);
        assert_eq!(doc.sel, selection);
        assert!(!view.take_scroll());

        // A real scroll replaces the old anchor, even with the caret visible.
        view.scroll(point(px(0.), -view.height));
        view.layout(bounds, &doc, &style, &system);
        assert!(view.take_scroll());
        let scrolled = view.top;
        assert!(scrolled > anchor);
        doc.select(Selection::caret(view.rows.last().unwrap().start()));
        style.line_numbers = false;
        view.layout(bounds, &doc, &style, &system);
        assert!(view.rows[0].contains(Caret::new(scrolled)));
        assert!(!view.take_scroll());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn candidate_tracks_utf16_preedit_wrap_scroll_and_resize_before_paint() {
        let system = WindowTextSystem::new(std::sync::Arc::new(gpui::TextSystem::new(
            gpui_platform::current_platform(true).text_system(),
        )));
        let mut style = Style {
            theme: mdview::theme::Theme::light(),
            font: ".SystemUIFont".into(),
            size: 14.,
            multiline: true,
            line_numbers: true,
            wrap: true,
            read_only: false,
        };
        let mut doc = Buffer::new("前🙂\n\t".into());
        let mut view = Viewport::default();
        let mut bounds = Bounds::new(point(px(45.), px(30.)), size(px(220.), px(110.)));
        view.layout(bounds, &doc, &style, &system);
        doc.preedit(Some(5..5), &"拼音 a 日本語 한글 🙂 ".repeat(15), None, true);
        view.invalidate();
        let marked = doc.units(doc.marked.clone().unwrap());
        let selection = gpui::UTF16Selection {
            range: doc.units(doc.sel.range()),
            reversed: false,
        };
        let candidate = |view: &Viewport| {
            gpui::PlatformInputHandler::compute_ime_candidate_bounds(
                Some(marked.clone()),
                &selection,
                |range| view.native_bounds(range, &doc),
            )
            .unwrap()
        };
        view.ensure_layout(Some(bounds), &doc, &style, &system);
        let caret = view.native_bounds(selection.range.clone(), &doc).unwrap();
        let anchor = candidate(&view);
        assert_eq!(anchor.top(), caret.top());
        assert_eq!(anchor.left(), view.area.left());
        assert_eq!(
            view.native_hit(caret.origin, &doc),
            Some(selection.range.end)
        );
        assert!(view.native_selection(marked.clone(), &doc).len() > 1);
        style.wrap = false;
        view.restyle(&doc);
        view.ensure_layout(Some(bounds), &doc, &style, &system);
        assert!(view.x > px(0.));
        assert_eq!(candidate(&view).left(), view.area.left());
        bounds.origin.x += px(20.);
        view.ensure_layout(Some(bounds), &doc, &style, &system);
        assert_eq!(candidate(&view).left(), anchor.left() + px(20.));
    }

    // Linux's headless platform supplies the real desktop text shaper without
    // opening a window. Other desktop platforms may require a main-thread app.
    #[cfg(target_os = "linux")]
    #[test]
    fn native_wrapping_hit_testing_and_large_document_reveal() {
        use super::super::buffer::Selection;
        let system = WindowTextSystem::new(std::sync::Arc::new(gpui::TextSystem::new(
            gpui_platform::current_platform(true).text_system(),
        )));
        let mut style = Style {
            theme: mdview::theme::Theme::dark(),
            font: ".SystemUIFont".into(),
            size: 14.,
            multiline: true,
            line_numbers: true,
            wrap: true,
            read_only: false,
        };
        let mut doc = Buffer::new(format!(
            "\t中文 🙂 {}\n{}",
            "long text ".repeat(50),
            "more\n".repeat(25_000)
        ));
        let mut view = Viewport::default();
        let bounds = Bounds::new(point(px(15.), px(20.)), size(px(270.), px(120.)));
        view.layout(bounds, &doc, &style, &system);
        assert!(view.rows.len() < 10);
        let end = view.navigate(&doc, &style, &system, "end");
        assert!(end.upstream);
        assert_eq!(end.byte, view.rows[1].start());
        assert_eq!(view.hit(view.origin(1), &doc).unwrap().byte, end.byte);
        assert_eq!(
            view.rectangles(end.byte..end.byte)[0].top(),
            view.origin(1).y
        );
        view.upstream = true;
        assert_eq!(
            view.rectangles(end.byte..end.byte)[0].top(),
            view.origin(0).y
        );
        style.wrap = false;
        doc.select(Selection::caret(doc.start(1) - 1));
        view.invalidate();
        view.layout(bounds, &doc, &style, &system);
        assert!(view.x > px(0.));
        assert_eq!(view.rows[1].start(), doc.start(1));
        assert!(view.rectangles(doc.sel.range())[0].right() <= view.area.right());
        doc.select(Selection::caret(doc.text.len()));
        view.reveal = true;
        view.layout(bounds, &doc, &style, &system);
        assert_eq!(view.rows.last().unwrap().start(), doc.text.len());
        assert_eq!(view.x, px(0.));
        assert_eq!(view.rectangles(doc.sel.range()).len(), 1);
        assert_eq!(view.reading_top(&doc), ReadingTop::End);
        assert!(view.take_scroll());
        let top = view.top;
        view.scroll(point(px(0.), view.height));
        view.layout(bounds, &doc, &style, &system);
        assert!(view.top < top);
        let top = view.top;
        view.restyle(&doc);
        style.wrap = true;
        view.layout(bounds, &doc, &style, &system);
        assert_eq!(view.top, top);
        let selection = doc.sel.range();
        view.follow(&doc, ReadingTop::Line(12_345, 0.));
        let mut resized = bounds;
        resized.size.width = px(310.);
        view.layout(resized, &doc, &style, &system);
        assert_eq!(view.reading_top(&doc), ReadingTop::Line(12_345, 0.));
        assert!(!view.take_scroll());
        assert_eq!(doc.sel.range(), selection);
        view.follow(&doc, ReadingTop::Line(1, 0.5));
        view.layout(bounds, &doc, &style, &system);
        assert!(matches!(view.reading_top(&doc), ReadingTop::Line(1, f) if f > 0.35 && f <= 0.51));
        view.follow(&doc, ReadingTop::End);
        view.layout(bounds, &doc, &style, &system);
        assert_eq!(view.reading_top(&doc), ReadingTop::End);
        assert_eq!(
            view.native_hit(bounds.origin - point(px(5.), px(0.)), &doc),
            None
        );
    }
}
