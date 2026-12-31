//! Watch the containing directory, not the inode: editors frequently save by rename.

use std::path::Path;

use async_channel::Receiver;
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

pub struct FileWatch {
    _watcher: RecommendedWatcher,
    changes: Receiver<notify::Result<()>>,
}

fn affects_file(event: &Event, path: &Path) -> bool {
    // Opening/reading our own document must never trigger a reload loop.
    if matches!(event.kind, EventKind::Access(_)) {
        return false;
    }
    event.need_rescan()
        || event.paths.iter().any(|candidate| {
            // There is exactly one non-recursive directory watch. Its reported path
            // may be canonicalized by the backend (e.g. /private/tmp on macOS).
            let name = candidate.file_name().unwrap_or_default();
            let target = path.file_name().unwrap_or_default();
            name == target || (cfg!(windows) && name.eq_ignore_ascii_case(target))
        })
}

impl FileWatch {
    /// Install before reading so an edit during parsing isn't lost.
    pub fn new(path: &Path) -> notify::Result<Self> {
        let target = path.to_owned();
        let (tx, changes) = async_channel::bounded(1);
        let mut watcher = notify::recommended_watcher(move |event: notify::Result<Event>| {
            let message = match event {
                Ok(event) if affects_file(&event, &target) => Ok(()),
                Ok(_) => return,
                Err(err) => Err(err),
            };
            // One dirty bit is sufficient even if the user saves repeatedly during parsing.
            let _ = tx.try_send(message);
        })?;
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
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
    fn ignores_reads_and_siblings_but_accepts_both_rename_endpoints() {
        let path = Path::new("中文.md");
        let sibling = Path::new("./.tmp");
        let event = Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Both)));
        let rename = event.add_path(sibling.into());
        assert!(!affects_file(&rename, path));
        assert!(affects_file(&rename.add_path(path.into()), path));
        let read = Event::new(EventKind::Access(AccessKind::Read)).add_path(path.into());
        assert!(!affects_file(&read, path));
        let remove =
            Event::new(EventKind::Remove(notify::event::RemoveKind::File)).add_path(path.into());
        assert!(affects_file(&remove, path));
    }
}
