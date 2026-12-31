//! Immutable, flattened snapshots. Only expanded directories have listings; a
//! new snapshot reuses unaffected listings and drops collapsed branches.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

const MAX_ROWS: usize = 50_000;
const MAX_PATH_BYTES: usize = 24 * 1024 * 1024;
const MAX_DEPTH: usize = 64;
const MAX_EXPANDED: usize = 256;

pub(super) fn is_markdown(path: &Path) -> bool {
    path.extension().is_some_and(|ext| {
        ["md", "markdown", "mdown", "mkd", "mdx"]
            .iter()
            .any(|suffix| ext.eq_ignore_ascii_case(suffix))
    })
}

pub(super) fn hidden(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.as_encoded_bytes().starts_with(b"."))
}

pub(super) fn same_path(a: &Path, b: &Path) -> bool {
    a == b || (cfg!(windows) && a.as_os_str().eq_ignore_ascii_case(b.as_os_str()))
}

#[derive(Clone, Default)]
pub(super) struct Branches(HashSet<PathBuf>);

impl Branches {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn toggle(&mut self, root: &Path, path: &Path) -> bool {
        if self.0.contains(path) {
            self.0.retain(|p| !p.starts_with(path));
            return true;
        }
        if self.0.len() >= MAX_EXPANDED
            || !path
                .strip_prefix(root)
                .is_ok_and(|p| p.components().count() <= MAX_DEPTH)
        {
            return false;
        }
        self.0.insert(path.to_owned())
    }

    pub fn reveal(&mut self, root: &Path, file: &Path) {
        if let Ok(relative) = file.strip_prefix(root) {
            let mut path = root.to_owned();
            for part in relative
                .parent()
                .unwrap_or(Path::new(""))
                .iter()
                .take(MAX_DEPTH)
            {
                if self.0.len() >= MAX_EXPANDED {
                    break;
                }
                path.push(part);
                self.0.insert(path.clone());
            }
        }
    }

    pub fn retain_visible(&mut self, snapshot: &Snapshot) {
        self.0.retain(|p| snapshot.listings.contains_key(p));
    }
}

struct Entry {
    path: Arc<Path>,
    directory: bool,
}

#[cfg(windows)]
fn windows_excluded(metadata: &fs::Metadata, show_all: bool) -> bool {
    use std::os::windows::fs::MetadataExt;
    // FILE_ATTRIBUTE_HIDDEN and FILE_ATTRIBUTE_REPARSE_POINT (junctions).
    let attributes = metadata.file_attributes();
    attributes & 0x400 != 0 || (!show_all && attributes & 0x2 != 0)
}

#[derive(Default)]
struct Listing {
    entries: Vec<Entry>,
    path_bytes: usize,
    truncated: bool,
}

fn scan_folder(
    path: &Path,
    count: usize,
    bytes: usize,
    show_all: bool,
    cancel: &AtomicBool,
) -> io::Result<Listing> {
    // A cached directory can have been replaced by a symlink since the
    // parent was listed. Never descend through that replacement.
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    #[cfg(windows)]
    if windows_excluded(&metadata, show_all) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let mut listing = Listing::default();
    for item in fs::read_dir(path)? {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let entry = item?;
        let name = entry.file_name();
        if !show_all && hidden(Path::new(&name)) {
            continue;
        }
        #[cfg(windows)]
        if !entry
            .metadata()
            .is_ok_and(|m| !windows_excluded(&m, show_all))
        {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if !(kind.is_dir() || kind.is_file() && (show_all || is_markdown(Path::new(&name)))) {
            continue;
        }
        let path = entry.path();
        if listing.entries.len() >= count || listing.path_bytes + path.as_os_str().len() > bytes {
            listing.truncated = true;
            break;
        }
        listing.path_bytes += path.as_os_str().len();
        listing.entries.push(Entry {
            path: path.into(),
            directory: kind.is_dir(),
        });
    }
    if !cancel.load(Ordering::Relaxed) {
        listing.entries.sort_by_cached_key(|e| {
            (
                !e.directory,
                e.path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_lowercase(),
                e.path.clone(),
            )
        });
    }
    Ok(listing)
}

pub(super) enum Row {
    Item {
        path: Arc<Path>,
        directory: bool,
        open: bool,
        depth: usize,
    },
    Hint {
        text: String,
        depth: usize,
    },
}

#[derive(Default)]
pub(super) struct Snapshot {
    listings: HashMap<PathBuf, Arc<Listing>>,
    pub rows: Vec<Row>,
    show_all: bool,
    count: usize,
    bytes: usize,
}

impl Snapshot {
    pub fn index(&self, path: &Path) -> Option<usize> {
        self.rows
            .iter()
            .position(|row| matches!(row, Row::Item { path: p, .. } if same_path(p, path)))
    }

    pub fn has_directory(&self, path: &Path) -> bool {
        self.listings.contains_key(path)
    }

    pub fn rebuild(
        &self,
        root: &Path,
        branches: &Branches,
        invalid: &HashSet<PathBuf>,
        show_all: bool,
        cancel: &AtomicBool,
    ) -> Self {
        let mut snapshot = Snapshot {
            show_all,
            ..Default::default()
        };
        let mut visit = Visit {
            old: self,
            expanded: &branches.0,
            invalid,
            cancel,
            next: &mut snapshot,
        };
        visit.directory(root, 0);
        snapshot
    }
}

struct Visit<'a> {
    old: &'a Snapshot,
    expanded: &'a HashSet<PathBuf>,
    invalid: &'a HashSet<PathBuf>,
    cancel: &'a AtomicBool,
    next: &'a mut Snapshot,
}

