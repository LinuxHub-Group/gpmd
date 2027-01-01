use super::*;
use std::time::Instant;

const DRAFT_IDLE: Duration = Duration::from_millis(600);
const DRAFT_INTERVAL: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(super) struct DraftQueue {
    pending: Option<DraftDeadline>,
    in_flight: bool,
    task: Option<Task<()>>,
}

struct DraftDeadline {
    limit: Instant,
    due: Instant,
    revision: u64,
}

impl DraftQueue {
    // One timer per burst. Typing can move the quiet deadline, never the
    // maximum delay. Expiry snapshots the latest edit, not the first one.
    fn schedule(&mut self, now: Instant, revision: u64) -> bool {
        if let Some(pending) = &mut self.pending {
            pending.due = pending.limit.min(now + DRAFT_IDLE);
            pending.revision = revision;
            return false;
        }
        self.pending = Some(DraftDeadline {
            limit: now + DRAFT_INTERVAL,
            due: now + DRAFT_IDLE,
            revision,
        });
        // A slow writer will pick up the newest request when it finishes.
        !self.in_flight
    }

    fn poll(&mut self, now: Instant) -> Option<Result<u64, Duration>> {
        let pending = self.pending.as_ref()?;
        if pending.due > now {
            return Some(Err(pending.due - now));
        }
        self.in_flight = true;
        self.pending.take().map(|deadline| Ok(deadline.revision))
    }

    fn finished(&mut self, now: Instant) -> Option<Duration> {
        self.in_flight = false;
        self.pending
            .as_ref()
            .map(|next| next.due.saturating_duration_since(now))
    }
}

impl Tab {
    // A disk snapshot owns a distinct recovery slot. Cleanup of the old
    // slot can finish independently of edits against the new base.
    pub(super) fn replace_base(&mut self, base: Snapshot) {
        self.backup = DraftQueue::default();
        self.gate = Arc::default();
        self.base = Some(base);
    }
}

// Protected by the same lock as publication. A queued snapshot may lag
// ordinary typing, but never overwrite a newer backup, cleanup or discard.
#[derive(Default)]
pub(super) struct BackupOrder {
    latest: u64,
    discarded: Option<u64>,
}

impl BackupOrder {
    fn claim(&mut self, revision: u64) -> bool {
        if revision < self.latest || self.discarded == Some(revision) {
            return false;
        }
        self.latest = revision;
        true
    }
}

#[test]
fn draft_deadline_tracks_the_last_edit_but_does_not_starve() {
    let start = Instant::now();
    let at = |ms| start + Duration::from_millis(ms);
    let mut queue = DraftQueue::default();
    assert!(queue.schedule(start, 1));
    assert!(!queue.schedule(at(450), 2));
    assert_eq!(queue.poll(at(600)), Some(Err(Duration::from_millis(450))));
    assert_eq!(queue.poll(at(1050)), Some(Ok(2)));
    assert_eq!(queue.finished(at(1100)), None);
    assert!(queue.schedule(at(1200), 3));
    for n in 1..=20 {
        assert!(!queue.schedule(at(1200 + n * 100), 3 + n));
    }
    assert_eq!(queue.poll(at(3200)), Some(Ok(23)));
    assert!(!queue.schedule(at(3250), 24));
    assert_eq!(queue.finished(at(3350)), Some(Duration::from_millis(500)));
    assert_eq!(queue.poll(at(3850)), Some(Ok(24)));
    // Three seconds of edits while the previous write is still running:
    // no additional worker, then one immediate snapshot of the latest edit.
    for n in 1..=30 {
        assert!(!queue.schedule(at(3850 + n * 100), 24 + n));
    }
    assert_eq!(queue.finished(at(6860)), Some(Duration::ZERO));
    assert_eq!(queue.poll(at(6860)), Some(Ok(54)));
    assert_eq!(queue.finished(at(6870)), None);
}

pub(super) struct ManualSave {
    gate: Arc<DraftGate>,
    editor_revision: Option<u64>,
}

impl ManualSave {
    pub(super) fn has_newer_edits(&self, tab: &Tab, cx: &App) -> bool {
        Arc::ptr_eq(&self.gate, &tab.gate)
            && self.editor_revision != tab.input.as_ref().map(|i| i.read(cx).content_revision())
    }
}

