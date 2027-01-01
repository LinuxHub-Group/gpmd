//! Window-local note sessions. GPUI entities never leave the foreground thread;
//! readers, writers and the preview parser only receive owned, immutable snapshots.
mod actions;
mod cache;
mod chrome;
mod dialogs;
mod drafts;
mod reading;
mod session;
pub(crate) use session::Session;
mod shelf;
mod switcher;
use shelf::Shelf;

use super::*;
use crate::note_input::{InputEvent, NoteInput, ReadingTop, MAX_EDITOR_BYTES};
use crate::paste::{self, Attachment};
use gpui::{Entity, ScrollHandle};
use mdview::catalog::Mode as LibraryMode;
use std::io;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Mutex,
};

const MAX_TABS: usize = 20;
const MAX_HISTORY: usize = 128;
const MAX_TAB_SOURCE_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum View {
    #[default]
    Preview,
    Split,
    Source,
}

#[derive(Clone, Debug)]
pub(super) struct Visit {
    path: PathBuf,
    offset: ListOffset,
    top: ReadingTop,
    from_preview: bool,
}

pub(super) enum Navigation {
    Open(Option<String>),
    Line(usize),
    History { visit: Visit, back: bool },
    Created,
    Rename,
    Trash,
    Reload,
    AfterClose,
}

#[derive(Default)]
struct History {
    back: Vec<Visit>,
    forward: Vec<Visit>,
}

impl History {
    fn push(stack: &mut Vec<Visit>, visit: Visit) {
        if stack.len() == MAX_HISTORY {
            stack.remove(0);
        }
        stack.push(visit);
    }

    // Only move the cursor once the destination has successfully loaded.
    fn record(&mut self, previous: Option<Visit>, path: &Path, nav: &Navigation) {
        if let Navigation::History { back, .. } = nav {
            let (from, to) = if *back {
                (&mut self.back, &mut self.forward)
            } else {
                (&mut self.forward, &mut self.back)
            };
            from.pop();
            if let Some(old) = previous {
                Self::push(to, old);
            }
        } else if let Some(old) = previous {
            let jump = matches!(nav, Navigation::Line(1..) | Navigation::Open(Some(_)));
            if !matches!(nav, Navigation::AfterClose) && (old.path != path || jump) {
                Self::push(&mut self.back, old);
                self.forward.clear();
            }
        }
    }

    fn forget(&mut self, path: &Path) {
        self.back.retain(|v| v.path != path);
        self.forward.retain(|v| v.path != path);
    }
}

#[derive(Default)]
struct DraftGate {
    revision: AtomicU64,
    writer: Mutex<drafts::BackupOrder>,
}

struct Tab {
    path: PathBuf,
    // Deferred notes and all non-Markdown tabs hold only metadata. Only a
    // loaded Markdown note has a snapshot and can enter the editing pipeline.
    base: Option<Snapshot>,
    resume_top: Option<ReadingTop>,
    input: Option<Entity<NoteInput>>,
    subscriptions: Vec<gpui::Subscription>,
    mode: View,
    wrap: bool,
    scroll: ListOffset,
    dirty: bool,
    conflict: bool,
    recovered: bool,
    // Tab-local only: navigation can rediscover a draft, but reopening should remind again.
    draft_notice_dismissed: bool,
    pending: Vec<Attachment>,
    images: Rc<HashMap<String, Arc<gpui::Image>>>,
    gate: Arc<DraftGate>,
    backup: drafts::DraftQueue,
    backup_error: Option<String>,
}

impl Tab {
    #[cfg(test)]
    fn new(path: PathBuf, base: Snapshot) -> Self {
        Self {
            base: Some(base),
            ..Self::deferred(path)
        }
    }

    fn deferred(path: PathBuf) -> Self {
        Self {
            path,
            base: None,
            resume_top: None,
            input: None,
            subscriptions: Vec::new(),
            mode: View::Preview,
            wrap: true,
            scroll: ListOffset::default(),
            dirty: false,
            conflict: false,
            recovered: false,
            draft_notice_dismissed: false,
            pending: Vec::new(),
            images: Rc::default(),
            gate: Arc::default(),
            backup: drafts::DraftQueue::default(),
            backup_error: None,
        }
    }