impl Visit<'_> {
    fn directory(&mut self, path: &Path, depth: usize) {
        let count = MAX_ROWS - self.next.count;
        let bytes = MAX_PATH_BYTES - self.next.bytes;
        let cached = self.old.listings.get(path).filter(|listing| {
            self.old.show_all == self.next.show_all
                && !self.invalid.contains(path)
                && !listing.truncated
                && listing.entries.len() <= count
                && listing.path_bytes <= bytes
        });
        let listing = match cached {
            Some(listing) => listing.clone(),
            None => match scan_folder(path, count, bytes, self.next.show_all, self.cancel) {
                Ok(listing) => Arc::new(listing),
                Err(error) => {
                    self.next.rows.push(Row::Hint {
                        depth,
                        text: format!("Could not read folder: {error}"),
                    });
                    // Leave the branch expanded, but force a retry on refresh.
                    self.next.listings.insert(
                        path.to_owned(),
                        Arc::new(Listing {
                            truncated: true,
                            ..Default::default()
                        }),
                    );
                    return;
                }
            },
        };
        self.next.count += listing.entries.len();
        self.next.bytes += listing.path_bytes;
        self.next.listings.insert(path.to_owned(), listing.clone());
        for entry in &listing.entries {
            if self.cancel.load(Ordering::Relaxed) {
                return;
            }
            let open = entry.directory && self.expanded.contains(entry.path.as_ref());
            self.next.rows.push(Row::Item {
                path: entry.path.clone(),
                directory: entry.directory,
                open,
                depth,
            });
            if open {
                self.directory(&entry.path, depth + 1);
            }
        }
        if listing.truncated {
            self.next.rows.push(Row::Hint {
                depth,
                text: "Tree limit reached. Try search.".into(),
            });
        } else if listing.entries.is_empty() {
            self.next.rows.push(Row::Hint {
                depth,
                text: if depth == 0 && !self.next.show_all {
                    "No Markdown files or subfolders."
                } else {
                    "Empty folder"
                }
                .into(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_extensions_are_case_insensitive_and_exact() {
        for name in [
            "notes.md",
            "README.MARKDOWN",
            "abc.mdown",
            "教程.MkD",
            "post.MDX",
        ] {
            assert!(is_markdown(Path::new(name)));
        }
        for name in [".md", "LICENSE", "test.txt", "notes.md.bak", "img.png"] {
            assert!(!is_markdown(Path::new(name)));
        }
    }

    #[test]
    fn lazy_tree_invalidates_and_drops_collapsed_branches() {
        let root = std::env::temp_dir().join(format!("mdview-tree-{}", std::process::id()));
        let child = root.join("Books.md");
        let nested = child.join("章节");
        fs::create_dir_all(&nested).unwrap();
        fs::create_dir(root.join(".git")).unwrap();
        for name in [
            ".secret.md",
            "Zoo.md",
            "a.MD",
            "ignore.png",
            "Books.md/章节/稿.markdown",
        ] {
            fs::write(root.join(name), []).unwrap();
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(&root, root.join("loop")).unwrap();
        let cancel = AtomicBool::new(false);
        let capped = scan_folder(&root, 1, MAX_PATH_BYTES, false, &cancel).unwrap();
        assert!(capped.truncated);
        assert_eq!(capped.entries.len(), 1);
        assert!(
            scan_folder(&root, MAX_ROWS, 1, false, &cancel)
                .unwrap()
                .truncated
        );
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            assert!(
                scan_folder(&root.join("loop"), MAX_ROWS, MAX_PATH_BYTES, true, &cancel).is_err()
            );
            let name = std::ffi::OsStr::from_bytes(b"notes-\xff.md");
            let path = nested.join(name);
            fs::write(&path, []).unwrap();
            let listing = scan_folder(&nested, MAX_ROWS, MAX_PATH_BYTES, false, &cancel).unwrap();
            assert!(listing.entries.iter().any(|e| e.path.as_ref() == path));
            fs::remove_file(path).unwrap();
        }
        let mut branches = Branches::default();
        let mut tree =
            Snapshot::default().rebuild(&root, &branches, &HashSet::new(), false, &cancel);
        assert_eq!(tree.listings.len(), 1);
        assert_eq!(tree.rows.len(), 3);
        assert_eq!(tree.index(&child), Some(0));
        assert_eq!(tree.index(&root.join("a.MD")), Some(1));
        let file = nested.join("稿.markdown");
        branches.reveal(&root, &file);
        tree = tree.rebuild(&root, &branches, &HashSet::new(), true, &cancel);
        for name in [".git", ".secret.md", "ignore.png"] {
            assert!(tree.index(&root.join(name)).is_some());
        }
        assert!(tree.index(&root.join("loop")).is_none());
        tree = tree.rebuild(&root, &branches, &HashSet::new(), false, &cancel);
        assert!(tree.index(&root.join(".secret.md")).is_none());
        assert_eq!(tree.index(&file), Some(2));
        fs::remove_file(&file).unwrap();
        tree = tree.rebuild(&root, &branches, &HashSet::from([nested]), false, &cancel);
        assert!(tree.index(&file).is_none());
        assert!(matches!(tree.rows[2], Row::Hint { .. }));
        assert!(branches.toggle(&root, &child));
        tree = tree.rebuild(&root, &branches, &HashSet::new(), false, &cancel);
        assert_eq!(tree.listings.len(), 1);
        assert!(branches.0.is_empty());
        fs::remove_dir_all(&root).unwrap();
        assert!(scan_folder(&root, MAX_ROWS, MAX_PATH_BYTES, false, &cancel).is_err());
    }
}
