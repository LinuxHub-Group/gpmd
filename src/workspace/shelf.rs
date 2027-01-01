//! Path metadata only. One FIFO per application, one locked read/modify/replace
//! per operation across processes. Never write a window's (possibly stale) copy.
mod home;

use super::*;
use crate::app::folder::controls::tip;
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::Read;

const PINS: usize = 24;
const RECENT: usize = 32;
const MAX_BYTES: u64 = 512 * 1024;
const FILE: &str = "shelf-v1.json";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    path: PathBuf,
    folder: bool,
}

#[derive(Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entries {
    pins: Vec<Entry>,
    recent: Vec<Entry>,
}

enum Change {
    Load,
    Visit(Entry),
    Pin(Entry, bool),
    Rename(PathBuf, Option<PathBuf>),
    Forget(PathBuf),
    Clear,
}

pub(super) fn valid(path: &Path) -> bool {
    use std::path::Component;
    path.is_absolute()
        && path.as_os_str().len() <= 4096
        && path
            .to_str()
            .is_some_and(|s| !s.chars().any(char::is_control))
        && path.components().all(|part| match part {
            Component::ParentDir => false,
            #[cfg(windows)]
            Component::Prefix(p) => matches!(
                p.kind(),
                std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)
            ),
            #[cfg(windows)]
            Component::Normal(name) => !name.to_string_lossy().contains(':'),
            _ => true,
        })
}

impl Entries {
    fn pinned(&self, path: &Path) -> bool {
        self.pins.iter().any(|e| e.path == path)
    }

    fn check(&self) -> io::Result<()> {
        if self.pins.len() > PINS
            || self.recent.len() > RECENT
            || [&self.pins, &self.recent].iter().any(|list| {
                let mut seen = HashSet::new();
                list.iter()
                    .any(|e| !valid(&e.path) || !seen.insert(&e.path))
            })
        {
            return Err(io::Error::other(
                "Invalid or oversized shelf. Existing data was not replaced.",
            ));
        }
        Ok(())
    }

    fn apply(&mut self, change: Change) -> io::Result<()> {
        match change {
            Change::Load => (),
            Change::Visit(entry) => {
                self.recent.retain(|e| e.path != entry.path);
                self.recent.insert(0, entry);
                self.recent.truncate(RECENT);
            }
            Change::Pin(entry, true) if !self.pinned(&entry.path) => {
                if self.pins.len() >= PINS {
                    return Err(io::Error::other(format!(
                        "All {PINS} pins are in use. Unpin an item first."
                    )));
                }
                self.pins.push(entry);
            }
            Change::Pin(_, true) => (),
            Change::Pin(entry, false) => self.pins.retain(|e| e.path != entry.path),
            Change::Forget(path) => self.recent.retain(|e| e.path != path),
            Change::Clear => self.recent.clear(),
            Change::Rename(old, new) => {
                for list in [&mut self.pins, &mut self.recent] {
                    let mut seen = HashSet::new();
                    list.retain_mut(|e| {
                        if e.path == old {
                            let Some(dest) = &new else { return false };
                            e.path.clone_from(dest);
                        }
                        seen.insert(e.path.clone())
                    });
                }
            }
        }
        self.check()
    }
}

pub(super) mod storage {
    use super::*;

