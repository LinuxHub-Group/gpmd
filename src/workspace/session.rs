//! Window state, never document content. The selected note goes through the
//! normal guarded reader. Other tabs are path-only until activated.
use super::*;
use gpui::WindowBounds;
use serde::{Deserialize, Serialize};
use shelf::{storage, valid};
use std::io::Read;

const FILE: &str = "session-v1.json";
const MAX_BYTES: usize = 3 * 1024 * 1024;
const MAX_FOLDERS: usize = 256;

#[derive(Default)]
pub(super) struct State {
    bounds: WindowBounds,
    restoring: bool,
    closing: bool,
    forget: bool,
    // Retry missing volumes on the next launch, without opening phantom tabs.
    unavailable: Session,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Session {
    window: [f32; 4],
    maximized: bool,
    root: Option<PathBuf>,
    expanded: Vec<PathBuf>,
    sidebar: bool,
    collapsed: bool,
    active: Option<PathBuf>,
    tabs: Vec<SavedTab>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedTab {
    path: PathBuf,
    mode: View,
    wrap: bool,
    block: usize,
    offset: f32,
    line: Option<usize>,
}

// Keep the existing one-based field and file format. In a bounded editor
// MAX_EDITOR_BYTES + 1 can only be the final (empty) line, never an interior
// position. Older builds will also clamp this marker to the last line.
const LAST_LINE: usize = MAX_EDITOR_BYTES + 1;

fn saved_line(mode: View, top: Option<ReadingTop>) -> Option<usize> {
    if mode == View::Preview {
        return None; // Preserve the more precise block + pixel offset instead.
    }
    Some(match top? {
        ReadingTop::End => LAST_LINE,
        ReadingTop::Line(line, _) => line.clamp(1, LAST_LINE),
    })
}

impl SavedTab {
    fn into_tab(self) -> Tab {
        let mut tab = Tab::deferred(self.path);
        if folder::is_markdown(&tab.path) {
            tab.mode = self.mode;
            tab.wrap = self.wrap;
            if tab.mode != View::Preview {
                tab.resume_top = self.line.map(|line| match line {
                    LAST_LINE.. => ReadingTop::End,
                    _ => ReadingTop::Line(line.max(1), 0.),
                });
            }
        }
        tab.scroll = ListOffset {
            item_ix: self.block,
            offset_in_item: px(self.offset.clamp(0., 1_000_000.)),
        };
        tab
    }
}

impl Session {
    pub(crate) fn load() -> Option<Self> {
        let dir = AppConfig::config_dir()?;
        match Self::read(&dir) {
            Ok(saved) => Some(saved),
            Err(err) => {
                if err.kind() != io::ErrorKind::NotFound {
                    eprintln!("Cannot restore window state: {err}");
                }
                None
            }
        }
    }

    fn read(dir: &Path) -> io::Result<Self> {
        storage::check_path(dir, true, false)?;
        #[cfg(target_os = "linux")]
        let (_handle, dir) = storage::config_handle(dir)?;
        let mut bytes = Vec::new();
        storage::open_file(&dir.join(FILE), false)?
            .take((MAX_BYTES + 1) as u64)
            .read_to_end(&mut bytes)?;
        if bytes.len() > MAX_BYTES {
            return Err(io::Error::other("Session exceeds its size limit"));
        }
        let state: Self = serde_json::from_slice(&bytes)?;
        if state.tabs.len() > MAX_TABS || state.expanded.len() > MAX_FOLDERS {
            return Err(io::Error::other("Too many session entries"));
        }
        Ok(state)
    }

    pub(super) fn save(self) {
        if let Some(dir) = AppConfig::config_dir() {
            if let Err(err) = self.write(&dir) {
                // Never trap the user in a window because preferences are read-only.
                eprintln!("Could not remember this session: {err}");
            }
        }
    }

    fn write(&self, dir: &Path) -> io::Result<()> {
        let bytes = serde_json::to_vec(self)?;
        if bytes.len() > MAX_BYTES {
            return Err(io::Error::other("Session exceeds its size limit"));
        }
        #[cfg(target_os = "linux")]
        let (_handle, dir) = storage::config_handle(dir)?;
        #[cfg(not(target_os = "linux"))]
        storage::check_path(dir, true, true)?;
        let path = dir.join(FILE);
        // Atomic whole-window snapshots; concurrent processes never merge tabs.
        match storage::open_file(&path, false) {
            Ok(_) => (),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        io::Write::write_all(&mut temp, &bytes)?;
        temp.as_file().sync_all()?;
        temp.persist(path)?;
        Ok(())
    }

    pub(crate) fn window_bounds(&self, cx: &App) -> Option<(WindowBounds, gpui::DisplayId)> {
        let [x, y, w, h] = self.window;
        if w < 320. || h < 240. {
            return None;
        }
        // Restore on the same display when possible. A removed screen or
        // changed scale must never leave the title bar out of reach.
        let display = cx
            .displays()
            .into_iter()
            .find(|d| {
                d.visible_bounds()
                    .contains(&point(px(x + 32.), px(y + 16.)))
            })
            .or_else(|| cx.primary_display())?;
        let screen = display.visible_bounds();
        let size = size(px(w).min(screen.size.width), px(h).min(screen.size.height));
        let origin = point(
            px(x).max(screen.left()).min(screen.right() - size.width),
            px(y).max(screen.top()).min(screen.bottom() - size.height),
        );
        let bounds = Bounds::new(origin, size);
        let placement = if self.maximized {
            WindowBounds::Maximized(bounds)
        } else {
            WindowBounds::Windowed(bounds)
        };
        Some((placement, display.id()))
    }

    // A missing parent may be an unmounted drive. Keep that metadata separately
    // from live tabs. A deleted file in a reachable directory stays deleted.
    fn unavailable(&self) -> Session {
        let offline = |path: &Path| {
            valid(path)
                && storage::check_path(path, true, false).is_err_and(|e| e.raw_os_error().is_some())
        };
        let mut pending = Session::default();
        if self.root.as_deref().is_some_and(offline) {
            pending.root.clone_from(&self.root);
            pending.expanded = self.expanded.iter().filter(|p| valid(p)).cloned().collect();
            pending.collapsed = self.collapsed;
        }
        for tab in &self.tabs {
            if valid(&tab.path) && tab.path.parent().is_some_and(offline) {
                pending.tabs.push(tab.clone());
            }
        }
        pending.active = self
            .active
            .clone()
            .filter(|p| pending.tabs.iter().any(|t| t.path == *p));
        pending
    }

    fn with_unavailable(mut self, pending: &Session) -> Self {
        if self.root.is_none() && pending.root.is_some() {
            self.root.clone_from(&pending.root);
            self.expanded.clone_from(&pending.expanded);
            self.collapsed = pending.collapsed;
        }
        if self.tabs.is_empty() && self.active.is_none() {
            self.active.clone_from(&pending.active);
        }
        for tab in &pending.tabs {
            if self.tabs.len() < MAX_TABS && !self.tabs.iter().any(|t| t.path == tab.path) {
                self.tabs.push(tab.clone());
            }
        }
        self
    }

    // Validate on the worker, never create missing paths or follow saved links.
    fn prepare(&mut self, font: f32, width: f32) -> Option<OpenedFile> {
        self.root = self
            .root
            .take()
            .filter(|p| storage::check_path(p, true, false).is_ok());
        let mut seen = HashSet::new();
        self.tabs.retain(|tab| {
            valid(&tab.path)
                && seen.insert(tab.path.clone())
                && storage::check_path(&tab.path, false, false).is_ok()
        });
        // Older sessions recorded the active non-note path outside the tab list.
        if let Some(path) = &self.active {
            if !folder::is_markdown(path)
                && valid(path)
                && self.tabs.len() < MAX_TABS
                && !seen.contains(path)
                && storage::check_path(path, false, false).is_ok()
            {
                self.tabs.push(SavedTab {
                    path: path.clone(),
                    mode: View::Preview,
                    wrap: true,
                    block: 0,
                    offset: 0.,
                    line: None,
                });
            }
        }
        while !self.tabs.is_empty() {
            let ix = self
                .tabs
                .iter()
                .position(|t| Some(&t.path) == self.active.as_ref())
                .unwrap_or(0);
            let path = &self.tabs[ix].path;
            if let Ok(opened) = OpenedFile::read(path, font, width) {
                self.active = Some(path.clone());
                return Some(opened);
            }
            self.tabs.remove(ix);
        }
        self.active = None;
        None
    }
}

impl Workspace {
    fn preserve_previous_session(&self, loading: bool, has_folder: bool) -> bool {
        (self.unfulfilled_launch || self.session.restoring || loading)
            && self.tabs.is_empty()
            && !has_folder
    }
}

impl MdViewApp {
    pub(in crate::app) fn replace_session_root(&mut self) {
        self.workspace.unfulfilled_launch = false;
        // Explicitly choosing a root supersedes an offline library, even when
        // the replacement is subsequently closed before quitting.
        let pending = &mut self.workspace.session.unavailable;
        pending.root = None;
        pending.expanded.clear();
    }

    pub(in crate::app) fn set_restore_session(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.config.restore_session = enabled;
        self.workspace.session.forget = !enabled;
        if !enabled {
            self.workspace.session.unavailable = Session::default();
        }
        self.persist_config();
        cx.notify();
    }

    pub(super) fn track_window_bounds(&mut self, window: &mut Window, cx: &Context<Self>) {
        self.workspace.session.bounds = window.window_bounds();
        cx.observe_window_bounds(window, |view, window, _| {
            view.workspace.session.bounds = window.window_bounds();
        })
        .detach();
    }

    pub(super) fn capture_session(&self, cx: &App) -> Option<Session> {
        let state = &self.workspace.session;
        if state.closing {
            return None;
        }
        if !self.config.restore_session {
            return state.forget.then(Session::default);
        }
        if self
            .workspace
            .preserve_previous_session(self.loading, self.folder.is_some())
        {
            return None;
        }
        let bounds = state.bounds.get_bounds();
        let tabs = self
            .workspace
            .tabs
            .iter()
            .filter(|t| valid(&t.path))
            .map(|t| {
                let (scroll, top) = if Some(&t.path) == self.current_path.as_ref() {
                    (
                        self.list_state.logical_scroll_top(),
                        Some(self.reading_top(cx)),
                    )
                } else {
                    (t.scroll, t.resume_top)
                };
                SavedTab {
                    path: t.path.clone(),
                    mode: t.mode,
                    wrap: t.wrap,
                    block: scroll.item_ix,
                    offset: scroll.offset_in_item.into(),
                    line: saved_line(t.mode, top),
                }
            })
            .collect();
        Some(
            Session {
                window: [
                    bounds.origin.x.into(),
                    bounds.origin.y.into(),
                    bounds.size.width.into(),
                    bounds.size.height.into(),
                ],
                maximized: matches!(state.bounds, WindowBounds::Maximized(_)),
                root: self.library_root().filter(|p| valid(p)).map(Path::to_owned),
                expanded: self
                    .expanded_folders()
                    .filter(|p| valid(p))
                    .take(MAX_FOLDERS)
                    .map(Path::to_owned)
                    .collect(),
                sidebar: self.show_sidebar,
                collapsed: self.folder.as_ref().is_some_and(|folder| folder.collapsed),
                active: self.current_path.clone().filter(|p| valid(p)),
                tabs,
            }
            .with_unavailable(&state.unavailable),
        )
    }

    // A native last-window close can terminate the executor immediately. Finish
    // publication on the worker before allowing it, after any draft confirmation.
    pub(super) fn save_session_before_exit(
        &mut self,
        quit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if cx.windows().len() > 1 {
            return false;
        }
        let Some(session) = self.capture_session(cx) else {
            return false;
        };
        self.workspace.session.closing = true;
        self.workspace.busy = true;
        self.style_source(cx);
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor()
                .spawn(async move { session.save() })
                .await;
            let _ = this.update_in(cx, |_, window, cx| actions::finish_exit(quit, window, cx));
        })
        .detach();
        true
    }

    pub(in crate::app) fn resume_session(
        &mut self,
        saved: Session,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.workspace.session.restoring = true;
        let font = self.config.font_size;
        let width = self.config.content_max_width;
        let generation = self.load_generation;
        let epoch = self.workspace.epoch;
        cx.spawn_in(window, async move |this, cx| {
            let (saved, opened, unavailable, skipped) = cx
                .background_executor()
                .spawn(async move {
                    let mut available = saved.clone();
                    let opened = available.prepare(font, width);
                    // A legacy preview may add a tab even when another path
                    // was skipped. Compare paths, not just the total count.
                    let skipped = saved.root != available.root
                        || saved
                            .tabs
                            .iter()
                            .any(|old| !available.tabs.iter().any(|tab| tab.path == old.path));
                    let unavailable = if skipped {
                        saved.unavailable()
                    } else {
                        Session::default()
                    };
                    (available, opened, unavailable, skipped)
                })
                .await;
            let _ = this.update_in(cx, |view, window, cx| {
                view.workspace.session.restoring = false;
                // A file-open event, folder selection or dialog wins over slow I/O.
                if generation != view.load_generation
                    || epoch != view.workspace.epoch
                    || !view.config.restore_session
                    || !view.is_showing_welcome()
                    || view.workspace.busy
                    || view.modal()
                    || view.show_settings
                    || view.active_help_modal.is_some()
                    || !view.workspace.tabs.is_empty()
                {
                    return;
                }
                view.workspace.session.unavailable = unavailable;
                view.workspace.tabs = saved.tabs.into_iter().map(SavedTab::into_tab).collect();
                if let (Some(path), Some(opened)) = (saved.active, opened) {
                    view.finish_file(path, opened, Navigation::AfterClose, window, cx);
                }
                if let Some(root) = saved.root {
                    view.open_folder_with_state(root, Some(saved.expanded), cx);
                }
                view.show_sidebar = saved.sidebar;
                if let Some(folder) = &mut view.folder {
                    folder.collapsed = saved.collapsed;
                }
                if skipped {
                    view.set_transient_notice(
                        "Some session paths were unavailable. Check Recovery for drafts.",
                        cx,
                    );
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn saved_tab(path: PathBuf) -> SavedTab {
        SavedTab {
            path,
            mode: View::Split,
            wrap: false,
            block: 8,
            offset: 19.,
            line: Some(12),
        }
    }

    #[test]
    fn failed_explicit_open_is_not_a_request_to_replace_the_last_window_with_home() {
        let mut workspace = Workspace {
            unfulfilled_launch: true,
            ..Workspace::default()
        };
        assert!(workspace.preserve_previous_session(true, false));
        assert!(workspace.preserve_previous_session(false, false));
        assert!(!workspace.preserve_previous_session(false, true));
        workspace.unfulfilled_launch = false;
        assert!(!workspace.preserve_previous_session(false, false));
        assert!(workspace.preserve_previous_session(true, false));
        workspace.tabs.push(Tab::deferred("loaded.md".into()));
        assert!(!workspace.preserve_previous_session(true, false));
    }

    #[test]
    fn reopen_uses_fresh_active_text_and_leaves_background_tabs_unloaded() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().canonicalize().unwrap();
        let root = dir.join("知识库");
        let nested = root.join("电机");
        fs::create_dir_all(&nested).unwrap();
        let note = nested.join("实验.md");
        let loose = dir.join("实验.md");
        fs::write(&loose, "loose").unwrap();
        fs::write(&note, "before").unwrap();
        let session = Session {
            window: [20., 30., 1000., 700.],
            maximized: false,
            root: Some(root.clone()),
            sidebar: true,
            collapsed: true,
            expanded: vec![nested.clone()],
            active: Some(note.clone()),
            tabs: vec![saved_tab(loose.clone()), saved_tab(note.clone())],
        };
        session.write(&dir).unwrap();
        fs::write(&note, "updated while closed").unwrap();
        let mut saved = Session::read(&dir).unwrap();
        let Some(OpenedFile::Note(opened)) = saved.prepare(14., 800.) else {
            panic!()
        };
        assert_eq!(opened.base.text.as_ref(), "updated while closed");
        assert_eq!(saved.root, Some(root));
        assert!(saved.sidebar && saved.collapsed);
        assert_eq!(saved.expanded, vec![nested]);
        assert_eq!(saved.active.as_ref(), Some(&note));
        let tab = saved.tabs.remove(0).into_tab();
        assert_eq!(tab.path, loose);
        assert!(tab.base.is_none() && tab.input.is_none() && !tab.dirty);
        assert_eq!(tab.retained_bytes(), 0);
        assert_eq!(tab.mode, View::Split);
        assert!(!tab.wrap);
        assert_eq!(tab.resume_top, Some(ReadingTop::Line(12, 0.)));
        assert_eq!(tab.scroll.item_ix, 8);
        assert_eq!(tab.scroll.offset_in_item, px(19.));
    }

    #[test]
    fn session_restores_the_top_line_or_end_but_preview_uses_block_offsets() {
        for mode in [View::Split, View::Source] {
            for (top, expected) in [
                (ReadingTop::Line(160, 0.4), ReadingTop::Line(160, 0.)),
                (ReadingTop::End, ReadingTop::End),
            ] {
                let mut saved = saved_tab("test.md".into());
                saved.mode = mode;
                saved.line = saved_line(mode, Some(top));
                assert_eq!(saved.into_tab().resume_top, Some(expected));
            }
        }
        let mut legacy = saved_tab("test.md".into());
        legacy.mode = View::Preview;
        assert_eq!(legacy.into_tab().resume_top, None);
        assert_eq!(saved_line(View::Preview, Some(ReadingTop::End)), None);
    }

    #[test]
    fn restored_source_is_always_read_only_even_with_a_saved_split_mode() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().canonicalize().unwrap().join("main.c");
        fs::write(&path, "int main(void) {}").unwrap();
        for tabs in [vec![], vec![saved_tab(path.clone())]] {
            let mut saved = Session {
                active: Some(path.clone()),
                tabs,
                ..Default::default()
            };
            let Some(OpenedFile::Preview(file)) = saved.prepare(14., 800.) else {
                panic!()
            };
            assert!(matches!(file.kind, Preview::Text("C")));
            assert_eq!(saved.tabs.len(), 1);
            let tab = saved.tabs.remove(0).into_tab();
            assert_eq!(tab.mode, View::Preview);
            assert!(tab.input.is_none() && tab.base.is_none() && tab.resume_top.is_none());
        }
    }

    #[test]
    fn missing_and_duplicate_paths_do_not_displace_a_valid_note() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().canonicalize().unwrap();
        let valid = dir.join("good.md");
        let missing = dir.join("missing.md");
        fs::write(&valid, "kept").unwrap();
        let mut s = Session {
            root: Some(dir.join("missing")),
            active: Some(missing.clone()),
            tabs: vec![
                saved_tab(missing.clone()),
                saved_tab(valid.clone()),
                saved_tab(valid.clone()),
                saved_tab(PathBuf::from("../relative.md")),
                saved_tab(dir.join("abc.pdf")),
            ],
            ..Default::default()
        };
        assert!(s.prepare(14., 800.).is_some());
        assert_eq!(s.tabs.len(), 1);
        assert_eq!(s.active, Some(valid));
        assert!(s.root.is_none() && !missing.exists() && !dir.join("missing").exists());
    }

    #[test]
    fn unavailable_volume_is_retried_without_reviving_deleted_notes() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().canonicalize().unwrap();
        let root = dir.join("offline");
        let path = root.join("note.md");
        let saved = Session {
            root: Some(root.clone()),
            active: Some(path.clone()),
            tabs: vec![saved_tab(path.clone()), saved_tab(dir.join("deleted.md"))],
            ..Default::default()
        };
        let mut retry = Session::default().with_unavailable(&saved.unavailable());
        assert_eq!(retry.tabs.len(), 1);
        assert_eq!(retry.root.as_ref(), Some(&root));
        assert!(!root.exists());
        fs::create_dir(root).unwrap();
        fs::write(&path, "back online").unwrap();
        assert!(retry.prepare(14., 800.).is_some());
        assert_eq!(retry.active, Some(path));
    }

    #[test]
    fn bad_metadata_cannot_create_unbounded_tabs_or_follow_links() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().canonicalize().unwrap();
        let path = dir.join(FILE);
        fs::write(&path, b"{broken").unwrap();
        assert!(Session::read(&dir).is_err());
        let session = Session {
            tabs: (0..=MAX_TABS)
                .map(|i| saved_tab(dir.join(format!("{i}.md"))))
                .collect(),
            ..Default::default()
        };
        session.write(&dir).unwrap();
        assert!(Session::read(&dir).is_err());
        fs::File::create(&path)
            .unwrap()
            .set_len((MAX_BYTES + 1) as u64)
            .unwrap();
        assert!(Session::read(&dir).is_err());
        #[cfg(unix)]
        {
            let real = dir.join("other");
            fs::rename(&path, &real).unwrap();
            std::os::unix::fs::symlink(&real, &path).unwrap();
            assert!(Session::read(&dir).is_err());
            assert!(Session::default().write(&dir).is_err());
            assert!(path.is_symlink());
        }
    }
}
