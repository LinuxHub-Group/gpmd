//! Document coordinates are UTF-8 bytes. Only the platform text service sees UTF-16.
use std::{
    collections::VecDeque,
    ops::Range,
    time::{Duration, Instant},
};
use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};

// A pathological single line (e.g. a data URI) must not turn a viewport paint
// into a multi-megabyte shaping operation, even with ordinary wrapping disabled.
const PART_BYTES: usize = 8192;
pub(crate) const MAX_EDITOR_BYTES: usize = 4 * 1024 * 1024;
const HISTORY_BYTES: usize = 8 * 1024 * 1024;
const HISTORY_EDITS: usize = 512;
const INDENT: &str = "  ";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Selection {
    pub anchor: usize,
    pub head: usize,
}

impl Selection {
    pub fn caret(at: usize) -> Self {
        Self {
            anchor: at,
            head: at,
        }
    }
    pub fn range(self) -> Range<usize> {
        self.head.min(self.anchor)..self.head.max(self.anchor)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Start {
    // The editor is bounded at 4 MiB (disk comparison views at 32 MiB).
    // Both UTF-16 units and line numbers are bounded by the UTF-8 byte count.
    // Keep each part at 12 bytes even on 64-bit hosts; do all external range
    // and slice operations in usize, including arbitrarily large IME requests.
    byte: u32,
    utf16: u32,
    line: u32,
}

const _: () = assert!(MAX_EDITOR_BYTES < u32::MAX as usize);

// Long ASCII stretches (data URIs and logs) need no scalar-by-scalar
// conversion. Keep the exact UTF-16 count on mixed and non-BMP text.
fn utf16_len(text: &str) -> usize {
    if text.is_ascii() {
        text.len()
    } else {
        text.encode_utf16().count()
    }
}

// The first part of each logical line and any safety continuations. Include a
// trailing empty line: it is a real caret destination, not a split terminator.
fn index(text: &str, mut start: Start, parts: &mut Vec<Start>) {
    for line in text.split_inclusive('\n') {
        let mut rest = line;
        while rest.len() > PART_BYTES {
            // Probe only the boundary rather than walking every grapheme in
            // a giant data URI. Keep combining sequences and CRLF together.
            let cut = rest.ceil_char_boundary(PART_BYTES);
            let mut cursor = GraphemeCursor::new(cut, rest.len(), true);
            let n = if cursor.is_boundary(rest, 0).unwrap_or(true) {
                cut
            } else {
                cursor
                    .next_boundary(rest, 0)
                    .ok()
                    .flatten()
                    .unwrap_or(rest.len())
            };
            if n == rest.len() || &rest[n..] == "\n" || &rest[n..] == "\r\n" {
                break;
            }
            parts.push(start);
            start.byte += n as u32;
            start.utf16 += utf16_len(&rest[..n]) as u32;
            rest = &rest[n..];
        }
        parts.push(start);
        start.byte += rest.len() as u32;
        start.utf16 += utf16_len(rest) as u32;
        start.line += 1;
    }
    if text.is_empty() || text.ends_with('\n') {
        parts.push(start);
    }
}

pub(super) fn byte_at(text: &str, units: usize) -> usize {
    if units >= text.len() {
        return text.len();
    }
    if text.as_bytes()[..units].is_ascii() {
        return units;
    }
    let mut remaining = units;
    for (i, c) in text.char_indices() {
        if remaining == 0 {
            return i;
        }
        remaining = remaining.saturating_sub(c.len_utf16());
    }
    text.len()
}

pub(super) fn clean(text: &str, multiline: bool) -> String {
    let text = text.replace("\r\n", "\n");
    if multiline {
        text.replace('\r', "\n")
    } else {
        text.replace(['\r', '\n'], " ")
    }
}

struct Edit {
    at: usize,
    removed: String,
    inserted: String,
    before: Selection,
    after: Selection,
}

impl Edit {
    fn cost(&self) -> usize {
        self.removed.len() + self.inserted.len()
    }
}

#[derive(Default)]
struct History {
    undo: VecDeque<Edit>,
    redo: Vec<Edit>,
    bytes: usize,
    typed: Option<Instant>,
    composition: Option<Edit>,
}

impl History {
    fn push(&mut self, edit: Edit, typing: bool) {
        if edit.removed == edit.inserted {
            return;
        }
        self.bytes -= self.redo.drain(..).map(|edit| edit.cost()).sum::<usize>();
        self.bytes += edit.cost();
        let join = typing
            && self
                .typed
                .is_some_and(|time| time.elapsed() < Duration::from_millis(750))
            && self
                .undo
                .back()
                .is_some_and(|prev| prev.after == edit.before && prev.inserted.len() < 1024);
        self.typed = typing.then(Instant::now);
        if join {
            let prev = self.undo.back_mut().unwrap();
            prev.inserted.push_str(&edit.inserted);
            prev.after = edit.after;
        } else {
            self.undo.push_back(edit);
        }
        while self.undo.len() > HISTORY_EDITS || self.bytes > HISTORY_BYTES {
            self.bytes -= self.undo.pop_front().unwrap().cost();
        }
    }
}

pub(super) struct Buffer {
    pub text: String,
    pub sel: Selection,
    pub marked: Option<Range<usize>>,
    pub rejected: Option<&'static str>,
    parts: Vec<Start>,
    history: History,
}

impl Buffer {
    pub fn new(text: String) -> Self {
        assert!(text.len() < u32::MAX as usize, "input exceeds index range");
        let mut parts = Vec::new();
        index(&text, Start::default(), &mut parts);
        Self {
            text,
            parts,
            sel: Selection::default(),
            marked: None,
            rejected: None,
            history: History::default(),
        }
    }

    pub fn count(&self) -> usize {
        self.parts.len()
    }
    pub fn part(&self, at: usize) -> usize {
        self.parts.partition_point(|p| p.byte as usize <= at) - 1
    }
    pub fn line(&self, part: usize) -> usize {
        self.parts[part].line as usize
    }
    pub fn start(&self, part: usize) -> usize {
        self.parts
            .get(part)
            .map_or(self.text.len(), |p| p.byte as usize)
    }
    pub fn first(&self, line: usize) -> usize {
        self.parts.partition_point(|p| (p.line as usize) < line)
    }
    pub fn line_range(&self, at: usize) -> Range<usize> {
        let line = self.line(self.part(at));
        self.start(self.first(line))..self.start(self.first(line + 1))
    }
    pub fn part_text(&self, part: usize) -> &str {
        let raw = &self.text[self.start(part)..self.start(part + 1)];
        raw.strip_suffix("\r\n")
            .or_else(|| raw.strip_suffix('\n'))
            .unwrap_or(raw)
    }
    pub fn utf16(&self, byte: usize) -> usize {
        let p = self.parts[self.part(byte)];
        p.utf16 as usize + utf16_len(&self.text[p.byte as usize..byte])
    }
    pub fn units(&self, range: Range<usize>) -> Range<usize> {
        self.utf16(range.start)..self.utf16(range.end)
    }
    fn byte(&self, utf16: usize) -> usize {
        let i = self.parts.partition_point(|p| p.utf16 as usize <= utf16) - 1;
        let p = self.parts[i];
        let start = p.byte as usize;
        start
            + byte_at(
                &self.text[start..self.start(i + 1)],
                utf16 - p.utf16 as usize,
            )
    }
    pub fn bytes(&self, range: Range<usize>) -> Range<usize> {
        self.byte(range.start)..self.byte(range.end.max(range.start))
    }
    pub fn select_utf16(&mut self, range: Range<usize>) {
        let sel = Selection {
            anchor: self.byte(range.start),
            head: self.byte(range.end),
        };
        // A system selection inside the preedit is not a commit. Moving out
        // must retire the mark or the next insertion will replace stale text.
        if self
            .marked
            .as_ref()
            .is_some_and(|mark| sel.range().start >= mark.start && sel.range().end <= mark.end)
        {
            self.sel = sel;
        } else {
            self.select(sel);
        }
    }
    pub fn target(&self, explicit: Option<Range<usize>>) -> Range<usize> {
        explicit
            .map(|range| self.bytes(range))
            .or_else(|| self.marked.clone())
            .unwrap_or_else(|| self.sel.range())
    }
    pub fn adjacent(&self, at: usize, forward: bool, word: bool) -> usize {
        if forward {
            let rest = &self.text[at..];
            if word {
                return rest
                    .unicode_word_indices()
                    .next()
                    .map_or(self.text.len(), |(i, w)| at + i + w.len());
            }
            at + rest.graphemes(true).next().map_or(0, str::len)
        } else {
            let rest = &self.text[..at];
            if word {
                return rest
                    .unicode_word_indices()
                    .next_back()
                    .map_or(0, |(i, _)| i);
            }
            rest.grapheme_indices(true)
                .next_back()
                .map_or(0, |(i, _)| i)
        }
    }
    pub fn word_at(&self, at: usize) -> Range<usize> {
        let part = self.part(at);
        let start = self.start(part);
        let text = self.part_text(part);
        let index = (at - start).min(text.len().saturating_sub(1));
        text.split_word_bound_indices()
            .find(|(i, s)| i + s.len() > index)
            .map_or(at..at, |(i, s)| start + i..start + i + s.len())
    }

    // Only rescan touched lines. Shift the untouched suffix by the edit's
    // byte / UTF-16 / newline deltas, without rescanning its contents.
    fn splice(&mut self, range: Range<usize>, replacement: &str) {
        let first = self.first(self.line(self.part(range.start)));
        let next = self.first(self.line(self.part(range.end)) + 1);
        let origin = self.parts[first];
        let end = self.start(next) - range.len() + replacement.len();
        self.text.replace_range(range, replacement);
        let mut updated = Vec::new();
        index(&self.text[origin.byte as usize..end], origin, &mut updated);
        if next < self.count() {
            let old = self.parts[next];
            let new = updated.pop().unwrap(); // first start of the unchanged suffix
            if old != new {
                for part in &mut self.parts[next..] {
                    part.byte = part.byte - old.byte + new.byte;
                    part.utf16 = part.utf16 - old.utf16 + new.utf16;
                    part.line = part.line - old.line + new.line;
                }
            }
        }
        self.parts.splice(first..next, updated);
        // Undoing a line-heavy paste should not pin tens of MiB until the
        // tab closes. Leave room for new lines and avoid shrinking on normal edits.
        if self.parts.capacity() > 256 * 1024 && self.parts.capacity() / 4 > self.parts.len() {
            self.parts.shrink_to(self.parts.len() + 1024);
        }
    }

    pub fn unmark(&mut self) {
        self.marked = None;
        if let Some(mut edit) = self.history.composition.take() {
            edit.after = self.sel;
            self.history.push(edit, false);
        }
    }
    pub fn select(&mut self, sel: Selection) {
        self.unmark();
        self.history.typed = None;
        self.sel = sel;
    }

    pub fn preedit(
        &mut self,
        range: Option<Range<usize>>,
        raw: &str,
        selection: Option<Range<usize>>,
        multiline: bool,
    ) -> bool {
        let range = self.target(range);
        if raw.is_empty() {
            // An empty preedit is not a request to erase a normal selection.
            return self.marked.as_ref() == Some(&range) && self.cancel_preedit();
        }
        let text = clean(raw, multiline);
        // The replacement range is document-relative, the selection is
        // relative to the *incoming* string (before CRLF normalization).
        let offset = |units| {
            let end = byte_at(raw, units);
            range.start + end - raw[..end].matches("\r\n").count()
        };
        let after = selection.map_or_else(
            || Selection::caret(range.start + text.len()),
            |sel| Selection {
                anchor: offset(sel.start),
                head: offset(sel.end),
            },
        );
        self.replace(range, &text, after, true, false)
    }

    fn cancel_preedit(&mut self) -> bool {
        let Some(edit) = self.history.composition.take() else {
            return false;
        };
        self.marked = None;
        self.sel = edit.before;
        let changed = edit.inserted != edit.removed;
        if changed {
            self.splice(edit.at..edit.at + edit.inserted.len(), &edit.removed);
        }
        changed
    }

    // Only for key events delivered to the field with a mark still active.
    // Normally the platform consumes these and sends preedit/commit callbacks.
    // Some(false) means the key was handled without changing document text.
    pub fn composition_key(&mut self, key: &str) -> Option<bool> {
        let mark = self.marked.clone()?;
        match key {
            "enter" | "return" => {
                self.sel = Selection::caret(mark.end);
                self.unmark();
                Some(false)
            }
            "escape" => Some(self.cancel_preedit()),
            "backspace" | "delete" => {
                let mut remove = self.sel.range();
                if remove.is_empty() {
                    if key == "backspace" {
                        remove.start = self.adjacent(remove.start, false, false).max(mark.start);
                    } else {
                        remove.end = self.adjacent(remove.end, true, false).min(mark.end);
                    }
                }
                if remove.is_empty() || remove.start < mark.start || remove.end > mark.end {
                    return Some(false);
                }
                if remove == mark {
                    return Some(self.cancel_preedit());
                }
                let mut text = self.text[mark.clone()].to_owned();
                text.replace_range(remove.start - mark.start..remove.end - mark.start, "");
                Some(self.replace(mark, &text, Selection::caret(remove.start), true, false))
            }
            _ => None,
        }
    }

    // Keep all preedit updates and the final IME commit in one undo unit.
    pub fn replace(
        &mut self,
        range: Range<usize>,
        text: &str,
        after: Selection,
        mark: bool,
        typing: bool,
    ) -> bool {
        // Reject the whole edit before touching history or selection. A
        // partial paste can lose content and leave an unrecoverable draft.
        self.rejected =
            if (self.text.len() - range.len()).saturating_add(text.len()) > MAX_EDITOR_BYTES {
                Some("Edit not applied: the source editor limit is 4 MiB.")
            } else if text
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\t' | '\n'))
            {
                Some("Edit not applied: text contains unsupported control characters.")
            } else {
                None
            };
        if self.rejected.is_some() {
            return false;
        }
        if self.marked.as_ref() != Some(&range) {
            self.unmark();
        }
        let mut edit = self.history.composition.take().unwrap_or_else(|| Edit {
            at: range.start,
            removed: self.text[range.clone()].to_string(),
            inserted: String::new(),
            before: self.sel,
            after,
        });
        let changed = &self.text[range.clone()] != text;
        if changed {
            self.splice(range.clone(), text);
        }
        edit.after = after;
        edit.inserted = text.to_owned();
        self.sel = after;
        let joinable = typing
            && self.marked.is_none()
            && range.is_empty()
            && edit.before.range().is_empty()
            && range.start == edit.before.head
            && text.len() <= 4
            && text.chars().count() == 1
            && !text.contains(char::is_whitespace);
        self.marked = (mark && !text.is_empty()).then_some(range.start..range.start + text.len());
        if self.marked.is_some() {
            self.history.composition = Some(edit);
        } else {
            self.history.push(edit, joinable);
        }
        changed
    }

    pub fn insert(&mut self, range: Range<usize>, text: &str, typing: bool) -> bool {
        // GPUI's Linux backends also signal cancellation by replacing the
        // entire marked range with an empty string, without an unmark call.
        if typing && text.is_empty() && self.marked.as_ref() == Some(&range) {
            return self.cancel_preedit();
        }
        let after = Selection::caret(range.start + text.len());
        self.replace(range, text, after, false, typing)
    }
    pub fn undo(&mut self, redo: bool) -> bool {
        self.unmark();
        self.history.typed = None;
        if redo {
            let Some(edit) = self.history.redo.pop() else {
                return false;
            };
            self.splice(edit.at..edit.at + edit.removed.len(), &edit.inserted);
            self.sel = edit.after;
            self.history.undo.push_back(edit);
        } else {
            let Some(edit) = self.history.undo.pop_back() else {
                return false;
            };
            self.splice(edit.at..edit.at + edit.inserted.len(), &edit.removed);
            self.sel = edit.before;
            self.history.redo.push(edit);
        }
        true
    }

    pub fn indent(&mut self, outdent: bool) -> bool {
        let selected = self.sel.range();
        if !outdent && !self.text[selected.clone()].contains('\n') {
            return self.insert(selected, INDENT, false);
        }
        let start = self.line_range(selected.start).start;
        let last = self
            .line_range(selected.end.saturating_sub(1).max(selected.start))
            .start;
        let mut output = String::new();
        let mut end = start;
        let mut after = self.sel;
        let mut at = start;
        loop {
            let line = &self.text[at..];
            let remove = if !outdent {
                0
            } else if line.starts_with('\t') {
                1
            } else {
                line.bytes()
                    .take(INDENT.len())
                    .take_while(|b| *b == b' ')
                    .count()
            };
            let prefix = if outdent { "" } else { INDENT };
            output.push_str(&self.text[end..at]);
            output.push_str(prefix);
            end = at + remove;
            for pos in [&mut after.head, &mut after.anchor] {
                let shifted_start = start + output.len() - prefix.len();
                if *pos >= shifted_start {
                    *pos = (*pos).saturating_sub(remove).max(shifted_start) + prefix.len();
                }
            }
            if at == last {
                break;
            }
            at += line.find('\n').unwrap() + 1;
        }
        self.replace(start..end, &output, after, false, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "manual edit latency probe; see docs/reading-bench.md"]
    fn benchmark_index_pressure() {
        use std::hint::black_box;
        const N: usize = 3 * 1024 * 1024;
        let dir = std::path::PathBuf::from(std::env::var_os("GPMD_READING_FIXTURES").unwrap());
        let mixed = std::fs::read_to_string(dir.join("03-mixed.md")).unwrap();
        assert_eq!(mixed.len(), N);
        for (name, body) in [
            ("mixed", mixed),
            ("one_line", "x".repeat(N)),
            ("short_lines", "1\n".repeat(N / 2)),
            ("blank_lines", "\n".repeat(N)),
        ] {
            for middle in [false, true] {
                let mut doc = Buffer::new(body.clone());
                let mut plain = body.clone();
                let pos = if middle {
                    body.floor_char_boundary(N / 2)
                } else {
                    0
                };
                doc.select(Selection::caret(pos));
                let mut edits = Vec::with_capacity(100);
                let mut moves = Vec::with_capacity(100);
                for i in 0..105 {
                    let at = doc.sel.head;
                    let start = Instant::now();
                    plain.insert(at, '中');
                    black_box(&plain);
                    let moved = start.elapsed();
                    let start = Instant::now();
                    assert!(doc.insert(at..at, "中", true));
                    black_box(&doc);
                    let elapsed = start.elapsed();
                    if i >= 5 {
                        edits.push(elapsed);
                        moves.push(moved);
                    }
                }
                assert_eq!(plain, doc.text);
                assert_eq!(doc.utf16(doc.text.len()), plain.encode_utf16().count());
                edits.sort_unstable();
                moves.sort_unstable();
                eprintln!("{name} middle={middle} parts={} index_bytes={} edit_p50={:?} p95={:?} max={:?} plain_p50={:?}",
                    doc.count(), doc.parts.capacity() * std::mem::size_of::<Start>(),
                    edits[49], edits[94], edits[99], moves[49]);
            }
        }
    }

    #[test]
    fn compact_coordinates_survive_bulk_paste_undo_and_large_ime_offsets() {
        assert_eq!(std::mem::size_of::<Start>(), 12);
        let mut doc = Buffer::new("A🙂中".into());
        let paste = "\n".repeat(300_000);
        assert!(doc.insert(1..1, &paste, false));
        assert_eq!(doc.count(), 300_001);
        assert_eq!(doc.units(300_001..300_005), 300_001..300_003);
        assert_eq!(doc.bytes(300_003..usize::MAX), 300_005..300_008);
        assert_eq!(doc.part(usize::MAX), 300_000);
        assert_eq!(doc.first(usize::MAX), doc.count());
        assert!(doc.undo(false));
        assert_eq!(doc.text, "A🙂中");
        assert!(doc.parts.capacity() < 2048);
        assert!(doc.undo(true));
        assert_eq!(doc.line(doc.part(doc.text.len())), 300_000);
        assert_eq!(doc.utf16(doc.text.len()), 300_004);
    }

    #[test]
    fn index_tracks_utf16_newlines_and_trailing_empty_lines() {
        let mut doc = Buffer::new("A🙂\r\n漢\n".into());
        assert_eq!(doc.count(), 3);
        assert_eq!(doc.part_text(0), "A🙂");
        assert_eq!(doc.bytes(1..3), 1..5);
        assert_eq!(doc.bytes(2..usize::MAX), 5..doc.text.len());
        assert_eq!(doc.units(7..10), 5..6);
        assert_eq!(doc.line_range(11), 11..11);
        assert!(doc.insert(1..7, "中文\n\n", false));
        assert_eq!(doc.part_text(2), "漢");
        assert_eq!(doc.utf16(doc.text.len()), 7);
        assert!(doc.undo(false));
        assert_eq!(doc.text, "A🙂\r\n漢\n");
        assert_eq!(doc.utf16(doc.text.len()), 7);
    }

    #[test]
    fn preedit_uses_relative_utf16_and_undo_restores_replaced_selection() {
        let mut doc = Buffer::new("A🙂Z".into());
        let original = Selection { anchor: 5, head: 1 };
        doc.select(original);
        doc.preedit(Some(1..3), "é🙂", Some(1..3), true);
        assert_eq!(doc.sel.range(), 3..7);
        assert_eq!(doc.target(None), 1..7);
        doc.replace(doc.target(None), "zhong", Selection::caret(6), true, false);
        doc.insert(doc.target(None), "中", true);
        assert_eq!(doc.text, "A中Z");
        assert!(doc.marked.is_none());
        assert!(doc.undo(false));
        assert_eq!(doc.text, "A🙂Z");
        assert_eq!(doc.sel, original);
        assert!(!doc.undo(false));
        assert!(doc.undo(true));
        assert_eq!(doc.text, "A中Z");
    }

    #[test]
    fn cancelled_composition_does_not_pollute_history() {
        let mut doc = Buffer::new(String::new());
        doc.replace(0..0, "pin", Selection::caret(3), true, false);
        doc.replace(doc.target(None), "", Selection::default(), true, false);
        assert!(doc.marked.is_none());
        assert!(doc.text.is_empty());
        assert!(!doc.undo(false));
    }

    #[test]
    fn native_selection_tracks_normalized_preedit_and_exiting_the_mark() {
        let mut doc = Buffer::new("🙂前後".into());
        doc.preedit(Some(3..3), "日\r\n🙂한", Some(3..5), true);
        assert_eq!(doc.text, "🙂前日\n🙂한後");
        assert_eq!(doc.units(doc.sel.range()), 5..7);
        assert_eq!(doc.units(doc.marked.clone().unwrap()), 3..8);
        doc.select_utf16(7..8);
        assert_eq!(&doc.text[doc.sel.range()], "한");
        assert!(doc.marked.is_some());
        doc.select_utf16(0..2);
        assert!(doc.marked.is_none());
        assert_eq!(&doc.text[doc.target(None)], "🙂");
    }

    #[test]
    fn escape_and_native_cancellation_restore_reversed_selection_and_redo() {
        for cancel in ["escape", "empty mark", "empty replacement"] {
            let mut doc = Buffer::new("甲🙂乙".into());
            let original = Selection { anchor: 7, head: 3 };
            doc.select(original);
            doc.insert(doc.target(None), "新", false);
            assert!(doc.undo(false));
            assert!(!doc.preedit(None, "", None, false));
            assert!(doc.preedit(None, "にほん", None, false));
            match cancel {
                "escape" => assert_eq!(doc.composition_key(cancel), Some(true)),
                "empty mark" => assert!(doc.preedit(None, "", None, false)),
                _ => assert!(doc.insert(doc.target(Some(1..4)), "", true)),
            }
            assert_eq!(doc.text, "甲🙂乙");
            assert_eq!(doc.sel, original);
            assert!(doc.marked.is_none());
            assert!(!doc.undo(false));
            assert!(doc.undo(true));
            assert_eq!(doc.text, "甲新乙");
        }
    }

    #[test]
    fn composition_deletion_is_scoped_and_enter_commits_one_undo_unit() {
        let mut doc = Buffer::new("前後".into());
        doc.preedit(Some(1..1), "한👩‍💻かな", Some(6..8), true);
        assert_eq!(doc.composition_key("backspace"), Some(true));
        assert_eq!(doc.text, "前한👩‍💻後");
        assert_eq!(doc.composition_key("delete"), Some(false));
        assert_eq!(doc.composition_key("backspace"), Some(true));
        assert_eq!(doc.text, "前한後");
        doc.select_utf16(1..1);
        assert_eq!(doc.composition_key("backspace"), Some(false));
        assert_eq!(doc.composition_key("enter"), Some(false));
        assert!(doc.marked.is_none());
        assert_eq!(doc.sel, Selection::caret(6));
        assert_eq!(doc.composition_key("enter"), None);
        assert!(doc.undo(false));
        assert_eq!(doc.text, "前後");
        assert!(!doc.undo(false));
        assert!(doc.undo(true));
        assert_eq!(doc.sel, Selection::caret(6));
    }

    #[test]
    fn graphemes_and_words_are_navigation_units() {
        let doc = Buffer::new("e\u{301}👩‍💻\r\nword  next".into());
        let mut i = 0;
        for g in ["e\u{301}", "👩‍💻", "\r\n"] {
            let next = doc.adjacent(i, true, false);
            assert_eq!(&doc.text[i..next], g);
            assert_eq!(doc.adjacent(next, false, false), i);
            i = next;
        }
        assert_eq!(doc.word_at(i + 1), i..i + 4);
        assert_eq!(doc.adjacent(i + 4, true, true), doc.text.len());
        assert_eq!(doc.adjacent(doc.text.len(), false, true), i + 6);
    }

    #[test]
    fn oversized_or_binary_edits_are_rejected_atomically() {
        let mut doc = Buffer::new("原文".into());
        for text in ["bad\0paste", &"x".repeat(MAX_EDITOR_BYTES)] {
            assert!(!doc.insert(0..3, text, false));
            assert!(doc.rejected.is_some());
            assert_eq!(doc.text, "原文");
            assert!(!doc.undo(false));
        }
        assert!(doc.insert(3..3, "始", false));
        assert!(doc.rejected.is_none());
        assert_eq!(doc.text, "原始文");
    }

    #[test]
    fn indentation_preserves_direction_and_excludes_next_line() {
        let mut doc = Buffer::new("甲\n乙\n丙".into());
        let sel = Selection { anchor: 8, head: 0 };
        doc.select(sel);
        assert!(doc.indent(false));
        assert_eq!(doc.text, "  甲\n  乙\n丙");
        assert_eq!(
            doc.sel,
            Selection {
                anchor: 12,
                head: 2
            }
        );
        assert!(doc.indent(true));
        assert_eq!(doc.text, "甲\n乙\n丙");
        assert_eq!(doc.sel, sel);
        assert!(doc.undo(false));
        assert_eq!(doc.text, "  甲\n  乙\n丙");
        doc.select(Selection::caret(1));
        doc.indent(true);
        assert_eq!(doc.sel, Selection::default());
        assert!(!doc.undo(true));
    }

    #[test]
    fn typing_groups_but_selection_and_other_edits_break_groups() {
        let mut doc = Buffer::new(String::new());
        for c in ["a", "b", "c"] {
            doc.insert(doc.target(None), c, true);
        }
        doc.select(Selection::caret(3));
        doc.insert(3..3, "d", true);
        assert!(doc.undo(false));
        assert_eq!(doc.text, "abc");
        assert!(doc.undo(false));
        assert!(doc.text.is_empty());
        for _ in 0..HISTORY_EDITS + 2 {
            doc.insert(0..0, "a", false);
        }
        assert_eq!(doc.history.undo.len(), HISTORY_EDITS);
        assert_eq!(doc.history.bytes, HISTORY_EDITS);
    }

    #[test]
    fn long_lines_split_only_for_display() {
        let first = "🇹🇼繁體中文".repeat(1600);
        let mut doc = Buffer::new(format!("{first}\nend"));
        assert!(doc.count() > 3);
        let last = doc.first(1);
        assert_eq!(doc.line(last - 1), 0);
        assert_eq!(doc.start(last), first.len() + 1);
        assert_eq!(doc.line_range(PART_BYTES + 1), 0..first.len() + 1);
        let boundary = doc.start(1);
        assert!(first.grapheme_indices(true).any(|(i, _)| i == boundary));
        doc.insert(boundary..boundary, "🙂\n", false);
        assert_eq!(doc.part_text(doc.first(2)), "end");
        assert!(doc.undo(false));
        assert_eq!(doc.text, format!("{first}\nend"));
    }

    #[test]
    fn incremental_line_index_matches_rebuilding_after_arbitrary_edits() {
        let mut doc = Buffer::new("中文\n标题\n".into());
        let mut state = 42usize;
        let mut next = || {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            state
        };
        let snippets = [
            "\n", "猫", "\r\n", "", "\n🧋\n", "a\nb\nc", "aaa", "e\u{301}",
        ];
        for _ in 0..500 {
            let n = doc.utf16(doc.text.len()) + 1;
            let (a, b) = (next() % n, next() % n);
            let range = doc.bytes(a.min(b)..a.max(b));
            doc.insert(range, snippets[next() % snippets.len()], false);
            let mut rebuilt = Vec::new();
            index(&doc.text, Start::default(), &mut rebuilt);
            assert_eq!(doc.parts, rebuilt);
            for i in doc
                .text
                .char_indices()
                .map(|(i, _)| i)
                .chain([doc.text.len()])
            {
                assert_eq!(doc.byte(doc.utf16(i)), i);
            }
        }
    }

    #[test]
    fn prompt_is_single_line_and_markdown_paste_preserves_tabs() {
        assert_eq!(clean("A\r\nB\rC\nD", false), "A B C D");
        assert_eq!(clean("A\r\n\tB\rC\nD", true), "A\n\tB\nC\nD");
    }
}
