//! A single native subscription per library. Closing the folder releases
//! its watcher on the background executor.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::Duration;

use gpui::BackgroundExecutor;
use notify::event::{CreateKind, MetadataKind, ModifyKind, RemoveKind};
use notify::{Config, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use super::tree::{hidden, is_markdown, Directory};

#[derive(Debug, PartialEq)]
enum Change {
    Contents,
    Listing {
        path: PathBuf,
        hidden: bool,
        maybe_directory: bool,
    },
    All,
    Failed,
}

fn classify(
    event: &Event,
    root: &Path,
    canonical: &Path,
    show_all: bool,
    mut emit: impl FnMut(Change),
) {
    if event.need_rescan() {
        emit(Change::All);
        return;
    }
    // Never let reading a note (including our own search) trigger another scan.
    if matches!(
        event.kind,
        EventKind::Access(_) | EventKind::Modify(ModifyKind::Metadata(MetadataKind::AccessTime))
    ) {
        return;
    }
    if event.paths.is_empty() {
        emit(Change::All);
        return;
    }
    for path in &event.paths {
        let Ok(relative) = path
            .strip_prefix(root)
            .or_else(|_| path.strip_prefix(canonical))
        else {
            emit(Change::All);
            continue;
        };
        if relative.as_os_str().is_empty() {
            emit(Change::All);
            continue;
        }
        // Show All affects listings and filename search, not note content. Classify
        // both ends of a rename independently, including moves across filters.
        let hidden = relative.iter().any(|name| hidden(Path::new(name)));
        if hidden && !show_all {
            continue;
        }
        if matches!(event.kind, EventKind::Modify(ModifyKind::Data(_))) {
            if !hidden && is_markdown(relative) {
                emit(Change::Contents);
            }
            continue;
        }
        emit(Change::Listing {
            path: root.join(relative),
            hidden,
            maybe_directory: !matches!(
                event.kind,
                EventKind::Create(CreateKind::File) | EventKind::Remove(RemoveKind::File)
            ),
        });
    }
}

#[derive(Default)]
pub(super) struct Changes {
    pub all: bool,
    pub directories: HashSet<PathBuf>,
    pub failed: bool,
    pub search: bool,
}

impl Changes {
    fn record(&mut self, change: Change) {
        match change {
            Change::Listing {
                path,
                hidden,
                maybe_directory,
            } => {
                self.search |= !hidden;
                if let Some(parent) = path.parent() {
                    self.directories.insert(parent.to_owned());
                }
                // Some backends report only the changed directory itself.
                // FolderBrowser filters these candidates against open listings.
                if maybe_directory {
                    self.directories.insert(path);
                }
            }
            Change::Contents => self.search = true,
            Change::All => self.all = true,
            Change::Failed => {
                self.all = true;
                self.failed = true;
            }
        }
    }
}

const LOST: u8 = 1;
const FAILED: u8 = 2;

pub(super) struct LibraryWatch {
    changes: async_channel::Receiver<Change>,
    overflow: Arc<AtomicU8>,
}

fn install(
    root: &Path,
    show_all: Arc<AtomicBool>,
    emit: impl Fn(Change) + Send + 'static,
) -> notify::Result<RecommendedWatcher> {
    // follow_symlinks(false) alone does not reject a symlink *root*.
    let _directory = Directory::open(root).map_err(notify::Error::io)?;
    let canonical = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_owned());
    let watched = root.to_owned();
    let handler = move |event: notify::Result<Event>| match event {
        Ok(event) => classify(
            &event,
            &watched,
            &canonical,
            show_all.load(Ordering::Relaxed),
            &emit,
        ),
        Err(_) => emit(Change::Failed),
    };
    let mut watcher =
        RecommendedWatcher::new(handler, Config::default().with_follow_symlinks(false))?;
    watcher.watch(root, RecursiveMode::Recursive)?;
    Ok(watcher)
}

impl LibraryWatch {
    pub fn new(root: PathBuf, show_all: Arc<AtomicBool>, executor: &BackgroundExecutor) -> Self {
        let (tx, changes) = async_channel::bounded(64);
        let overflow = Arc::new(AtomicU8::new(0));
        let lost = overflow.clone();
        executor
            .spawn(async move {
                if tx.is_closed() {
                    return;
                }
                let writer = tx.clone();
                let watcher = install(&root, show_all, move |change| {
                    if let Err(async_channel::TrySendError::Full(change)) = writer.try_send(change)
                    {
                        let flag = if change == Change::Failed {
                            FAILED
                        } else {
                            LOST
                        };
                        lost.fetch_or(flag, Ordering::Relaxed);
                        // The receiver may have drained the queue between try_send
                        // and fetch_or. Ensure it wakes even if this was the last event.
                        let _ = writer.try_send(Change::All);
                    }
                });
                match watcher {
                    Ok(watcher) => {
                        // Reconcile any changes between first paint and registration.
                        let _ = tx.send(Change::All).await;
                        tx.closed().await;
                        drop(watcher);
                    }
                    Err(_) => {
                        let _ = tx.send(Change::Failed).await;
                    }
                }
            })
            .detach();
        Self { changes, overflow }
    }