    fn real(path: &Path) -> io::Result<fs::Metadata> {
        let meta = fs::symlink_metadata(path)?;
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 {
                return Err(io::Error::other("Reparse points are not supported"));
            }
        }
        if meta.is_symlink() {
            return Err(io::Error::other("Symbolic links are not supported"));
        }
        Ok(meta)
    }

    // Walk from the root, including the final component (without a trailing slash).
    // Only create directories for the trusted config path, never for a saved entry.
    pub(in crate::app::workspace) fn check_path(
        path: &Path,
        folder: bool,
        create: bool,
    ) -> io::Result<()> {
        if !valid(path) {
            return Err(io::Error::other("Expected an absolute local UTF-8 path"));
        }
        // Rebuilding a verbatim Windows path one component at a time can
        // lose its drive when RootDir is pushed. Borrow the actual ancestors
        // instead. Strip trailing separators before checking the final link.
        let path = path.components().as_path();
        let ancestors: Vec<_> = path.ancestors().filter(|p| p.is_absolute()).collect();
        for part in ancestors.into_iter().rev() {
            let meta = match real(part) {
                Err(e) if create && e.kind() == io::ErrorKind::NotFound => {
                    match fs::create_dir(part) {
                        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
                        _ => real(part)?,
                    }
                }
                other => other?,
            };
            let directory = folder || part != path;
            if (directory && !meta.is_dir()) || (!directory && !meta.is_file()) {
                return Err(io::Error::other("Path is no longer the expected kind"));
            }
        }
        Ok(())
    }

    pub(in crate::app::workspace) fn open_file(path: &Path, lock: bool) -> io::Result<File> {
        match real(path) {
            Ok(meta) if meta.is_file() => (),
            Ok(_) => return Err(io::Error::other("Not a regular shelf file")),
            Err(e) if lock && e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
        let mut opts = OpenOptions::new();
        opts.read(true).write(lock).create(lock);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600).custom_flags(mdview::file_flags::REGULAR);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            opts.custom_flags(0x00200000); // OPEN_REPARSE_POINT
        }
        let file = opts.open(path)?;
        if !file.metadata()?.is_file() {
            return Err(io::Error::other("Unsafe shelf file"));
        }
        Ok(file)
    }

    // Resolve config components relative to pinned parents. Keep the final handle
    // alive through publication, even if a directory gets replaced concurrently.
    #[cfg(target_os = "linux")]
    pub(in crate::app::workspace) fn config_handle(dir: &Path) -> io::Result<(File, PathBuf)> {
        use std::os::{fd::AsRawFd, unix::fs::OpenOptionsExt};
        if !valid(dir) {
            return Err(io::Error::other("Invalid config directory"));
        }
        let location = |file: &File| PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()));
        let mut handle = File::open("/")?;
        let mut opts = OpenOptions::new();
        opts.read(true).custom_flags(mdview::file_flags::DIRECTORY);
        for part in dir.components() {
            let std::path::Component::Normal(name) = part else {
                continue;
            };
            let path = location(&handle).join(name);
            handle = match opts.open(&path) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    if let Err(e) = fs::create_dir(&path) {
                        if e.kind() != io::ErrorKind::AlreadyExists {
                            return Err(e);
                        }
                    }
                    opts.open(path)?
                }
                other => other?,
            };
        }
        let path = location(&handle);
        Ok((handle, path))
    }

    pub(super) fn transact(dir: &Path, change: Change) -> io::Result<Entries> {
        #[cfg(target_os = "linux")]
        let (_handle, dir) = config_handle(dir)?;
        #[cfg(not(target_os = "linux"))]
        check_path(dir, true, true)?;
        let lock = open_file(&dir.join("shelf-v1.lock"), true)?;
        lock.lock()?;
        let path = dir.join(FILE);
        let mut entries = match open_file(&path, false) {
            Ok(file) => {
                let mut bytes = Vec::new();
                file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
                if bytes.len() as u64 > MAX_BYTES {
                    return Err(io::Error::other("Shelf file is too large"));
                }
                serde_json::from_slice::<Entries>(&bytes)?
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Entries::default(),
            Err(e) => return Err(e),
        };
        entries.check()?;
        if !matches!(change, Change::Load) {
            entries.apply(change)?;
            let mut tmp = tempfile::NamedTempFile::new_in(dir.as_os_str())?;
            serde_json::to_writer(&mut tmp, &entries)?;
            tmp.as_file().sync_all()?;
            tmp.persist(path)?;
        }
        Ok(entries)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn item(i: usize) -> Entry {
            Entry {
                path: std::env::temp_dir().join(format!("旅行/ノート {i}.md")),
                folder: false,
            }
        }

        #[test]
        fn bounded_mru_and_independent_stable_pins() {
            let mut s = Entries::default();
            for i in 0..PINS {
                s.apply(Change::Pin(item(i), true)).unwrap();
            }
            assert!(s.apply(Change::Pin(item(PINS), true)).is_err());
            for i in 0..=RECENT {
                s.apply(Change::Visit(item(i))).unwrap();
            }
            s.apply(Change::Visit(item(3))).unwrap();
            assert_eq!(s.recent.len(), RECENT);
            assert_eq!(s.recent[0], item(3));
            assert_eq!(s.recent[1], item(RECENT));
            assert!(!s.recent.contains(&item(0)));
            s.apply(Change::Clear).unwrap();
            assert!(s.recent.is_empty());
            assert_eq!(s.pins, (0..PINS).map(item).collect::<Vec<_>>());
            s.apply(Change::Pin(item(0), false)).unwrap();
            assert!(!s.pinned(&item(0).path));
        }

        #[test]
        fn concurrent_writers_merge_then_rename_and_forget() {
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path().canonicalize().unwrap().join("mdview");
            std::thread::scope(|scope| {
                for i in 0..8 {
                    let dir = &dir;
                    scope.spawn(move || transact(dir, Change::Pin(item(i), true)).unwrap());
                }
            });
            let folder = Entry {
                folder: true,
                ..item(9)
            };
            transact(&dir, Change::Visit(folder.clone())).unwrap();
            let s = transact(&dir, Change::Visit(item(0))).unwrap();
            assert_eq!(s.pins.len(), 8);
            let s = transact(&dir, Change::Rename(item(0).path, Some(item(1).path))).unwrap();
            assert_eq!(s.pins.len(), 7);
            assert_eq!(s.recent, [item(1), folder.clone()]);
            transact(&dir, Change::Forget(folder.path)).unwrap();
            let s = transact(&dir, Change::Rename(item(1).path, None)).unwrap();
            assert!(s.recent.is_empty());
            assert_eq!(s.pins.len(), 6);
            assert_eq!(transact(&dir, Change::Load).unwrap(), s);
        }

        #[test]
        fn invalid_data_never_overwritten() {
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path().canonicalize().unwrap();
            let path = dir.join(FILE);
            for bad in [b"{".to_vec(), vec![b' '; MAX_BYTES as usize + 1]] {
                fs::write(&path, &bad).unwrap();
                assert!(transact(&dir, Change::Visit(item(0))).is_err());
                assert_eq!(fs::read(&path).unwrap(), bad);
            }
            // PathBuf::join normalizes `..` away on a verbatim Windows path.
            let mut traversal = dir.into_os_string();
            let sep = std::path::MAIN_SEPARATOR;
            traversal.push(format!("{sep}..{sep}traversal"));
            assert!(!valid(Path::new(&traversal)));
        }

        #[cfg(unix)]
        #[test]
        fn rejects_symlinked_config_lock_data_and_visit_targets() {
            use std::os::unix::fs::symlink;
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path().canonicalize().unwrap();
            let link = dir.join("link");
            symlink(&dir, &link).unwrap();
            assert!(transact(&link.join("mdview"), Change::Clear).is_err());
            assert!(!dir.join("mdview").exists());
            assert!(check_path(&link.join(""), true, false).is_err());
            for name in ["shelf-v1.lock", FILE] {
                let path = dir.join(name);
                symlink(dir.join("missing"), &path).unwrap();
                assert!(transact(&dir, Change::Clear).is_err());
                assert!(path.is_symlink());
                fs::remove_file(path).unwrap();
            }
        }
    }
} // storage