    fn base(&self) -> &Snapshot {
        self.base
            .as_ref()
            .expect("active or modified tab has a disk snapshot")
    }

    fn retained_bytes(&self) -> usize {
        self.base.as_ref().map_or(0, |base| base.text.len())
    }

    fn show_draft_notice(&self) -> bool {
        self.recovered
            && !self.draft_notice_dismissed
            && !self.conflict
            && self.backup_error.is_none()
    }

    fn read_only(&self) -> Option<&str> {
        if self.retained_bytes() > MAX_EDITOR_BYTES {
            return Some("Preview only: note exceeds 4 MiB");
        }
        self.base().read_only.as_deref()
    }

    fn line(&self, cx: &App) -> usize {
        self.input.as_ref().map_or(1, |input| input.read(cx).line())
    }
}

#[derive(Default)]
pub(super) struct Workspace {
    tabs: Vec<Tab>,
    session: session::State,
    // Opening a missing command-line path should not replace the last
    // usable session with Home. Clear on accepting a tab or folder.
    pub(super) unfulfilled_launch: bool,
    shelf: Shelf,
    pub(super) hit_line: Option<usize>,
    tab_scroll: ScrollHandle,
    last_bar_width: std::cell::Cell<f32>,
    history: History,
    pub(super) lines: Arc<Vec<usize>>,
    recent: cache::Recent,
    pub(super) busy: bool,
    // Manual Save alone permits typing. Draft jobs for that exact tab must
    // wait for the new base; background edits use their own independent gate.
    saving: Option<drafts::ManualSave>,
    pub(super) epoch: u64,
    pending_recheck: Option<PathBuf>,
    recheck_task: Option<Task<()>>,
    dialog: Option<dialogs::Dialog>,
    preview_task: Option<Task<()>>,
    last_split_edit: Option<std::time::Instant>,
    pub(super) preview_stale: bool,
    pub(super) preview_pending: Option<crate::note_input::ReadingTop>,
    pub(super) reading: reading::Reading,
}

/// The title bar can replace the document bar only if it would not hide a
/// navigation target, an editing command, or a pending file decision.
pub(super) struct ReaderTitle<'a> {
    pub name: &'a std::ffi::OsStr,
    pub can_split: bool,
}

impl Workspace {
    pub(super) fn open_notes(&self) -> impl Iterator<Item = (&Path, bool)> {
        self.tabs.iter().map(|tab| (tab.path.as_path(), tab.dirty))
    }

    pub(super) fn can_travel(&self, back: bool) -> bool {
        if back {
            !self.history.back.is_empty()
        } else {
            !self.history.forward.is_empty()
        }
    }

    pub(super) fn reader_title(&self, path: Option<&Path>) -> Option<ReaderTitle<'_>> {
        let [tab] = self.tabs.as_slice() else {
            return None;
        };
        if tab.path != path?
            || tab.mode != View::Preview
            || tab.dirty
            || tab.conflict
            || tab.show_draft_notice()
            || tab.backup_error.is_some()
            || !self.history.back.is_empty()
            || !self.history.forward.is_empty()
        {
            return None;
        }
        Some(ReaderTitle {
            name: tab.path.file_name()?,
            can_split: tab.base.is_some() && tab.retained_bytes() <= MAX_EDITOR_BYTES,
        })
    }
}

pub(super) fn note_path(path: PathBuf) -> PathBuf {
    let path = std::path::absolute(&path).unwrap_or(path);
    // Preserve a verbatim drive/UNC prefix as one unit. Pushing RootDir
    // separately can change its meaning on Windows. Reject remaining parent
    // components at the storage boundary, rather than folding a verbatim path.
    #[cfg(windows)]
    if matches!(path.components().next(), Some(std::path::Component::Prefix(p)) if p.kind().is_verbatim())
    {
        return path;
    }
    let mut out = PathBuf::new();
    for part in path.components() {
        if part == std::path::Component::ParentDir {
            out.pop();
        } else {
            out.push(part);
        }
    }
    out
}

pub(super) fn read_snapshot(path: &Path) -> io::Result<Snapshot> {
    if !folder::is_markdown(path) {
        return Err(io::Error::other("Choose a Markdown note or a folder"));
    }
    vault::read(path)
}