    pub async fn changed(&self, executor: &BackgroundExecutor) -> Option<Changes> {
        let first = self.changes.recv().await.ok()?;
        executor.timer(Duration::from_millis(180)).await;
        let mut batch = Changes::default();
        let queued = self.changes.len();
        for change in
            std::iter::once(first).chain((0..queued).filter_map(|_| self.changes.try_recv().ok()))
        {
            batch.record(change);
        }
        let overflow = self.overflow.swap(0, Ordering::Relaxed);
        batch.all |= overflow != 0;
        batch.failed |= overflow & FAILED != 0;
        Some(batch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{AccessKind, DataChange, RenameMode};

    #[cfg(target_os = "linux")]
    #[test]
    fn native_watch_delivers_nested_rename_not_hidden_churn() {
        use std::fs;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let nested = root.join("book/章节");
        fs::create_dir_all(nested.join(".hidden")).unwrap();
        let (tx, rx) = std::sync::mpsc::sync_channel(8);
        let watcher = install(&root, Arc::new(AtomicBool::new(false)), move |change| {
            let _ = tx.try_send(change);
        })
        .unwrap();
        let tmp = nested.join(".hidden/new.md");
        fs::write(&tmp, "# 你好").unwrap();
        fs::rename(tmp, nested.join("new.md")).unwrap();
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(3)).unwrap(),
            Change::Listing {
                path: nested.join("new.md"),
                hidden: false,
                maybe_directory: true,
            }
        );
        drop(watcher);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn native_watch_honors_show_all_toggle_inside_hidden_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let folder = root.join(".hidden/sub");
        std::fs::create_dir_all(&folder).unwrap();
        let show_all = Arc::new(AtomicBool::new(false));
        let (tx, rx) = std::sync::mpsc::sync_channel(8);
        let _watcher = install(&root, show_all.clone(), move |change| {
            let _ = tx.try_send(change);
        })
        .unwrap();
        show_all.store(true, Ordering::Relaxed);
        std::fs::write(folder.join(".env"), "test").unwrap();
        let mut batch = Changes::default();
        batch.record(rx.recv_timeout(Duration::from_secs(3)).unwrap());
        assert_eq!(batch.directories, HashSet::from([folder]));
        assert!(!batch.search && !batch.all);
    }

    #[test]
    fn ignores_reads_and_hidden_subtrees_but_tracks_atomic_saves() {
        let root = Path::new("/tmp/notes");
        let canonical = Path::new("/private/tmp/notes");
        let mut changes = Vec::new();
        let mut send = |event: Event| {
            classify(&event, root, canonical, false, |change| {
                changes.push(change)
            })
        };
        send(Event::new(EventKind::Access(AccessKind::Read)).add_path(root.join("test.md")));
        send(Event::new(EventKind::Any).add_path(root.join("dir/.git/nested/README.md")));
        send(
            Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Both)))
                .add_path(root.join("dir/.save"))
                .add_path(canonical.join("dir/测试.md")),
        );
        send(
            Event::new(EventKind::Modify(ModifyKind::Data(DataChange::Any)))
                .add_path(root.join("dir/测试.md")),
        );
        assert_eq!(
            changes,
            [
                Change::Listing {
                    path: root.join("dir/测试.md"),
                    hidden: false,
                    maybe_directory: true,
                },
                Change::Contents,
            ]
        );
    }

    #[test]
    fn hidden_changes_refresh_open_listings_without_searching() {
        let root = Path::new("/tmp/notes");
        let canonical = Path::new("/private/tmp/notes");
        let mut changes = Changes::default();
        let mut send = |event: Event| {
            classify(&event, root, canonical, true, |c| changes.record(c));
        };
        send(Event::new(EventKind::Any).add_path(canonical.join(".sub/assets")));
        send(Event::new(EventKind::Create(CreateKind::File)).add_path(root.join(".sub/x/a.png")));
        send(Event::new(EventKind::Remove(RemoveKind::File)).add_path(root.join(".sub/y/.env")));
        send(
            Event::new(EventKind::Modify(ModifyKind::Data(DataChange::Content)))
                .add_path(root.join(".sub/ignored/readme.md")),
        );
        assert!(!changes.search && !changes.all);
        assert_eq!(
            changes.directories,
            HashSet::from([
                root.join(".sub"),
                root.join(".sub/assets"),
                root.join(".sub/x"),
                root.join(".sub/y"),
            ])
        );
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_watch_roots_and_ancestors() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join("real/sub")).unwrap();
        std::os::unix::fs::symlink(root.join("real"), root.join("alias")).unwrap();
        for path in [root.join("alias/"), root.join("alias/sub")] {
            assert!(install(&path, Arc::new(AtomicBool::new(true)), |_| {}).is_err());
        }
    }
}
