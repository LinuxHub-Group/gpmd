//! The vault returns a newest-first, immutable snapshot. Only index it on open;
//! translating a visible row back to a record must never involve a path lookup.
use super::*;
use crate::app::folder::controls::{button, tip};
use std::time::{SystemTime, UNIX_EPOCH};
use vault::Kind;

const ROW_HEIGHT: f32 = 48.;
const TABS: [&str; 3] = ["Drafts", "History", "Trash"];

#[derive(Default)]
struct Section {
    count: usize,
    groups: Vec<Vec<usize>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Version {
    record: usize,
    previous: Option<usize>,
    number: usize,
    total: usize,
}

#[derive(Default)]
struct Index {
    sections: [Section; 3],
    active: usize,
    expanded: HashSet<usize>,
    rows: Vec<Version>,
}

impl Index {
    fn new<'a>(entries: impl Iterator<Item = (Kind, &'a Path)>) -> Self {
        let mut index = Self::default();
        let mut groups = HashMap::new();
        // First occurrence orders the groups by their most recent version. Use
        // the entire relative Path, not a basename or lossy display string.
        for (record, (kind, path)) in entries.enumerate() {
            let tab = match kind {
                Kind::Draft => 0,
                Kind::History => 1,
                Kind::Trash => 2,
            };
            let section = &mut index.sections[tab];
            section.count += 1;
            let group = groups.entry((tab, path)).or_insert_with(|| {
                section.groups.push(Vec::new());
                section.groups.len() - 1
            });
            section.groups[*group].push(record);
        }
        index.active = index.sections.iter().position(|s| s.count > 0).unwrap_or(0);
        index.refresh();
        index
    }

    fn select(&mut self, tab: usize) {
        self.active = tab;
        self.refresh();
    }

    fn toggle(&mut self, latest: usize) {
        if !self.expanded.remove(&latest) {
            self.expanded.insert(latest);
        }
        self.refresh();
    }

    fn refresh(&mut self) {
        self.rows.clear();
        for versions in &self.sections[self.active].groups {
            let expanded = self.expanded.contains(&versions[0]);
            for (position, &record) in versions.iter().enumerate() {
                self.rows.push(Version {
                    record,
                    previous: versions.get(position + 1).copied(),
                    number: versions.len() - position,
                    total: versions.len(),
                });
                if !expanded {
                    break;
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Operation {
    Restore,
    Discard,
}

struct Browser {
    root: PathBuf,
    records: Arc<Vec<vault::Record>>,
    index: Index,
    scroll: UniformListScrollHandle,
    pending: Option<(Operation, Version)>,
}

fn relative<'a>(root: &Path, path: &'a Path) -> &'a Path {
    path.strip_prefix(root).unwrap_or(path)
}

fn size_label(bytes: usize, previous: Option<usize>) -> String {
    let size = format_byte_size(bytes);
    let Some(previous) = previous else {
        return size;
    };
    let sign = match bytes.cmp(&previous) {
        std::cmp::Ordering::Less => "-",
        std::cmp::Ordering::Equal => "",
        std::cmp::Ordering::Greater => "+",
    };
    format!(
        "{size} ({sign}{})",
        format_byte_size(bytes.abs_diff(previous))
    )
}

// Use a stable timestamp, not an age that becomes stale while the dialog is
// idle. Gregorian conversion via March-based 400-year eras (civil_from_days).
fn timestamp(time: SystemTime) -> String {
    let seconds = match time.duration_since(UNIX_EPOCH) {
        Ok(d) => i128::from(d.as_secs()),
        Err(e) => {
            -i128::from(e.duration().as_secs()) - i128::from(e.duration().subsec_nanos() != 0)
        }
    };
    let days = seconds.div_euclid(86_400) + 719_468;
    let era = days.div_euclid(146_097);
    let day = days.rem_euclid(146_097);
    let year = (day - day / 1460 + day / 36524 - day / 146096) / 365;
    let doy = day - (365 * year + year / 4 - year / 100);
    let month = (5 * doy + 2) / 153;
    let day = doy - (153 * month + 2) / 5 + 1;
    let year = era * 400 + year + i128::from(month >= 10);
    let month = if month < 10 { month + 3 } else { month - 9 };
    let clock = seconds.rem_euclid(86_400);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",
        clock / 3600,
        clock / 60 % 60,
        clock % 60
    )
}

impl Browser {
    fn metadata(&self, version: Version) -> String {
        let record = &self.records[version.record];
        let previous = version.previous.map(|i| self.records[i].note_bytes());
        format!(
            "v{} of {} · {} · {}",
            version.number,
            version.total,
            timestamp(record.modified),
            size_label(record.note_bytes(), previous)
        )
    }

    fn row(
        &self,
        state: &Entity<Self>,
        row: usize,
        theme: Theme,
        compact: bool,
    ) -> gpui::Stateful<gpui::Div> {
        let version = self.index.rows[row];
        let c = theme.chrome;
        let muted = hsla_from_rgb(c.text_muted);
        let record = &self.records[version.record];
        let path = relative(&self.root, &record.path).display().to_string();
        let metadata = self.metadata(version);
        let latest = version.number == version.total;
        let expandable = latest && version.total > 1;
        let expanded = self.index.expanded.contains(&version.record);
        let info = div()
            .id("version")
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .gap(px(5.))
            .rounded(px(5.))
            .tooltip(tip(theme, format!("{path}\n{metadata}")))
            .when(!latest, |el| el.pl(px(20.)))
            .when(expandable, |el| {
                let state = state.clone();
                let icon = if expanded {
                    Icon::ChevronDown
                } else {
                    Icon::ChevronRight
                };
                el.cursor_pointer()
                    .role(gpui::Role::Button)
                    .aria_label(if expanded {
                        "Hide older versions"
                    } else {
                        "Show older versions"
                    })
                    .hover(move |s| s.bg(hsla_from_rgb(c.hover_bg)))
                    .on_click(move |_, _, cx| {
                        state.update(cx, |view, cx| {
                            view.index.toggle(version.record);
                            if !expanded {
                                view.scroll
                                    .scroll_to_item(row + 1, gpui::ScrollStrategy::Nearest);
                            }
                            cx.notify();
                        });
                    })
                    .child(icon_svg(icon, 15., muted))
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(path),
                            )
                            .when(expandable, |el| {
                                el.child(
                                    div()
                                        .flex_none()
                                        .text_size(px(11.5))
                                        .text_color(muted)
                                        .child(format!("{} older", version.total - 1)),
                                )
                            }),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.))
                            .text_color(muted)
                            .child(metadata),
                    ),
            );
        let action = |id, label, icon, operation| {
            let state = state.clone();
            let control = if compact {
                button(theme, id, icon, label)
            } else {
                dialog_button(theme, id, label, false).px(px(8.))
            };
            control.on_click(move |_, _, cx| {
                state.update(cx, |view, cx| {
                    view.pending = Some((operation, version));
                    cx.notify();
                });
            })
        };
        div()
            .id(("recovery-item", version.record))
            .w_full()
            .h(px(ROW_HEIGHT))
            .flex()
            .items_center()
            .gap(px(4.))
            .border_b_1()
            .border_color(hsla_from_rgb(c.border_subtle))
            .child(info)
            .when(record.kind == Kind::Draft, |el| {
                el.child(action(
                    "discard",
                    "Discard…",
                    Icon::Trash,
                    Operation::Discard,
                ))
            })
            .child(
                action(
                    "restore",
                    "Restore copy…",
                    Icon::RotateCcw,
                    Operation::Restore,
                )
                .text_color(hsla_from_rgb(c.accent)),
            )
    }
}

