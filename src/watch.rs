//! Watch the containing directory, not the inode: editors frequently save by rename.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use async_channel::Receiver;
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

pub struct FileWatch {
    _watcher: RecommendedWatcher,
    changes: Receiver<notify::Result<()>>,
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