#[derive(Clone, Default)]
struct SnapshotView {
    entries: Option<Arc<Entries>>,
    error: Option<String>,
}

#[derive(Clone, Copy)]
enum OpenFrom {
    Shelf,
    Home,
}

#[derive(Default)]
pub(in crate::app) struct Shelf {
    view: SnapshotView,
    opening: Option<Task<()>>,
}

struct Service {
    tx: async_channel::Sender<Change>,
    view: SnapshotView,
}
impl gpui::Global for Service {}

fn start(cx: &mut App) {
    let (tx, rx) = async_channel::bounded(64);
    let (updates, results) = async_channel::bounded(2);
    let mut worker = Some(cx.background_executor().spawn(async move {
        while let Ok(change) = rx.recv().await {
            let result = AppConfig::config_dir()
                .ok_or_else(|| io::Error::other("No config directory"))
                .and_then(|dir| storage::transact(&dir, change));
            let _ = updates.send(result).await;
        }
    }));
    // Drain pending changes even if the last window closed immediately after Pin.
    let stop = tx.clone();
    let drain = results.clone();
    cx.on_app_quit(move |_| {
        stop.close();
        drain.close();
        let task = worker.take();
        async move {
            if let Some(task) = task {
                task.await;
            }
        }
    })
    .detach();
    cx.set_global(Service {
        tx,
        view: SnapshotView::default(),
    });
    cx.spawn(async move |cx| {
        while let Ok(result) = results.recv().await {
            cx.update_global::<Service, _>(|service, _| match result {
                Ok(entries) => {
                    service.view = SnapshotView {
                        entries: Some(Arc::new(entries)),
                        error: None,
                    }
                }
                Err(e) => service.view.error = Some(format!("Library shelf: {e:.180}")),
            });
        }
    })
    .detach();
}