impl MdViewApp {
    pub(super) fn render_recovery(
        &self,
        root: &Path,
        records: &Arc<Vec<vault::Record>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        // The window owns the index only for this open snapshot. Cancelling a
        // confirmation preserves the selected tab, expansion and scroll offset.
        let state = window.use_keyed_state(
            ("recovery-browser", self.workspace.epoch as usize),
            cx,
            |_, _| Browser {
                root: root.to_owned(),
                records: records.clone(),
                index: Index::new(records.iter().map(|r| (r.kind, relative(root, &r.path)))),
                scroll: UniformListScrollHandle::new(),
                pending: None,
            },
        );
        let browser = state.read(cx);
        if let Some((operation, version)) = browser.pending {
            return self.recovery_confirmation(&state, operation, version, cx);
        }
        let theme = self.theme;
        let c = theme.chrome;
        let muted = hsla_from_rgb(c.text_muted);
        let path = root.display().to_string();
        let mut tabs = div().flex().flex_wrap().gap(px(4.));
        for (tab, label) in TABS.iter().copied().enumerate() {
            let selected = browser.index.active == tab;
            let count = browser.index.sections[tab].count;
            let state = state.clone();
            tabs = tabs.child(
                dialog_button(theme, label, label, false)
                    .px(px(8.))
                    .gap(px(5.))
                    .aria_toggled(if selected {
                        gpui::Toggled::True
                    } else {
                        gpui::Toggled::False
                    })
                    .when(selected, |el| {
                        el.bg(hsla_from_rgb(c.active_bg))
                            .text_color(hsla_from_rgb(c.accent))
                    })
                    .child(div().text_size(px(11.5)).child(count.to_string()))
                    .on_click(move |_, _, cx| {
                        state.update(cx, |view, cx| {
                            if view.index.active != tab {
                                view.index.select(tab);
                                view.scroll = UniformListScrollHandle::new();
                                cx.notify();
                            }
                        });
                    }),
            );
        }
        let count = browser.index.rows.len();
        let mut panel = dialog_panel(theme, 720., "Recovery")
            .child(
                div()
                    .id("recovery-root")
                    .truncate()
                    .text_size(px(12.5))
                    .text_color(muted)
                    .tooltip(tip(theme, path.clone()))
                    .child(path),
            )
            .child(tabs);
        if count == 0 {
            let empty = [
                "No drafts here.",
                "No pre-save backups here.",
                "Trash is empty.",
            ];
            panel = panel.child(
                div()
                    .py(px(16.))
                    .text_size(px(13.))
                    .child(empty[browser.index.active]),
            );
        } else {
            let height = (f32::from(window.viewport_size().height) - 260.)
                .clamp(ROW_HEIGHT, 480.)
                .min(count as f32 * ROW_HEIGHT);
            let compact = f32::from(window.viewport_size().width) < 610.;
            let rows = state.clone();
            let list = uniform_list("local-recovery", count, move |range, _, cx| {
                let browser = rows.read(cx);
                range
                    .map(|ix| browser.row(&rows, ix, theme, compact))
                    .collect()
            })
            .size_full()
            .pr(px(SCROLLBAR_TRACK_SIZE + 2.))
            .track_scroll(&browser.scroll);
            panel = panel.child(
                div()
                    .relative()
                    .w_full()
                    .h(px(height))
                    .overflow_hidden()
                    .child(list)
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .right_0()
                            .bottom_0()
                            .w(px(SCROLLBAR_TRACK_SIZE))
                            .child(VerticalScrollbar::new(
                                "recovery-scrollbar",
                                browser.scroll.0.borrow().base_handle.clone(),
                                ScrollbarPalette::from_chrome(&c),
                            )),
                    ),
            );
        }
        let hint = if browser.index.active == 1 {
            "Pre-save backups. Sizes compare with the previous backup."
        } else {
            "Restore creates a new file. Originals stay unchanged."
        };
        dialog_overlay(
            panel.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.))
                            .text_color(muted)
                            .child(hint),
                    )
                    .child(
                        dialog_button(theme, "cancel-dialog", "Close", false).on_click(
                            cx.listener(|this, _, window, cx| this.dismiss_dialog(window, cx)),
                        ),
                    ),
            ),
        )
    }

    fn recovery_confirmation(
        &self,
        state: &Entity<Browser>,
        operation: Operation,
        version: Version,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let browser = state.read(cx);
        let root = browser.root.clone();
        // Clone the precise vault token, including its private slot and digest.
        // The worker rechecks it even if another process replaces this draft.
        let record = browser.records[version.record].clone();
        let (title, submit, warning) = match operation {
            Operation::Restore => (
                "Restore this version?",
                "Restore copy",
                if record.has_pdf() {
                    "Creates a new file and restores its staged attachments, including PDF files. The original stays unchanged."
                } else {
                    "Creates a new file. The original and this backup stay unchanged."
                },
            ),
            Operation::Discard => (
                "Permanently discard this draft?",
                "Discard draft",
                "This draft and its staged attachments will be removed. This cannot be undone.",
            ),
        };
        let theme = self.theme;
        let path = relative(&root, &record.path).display().to_string();
        let details = format!("{} · {}", record.kind, browser.metadata(version));
        let state = state.clone();
        dialog_overlay(
            dialog_panel(theme, 520., title)
                .child(
                    div()
                        .id("recovery-target")
                        .truncate()
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .tooltip(tip(theme, record.path.display().to_string()))
                        .child(path),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(hsla_from_rgb(theme.chrome.text_muted))
                        .child(details),
                )
                .child(div().text_size(px(13.)).child(warning))
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .flex_wrap()
                        .gap(px(8.))
                        .child(
                            dialog_button(theme, "cancel-dialog", "Cancel", false).on_click(
                                move |_, _, cx| {
                                    state.update(cx, |view, cx| {
                                        view.pending = None;
                                        cx.notify();
                                    });
                                },
                            ),
                        )
                        .child(
                            dialog_button(theme, "confirm-dialog", submit, true).on_click(
                                cx.listener(move |this, _, window, cx| match operation {
                                    Operation::Restore => this.restore_record(
                                        root.clone(),
                                        record.clone(),
                                        window,
                                        cx,
                                    ),
                                    Operation::Discard => {
                                        this.discard_record(record.clone(), window, cx)
                                    }
                                }),
                            ),
                        ),
                ),
        )
    }

    fn discard_record(
        &mut self,
        record: vault::Record,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_dialog(window, cx);
        self.work(
            "Removing draft…",
            window,
            cx,
            move || {
                vault::discard_recovered_draft(&record)?;
                let remaining = vault::has_draft(&record.path);
                Ok((record.path, remaining))
            },
            |this, (path, remaining), window, cx| {
                if let Some(tab) = this.tab_mut().filter(|t| t.path == path) {
                    tab.recovered = remaining;
                }
                this.show_recovery(window, cx);
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn visible(index: &Index) -> Vec<usize> {
        index.rows.iter().map(|v| v.record).collect()
    }

    #[test]
    fn separate_kinds_and_paths_keep_newest_first_and_original_record_ids() {
        let root = Path::new("library");
        let a = relative(root, Path::new("library/中文/笔记.md"));
        let b = relative(root, Path::new("library/资料/笔记.md"));
        assert_eq!(a, Path::new("中文/笔记.md"));
        let mut index = Index::new(
            [
                (Kind::History, b),
                (Kind::Draft, a),
                (Kind::History, a),
                (Kind::Trash, a),
                (Kind::History, b),
                (Kind::Draft, a),
                (Kind::History, a),
                (Kind::History, b),
            ]
            .into_iter(),
        );
        assert_eq!(index.sections.each_ref().map(|s| s.count), [2, 5, 1]);
        assert_eq!(visible(&index), [1]);
        assert_eq!(index.rows[0].previous, Some(5));
        index.toggle(1);
        assert_eq!(visible(&index), [1, 5]);
        index.select(1);
        assert_eq!(visible(&index), [0, 2]);
        assert_eq!(index.rows[0].previous, Some(4));
        index.toggle(0);
        assert_eq!(visible(&index), [0, 4, 7, 2]);
        let selected = index.rows[1];
        assert_eq!(
            selected,
            Version {
                record: 4,
                previous: Some(7),
                number: 2,
                total: 3
            }
        );
        assert_eq!(index.rows[2].previous, None);
        index.toggle(0);
        assert_eq!(visible(&index), [0, 2]);
        assert_eq!(selected.record, 4);
        index.select(2);
        assert_eq!(visible(&index), [3]);
        assert_eq!(index.rows[0].previous, None);
        index.select(0);
        assert_eq!(visible(&index), [1, 5]);
    }

    #[test]
    fn empty_snapshot_is_safe_and_history_only_opens_on_history() {
        assert!(Index::new(std::iter::empty()).rows.is_empty());
        let mut index = Index::new((0..512).map(|_| (Kind::History, Path::new("n.md"))));
        assert_eq!(index.active, 1);
        assert_eq!(visible(&index), [0]);
        index.toggle(0);
        assert_eq!(index.rows.len(), 512);
        assert_eq!(index.rows[511].number, 1);
        assert_eq!(index.rows[511].previous, None);
    }

    #[test]
    fn sizes_compare_to_the_next_older_version_including_shrinkage_and_zero() {
        assert_eq!(size_label(0, None), "0 B");
        assert_eq!(size_label(1024, Some(1023)), "1.0 KB (+1 B)");
        assert_eq!(size_label(5, Some(1029)), "5 B (-1.0 KB)");
        assert_eq!(size_label(8, Some(8)), "8 B (0 B)");
    }

    #[test]
    fn utc_labels_handle_leap_days_and_pre_epoch_times() {
        assert_eq!(timestamp(UNIX_EPOCH), "1970-01-01 00:00:00 UTC");
        assert_eq!(
            timestamp(UNIX_EPOCH - Duration::from_millis(1)),
            "1969-12-31 23:59:59 UTC"
        );
        assert_eq!(
            timestamp(UNIX_EPOCH + Duration::from_secs(951_827_696)),
            "2000-02-29 12:34:56 UTC"
        );
    }
}