/// A complete, immutable input to a worker. The serial gate prevents a late
/// autosnapshot from resurrecting a draft the user already saved or discarded.
pub(super) struct Write {
    pub path: PathBuf,
    pub base: Snapshot,
    pub text: Arc<str>,
    pub pending: Vec<Attachment>,
    gate: Arc<DraftGate>,
    revision: u64,
}

impl Write {
    pub fn now(tab: &Tab, cx: &App) -> Self {
        let text = tab
            .input
            .as_ref()
            .map(|input| Arc::from(input.read(cx).text()))
            .unwrap_or_else(|| tab.base().text.clone());
        Self::new(tab, text)
    }

    fn new(tab: &Tab, text: Arc<str>) -> Self {
        Self {
            path: tab.path.clone(),
            base: tab.base().clone(),
            text,
            pending: tab.pending.clone(),
            gate: tab.gate.clone(),
            revision: tab.gate.revision.load(Ordering::Acquire),
        }
    }

    pub fn matches_tab(&self, tab: &Tab, cx: &App) -> bool {
        Arc::ptr_eq(&self.gate, &tab.gate)
            && tab
                .input
                .as_ref()
                .is_some_and(|input| input.read(cx).text() == self.text.as_ref())
    }

    pub fn current(&self) -> io::Result<()> {
        if self.gate.revision.load(Ordering::Acquire) != self.revision {
            return Err(io::Error::other(
                "Draft changed while writing. Please try again.",
            ));
        }
        Ok(())
    }

    pub fn backup(&self) -> io::Result<()> {
        self.current()?;
        self.queued_backup()?;
        self.current()
    }

    fn queued_backup(&self) -> io::Result<()> {
        self.publish_in_order(|| {
            if self.text == self.base.text {
                vault::discard_draft(&self.path, &self.base)
            } else {
                self.store_draft(&self.base)
            }
        })
    }

    fn publish_in_order(&self, publish: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
        let mut order = self
            .gate
            .writer
            .lock()
            .map_err(|_| io::Error::other("Draft worker stopped"))?;
        if order.claim(self.revision) {
            // A delayed cleanup is destructive: after Redo the existing
            // draft may already be the best copy of the editor contents.
            // Check under the writer lock, not when the task is enqueued.
            if self.text == self.base.text {
                self.current()?;
            }
            publish()?;
        }
        Ok(())
    }

    pub(super) fn shutdown_backup(&self, newer_than_save: bool) -> io::Result<()> {
        if !newer_than_save {
            return self.backup();
        }
        // OS quit can race either side of discard(). This immutable snapshot
        // must not share its slot or freshness gate with the older Save. Even
        // Undo to the previous base is a real change relative to that Save.
        self.store_draft(&self.base.independent_draft())
    }

    fn store_draft(&self, base: &Snapshot) -> io::Result<()> {
        let assets: Vec<_> = paste::referenced(&self.text, &self.pending)
            .into_iter()
            .map(|a| (a.url(), a.bytes()))
            .collect();
        vault::backup_draft(&self.path, base, &self.text, &assets)
    }

    pub fn discard(&self) -> io::Result<()> {
        self.retire_with(|| vault::discard_draft(&self.path, &self.base))
    }

