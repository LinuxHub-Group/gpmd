//! Immutable, flattened snapshots. Only expanded directories have listings; a
//! new snapshot reuses unaffected listings and drops collapsed branches.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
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
    pub fn expanded(&self) -> impl Iterator<Item = &Path> {
        self.0.iter().map(PathBuf::as_path)
    }

    pub fn restore(root: &Path, paths: Vec<PathBuf>) -> Self {
        // Only entries found during a normal tree scan can ever be expanded.
        Self(
            paths
                .into_iter()
                .filter(|path| {
                    path.strip_prefix(root).is_ok_and(|rel| {
                        !rel.as_os_str().is_empty()
                            && rel.components().count() <= MAX_DEPTH
                            && rel
                                .components()
                                .all(|c| matches!(c, std::path::Component::Normal(_)))
                    })
                })
                .take(MAX_EXPANDED)
                .collect(),
        )
    }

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

// A cached ancestor, not just the leaf, may have been replaced by a link.
// Pin the directory for the duration of enumeration, never in the snapshot.
pub(super) struct Directory {
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    path: PathBuf,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    handle: fs::File,
    #[cfg(windows)]
    _handles: Vec<fs::File>,
}

impl Directory {
    pub fn open(path: &Path) -> io::Result<Self> {
        use std::path::Component;
        if !path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        #[cfg(target_os = "linux")]
        {
            use std::os::fd::AsRawFd;
            use std::os::unix::fs::OpenOptionsExt;
            let mut options = fs::OpenOptions::new();
            options
                .read(true)
                .custom_flags(mdview::file_flags::DIRECTORY);
            let mut handle = options.open("/")?;
            for part in path.components() {
                if let Component::Normal(name) = part {
                    let parent = format!("/proc/self/fd/{}", handle.as_raw_fd());
                    handle = options.open(Path::new(&parent).join(name))?;
                }
            }
            Ok(Self { handle })
        }
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::fs::OpenOptionsExt;
            let handle = fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW_ANY)
                .open(path)?;
            Ok(Self { handle })
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        {
            #[cfg(windows)]
            let mut handles = Vec::new();
            for parent in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
                if !parent.is_absolute() {
                    continue;
                }
                #[cfg(windows)]
                let metadata = {
                    use std::os::windows::fs::OpenOptionsExt;
                    // Deny delete sharing and inspect the reparse point itself.
                    let handle = fs::OpenOptions::new()
                        .access_mode(0x80 | 0x20) // READ_ATTRIBUTES | TRAVERSE
                        .share_mode(3) // READ | WRITE
                        .custom_flags(0x02200000) // BACKUP_SEMANTICS | OPEN_REPARSE_POINT
                        .open(parent)?;
                    let metadata = handle.metadata()?;
                    if windows_excluded(&metadata, true) {
                        return Err(io::ErrorKind::PermissionDenied.into());
                    }
                    handles.push(handle);
                    metadata
                };
                #[cfg(not(windows))]
                let metadata = fs::symlink_metadata(parent)?;
                if !metadata.is_dir() {
                    return Err(io::ErrorKind::NotADirectory.into());
                }
            }
            Ok(Self {
                path: path.to_owned(),
                #[cfg(windows)]
                _handles: handles,
            })
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn entries(&self, show_all: bool) -> io::Result<impl Iterator<Item = io::Result<Child>>> {
        #[cfg(windows)]
        if !show_all && windows_excluded(&fs::symlink_metadata(&self.path)?, false) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        #[cfg(target_os = "linux")]
        let entries = {
            use std::os::fd::AsRawFd;
            fs::read_dir(format!("/proc/self/fd/{}", self.handle.as_raw_fd()))?
        };
        #[cfg(not(target_os = "linux"))]
        let entries = fs::read_dir(&self.path)?;
        Ok(entries.map(move |item| {
            let entry = item?;
            let name = entry.file_name();
            if !show_all && hidden(Path::new(&name)) {
                return Ok(Child::Skip);
            }
            #[cfg(windows)]
            if windows_excluded(&entry.metadata()?, show_all) {
                return Ok(Child::Skip);
            }
            let kind = entry.file_type()?;
            Ok(match (kind.is_dir(), kind.is_file()) {
                (true, _) => Child::Directory(name),
                (_, true) => Child::File(name),
                _ => Child::Skip,
            })
        }))
    }

