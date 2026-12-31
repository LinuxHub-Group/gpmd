//! Watch the containing directory, not the inode: editors frequently save by rename.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_channel::Receiver;
use notify::event::ModifyKind;
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

pub struct FileWatch {
    _watcher: RecommendedWatcher,
    changes: Receiver<notify::Result<()>>,
}

/// Which cached directories need to be rescanned after a native filesystem event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FolderRefresh {
    All,
    Dirs(Vec<PathBuf>),
}

#[derive(Default)]
struct DirtyDirs {
    all: bool,
    dirs: HashSet<PathBuf>,
}

/// Cloneable async receiver waiting on coalesced [`FolderWatch`] events.
#[derive(Clone)]
pub struct FolderWatchEvents {
    dirty: Arc<Mutex<DirtyDirs>>,
    wake: Receiver<()>,
}

impl FolderWatchEvents {
    /// Waits for the next batch of directory changes, coalescing bursts into one refresh.
    pub async fn changed(&self, executor: &gpui::BackgroundExecutor) -> Option<FolderRefresh> {
        self.wake.recv().await.ok()?;
        executor.timer(std::time::Duration::from_millis(180)).await;
        // Drain any wake token emitted during the coalescing window.
        let _ = self.wake.try_recv();
        let mut guard = self.dirty.lock().ok()?;
        if guard.all {
            guard.all = false;
            guard.dirs.clear();
            Some(FolderRefresh::All)
        } else if guard.dirs.is_empty() {
            None
        } else {
            Some(FolderRefresh::Dirs(guard.dirs.drain().collect()))
        }
    }
}

/// Watches only the currently expanded directories in the Files tree (`NonRecursive`),
/// avoiding exhausting `inotify` limits on large workspaces and keeping idle CPU at 0%.
pub struct FolderWatch {
    watcher: RecommendedWatcher,
    watched: HashSet<PathBuf>,
    canonical_to_raw: Arc<Mutex<HashMap<PathBuf, PathBuf>>>,
    events: FolderWatchEvents,
}

fn is_directory_listing_event(event: &Event) -> bool {
    if event.need_rescan() {
        return true;
    }
    matches!(
        event.kind,
        EventKind::Create(_)
            | EventKind::Remove(_)
            | EventKind::Modify(ModifyKind::Name(_))
            | EventKind::Modify(ModifyKind::Any)
            | EventKind::Any
            | EventKind::Other
    )
}

impl FolderWatch {
    pub fn new(initial_dirs: &HashSet<PathBuf>) -> notify::Result<Self> {
        let canonical_to_raw: Arc<Mutex<HashMap<PathBuf, PathBuf>>> = Arc::default();
        let dirty: Arc<Mutex<DirtyDirs>> = Arc::default();
        let (tx, wake) = async_channel::bounded(1);
        let map_for_cb = Arc::clone(&canonical_to_raw);
        let dirty_for_cb = Arc::clone(&dirty);

        let watcher = notify::recommended_watcher(move |event: notify::Result<Event>| {
            let Ok(event) = event else {
                if let Ok(mut d) = dirty_for_cb.lock() {
                    d.all = true;
                }
                let _ = tx.try_send(());
                return;
            };
            if !is_directory_listing_event(&event) {
                return;
            }
            let mut matched = false;
            if event.need_rescan() {
                if let Ok(mut d) = dirty_for_cb.lock() {
                    d.all = true;
                }
                matched = true;
            } else if let Ok(map) = map_for_cb.lock() {
                if let Ok(mut d) = dirty_for_cb.lock() {
                    for candidate in &event.paths {
                        // A watched dir may appear directly or as the parent of a changed entry.
                        for probe in [Some(candidate.as_path()), candidate.parent()] {
                            let Some(dir) = probe else {
                                continue;
                            };
                            if let Some(raw) = map.get(dir) {
                                d.dirs.insert(raw.clone());
                                matched = true;
                            } else if cfg!(windows) {
                                if let Some((_, raw)) = map.iter().find(|(k, _)| {
                                    k.as_os_str().eq_ignore_ascii_case(dir.as_os_str())
                                }) {
                                    d.dirs.insert(raw.clone());
                                    matched = true;
                                }
                            }
                        }
                    }
                }
            }
            if matched {
                let _ = tx.try_send(());
            }
        })?;

        let mut this = Self {
            watcher,
            watched: HashSet::new(),
            canonical_to_raw,
            events: FolderWatchEvents { dirty, wake },
        };
        this.sync_dirs(initial_dirs);
        Ok(this)
    }

