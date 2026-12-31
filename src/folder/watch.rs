//! A single native subscription per library. The receiver lives with the Files
//! tab; closing it also releases the OS watcher on the background executor.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use gpui::BackgroundExecutor;
use notify::event::{MetadataKind, ModifyKind};
use notify::{Config, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use super::tree::{hidden, is_markdown};

#[derive(Debug, PartialEq)]
enum Change {
    Contents,
    Listing(PathBuf),
    HiddenListing(PathBuf),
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
    if event.need_rescan() || event.paths.is_empty() && !matches!(event.kind, EventKind::Access(_))
    {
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
    for path in &event.paths {
        let Ok(relative) = path
            .strip_prefix(root)
            .or_else(|_| path.strip_prefix(canonical))
        else {
            emit(Change::All);
            continue;
        };
        if relative.iter().any(|name| hidden(Path::new(name))) {
            // Show All affects the tree only. Hidden files never participate
            // in content queries, even when their names are visible.
            if show_all && !matches!(event.kind, EventKind::Modify(ModifyKind::Data(_))) {
                if let Some(parent) = relative.parent() {
                    emit(Change::HiddenListing(root.join(parent)));
                }
            }
            continue;
        }
        if matches!(event.kind, EventKind::Modify(ModifyKind::Data(_))) {
            if is_markdown(relative) {
                emit(Change::Contents);
            }
        } else if let Some(parent) = relative.parent() {
            emit(Change::Listing(root.join(parent)));
        } else {
            emit(Change::All);
        }
    }
}

#[derive(Default)]
pub(super) struct Changes {
    pub all: bool,
    pub directories: HashSet<PathBuf>,
    pub failed: bool,
    pub search: bool,
}

pub(super) struct LibraryWatch {
    changes: async_channel::Receiver<Change>,
    overflow: Arc<AtomicBool>,
}

fn install(
    root: &Path,
    show_all: Arc<AtomicBool>,
    emit: impl Fn(Change) + Send + 'static,
) -> notify::Result<RecommendedWatcher> {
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
        let overflow = Arc::new(AtomicBool::new(false));
        let lost = overflow.clone();
        executor
            .spawn(async move {
                if tx.is_closed() {
                    return;
                }
                let writer = tx.clone();
                let watcher = install(&root, show_all, move |change| {
                    if writer.try_send(change).is_err() {
                        lost.store(true, Ordering::Relaxed);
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
            batch.search |= !matches!(change, Change::HiddenListing(_));
            match change {
                Change::Listing(path) | Change::HiddenListing(path) => {
                    batch.directories.insert(path);
                }
                Change::Contents => {}
                Change::All => batch.all = true,
                Change::Failed => {
                    batch.all = true;
                    batch.failed = true;
                }
            }
        }
        batch.all |= self.overflow.swap(false, Ordering::Relaxed);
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
        let root =
            std::env::temp_dir().join(format!("mdview-library-watch-{}", std::process::id()));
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
            Change::Listing(nested)
        );
        drop(watcher);
        fs::remove_dir_all(root).unwrap();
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
            [Change::Listing(root.join("dir")), Change::Contents]
        );
        classify(
            &Event::new(EventKind::Any).add_path(root.join(".sub/assets.png")),
            root,
            canonical,
            true,
            |change| changes.push(change),
        );
        assert_eq!(
            changes.last(),
            Some(&Change::HiddenListing(root.join(".sub")))
        );
    }
}