impl MdViewApp {
    pub(in crate::app) fn init_shelf(&mut self, cx: &mut Context<Self>) {
        if !cx.has_global::<Service>() {
            start(cx);
        }
        self.workspace.shelf.view = cx.global::<Service>().view.clone();
        cx.observe_global::<Service>(|this, cx| {
            this.workspace.shelf.view = cx.global::<Service>().view.clone();
            if let Some(message) = this.workspace.shelf.view.error.clone() {
                this.set_transient_notice(message, cx);
            }
            cx.notify();
        })
        .detach();
        self.change_shelf(Change::Load, cx);
    }

    fn change_shelf(&mut self, change: Change, cx: &mut Context<Self>) {
        let valid_paths = match &change {
            Change::Visit(e) | Change::Pin(e, _) => valid(&e.path),
            Change::Rename(old, new) => valid(old) && new.as_deref().is_none_or(valid),
            _ => true,
        };
        if !valid_paths || cx.global::<Service>().tx.try_send(change).is_err() {
            let message = if valid_paths {
                "Shelf busy. Change not saved; try again."
            } else {
                "Shelf not changed: expected a local UTF-8 path of at most 4096 bytes."
            };
            self.workspace.shelf.view.error = Some(message.into());
            self.set_transient_notice(message, cx);
        }
    }

    pub(in crate::app) fn visit_shelf(
        &mut self,
        path: &Path,
        folder: bool,
        cx: &mut Context<Self>,
    ) {
        self.change_shelf(
            Change::Visit(Entry {
                path: path.into(),
                folder,
            }),
            cx,
        );
    }

    pub(in crate::app) fn rename_shelf(
        &mut self,
        old: &Path,
        new: Option<&Path>,
        cx: &mut Context<Self>,
    ) {
        self.change_shelf(Change::Rename(old.into(), new.map(PathBuf::from)), cx);
    }

    pub(in crate::app) fn is_pinned(&self) -> bool {
        self.current_path.as_ref().is_some_and(|path| {
            self.workspace
                .shelf
                .view
                .entries
                .as_ref()
                .is_some_and(|e| e.pinned(path))
        })
    }

    pub(in crate::app) fn toggle_pin(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.current_path.clone() {
            self.change_shelf(
                Change::Pin(
                    Entry {
                        path,
                        folder: false,
                    },
                    !self.is_pinned(),
                ),
                cx,
            );
        }
    }

