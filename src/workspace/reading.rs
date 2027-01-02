//! Only user movement selects a leader. ListState::scroll_to never fires its
//! wheel callback and Viewport::follow suppresses the corresponding input event.
use super::*;
use crate::note_input::ReadingTop;

#[derive(Default)]
pub(in crate::app) struct Reading {
    source_leads: bool,
    // Until the new width has been measured, a second mode change must use the
    // original source coordinate, not the temporary top of an unmeasured block.
    restoring: Option<ReadingTop>,
    follow: Option<Task<()>>,
    settle: Option<Task<()>>,
}

fn span(lines: &[usize], ix: usize, total: usize) -> (usize, usize) {
    let start = lines.get(ix).copied().unwrap_or(1);
    let next = lines
        .get(ix + 1)
        .copied()
        .unwrap_or(total.saturating_add(1));
    (start, next.saturating_sub(start).max(1))
}

fn at_offset(lines: &[usize], ix: usize, total: usize, fraction: f32) -> ReadingTop {
    let (start, length) = span(lines, ix, total);
    let line = fraction.clamp(0., 1.) * length as f32;
    ReadingTop::Line(start + line.floor() as usize, line.fract())
}

fn target(lines: &[usize], total: usize, line: usize, fraction: f32) -> (usize, f32) {
    let ix = block_for_line(lines, line);
    let (start, length) = span(lines, ix, total);
    let offset = (line.saturating_sub(start) as f32 + fraction) / length as f32;
    (ix, offset.clamp(0., 0.9999))
}

impl MdViewApp {
    fn preview_top(&self) -> ReadingTop {
        let offset = self.list_state.logical_scroll_top();
        if offset.item_ix == 0 && offset.offset_in_item <= px(0.) {
            return ReadingTop::Line(1, 0.);
        }
        if offset.item_ix >= self.workspace.lines.len()
            || self.list_state.is_scrolled_to_end() == Some(true)
        {
            return ReadingTop::End;
        }
        let height = self
            .list_state
            .bounds_for_item(offset.item_ix)
            .map_or(px(self.estimated_item_height), |b| b.size.height);
        at_offset(
            &self.workspace.lines,
            offset.item_ix,
            self.document.stats.line_count,
            offset.offset_in_item / height.max(px(1.)),
        )
    }

    pub(super) fn reading_top(&self, cx: &App) -> ReadingTop {
        if let Some(top) = self
            .workspace
            .preview_pending
            .or(self.workspace.reading.restoring)
        {
            return top;
        }
        if self.view_mode() == View::Source
            || (self.view_mode() == View::Split && self.workspace.reading.source_leads)
        {
            if let Some(input) = self.tab().and_then(|t| t.input.as_ref()) {
                return input.read(cx).reading_top();
            }
        }
        self.preview_top()
    }

    pub(super) fn position_preview(&self, top: ReadingTop) {
        match top {
            ReadingTop::End => self.list_state.scroll_to_end(),
            ReadingTop::Line(line, fraction) => {
                let (item_ix, progress) = target(
                    &self.workspace.lines,
                    self.document.stats.line_count,
                    line,
                    fraction,
                );
                // A far jump first brings the block into the measured window.
                // The trailing update below applies its real height, not an
                // estimate which could overshoot many short blocks.
                let offset_in_item = self
                    .list_state
                    .bounds_for_item(item_ix)
                    .map_or(px(0.), |b| b.size.height * progress);
                self.list_state.scroll_to(ListOffset {
                    item_ix,
                    offset_in_item,
                });
            }
        }
    }

    fn position_source(&self, top: ReadingTop, cx: &mut Context<Self>) {
        if let Some(input) = self.tab().and_then(|t| t.input.as_ref()) {
            input.update(cx, |input, cx| input.scroll_to_top(top, cx));
        }
    }

    pub(super) fn restore_reading(&mut self, top: ReadingTop, cx: &mut Context<Self>) {
        // Blank source lines have no preview blocks. Keep the restored source
        // authoritative until a genuine preview gesture chooses a new leader.
        self.workspace.reading = Reading {
            source_leads: self.view_mode() == View::Split,
            ..Reading::default()
        };
        if self.view_mode() != View::Preview {
            self.position_source(top, cx);
        }
        self.workspace.preview_pending = None;
        if self.view_mode() != View::Source {
            if self.workspace.preview_stale {
                self.workspace.preview_pending = Some(top);
            } else {
                self.restore_preview(top, cx);
            }
        }
    }

    pub(super) fn restore_preview(&mut self, top: ReadingTop, cx: &mut Context<Self>) {
        self.position_preview(top);
        self.workspace.reading.restoring = Some(top);
        self.workspace.reading.settle = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(120))
                .await;
            let _ = this.update(cx, |view, cx| {
                if let Some(top) = view.workspace.reading.restoring.take() {
                    view.position_preview(top);
                    cx.notify();
                }
            });
        }));
    }

    fn follow_leader(&self, cx: &mut Context<Self>) {
        if self.view_mode() != View::Split {
            return;
        }
        let top = self.reading_top(cx);
        if self.workspace.reading.source_leads {
            self.position_preview(top);
            cx.notify();
        } else {
            self.position_source(top, cx);
        }
    }

    pub(in crate::app) fn preview_scrolled(&mut self, cx: &mut Context<Self>) {
        self.pane_scrolled(false, cx);
    }

    pub(super) fn pane_scrolled(&mut self, source: bool, cx: &mut Context<Self>) {
        // This can run in the ListState wheel handler while GPUI still holds
        // a mutable borrow of the list. Only inspect the list in the timer.
        if self.workspace.preview_pending.is_some() {
            if source {
                self.workspace.preview_pending = self
                    .tab()
                    .and_then(|tab| tab.input.as_ref())
                    .map(|i| i.read(cx).reading_top());
            }
            return;
        }
        if self.view_mode() != View::Split {
            self.workspace.reading = Reading::default();
            return;
        }
        let reading = &mut self.workspace.reading;
        reading.source_leads = source;
        reading.restoring = None;
        if reading.follow.is_none() {
            reading.follow = Some(cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let _ = this.update(cx, |view, cx| {
                    view.workspace.reading.follow = None;
                    view.follow_leader(cx);
                });
            }));
        }
        reading.settle = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            let _ = this.update(cx, |view, cx| view.follow_leader(cx));
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_progress_round_trips_in_long_code_tables_and_wrapped_lines() {
        let lines = [1, 3, 131, 163, 165];
        for (line, offset) in [(1, 0.), (64, 0.25), (131, 0.), (153, 0.5), (165, 0.75)] {
            let (ix, fraction) = target(&lines, 165, line, offset);
            assert_eq!(
                at_offset(&lines, ix, 165, fraction),
                ReadingTop::Line(line, offset)
            );
        }
    }

    #[test]
    fn degenerate_and_stale_coordinates_are_bounded() {
        assert_eq!(target(&[], 0, 1, 0.), (0, 0.));
        assert_eq!(target(&[4, 4, 6], 7, 1, 0.), (0, 0.));
        assert_eq!(target(&[4, 4, 6], 7, 4, 0.), (1, 0.));
        assert!(target(&[4], 7, 999, 0.).1 < 1.);
        assert_eq!(at_offset(&[4, 4, 6], 0, 7, 0.5), ReadingTop::Line(4, 0.5));
    }
}