    fn retire_with(&self, remove: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
        let mut order = self
            .gate
            .writer
            .lock()
            .map_err(|_| io::Error::other("Draft worker stopped"))?;
        self.gate
            .revision
            .compare_exchange(
                self.revision,
                self.revision.wrapping_add(1),
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .map_err(|_| io::Error::other("The draft changed; close cancelled."))?;
        let next = self.revision.wrapping_add(1);
        order.latest = next;
        remove()?;
        // OS quit can capture a dirty tab after removal but before the UI
        // receives the result. That new snapshot must not recreate this slot.
        order.discarded = Some(next);
        Ok(())
    }

    pub(super) fn check_publication(&self, root: Option<&Path>) -> io::Result<()> {
        self.current()?;
        if !root.is_some_and(|dir| self.path.starts_with(dir))
            && self.pending.iter().any(Attachment::is_pdf)
            && paste::referenced(&self.text, &self.pending)
                .iter()
                .any(|a| a.is_pdf())
        {
            return Err(io::Error::other(
                "Open this note's folder as a library before saving PDF attachments.",
            ));
        }
        Ok(())
    }

    fn save(&self, root: Option<&Path>) -> io::Result<(Snapshot, bool)> {
        self.check_publication(root)?;
        let saved = vault::save_with(&self.path, &self.base, &self.text, || {
            self.current()?;
            paste::materialize(&self.path, &self.text, &self.pending)
        })?;
        let obsolete_backup = self.discard().is_err();
        Ok((saved, obsolete_backup))
    }
}

#[cfg(test)]
#[test]
fn stale_draft_jobs_cannot_write_discard_or_authorize_close() {
    let dir = tempfile::tempdir().unwrap();
    // On macOS the system temporary path can include the /var symlink.
    let path = dir.path().canonicalize().unwrap().join("demo.md");
    std::fs::write(&path, "before").unwrap();
    let tab = Tab::new(path.clone(), read_snapshot(&path).unwrap());
    let delayed = Write::new(&tab, "after".into());
    tab.gate.revision.fetch_add(1, Ordering::AcqRel);
    assert!(delayed.backup().is_err());
    assert!(delayed.discard().is_err());
    assert!(delayed.save(None).is_err());
    assert_eq!(tab.gate.revision.load(Ordering::Acquire), 1);
    assert_eq!(std::fs::read_to_string(path).unwrap(), "before");
}

#[test]
fn delayed_snapshots_make_progress_but_never_resurrect_a_retired_slot() {
    let path = Path::new("note.md");
    let mut tab = Tab::new(
        path.into(),
        Snapshot::from_bytes(path, b"original".to_vec()),
    );
    let old = Write::new(&tab, "first".into());
    tab.gate.revision.fetch_add(1, Ordering::AcqRel);
    let newer = Write::new(&tab, "second".into());
    let mut saved = Vec::new();
    for job in [&old, &newer, &old] {
        job.publish_in_order(|| {
            saved.push(job.text.to_string());
            Ok(())
        })
        .unwrap();
    }
    assert_eq!(saved, ["first", "second"]);
    newer.retire_with(|| Ok(())).unwrap();
    let quit = Write::new(&tab, "second".into());
    for job in [&old, &newer, &quit] {
        job.publish_in_order(|| panic!("revived a discarded draft"))
            .unwrap();
    }
    tab.replace_base(Snapshot::from_bytes(path, b"external".to_vec()));
    let fresh = Write::new(&tab, "fresh".into());
    assert!(!Arc::ptr_eq(&fresh.gate, &old.gate));
    assert!(fresh.retire_with(|| Err(io::Error::other("busy"))).is_err());
    let retry = Write::new(&tab, "fresh".into());
    retry
        .publish_in_order(|| {
            saved.push(retry.text.to_string());
            Ok(())
        })
        .unwrap();
    assert_eq!(saved.last().unwrap(), "fresh");
}

#[test]
fn delayed_clean_undo_cannot_remove_a_redone_draft() {
    let path = Path::new("note.md");
    let tab = Tab::new(path.into(), Snapshot::from_bytes(path, b"base".to_vec()));
    let next = |text: &str| {
        tab.gate.revision.fetch_add(1, Ordering::AcqRel);
        Write::new(&tab, text.into())
    };
    let initial = next("draft");
    let mut slot = String::new();
    initial
        .publish_in_order(|| {
            slot.push_str(&initial.text);
            Ok(())
        })
        .unwrap();
    let clean = next("base");
    let redo = next("draft");
    assert!(clean
        .publish_in_order(|| {
            slot.clear();
            Ok(())
        })
        .is_err());
    assert!(redo
        .publish_in_order(|| Err(io::Error::other("full")))
        .is_err());
    assert_eq!(slot, "draft");
    let keep = Write::new(&tab, "draft".into());
    for job in [&keep, &redo, &keep] {
        let mut called = false;
        job.publish_in_order(|| {
            called = true;
            Ok(())
        })
        .unwrap();
        assert!(called);
    }
}

#[test]
fn staged_pdfs_follow_references_and_active_library_authority() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let path = root.join("demo.md");
    std::fs::write(&path, "before").unwrap();
    let pdf = root.join("test.pdf");
    std::fs::write(&pdf, b"%PDF-1.7\n%Example\n%%EOF\n").unwrap();
    let mut tab = Tab::new(path.clone(), read_snapshot(&path).unwrap());
    let attachment = paste::from_pdf_file(&pdf).unwrap();
    let markdown = attachment.markdown();
    tab.pending.push(attachment);
    let linked = Write::new(&tab, markdown.into());
    assert!(linked.check_publication(Some(&root)).is_ok());
    assert!(linked.check_publication(None).is_err());
    assert!(linked.save(Some(&root.join("other"))).is_err());
    assert!(!root.join("assets").exists());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "before");
    let unlinked = Write::new(&tab, "regular edit".into());
    assert!(unlinked.check_publication(None).is_ok());
}