    // Darwin has no /proc/self/fd. Hand the checked descriptor to fdopendir
    // instead of resolving the user path a second time through read_dir.
    #[cfg(target_os = "macos")]
    fn entries(self, show_all: bool) -> io::Result<impl Iterator<Item = io::Result<Child>>> {
        use std::ffi::CStr;
        use std::os::fd::{AsRawFd, IntoRawFd};
        use std::os::unix::ffi::OsStringExt;
        struct Stream(*mut libc::DIR);
        impl Drop for Stream {
            fn drop(&mut self) {
                // SAFETY: Stream uniquely owns this successful fdopendir result.
                unsafe { libc::closedir(self.0) };
            }
        }
        // SAFETY: the file retains ownership on failure; on success ownership
        // of its descriptor passes to the directory stream until closedir.
        let ptr = unsafe { libc::fdopendir(self.handle.as_raw_fd()) };
        if ptr.is_null() {
            return Err(io::Error::last_os_error());
        }
        let _ = self.handle.into_raw_fd();
        let stream = Stream(ptr);
        let mut done = false;
        Ok(std::iter::from_fn(move || {
            if done {
                return None;
            }
            // SAFETY: keep the stream alive, copy the name before the next
            // readdir, and never dereference a null return (EOF or error).
            unsafe {
                let dir = &stream;
                *libc::__error() = 0;
                let entry = libc::readdir(dir.0);
                if entry.is_null() {
                    done = true;
                    let error = io::Error::last_os_error();
                    return (error.raw_os_error() != Some(0)).then_some(Err(error));
                }
                let name = CStr::from_ptr(std::ptr::addr_of!((*entry).d_name).cast());
                if matches!(name.to_bytes(), b"." | b"..")
                    || (!show_all && name.to_bytes().starts_with(b"."))
                {
                    return Some(Ok(Child::Skip));
                }
                let mut kind = (*entry).d_type;
                if kind == libc::DT_UNKNOWN {
                    let mut info = std::mem::MaybeUninit::<libc::stat>::uninit();
                    if libc::fstatat(
                        libc::dirfd(dir.0),
                        name.as_ptr(),
                        info.as_mut_ptr(),
                        libc::AT_SYMLINK_NOFOLLOW,
                    ) != 0
                    {
                        return Some(Err(io::Error::last_os_error()));
                    }
                    kind = match info.assume_init().st_mode & libc::S_IFMT {
                        libc::S_IFDIR => libc::DT_DIR,
                        libc::S_IFREG => libc::DT_REG,
                        _ => return Some(Ok(Child::Skip)),
                    };
                }
                let name = OsString::from_vec(name.to_bytes().to_vec());
                Some(Ok(match kind {
                    libc::DT_DIR => Child::Directory(name),
                    libc::DT_REG => Child::File(name),
                    _ => Child::Skip,
                }))
            }
        }))
    }
}

enum Child {
    Directory(OsString),
    File(OsString),
    Skip,
}

#[derive(Default)]
struct Listing {
    entries: Vec<Entry>,
    path_bytes: usize,
    truncated: bool,
    incomplete: bool,
}

fn scan_folder(
    path: &Path,
    count: usize,
    bytes: usize,
    show_all: bool,
    cancel: &AtomicBool,
) -> io::Result<Listing> {
    let folder = Directory::open(path)?;
    let entries = folder.entries(show_all)?;
    Ok(collect_listing(
        path, entries, count, bytes, show_all, cancel,
    ))
}