    fn shelf_open_allowed(&self, from: OpenFrom) -> bool {
        !self.loading
            && !self.workspace.busy
            && !self.show_settings
            && self.active_help_modal.is_none()
            && match from {
                OpenFrom::Shelf => matches!(self.workspace.dialog, Some(dialogs::Dialog::Shelf)),
                OpenFrom::Home => self.home_visible() && !self.modal(),
            }
    }

    fn open_shelf_entry(
        &mut self,
        entry: Entry,
        from: OpenFrom,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.shelf_open_allowed(from) {
            return;
        }
        // A folder picker can change the library without starting a document load.
        let root = self.library_root().map(Path::to_owned);
        let generation = self.load_generation;
        let epoch = self.workspace.epoch;
        let focus = window.focused(cx);
        // Do not probe a history of potentially offline drives on startup or render.
        self.workspace.shelf.opening = Some(cx.spawn_in(window, async move |this, cx| {
            let (entry, result) = cx
                .background_executor()
                .spawn(async move {
                    let result = storage::check_path(&entry.path, entry.folder, false);
                    (entry, result)
                })
                .await;
            let _ = this.update_in(cx, |view, window, cx| {
                if !view.shelf_open_allowed(from)
                    || view.load_generation != generation
                    || view.workspace.epoch != epoch
                    || view.library_root() != root.as_deref()
                    || window.focused(cx) != focus
                    || !window.is_window_active()
                {
                    return;
                }
                if let Err(err) = result {
                    let message =
                        format!("Unavailable: {err}. Unpin or forget this path in Library Shelf.");
                    match from {
                        OpenFrom::Shelf => view.workspace.shelf.view.error = Some(message),
                        OpenFrom::Home => view.error_banner = Some(message),
                    }
                    cx.notify();
                    return;
                }
                if matches!(from, OpenFrom::Shelf) {
                    view.dismiss_dialog(window, cx);
                }
                view.open_path(entry.path, None, window, cx);
            });
        }));
    }