    /// Returns a cloneable async event stream for the background refresh task.
    pub fn events(&self) -> FolderWatchEvents {
        self.events.clone()
    }

    /// Synchronizes the watcher so it observes exactly `dirs` (non-recursively).
    pub fn sync_dirs(&mut self, dirs: &HashSet<PathBuf>) {
        let to_remove: Vec<PathBuf> = self.watched.difference(dirs).cloned().collect();
        for dir in to_remove {
            let _ = self.watcher.unwatch(&dir);
            self.watched.remove(&dir);
            if let Ok(mut map) = self.canonical_to_raw.lock() {
                map.retain(|_, raw| raw != &dir);
            }
        }
        for dir in dirs {
            if self.watched.contains(dir) {
                continue;
            }
            if self.watcher.watch(dir, RecursiveMode::NonRecursive).is_ok() {
                let canon = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.clone());
                if let Ok(mut map) = self.canonical_to_raw.lock() {
                    map.insert(dir.clone(), dir.clone());
                    map.insert(canon, dir.clone());
                }
                self.watched.insert(dir.clone());
            }
        }
    }
}

fn names_match(a: &OsStr, b: &OsStr) -> bool {
    a == b || (cfg!(windows) && a.eq_ignore_ascii_case(b))
}

fn dirs_match(candidate_dir: &Path, raw_dir: &Path, canonical_dir: &Path) -> bool {
    if candidate_dir.as_os_str().is_empty() {
        return true;
    }
    candidate_dir == raw_dir
        || candidate_dir == canonical_dir
        || (cfg!(windows)
            && (candidate_dir
                .as_os_str()
                .eq_ignore_ascii_case(raw_dir.as_os_str())
                || candidate_dir
                    .as_os_str()
                    .eq_ignore_ascii_case(canonical_dir.as_os_str())))
}

fn affects_file(event: &Event, target_name: &OsStr, raw_dir: &Path, canonical_dir: &Path) -> bool {
    // Opening/reading our own document must never trigger a reload loop.
    if matches!(event.kind, EventKind::Access(_)) {
        return false;
    }
    if target_name.is_empty() {
        return false;
    }
    event.need_rescan()
        || event.paths.iter().any(|candidate| {
            let Some(name) = candidate.file_name() else {
                return false;
            };
            if !names_match(name, target_name) {
                return false;
            }
            // FSEvents on macOS can emit events from nested subdirectories even on a
            // non-recursive watch; verify the parent directory matches either the raw
            // or canonicalized watched directory (e.g. /tmp vs /private/tmp).
            candidate
                .parent()
                .is_none_or(|parent| dirs_match(parent, raw_dir, canonical_dir))
        })
}

impl FileWatch {
    /// Install before reading so an edit during parsing isn't lost.
    pub fn new(path: &Path) -> notify::Result<Self> {
        let target_name = path.file_name().unwrap_or_default().to_os_string();
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let raw_dir: PathBuf = parent.to_path_buf();
        let canonical_dir: PathBuf =
            std::fs::canonicalize(parent).unwrap_or_else(|_| raw_dir.clone());
        let (tx, changes) = async_channel::bounded(1);
        let raw_for_cb = raw_dir.clone();
        let canonical_for_cb = canonical_dir.clone();
        let mut watcher = notify::recommended_watcher(move |event: notify::Result<Event>| {
            let message = match event {
                Ok(event) if affects_file(&event, &target_name, &raw_for_cb, &canonical_for_cb) => {
                    Ok(())
                }
                Ok(_) => return,
                Err(err) => Err(err),
            };
            // One dirty bit is sufficient even if the user saves repeatedly during parsing.
            let _ = tx.try_send(message);
        })?;
        watcher.watch(parent, RecursiveMode::NonRecursive)?;
        Ok(Self {
            _watcher: watcher,
            changes,
        })
    }