#[derive(Clone, Copy)]
pub(super) enum PreviewDemand {
    Edit,
    Switch,
    Headings,
}

impl PreviewDemand {
    fn delay(self, stale: bool, mode: View, gap: Option<Duration>) -> Option<Duration> {
        if !stale || (mode == View::Source && !matches!(self, Self::Headings)) {
            return None;
        }
        if !matches!(self, Self::Edit) {
            return Some(Duration::ZERO);
        }
        // At 4–5 keys/s a fixed 160 ms timer starts a full parse after
        // almost every key. Leave a little room for the next similar gap,
        // but keep isolated edits and fast typing on the short delay.
        let min = Duration::from_millis(160);
        let max = Duration::from_millis(320);
        let wait = gap
            .filter(|gap| *gap < max)
            .map_or(min, |gap| (gap + Duration::from_millis(60)).clamp(min, max));
        Some(wait)
    }
}

#[test]
fn source_typing_defers_parsing_until_the_document_is_needed() {
    use PreviewDemand::*;
    for mode in [View::Source, View::Split, View::Preview] {
        for request in [Edit, Switch, Headings] {
            assert_eq!(request.delay(false, mode, None), None);
        }
        assert_eq!(Headings.delay(true, mode, None), Some(Duration::ZERO));
    }
    assert_eq!(Edit.delay(true, View::Source, None), None);
    assert_eq!(Switch.delay(true, View::Source, None), None);
    assert_eq!(Switch.delay(true, View::Split, None), Some(Duration::ZERO));
    assert_eq!(
        Switch.delay(true, View::Preview, None),
        Some(Duration::ZERO)
    );
}

#[test]
fn split_typing_coalesces_regular_edits_without_delaying_navigation() {
    use PreviewDemand::*;
    let ms = Duration::from_millis;
    assert_eq!(Edit.delay(true, View::Split, None), Some(ms(160)));
    for (gap, expected) in [(50, 160), (200, 260), (250, 310), (290, 320), (500, 160)] {
        let gap = Some(ms(gap));
        assert_eq!(Edit.delay(true, View::Split, gap), Some(ms(expected)));
        assert_eq!(Switch.delay(true, View::Split, gap), Some(Duration::ZERO));
        assert_eq!(Headings.delay(true, View::Split, gap), Some(Duration::ZERO));
        assert_eq!(Edit.delay(true, View::Source, gap), None);
    }
}