    pub(in crate::app) fn render_shelf(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = self.theme;
        let c = theme.chrome;
        let view = &self.workspace.shelf.view;
        let muted = hsla_from_rgb(c.text_muted);
        let accent = hsla_from_rgb(c.accent);
        let button = move |id: &'static str, text: &'static str| {
            div()
                .id(id)
                .flex_none()
                .rounded(px(5.))
                .px(px(9.))
                .h(px(28.))
                .flex()
                .items_center()
                .cursor_pointer()
                .text_size(px(12.5))
                .text_color(muted)
                .hover(move |s| {
                    s.bg(hsla_from_rgb(c.hover_bg))
                        .text_color(hsla_from_rgb(c.text))
                })
                .child(text)
        };
        let mut panel = div()
            .w(px(680.))
            .max_w_full()
            .p(px(20.))
            .rounded(px(10.))
            .shadow(popup_shadows())
            .border_1()
            .border_color(hsla_from_rgb(c.border))
            .bg(hsla_from_rgb(c.panel_bg))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(18.))
                            .child("Library shelf"),
                    )
                    .child(button("close-shelf", "Close").on_click(
                        cx.listener(|this, _, window, cx| this.dismiss_dialog(window, cx)),
                    )),
            )
            .child(div().h(px(1.)).bg(hsla_from_rgb(c.border_subtle)))
            .when_some(view.error.clone(), |el, message| {
                el.child(div().text_color(accent).text_size(px(12.)).child(message))
            });
        if let Some(entries) = &view.entries {
            let pins = entries.pins.len();
            let recent: Vec<_> = (0..entries.recent.len())
                .filter(|&i| !entries.pinned(&entries.recent[i].path))
                .collect();
            let count = pins + recent.len();
            if count == 0 {
                panel = panel.child(
                    div()
                        .py(px(24.))
                        .text_size(px(13.))
                        .child("Open a note or folder to see it here."),
                );
            } else {
                let height = (f32::from(window.viewport_size().height) - 245.)
                    .clamp(60., 480.)
                    .min(count as f32 * 48.);
                let rows = entries.clone();
                panel = panel.child(
                    uniform_list(
                        "shelf-rows",
                        count,
                        cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
                            range
                                .map(|ix| {
                                    let pinned = ix < pins;
                                    let entry = if pinned {
                                        &rows.pins[ix]
                                    } else {
                                        &rows.recent[recent[ix - pins]]
                                    };
                                    let path = entry.path.display().to_string();
                                    let parent =
                                        entry.path.parent().map(|dir| dir.display().to_string());
                                    let name = entry
                                        .path
                                        .file_name()
                                        .unwrap_or(entry.path.as_os_str())
                                        .to_string_lossy()
                                        .into_owned();
                                    let icon = if entry.folder {
                                        Icon::FolderOpen
                                    } else {
                                        Icon::FileText
                                    };
                                    let target = entry.clone();
                                    let pin = entry.clone();
                                    div()
                                        .id(("shelf-item", ix))
                                        .w_full()
                                        .flex()
                                        .items_center()
                                        .h(px(48.))
                                        .child(
                                            div()
                                                .id("open")
                                                .min_w_0()
                                                .flex_1()
                                                .flex()
                                                .items_center()
                                                .gap(px(9.))
                                                .px(px(6.))
                                                .h_full()
                                                .cursor_pointer()
                                                .rounded(px(5.))
                                                .hover(move |s| s.bg(hsla_from_rgb(c.hover_bg)))
                                                .tooltip(tip(theme, path))
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.open_shelf_entry(
                                                            target.clone(),
                                                            OpenFrom::Shelf,
                                                            window,
                                                            cx,
                                                        )
                                                    },
                                                ))
                                                .child(icon_svg(
                                                    icon,
                                                    16.,
                                                    if pinned { accent } else { muted },
                                                ))
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .flex()
                                                        .flex_col()
                                                        .child(
                                                            div()
                                                                .truncate()
                                                                .text_size(px(13.))
                                                                .font_weight(FontWeight::MEDIUM)
                                                                .child(name),
                                                        )
                                                        .when_some(parent, |el, parent| {
                                                            el.child(
                                                                div()
                                                                    .truncate()
                                                                    .text_size(px(12.))
                                                                    .text_color(muted)
                                                                    .child(parent),
                                                            )
                                                        }),
                                                ),
                                        )
                                        .child(
                                            button("pin", if pinned { "Unpin" } else { "Pin" })
                                                .when(pinned, |el| el.text_color(accent))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.change_shelf(
                                                        Change::Pin(pin.clone(), !pinned),
                                                        cx,
                                                    )
                                                })),
                                        )
                                        .when(!pinned, |el| {
                                            let path = entry.path.clone();
                                            el.child(
                                                crate::app::folder::controls::button(
                                                    theme,
                                                    "forget",
                                                    Icon::WindowClose,
                                                    "Remove from recent",
                                                )
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.change_shelf(
                                                        Change::Forget(path.clone()),
                                                        cx,
                                                    )
                                                })),
                                            )
                                        })
                                })
                                .collect()
                        }),
                    )
                    .w_full()
                    .h(px(height)),
                );
            }
            if !entries.recent.is_empty() {
                panel = panel.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(button("clear-recent", "Clear recent").on_click(
                            cx.listener(|this, _, _, cx| this.change_shelf(Change::Clear, cx)),
                        ))
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(muted)
                                .child("Pins and files are kept."),
                        ),
                );
            }
        } else if view.error.is_none() {
            panel = panel.child("Loading shelf…");
        }
        div()
            .id("shelf-overlay")
            .absolute()
            .inset_0()
            .occlude()
            .bg(rgba(0x00000055))
            .p(px(16.))
            .flex()
            .items_center()
            .justify_center()
            .child(panel)
            .into_any_element()
    }
}