pub(super) enum OpenOutcome {
    Folder,
    File(OpenedFile),
}

/// The worker and its normalized target travel together. A new window has
/// neither an in-memory draft nor a cache, unlike an in-window navigation.
pub(crate) struct PendingOpen {
    pub(super) path: PathBuf,
    pub(super) task: Task<io::Result<OpenOutcome>>,
}

impl PendingOpen {
    pub(crate) fn initial(path: PathBuf, config: &AppConfig, cx: &App) -> Self {
        Self::queue(note_path(path), config, None, None, cx)
    }

    pub(super) fn queue(
        path: PathBuf,
        config: &AppConfig,
        draft: Option<Draft>,
        cached: Option<cache::Candidate>,
        cx: &App,
    ) -> Self {
        let target = path.clone();
        let font = config.font_size;
        let width = config.content_max_width;
        let task = cx.background_executor().spawn(async move {
            if let Some(draft) = draft {
                let opened = draft.reopen(&target, font, width);
                return Ok(OpenOutcome::File(OpenedFile::Note(Box::new(opened))));
            }
            let metadata = std::fs::metadata(&target)?;
            if metadata.is_dir() {
                return Ok(OpenOutcome::Folder);
            }
            if !metadata.is_file() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Not a regular file",
                ));
            }
            OpenedFile::read_with(&target, font, width, cached).map(OpenOutcome::File)
        });
        Self { path, task }
    }
}

pub(super) enum OpenedFile {
    Note(Box<Opened>),
    Preview(Box<preview::Opened>),
}

impl OpenedFile {
    pub(super) fn read(path: &Path, font: f32, width: f32) -> io::Result<Self> {
        Self::read_with(path, font, width, None)
    }

    pub(super) fn read_with(
        path: &Path,
        font: f32,
        width: f32,
        candidate: Option<cache::Candidate>,
    ) -> io::Result<Self> {
        if folder::is_markdown(path) {
            Opened::read_with(path, font, width, candidate).map(|note| Self::Note(Box::new(note)))
        } else {
            preview::read(path, font, width).map(|file| Self::Preview(Box::new(file)))
        }
    }
}

pub(super) struct Opened {
    parsed: LoadedDocument,
    reuse: Option<cache::Candidate>,
    base: Snapshot,
    watch: notify::Result<FileWatch>,
    conflict: bool,
    recovered: bool,
}

impl Opened {
    pub(super) fn read(path: &Path, font: f32, width: f32) -> io::Result<Self> {
        Self::read_with(path, font, width, None)
    }

    fn read_with(
        path: &Path,
        font: f32,
        width: f32,
        candidate: Option<cache::Candidate>,
    ) -> io::Result<Self> {
        let watch = FileWatch::new(path);
        let base = read_snapshot(path)?;
        let (parsed, reuse) = if let Some(hit) = candidate.and_then(|c| c.reuse(&base, font, width))
        {
            (hit.parsed(), Some(hit))
        } else {
            let parsed = LoadedDocument::parse(&base.text, font, width);
            let reuse = cache::Candidate::prepare(&base, &parsed);
            (parsed, reuse)
        };
        Ok(Self {
            parsed,
            reuse,
            base,
            watch,
            conflict: false,
            recovered: vault::has_draft(path),
        })
    }
}

pub(super) struct Draft {
    base: Snapshot,
    text: String,
}

impl Draft {
    // A deleted file must not make an unsaved tab impossible to reopen.
    pub(super) fn reopen(self, path: &Path, font: f32, width: f32) -> Opened {
        let watch = FileWatch::new(path);
        let conflict = !read_snapshot(path).is_ok_and(|disk| disk.same_version(&self.base));
        let parsed = LoadedDocument::parse(&self.text, font, width);
        Opened {
            parsed,
            reuse: None,
            base: self.base,
            watch,
            conflict,
            recovered: false,
        }
    }
}

fn block_for_line(lines: &[usize], target: usize) -> usize {
    lines
        .partition_point(|line| *line <= target)
        .saturating_sub(1)
}