impl MdViewApp {
    pub(super) fn note_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.status_notice.as_deref() == Some("Saved") {
            self.status_notice = None;
        }
        let saving = self.workspace.saving.as_ref().map(|save| save.gate.clone());
        let Some(tab) = self.tab_mut() else { return };
        if tab.input.is_none() {
            return;
        }
        if saving
            .as_ref()
            .is_some_and(|gate| Arc::ptr_eq(gate, &tab.gate))
        {
            // Even an undo to the old base may become dirty once the save
            // commits. Don't invalidate the immutable manual write or queue a
            // backup against an about-to-be-retired recovery slot. The editor
            // revision still invalidates stale preview jobs immediately.
            tab.backup = DraftQueue::default();
            tab.dirty = true;
        } else {
            self.schedule_draft(cx);
        }
        self.workspace.preview_stale = true;
        self.refresh_preview(PreviewDemand::Edit, window, cx);
        self.update_window_title(window);
        cx.notify();
    }

    fn schedule_draft(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.tab_mut() else { return };
        let Some(input) = tab.input.as_ref() else {
            return;
        };
        tab.dirty = input.read(cx).text() != tab.base().text.as_ref();
        let revision = tab.gate.revision.fetch_add(1, Ordering::AcqRel) + 1;
        if !tab.dirty {
            tab.backup = DraftQueue::default();
            tab.backup_error = None;
            let clean = Write::now(tab, cx);
            // The clean tab can close at once. Do not make this dependent on
            // the lifetime of a debounce timer owned by the tab.
            cx.background_executor()
                .spawn(async move {
                    let _ = clean.queued_backup();
                })
                .detach();
        } else if tab.backup.schedule(Instant::now(), revision) {
            let gate = tab.gate.clone();
            let target = tab.path.clone();
            tab.backup.task = Some(cx.spawn(async move |this, cx| {
                let mut delay = DRAFT_IDLE;
                loop {
                    if !delay.is_zero() {
                        cx.background_executor().timer(delay).await;
                    }
                    let Ok(Some(step)) = this.update(cx, |view, cx| {
                        let tab = view
                            .workspace
                            .tabs
                            .iter_mut()
                            .find(|t| t.path == target && Arc::ptr_eq(&t.gate, &gate))?;
                        Some(tab.backup.poll(Instant::now())?.map(|revision| {
                            let mut write = Write::now(tab, cx);
                            // A manual save or discard may have advanced the
                            // gate before its result reached the UI thread.
                            write.revision = revision;
                            write
                        }))
                    }) else {
                        return;
                    };
                    let write = match step {
                        Ok(write) => write,
                        Err(wait) => {
                            delay = wait;
                            continue;
                        }
                    };
                    let result = cx
                        .background_executor()
                        .spawn(async move { write.queued_backup() })
                        .await;
                    let Ok(Some(wait)) = this.update(cx, |view, cx| {
                        let tab = view
                            .workspace
                            .tabs
                            .iter_mut()
                            .find(|t| Arc::ptr_eq(&t.gate, &gate))?;
                        tab.backup_error = result
                            .err()
                            .map(|err| format!("Draft backup failed: {err}"));
                        cx.notify();
                        tab.backup.finished(Instant::now())
                    }) else {
                        return;
                    };
                    delay = wait;
                }
            }));
        }
    }

    pub(super) fn refresh_preview(
        &mut self,
        demand: PreviewDemand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.workspace.preview_task = None;
        let mode = self.view_mode();
        let previous = self.workspace.last_split_edit.take();
        let gap = if mode == View::Split && matches!(demand, PreviewDemand::Edit) {
            let now = Instant::now();
            self.workspace.last_split_edit = Some(now);
            previous.map(|then| now.saturating_duration_since(then))
        } else {
            None
        };
        let Some(delay) = demand.delay(self.workspace.preview_stale, mode, gap) else {
            return;
        };
        let Some(tab) = self.tab() else { return };
        let Some(input) = tab.input.clone() else {
            return;
        };
        // A successful save retires the draft gate even when no text changed.
        // It must not invalidate an in-flight parse of those exact same bytes.
        let revision = input.read(cx).content_revision();
        let path = tab.path.clone();
        let font = self.config.font_size;
        let width = self.config.content_max_width;
        self.workspace.preview_task = Some(cx.spawn_in(window, async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            let Some(text) = input.read_with(cx, |input, _| {
                (input.content_revision() == revision).then(|| input.text().to_owned())
            }) else {
                return;
            };
            let parsed = cx
                .background_executor()
                .spawn(async move { LoadedDocument::parse(&text, font, width) })
                .await;
            let _ = this.update_in(cx, |view, window, cx| {
                if !view.workspace.preview_stale
                    || !view.tab().is_some_and(|tab| {
                        tab.path == path
                            && tab.input.as_ref() == Some(&input)
                            && input.read(cx).content_revision() == revision
                    })
                {
                    return;
                }
                let top = if view.view_mode() == View::Split && view.source_focused(window, cx) {
                    input.read(cx).reading_top()
                } else {
                    view.reading_top(cx)
                };
                let error = view.error_banner.take();
                view.apply_loaded_document(parsed, Some(path), None, window, cx);
                view.error_banner = error;
                if view.view_mode() != View::Source {
                    view.restore_preview(top, cx);
                }
                if matches!(demand, PreviewDemand::Headings) && !view.modal() {
                    view.show_headings(window, cx);
                }
                cx.notify();
            });
        }));
    }

    pub(in crate::app) fn save_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.current_path.clone() {
            self.save_path(&path, window, cx);
        }
    }

    pub(in crate::app) fn save_path(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.modal() || self.loading || self.workspace.busy {
            return;
        }
        self.dismiss_menus();
        let Some(tab) = self.workspace.tabs.iter().find(|t| t.path == path) else {
            return;
        };
        if !tab.dirty || tab.read_only().is_some() {
            return;
        }
        if tab.conflict {
            if self.current_path.as_deref() == Some(path) {
                self.save_copy(window, cx);
            } else {
                self.error_banner = Some(format!(
                    "Open {} to review the conflict and save a copy.",
                    path.display()
                ));
                cx.notify();
            }
            return;
        }
        let write = Write::now(tab, cx);
        let library = self.library_root().map(Path::to_owned);
        let gate = write.gate.clone();
        let before = tab.input.as_ref().map(|i| i.read(cx).content_revision());
        self.workspace.saving = Some(ManualSave {
            gate: gate.clone(),
            editor_revision: before,
        });
        self.work(
            "Saving note…",
            window,
            cx,
            move || {
                let result = write.save(library.as_deref());
                let conflict = result.is_err()
                    && !read_snapshot(&write.path).is_ok_and(|snap| snap.same_version(&write.base));
                let published = paste::referenced(&write.text, &write.pending)
                    .into_iter()
                    .map(|a| a.url().to_owned())
                    .collect::<Vec<_>>();
                Ok((result, conflict, published))
            },
            move |this, (result, conflict, published), window, cx| {
                this.workspace.saving = None;
                let Some(tab) = this
                    .workspace
                    .tabs
                    .iter_mut()
                    .find(|t| Arc::ptr_eq(&t.gate, &gate))
                else {
                    return;
                };
                match result {
                    Ok((base, obsolete)) => {
                        tab.replace_base(base);
                        tab.conflict = false;
                        tab.backup_error = None;
                        tab.dirty = tab
                            .input
                            .as_ref()
                            .is_some_and(|i| i.read(cx).text() != tab.base().text.as_ref());
                        // The image preview cache does not own attachments. Keep
                        // omitted ones (including PDFs) so Undo can restore links.
                        for url in &published {
                            Rc::make_mut(&mut tab.images).remove(url);
                        }
                        tab.pending
                            .retain(|a| !published.iter().any(|url| url == a.url()));
                        let newer = tab.dirty && this.current_path.as_ref() == Some(&tab.path);
                        if newer {
                            this.schedule_draft(cx);
                        }
                        // work() cleared pre-existing errors before dispatch.
                        // Preserve an input rejection raised during this write.
                        this.update_window_title(window);
                        this.set_transient_notice(
                            if newer {
                                "Saved · newer edits not saved"
                            } else if obsolete {
                                "Saved · old draft still in Recovery"
                            } else {
                                "Saved"
                            },
                            cx,
                        );
                    }
                    Err(err) => {
                        tab.conflict |= conflict;
                        this.error_banner =
                            Some(format!("Could not save {}: {err}", tab.path.display()));
                        if this.current_path.as_ref() == Some(&tab.path)
                            && before != tab.input.as_ref().map(|i| i.read(cx).content_revision())
                        {
                            this.schedule_draft(cx);
                            this.update_window_title(window);
                        }
                    }
                }
            },
        );
    }

    pub(in crate::app) fn pending_pdf(&self, path: &Path) -> bool {
        self.tab().is_some_and(|tab| {
            tab.path.parent().is_some_and(|dir| {
                tab.pending
                    .iter()
                    .any(|a| a.is_pdf() && dir.join(a.url()) == path)
            })
        })
    }

    pub(in crate::app) fn over_source(&self, window: &Window, cx: &App) -> bool {
        self.tab()
            .filter(|t| t.mode != View::Preview)
            .and_then(|t| t.input.as_ref())
            .is_some_and(|input| input.read(cx).contains(window.mouse_position()))
    }

    pub(in crate::app) fn stage_attachment(
        &mut self,
        image: Option<gpui::Image>,
        file: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self.tab() else { return };
        if tab.mode == View::Preview
            || tab.read_only().is_some()
            || self.modal()
            || self.show_settings
            || self.active_help_modal.is_some()
        {
            return;
        }
        let Some(input) = tab.input.clone() else {
            return;
        };
        let gate = tab.gate.clone();
        let path = tab.path.clone();
        let revision = input.read(cx).content_revision();
        if !self
            .library_root()
            .is_some_and(|root| tab.path.starts_with(root))
        {
            self.error_banner =
                Some("Open this note's folder as a library to attach files.".into());
            cx.notify();
            return;
        }
        let bytes: usize = tab.pending.iter().map(Attachment::len).sum();
        if tab.pending.len() >= vault::MAX_ATTACHMENTS {
            self.error_banner = Some("A tab can stage up to 32 attachments.".into());
            cx.notify();
            return;
        }
        self.work(
            "Preparing attachment…",
            window,
            cx,
            move || {
                let attachment = match (image, file) {
                    (Some(image), _) => paste::from_image(image)?,
                    (_, Some(path))
                        if path
                            .extension()
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf")) =>
                    {
                        paste::from_pdf_file(&path)?
                    }
                    (_, Some(path)) => paste::from_file(&path)?,
                    _ => return Err(io::Error::other("No attachment supplied")),
                };
                if bytes + attachment.len() > vault::MAX_ATTACHMENT_BYTES {
                    return Err(io::Error::other(
                        "A tab can stage up to 16 MiB of attachments.",
                    ));
                }
                if attachment.is_pdf() {
                    return Ok((attachment, None));
                }
                let ext = attachment.url().rsplit('.').next().unwrap_or("");
                let format = match ext {
                    "jpg" | "jpeg" => gpui::ImageFormat::Jpeg,
                    "webp" => gpui::ImageFormat::Webp,
                    "gif" => gpui::ImageFormat::Gif,
                    _ => gpui::ImageFormat::Png,
                };
                let preview =
                    Arc::new(gpui::Image::from_bytes(format, attachment.bytes().to_vec()));
                Ok((attachment, Some(preview)))
            },
            move |this, (attachment, preview), window, cx| {
                if !this
                    .library_root()
                    .is_some_and(|root| path.starts_with(root))
                {
                    return;
                }
                let Some(tab) = this.tab_mut().filter(|tab| {
                    tab.path == path
                        && tab.mode != View::Preview
                        && tab.read_only().is_none()
                        && Arc::ptr_eq(&tab.gate, &gate)
                        && tab.input.as_ref() == Some(&input)
                        && input.read(cx).content_revision() == revision
                }) else {
                    return;
                };
                let markdown = attachment.markdown();
                // A rejected insertion (read-only or 4 MiB limit) must not
                // retain a hidden file or consume the tab's attachment budget.
                if !input.update(cx, |input, cx| input.try_insert(&markdown, cx)) {
                    return;
                }
                if let Some(preview) = preview {
                    Rc::make_mut(&mut tab.images).insert(attachment.url().to_owned(), preview);
                }
                tab.pending.push(attachment);
                input.focus_handle(cx).focus(window, cx);
            },
        );
    }

    pub(super) fn paste_table(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.tab().and_then(|t| t.input.clone()) else {
            return;
        };
        let Some(table) = cx
            .read_from_clipboard()
            .and_then(|c| c.text())
            .and_then(|s| paste::table(&s))
        else {
            self.set_transient_notice("Copy a rectangular tab-separated table first", cx);
            return;
        };
        input.update(cx, |input, cx| input.insert(&table, cx));
        input.focus_handle(cx).focus(window, cx);
    }
}