fn collect_listing(
    path: &Path,
    entries: impl Iterator<Item = io::Result<Child>>,
    count: usize,
    bytes: usize,
    show_all: bool,
    cancel: &AtomicBool,
) -> Listing {
    let mut listing = Listing::default();
    for item in entries {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let (name, directory) = match item {
            Ok(Child::Directory(name)) => (name, true),
            Ok(Child::File(name)) if show_all || is_markdown(Path::new(&name)) => (name, false),
            Ok(_) => continue,
            Err(_) => {
                // A disappearing or unreadable entry must not hide its siblings.
                listing.incomplete = true;
                continue;
            }
        };
        let path = path.join(name);
        if listing.entries.len() >= count || listing.path_bytes + path.as_os_str().len() > bytes {
            listing.truncated = true;
            break;
        }
        listing.path_bytes += path.as_os_str().len();
        listing.entries.push(Entry {
            path: path.into(),
            directory,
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
    listing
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
            || (cfg!(windows) && self.listings.keys().any(|p| same_path(p, path)))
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
        visit.directory(root, 0, false);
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
    fn dirty(&self, path: &Path) -> bool {
        self.invalid.contains(path)
            || (cfg!(windows) && self.invalid.iter().any(|p| same_path(p, path)))
    }

    fn directory(&mut self, path: &Path, depth: usize, replaced: bool) {
        let count = MAX_ROWS - self.next.count;
        let bytes = MAX_PATH_BYTES - self.next.bytes;
        let dirty = self.dirty(path);
        // A structural event names both a possible directory and its parent.
        // A replacement at that path invalidates even same-named descendants.
        let replaced =
            replaced || (dirty && depth > 0 && path.parent().is_some_and(|p| self.dirty(p)));
        let cached = self.old.listings.get(path).filter(|listing| {
            self.old.show_all == self.next.show_all
                && !dirty
                && !replaced
                && !listing.truncated
                && !listing.incomplete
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
                self.directory(&entry.path, depth + 1, replaced);
            }
        }
        if listing.truncated {
            self.next.rows.push(Row::Hint {
                depth,
                text: "Tree limit reached. Try search.".into(),
            });
        } else if listing.incomplete {
            self.next.rows.push(Row::Hint {
                depth,
                text: "Some entries could not be read. Try refreshing.".into(),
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
    fn one_unreadable_entry_does_not_discard_readable_siblings() {
        let entries = [
            Ok(Child::File("before.txt".into())),
            Err(io::ErrorKind::PermissionDenied.into()),
            Ok(Child::Directory("after".into())),
        ];
        let listing = collect_listing(
            Path::new("library"),
            entries.into_iter(),
            MAX_ROWS,
            MAX_PATH_BYTES,
            true,
            &AtomicBool::new(false),
        );
        assert!(listing.incomplete && !listing.truncated);
        assert_eq!(listing.entries.len(), 2);
        assert!(listing.entries[0].path.ends_with("after"));
        assert!(listing.entries[1].path.ends_with("before.txt"));
    }

    #[test]
    fn show_all_lists_regular_files_and_refreshes_replaced_hidden_subtrees() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let hidden = root.join(".config");
        let nested = hidden.join("assets");
        let visible = root.join("src");
        fs::create_dir_all(&nested).unwrap();
        fs::create_dir(&visible).unwrap();
        let names = [
            "LICENSE",
            ".env",
            ".md",
            ".draft.md",
            "main.rs",
            "应用.json",
            "picture.png",
            "archive.tar.gz",
            "report.pdf",
            "notes.txt",
            "binary.bin",
        ];
        for name in names {
            fs::write(root.join(name), [0xff, 0, 1]).unwrap();
        }
        let note = visible.join("note.MdX");
        let original = nested.join(".old");
        fs::write(&note, []).unwrap();
        fs::write(&original, []).unwrap();
        let cancel = AtomicBool::new(false);
        let mut branches = Branches::default();
        branches.reveal(&root, &note);
        branches.reveal(&root, &original);
        let md = Snapshot::default().rebuild(&root, &branches, &HashSet::new(), false, &cancel);
        assert_eq!(md.rows.len(), 2);
        assert_eq!(md.index(&note), Some(1));
        let all = md.rebuild(&root, &branches, &HashSet::new(), true, &cancel);
        for name in names {
            assert!(all.index(&root.join(name)).is_some(), "missing {name}");
        }
        assert!(all.index(&original).is_some());
        fs::remove_dir_all(&hidden).unwrap();
        fs::create_dir_all(&nested).unwrap();
        let replacement = nested.join("new.svg");
        fs::write(&replacement, []).unwrap();
        let invalid = HashSet::from([root.clone(), hidden]);
        let next = all.rebuild(&root, &branches, &invalid, true, &cancel);
        assert!(next.index(&original).is_none());
        assert!(next.index(&replacement).is_some());
        assert!(Arc::ptr_eq(
            &all.listings[&visible],
            &next.listings[&visible]
        ));
        let md = next.rebuild(&root, &branches, &HashSet::new(), false, &cancel);
        assert_eq!(md.rows.len(), 2);
        assert_eq!(md.index(&note), Some(1));
    }

    #[cfg(windows)]
    #[test]
    fn show_all_includes_windows_hidden_attribute_files() {
        use std::os::windows::fs::OpenOptionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .attributes(0x2) // FILE_ATTRIBUTE_HIDDEN
            .open(root.join("hidden.md"))
            .unwrap();
        let cancel = AtomicBool::new(false);
        for show_all in [false, true] {
            let listing = scan_folder(&root, MAX_ROWS, MAX_PATH_BYTES, show_all, &cancel).unwrap();
            assert_eq!(listing.entries.len(), usize::from(show_all));
        }
    }

    #[cfg(unix)]
    #[test]
    fn never_follows_link_files_or_a_replaced_cached_ancestor() {
        use std::os::unix::{fs::symlink, net::UnixListener};
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let root = base.join("library");
        let child = root.join("folder");
        let nested = child.join("sub");
        let outside = base.join("outside");
        fs::create_dir_all(&nested).unwrap();
        fs::create_dir_all(outside.join("sub")).unwrap();
        fs::write(outside.join("sub/private.md"), []).unwrap();
        symlink(outside.join("sub/private.md"), root.join("alias.md")).unwrap();
        let _socket = UnixListener::bind(root.join("socket.md")).unwrap();
        let mut branches = Branches::default();
        let target = nested.join("private.md");
        branches.reveal(&root, &target);
        let cancel = AtomicBool::new(false);
        let tree = Snapshot::default().rebuild(&root, &branches, &HashSet::new(), true, &cancel);
        assert!(tree.index(&root.join("alias.md")).is_none());
        assert!(tree.index(&root.join("socket.md")).is_none());
        fs::remove_dir_all(&child).unwrap();
        symlink(&outside, &child).unwrap();
        let tree = tree.rebuild(&root, &branches, &HashSet::from([nested]), true, &cancel);
        assert!(tree.index(&target).is_none());
        assert!(Directory::open(&child.join("")).is_err());
    }

    #[test]
    fn lazy_tree_invalidates_and_drops_collapsed_branches() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap().join("library");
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
            assert!(is_markdown(&path));
            match fs::write(&path, []) {
                Ok(()) => {
                    for show_all in [false, true] {
                        let listing =
                            scan_folder(&nested, MAX_ROWS, MAX_PATH_BYTES, show_all, &cancel)
                                .unwrap();
                        assert!(listing.entries.iter().any(|e| e.path.as_ref() == path));
                    }
                    fs::remove_file(path).unwrap();
                }
                // APFS and other Unicode-only volumes reject this filename.
                // Skip only the on-disk round trip, never the rest of this test.
                Err(e)
                    if matches!(
                        e.raw_os_error(),
                        Some(libc::EILSEQ | libc::EINVAL | libc::ENOTSUP)
                    ) => {}
                Err(e) => panic!("could not create non-UTF-8 test file: {e}"),
            }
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