impl MdViewApp {
    fn tab(&self) -> Option<&Tab> {
        let path = self.current_path.as_deref()?;
        self.workspace
            .tabs
            .iter()
            .find(|tab| tab.path == path && tab.base.is_some())
    }

    fn tab_mut(&mut self) -> Option<&mut Tab> {
        let path = self.current_path.as_deref()?;
        self.workspace
            .tabs
            .iter_mut()
            .find(|tab| tab.path == path && tab.base.is_some())
    }

    fn view_mode(&self) -> View {
        self.tab().map_or(View::Preview, |tab| tab.mode)
    }

    pub(super) fn preview_images(&self) -> Rc<HashMap<String, Arc<gpui::Image>>> {
        self.tab().map(|tab| tab.images.clone()).unwrap_or_default()
    }

    pub(super) fn can_navigate(&mut self, cx: &mut Context<Self>) -> bool {
        if self.workspace.busy {
            self.set_transient_notice("Please wait for the current file operation", cx);
            return false;
        }
        self.workspace.dialog.is_none()
    }

    pub(super) fn cached_parse(&self, path: &Path) -> Option<cache::Candidate> {
        self.workspace.recent.lookup(path)
    }

    pub(super) fn draft_for(&self, path: &Path, cx: &App) -> Option<Draft> {
        let tab = self
            .workspace
            .tabs
            .iter()
            .find(|tab| tab.path == path && tab.dirty)?;
        Some(Draft {
            base: tab.base().clone(),
            text: tab.input.as_ref()?.read(cx).text().to_owned(),
        })
    }

    pub(super) fn remember_position(&mut self, cx: &App) -> Option<Visit> {
        let offset = self.list_state.logical_scroll_top();
        let path = self.current_path.as_ref()?;
        let top = self.reading_top(cx);
        let tab = self.workspace.tabs.iter_mut().find(|t| &t.path == path)?;
        tab.scroll = offset;
        let from_preview = tab.mode == View::Preview;
        // Keep Read's precise block + pixel offset. Multiple virtual blocks
        // (e.g. adjacent images) may come from the very same source line.
        tab.resume_top = (!from_preview).then_some(top);
        Some(Visit {
            path: tab.path.clone(),
            offset,
            top,
            from_preview,
        })
    }

    pub(super) fn open_at_line(
        &mut self,
        path: PathBuf,
        line: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.navigate(path, Navigation::Line(line), window, cx);
    }

    pub(super) fn travel(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let stack = if back {
            &self.workspace.history.back
        } else {
            &self.workspace.history.forward
        };
        if let Some(visit) = stack.last().cloned() {
            self.navigate(
                visit.path.clone(),
                Navigation::History { visit, back },
                window,
                cx,
            );
        }
    }

    pub(super) fn remember_jump(&mut self, cx: &App) {
        if let Some(visit) = self.remember_position(cx) {
            History::push(&mut self.workspace.history.back, visit);
            self.workspace.history.forward.clear();
        }
    }

    pub(super) fn finish_file(
        &mut self,
        path: PathBuf,
        opened: OpenedFile,
        navigation: Navigation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let file = match opened {
            OpenedFile::Note(note) => {
                return self.finish_navigation(path, *note, navigation, window, cx);
            }
            OpenedFile::Preview(file) => *file,
        };
        let Some(index) = self.begin_navigation(&path, 0, &navigation, cx) else {
            return;
        };
        let mut offset = match navigation {
            Navigation::History { visit, .. } => visit.offset,
            _ => self.workspace.tabs[index].scroll,
        };
        self.watch_task = None;
        self.workspace.hit_line = None;
        self.apply_loaded_document(file.parsed, Some(path), None, window, cx);
        self.preview = Some(file.kind);
        if !self.has_text_canvas() {
            self.search = search::SearchState::default();
        }
        offset.item_ix = offset
            .item_ix
            .min(self.document.blocks.len().saturating_sub(1));
        self.list_state.scroll_to(offset);
        self.status_notice = None;
        self.workspace.tab_scroll.scroll_to_item(index);
        self.library_file_changed(cx);
        self.focus_handle.focus(window, cx);
    }