    pub async fn changed(&self, executor: &gpui::BackgroundExecutor) -> notify::Result<()> {
        self.changes
            .recv()
            .await
            .map_err(|_| notify::Error::generic("file watcher stopped"))??;
        // One-shot coalescing window; no timer or background work between saves.
        executor.timer(std::time::Duration::from_millis(160)).await;
        if let Ok(result) = self.changes.try_recv() {
            result?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{AccessKind, ModifyKind, RenameMode};

    #[cfg(target_os = "linux")]
    #[test]
    fn native_watch_survives_atomic_replacement_and_another_write() {
        use std::{
            fs,
            time::{Duration, Instant},
        };
        let dir = std::env::temp_dir().join(format!("mdview-watch-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("中文.md");
        fs::write(&path, "one").unwrap();
        let watch = FileWatch::new(&path).unwrap();
        let expect_change = || {
            let deadline = Instant::now() + Duration::from_secs(3);
            while watch.changes.is_empty() {
                assert!(Instant::now() < deadline, "missing file notification");
                std::thread::sleep(Duration::from_millis(10));
            }
            watch.changes.try_recv().unwrap().unwrap();
        };
        let tmp = dir.join(".save");
        fs::write(&tmp, "two").unwrap();
        fs::rename(tmp, &path).unwrap();
        expect_change();
        fs::write(&path, "three").unwrap();
        expect_change();
        drop(watch);
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn folder_watch_detects_created_and_removed_entries() {
        use std::{
            fs,
            time::{Duration, Instant},
        };
        let dir = std::env::temp_dir().join(format!(
            "mdview-folder-watch-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        let mut dirs = HashSet::new();
        dirs.insert(dir.clone());
        let watch = FolderWatch::new(&dirs).unwrap();
        let events = watch.events();

        let wait_dirty = || {
            let deadline = Instant::now() + Duration::from_secs(3);
            while events.wake.is_empty() {
                assert!(Instant::now() < deadline, "missing folder notification");
                std::thread::sleep(Duration::from_millis(10));
            }
            let _ = events.wake.try_recv();
            let mut guard = events.dirty.lock().unwrap();
            let drained: Vec<_> = guard.dirs.drain().collect();
            assert!(guard.all || drained.contains(&dir));
        };

        let file = dir.join("added.md");
        fs::write(&file, "# hi").unwrap();
        wait_dirty();
        fs::remove_file(&file).unwrap();
        wait_dirty();

        drop(watch);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn ignores_reads_siblings_and_nested_same_name_files_but_accepts_canonical_parent() {
        let target_name = OsStr::new("中文.md");
        let raw_dir = Path::new("/tmp/book");
        let canonical_dir = Path::new("/private/tmp/book");
        let sibling = Path::new("/tmp/book/.tmp");
        let target = Path::new("/tmp/book/中文.md");
        let canonical_target = Path::new("/private/tmp/book/中文.md");
        let nested_same_name = Path::new("/tmp/book/sub/中文.md");

        let event = Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Both)));
        let rename = event.add_path(sibling.into());
        assert!(!affects_file(&rename, target_name, raw_dir, canonical_dir));
        assert!(affects_file(
            &rename.add_path(target.into()),
            target_name,
            raw_dir,
            canonical_dir
        ));

        let canonical_modify = Event::new(EventKind::Modify(ModifyKind::Any))
            .add_path(canonical_target.into());
        assert!(affects_file(
            &canonical_modify,
            target_name,
            raw_dir,
            canonical_dir
        ));

        let nested_modify = Event::new(EventKind::Modify(ModifyKind::Any))
            .add_path(nested_same_name.into());
        assert!(!affects_file(
            &nested_modify,
            target_name,
            raw_dir,
            canonical_dir
        ));

        let read = Event::new(EventKind::Access(AccessKind::Read)).add_path(target.into());
        assert!(!affects_file(&read, target_name, raw_dir, canonical_dir));

        let remove =
            Event::new(EventKind::Remove(notify::event::RemoveKind::File)).add_path(target.into());
        assert!(affects_file(&remove, target_name, raw_dir, canonical_dir));
    }
}