    fn begin_navigation(
        &mut self,
        path: &Path,
        source_bytes: usize,
        navigation: &Navigation,
        cx: &App,
    ) -> Option<usize> {
        let previous = self.remember_position(cx);
        let mut retained_bytes = self
            .workspace
            .tabs
            .iter()
            .filter(|t| t.path != path)
            .map(Tab::retained_bytes)
            .sum::<usize>();
        let is_new = !self.workspace.tabs.iter().any(|tab| tab.path == path);
        while (is_new && self.workspace.tabs.len() >= MAX_TABS)
            || retained_bytes + source_bytes > MAX_TAB_SOURCE_BYTES
        {
            // Never evict a draft. Keep a strict cap on retained editors and undo history.
            if let Some(i) = self.workspace.tabs.iter().position(|t| {
                !t.dirty && t.path != path && Some(&t.path) != self.current_path.as_ref()
            }) {
                let removed = self.workspace.tabs.remove(i);
                self.workspace.recent.update(&removed.path, None, cx);
                retained_bytes -= removed.retained_bytes();
            } else if !is_new {
                // A draft must always remain reachable, even after a large
                // active note was replaced on disk.
                break;
            } else {
                self.status_notice = None;
                self.error_banner = Some(
                    "Tab or memory limit reached. Close a note before opening another.".into(),
                );
                return None;
            }
        }
        self.workspace.preview_task = None;
        self.workspace.last_split_edit = None;
        self.workspace.recheck_task = None;
        self.workspace.pending_recheck = None;
        self.workspace.unfulfilled_launch = false;
        self.workspace.history.record(previous, path, navigation);
        let tabs = &mut self.workspace.tabs;
        Some(tabs.iter().position(|t| t.path == path).unwrap_or_else(|| {
            tabs.push(Tab::deferred(path.to_owned()));
            tabs.len() - 1
        }))
    }

    pub(super) fn finish_navigation(
        &mut self,
        path: PathBuf,
        opened: Opened,
        navigation: Navigation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let same = self.current_path.as_ref() == Some(&path);
        let Some(index) = self.begin_navigation(&path, opened.base.text.len(), &navigation, cx)
        else {
            return;
        };
        let Opened {
            parsed,
            reuse,
            base,
            watch,
            conflict,
            recovered,
        } = opened;
        self.workspace.recent.update(&path, reuse, cx);
        let lossy = base.lossy();
        let tab = &mut self.workspace.tabs[index];
        if !tab.dirty && !tab.base.as_ref().is_some_and(|old| old.same_version(&base)) {
            tab.input = None;
            tab.subscriptions.clear();
            tab.pending.clear();
            tab.images = Rc::default();
            tab.replace_base(base);
        }
        tab.conflict = conflict;
        tab.recovered = recovered;
        if matches!(navigation, Navigation::Created) {
            tab.mode = View::Split;
        }
        if tab.retained_bytes() > MAX_EDITOR_BYTES {
            tab.mode = View::Preview;
        }
        let needs_initial_caret = tab.input.is_none();
        let mut resume = tab.resume_top.take();
        let mut offset = tab.scroll;
        let mode = tab.mode;
        let anchor = if let Navigation::Open(anchor) = &navigation {
            anchor.as_deref()
        } else {
            None
        };
        self.apply_loaded_document(parsed, Some(path.clone()), anchor, window, cx);
        self.status_notice = None;
        self.watch_task = match watch {
            Ok(watch) => Some(self.watch_file(path.clone(), watch, window, cx)),
            Err(err) => {
                self.error_banner = Some(format!("Live reload unavailable: {err}"));
                None
            }
        };
        self.workspace.hit_line = match &navigation {
            Navigation::Line(line) => Some(*line),
            _ => None,
        };
        self.visit_shelf(&path, false, cx);
        self.workspace.tab_scroll.scroll_to_item(index);
        self.library_file_changed(cx);
        self.focus_handle.focus(window, cx);
        let mut line = 0;
        if let Navigation::History { visit, .. } = &navigation {
            offset = visit.offset;
            resume = (!(visit.from_preview && mode == View::Preview)).then_some(visit.top);
        } else if let Navigation::Line(target) = &navigation {
            line = *target;
        }
        let mut target_mode = mode;
        if line > 0 {
            offset = ListOffset {
                item_ix: block_for_line(&self.workspace.lines, line),
                offset_in_item: px(0.),
            };
            // A block may be a long code fence or table. Show the exact source line too.
            if mode == View::Preview
                && self
                    .tab()
                    .is_some_and(|t| t.retained_bytes() <= MAX_EDITOR_BYTES)
            {
                target_mode = View::Split;
            }
        }
        if anchor.is_none()
            && (!same || line != 0 || matches!(navigation, Navigation::History { .. }))
        {
            offset.item_ix = offset
                .item_ix
                .min(self.document.blocks.len().saturating_sub(1));
            self.list_state.scroll_to(offset);
        }
        self.set_view(target_mode, window, cx);
        // History and tab switches are viewport changes, not edit commands.
        // Only an explicit line or heading jump should move the selection.
        if line == 0 && anchor.is_none() {
            if let Some(top) = resume {
                // A newly created editor has no selection to preserve. Start
                // typing in the restored viewport, not on line one off screen.
                if needs_initial_caret && target_mode != View::Preview {
                    if let Some(input) = self.tab().and_then(|t| t.input.as_ref()) {
                        input.update(cx, |input, cx| input.place_initial_caret(top, cx));
                    }
                }
                self.restore_reading(top, cx);
            }
        }
        if line > 0 {
            self.show_source_line(line, cx);
        }
        if let Some(anchor) = anchor {
            if let Some(line) = self
                .heading_anchors
                .get(anchor)
                .and_then(|ix| self.workspace.lines.get(*ix))
            {
                self.show_source_line(*line, cx);
            }
        }
        if lossy {
            self.set_transient_notice("Invalid UTF-8 · preview only", cx);
        }
        match navigation {
            Navigation::Rename => self.request_rename(path, window, cx),
            Navigation::Trash => self.request_trash(path, window, cx),
            _ => {}
        }
    }

    // A watcher may race a save, or its read may finish during a modal write.
    // Coalesce those events and read once after completion, never idle-poll.
    pub(super) fn queue_recheck(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.workspace.pending_recheck = self.current_path.clone();
        self.flush_recheck(window, cx);
    }

    pub(super) fn flush_recheck(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.loading || self.workspace.busy {
            return;
        }
        let Some(path) = self.workspace.pending_recheck.take() else {
            return;
        };
        if self.current_path.as_ref() != Some(&path) {
            return;
        }
        let epoch = self.workspace.epoch;
        let font = self.config.font_size;
        let width = self.config.content_max_width;
        self.workspace.recheck_task = Some(cx.spawn_in(window, async move |this, cx| {
            let file = path.clone();
            let result = cx
                .background_executor()
                .spawn(async move { LoadedDocument::read(&file, font, width) })
                .await;
            let _ = this.update_in(cx, |view, window, cx| {
                if view.current_path.as_ref() != Some(&path) {
                    return;
                }
                if view.workspace.epoch != epoch || view.loading || view.workspace.busy {
                    view.queue_recheck(window, cx);
                    return;
                }
                match result {
                    Ok((base, parsed)) => view.disk_changed(base, parsed, window, cx),
                    Err(_) => view.mark_missing(),
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn disk_changed(
        &mut self,
        snapshot: Snapshot,
        parsed: LoadedDocument,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.workspace.recheck_task = None;
        let Some(tab) = self.tab_mut() else { return };
        if tab.base().same_version(&snapshot) {
            tab.conflict = false;
            if self
                .error_banner
                .as_deref()
                .is_some_and(|s| s.starts_with("Could not reload"))
            {
                self.error_banner = None;
            }
            return;
        }
        if tab.dirty || self.workspace.dialog.is_some() {
            if let Some(tab) = self.tab_mut() {
                tab.conflict = true;
            }
            return;
        }
        let top = self.reading_top(cx);
        let tab = self.tab_mut().unwrap();
        let mode = tab.mode;
        let line = tab.line(cx);
        let path = tab.path.clone();
        tab.replace_base(snapshot);
        tab.pending.clear();
        tab.images = Rc::default();
        if tab.retained_bytes() > MAX_EDITOR_BYTES {
            tab.mode = View::Preview;
            tab.input = None;
            tab.subscriptions.clear();
        }
        if let Some(input) = &tab.input {
            input.update(cx, |input, cx| {
                input.set_text(tab.base().text.to_string(), cx);
                input.go_to_line(line, cx);
            });
        }
        tab.conflict = false;
        self.workspace.preview_task = None;
        self.workspace.last_split_edit = None;
        self.apply_loaded_document(parsed, Some(path), None, window, cx);
        self.restore_reading(top, cx);
        if mode != self.view_mode() {
            self.focus_handle.focus(window, cx);
        }
    }

    pub(super) fn mark_missing(&mut self) {
        if let Some(tab) = self.tab_mut() {
            tab.conflict = true;
        }
    }

    pub(super) fn show_source_line(&self, line: usize, cx: &mut Context<Self>) {
        if let Some(input) = self.tab().and_then(|t| t.input.as_ref()) {
            input.update(cx, |input, cx| input.go_to_line(line, cx));
        }
    }

    fn set_view(&mut self, mode: View, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_menus();
        let Some(tab) = self.tab() else { return };
        let top = (tab.mode != mode).then(|| self.reading_top(cx));
        if mode != View::Preview && tab.retained_bytes() > MAX_EDITOR_BYTES {
            self.set_transient_notice("Large note · preview only", cx);
            return;
        }
        if mode != View::Preview && tab.input.is_none() {
            let initial_line = self
                .workspace
                .lines
                .get(self.list_state.logical_scroll_top().item_ix)
                .copied()
                .unwrap_or(1);
            let text = tab.base().text.to_string();
            let input = cx.new(|cx| NoteInput::new(text, true, cx));
            let scrolled = cx.subscribe(
                &input,
                |this, input, _: &crate::note_input::Scrolled, cx| {
                    if this.tab().is_some_and(|t| t.input.as_ref() == Some(&input)) {
                        this.pane_scrolled(true, cx);
                    }
                },
            );
            let changed = cx.subscribe_in(&input, window, |this, input, event, window, cx| {
                if !this.tab().is_some_and(|t| t.input.as_ref() == Some(input)) {
                    return;
                }
                match event {
                    InputEvent::Changed => this.note_changed(window, cx),
                    InputEvent::Rejected(reason) => {
                        this.error_banner = Some((*reason).into());
                        cx.notify();
                    }
                    InputEvent::Escape => {
                        this.focus_handle.focus(window, cx);
                        cx.notify();
                    }
                    InputEvent::PasteImage(image) => {
                        this.stage_attachment(Some(image.clone()), None, window, cx)
                    }
                    InputEvent::Submit => {}
                }
            });
            if initial_line > 1 {
                input.update(cx, |edit, cx| edit.go_to_line(initial_line, cx));
            }
            let focus = input.focus_handle(cx);
            let focused = cx.on_focus(&focus, window, |this, _, cx| {
                this.search.editing = false;
                cx.notify();
            });
            let blurred = cx.on_blur(&focus, window, |_, _, cx| cx.notify());
            let tab = self.tab_mut().unwrap();
            tab.subscriptions = vec![changed, focused, blurred, scrolled];
            tab.input = Some(input);
        }
        let tab = self.tab_mut().unwrap();
        tab.mode = mode;
        if mode == View::Preview {
            self.focus_handle.focus(window, cx);
        } else if let Some(input) = &tab.input {
            input.focus_handle(cx).focus(window, cx);
            self.search.editing = false;
            if mode == View::Source {
                self.search = search::SearchState::default();
            }
        }
        if let Some(top) = top {
            self.restore_reading(top, cx);
            self.refresh_preview(drafts::PreviewDemand::Switch, window, cx);
        }
        cx.notify();
    }

    pub(super) fn cycle_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next = match self.view_mode() {
            View::Preview => View::Split,
            View::Split => View::Source,
            View::Source => View::Preview,
        };
        self.set_view(next, window, cx);
    }

    pub(super) fn find_in_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Match View → Find in Document: never broaden a document search to the folder.
        if self.home_visible() || !self.has_text_canvas() {
            return;
        }
        if self.view_mode() == View::Source {
            self.set_view(View::Split, window, cx);
        }
        self.focus_handle.focus(window, cx);
        self.open_search(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    #[test]
    fn preserve_verbatim_note_paths() {
        for path in [r"\\?\C:\库\note.md", r"\\?\UNC\server\share\note.md"] {
            assert_eq!(note_path(PathBuf::from(path)), Path::new(path));
        }
    }

    #[test]
    fn dismissing_a_draft_notice_only_affects_the_open_tab() {
        let path = Path::new("note.md");
        let open = || {
            let mut tab = Tab::new(path.into(), Snapshot::from_bytes(path, b"hi".to_vec()));
            tab.recovered = true;
            tab
        };
        let mut workspace = Workspace::default();
        workspace.tabs.push(open());
        assert!(workspace.reader_title(Some(path)).is_none());
        workspace.tabs[0].draft_notice_dismissed = true;
        assert!(workspace.tabs[0].recovered);
        assert!(workspace.reader_title(Some(path)).is_some());
        workspace.tabs[0].conflict = true;
        assert!(workspace.reader_title(Some(path)).is_none());
        let mut reopened = open();
        assert!(reopened.show_draft_notice());
        reopened.backup_error = Some("Disk full".into());
        assert!(!reopened.show_draft_notice());
    }

    #[test]
    fn standalone_preview_never_offers_an_editor_or_split() {
        let path = Path::new("scope.txt");
        let mut workspace = Workspace::default();
        workspace.tabs.push(Tab::deferred(path.into()));
        assert!(!workspace.reader_title(Some(path)).unwrap().can_split);
        assert!(read_snapshot(path).is_err());
    }

    #[test]
    fn compact_reader_never_hides_pending_work_or_navigation() {
        let path = Path::new("测试.md");
        let tab = || Tab::new(path.into(), Snapshot::from_bytes(path, b"hi".to_vec()));
        let mut workspace = Workspace::default();
        workspace.tabs.push(tab());
        assert!(workspace.reader_title(None).is_none());
        assert!(workspace.reader_title(Some(path)).unwrap().can_split);
        for mode in [View::Split, View::Source] {
            workspace.tabs[0].mode = mode;
            assert!(workspace.reader_title(Some(path)).is_none());
        }
        workspace.tabs[0].mode = View::Preview;
        workspace.tabs[0].dirty = true;
        assert!(workspace.reader_title(Some(path)).is_none());
        workspace.tabs[0].dirty = false;
        workspace.tabs[0].conflict = true;
        assert!(workspace.reader_title(Some(path)).is_none());
        workspace.tabs[0].conflict = false;
        workspace.history.back.push(visit("old.md"));
        assert!(workspace.reader_title(Some(path)).is_none());
        workspace.history.back.clear();
        workspace.tabs.push(tab());
        assert!(workspace.reader_title(Some(path)).is_none());
    }

    fn visit(name: &str) -> Visit {
        Visit {
            path: name.into(),
            offset: ListOffset::default(),
            top: ReadingTop::Line(1, 0.),
            from_preview: true,
        }
    }
    #[test]
    fn navigation_only_moves_on_success_and_branches_clear_forward() {
        let mut h = History::default();
        h.record(
            Some(visit("a.md")),
            Path::new("b.md"),
            &Navigation::Open(None),
        );
        h.record(
            Some(visit("b.md")),
            Path::new("a.md"),
            &Navigation::History {
                visit: visit("a.md"),
                back: true,
            },
        );
        assert!(h.back.is_empty());
        assert_eq!(h.forward[0].path, Path::new("b.md"));
        h.record(Some(visit("a.md")), Path::new("c.md"), &Navigation::Line(8));
        assert!(h.forward.is_empty());
        assert_eq!(h.back.len(), 1);
        h.forget(Path::new("a.md"));
        assert!(h.back.is_empty());
    }
    #[test]
    fn line_lookup_handles_blank_lines_and_continuations() {
        let lines = [2, 6, 10, 74, 90];
        for (target, ix) in [(1, 0), (9, 1), (10, 2), (73, 2), (74, 3), (999, 4)] {
            assert_eq!(block_for_line(&lines, target), ix);
        }
        assert_eq!(block_for_line(&[], 1), 0);
    }
}
