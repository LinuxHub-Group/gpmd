//! Publish complete images exclusively. Retrying a partially successful save
//! reuses only regular files with exactly the bytes in the draft.

use super::{check_size, Attachment, MAX_BYTES};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use tempfile::NamedTempFile;

fn check_entry(meta: &Metadata) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(io::Error::other(
                "Image paths cannot contain reparse points",
            ));
        }
    }
    if meta.is_symlink() {
        return Err(io::Error::other(
            "Image paths cannot contain symbolic links",
        ));
    }
    Ok(())
}

pub(super) fn read_file(path: &Path) -> io::Result<Vec<u8>> {
    let entry = fs::symlink_metadata(path)?;
    check_entry(&entry)?;
    if !entry.is_file() || entry.len() > MAX_BYTES as u64 {
        return Err(io::Error::other("Expected an image file of at most 16 MiB"));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // O_NOFOLLOW | O_NONBLOCK, including if a file is replaced by a FIFO.
        #[cfg(target_os = "linux")]
        options.custom_flags(0o400000 | 0o4000);
        #[cfg(target_os = "macos")]
        options.custom_flags(0x0100 | 0x0004);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x00200000); // OPEN_REPARSE_POINT
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    check_entry(&meta)?;
    if !meta.is_file() || meta.len() > MAX_BYTES as u64 {
        return Err(io::Error::other("Image file changed while opening"));
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take((MAX_BYTES + 1) as u64).read_to_end(&mut bytes)?;
    check_size(bytes.len())?;
    Ok(bytes)
}

// On Linux each lookup is relative to an already pinned directory, not a
// previously checked path that could now be a symlink. Keep the descriptor
// alive until the last temporary file has been cleaned up.
#[cfg(target_os = "linux")]
struct Directory(File);

#[cfg(target_os = "linux")]
impl Directory {
    fn open(path: &Path) -> io::Result<Self> {
        let mut dir = Self(File::open("/")?);
        for part in path.components() {
            if let Component::Normal(name) = part {
                dir = dir.child(name)?;
            }
        }
        Ok(dir)
    }

    fn child(&self, name: &std::ffi::OsStr) -> io::Result<Self> {
        use std::os::unix::fs::OpenOptionsExt;
        OpenOptions::new()
            .read(true)
            .custom_flags(0o10000000 | 0o200000 | 0o400000) // O_PATH | O_DIRECTORY | O_NOFOLLOW
            .open(self.path().join(name))
            .map(Self)
    }

    fn path(&self) -> PathBuf {
        use std::os::fd::AsRawFd;
        PathBuf::from(format!("/proc/self/fd/{}", self.0.as_raw_fd()))
    }
}

#[cfg(not(target_os = "linux"))]
struct Directory {
    path: PathBuf,
    #[cfg(windows)]
    _handles: Vec<File>,
}

#[cfg(not(target_os = "linux"))]
impl Directory {
    fn open(path: &Path) -> io::Result<Self> {
        #[cfg(windows)]
        let mut handles = Vec::new();
        for parent in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
            if !parent.is_absolute() {
                continue;
            }
            let meta = fs::symlink_metadata(parent)?;
            check_entry(&meta)?;
            if !meta.is_dir() {
                return Err(io::Error::other("Expected a folder"));
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt;
                // Deny rename/delete sharing, and inspect the reparse point itself.
                let file = OpenOptions::new()
                    .access_mode(0x80)
                    .share_mode(3)
                    .custom_flags(0x02200000)
                    .open(parent)?;
                check_entry(&file.metadata()?)?;
                handles.push(file);
            }
        }
        Ok(Self {
            path: path.to_owned(),
            #[cfg(windows)]
            _handles: handles,
        })
    }

    fn child(&self, name: &std::ffi::OsStr) -> io::Result<Self> {
        Self::open(&self.path.join(name))
    }

    fn path(&self) -> PathBuf {
        self.path.clone()
    }
}

// A sibling temp file has a visible name. Do not publish (or subsequently
// remove) a link or replacement at that name if it changed during the write.
fn check_stage(tmp: &NamedTempFile) -> io::Result<()> {
    let entry = fs::symlink_metadata(tmp.path())?;
    check_entry(&entry)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let handle = tmp.as_file().metadata()?;
        if entry.nlink() != 1 || (entry.dev(), entry.ino()) != (handle.dev(), handle.ino()) {
            return Err(io::Error::other("Staged image changed on disk"));
        }
    }
    Ok(())
}

pub(super) fn publish(note: &Path, assets: &[&Attachment]) -> io::Result<()> {
    if note.components().any(|c| c == Component::ParentDir) {
        return Err(io::Error::other("Parent traversal in note path"));
    }
    let note = std::path::absolute(note)?;
    let parent = note
        .parent()
        .ok_or_else(|| io::Error::other("Missing note folder"))?;
    let folder = Directory::open(parent)?;
    let base = folder.path();
    // A missing original is valid for Save a Copy after a conflict.
    match fs::symlink_metadata(base.join(note.file_name().unwrap())) {
        Ok(entry) => {
            check_entry(&entry)?;
            if !entry.is_file() {
                return Err(io::Error::other("Not a regular note"));
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(e) => return Err(e),
    }
    let path = base.join("assets");
    match fs::create_dir(&path) {
        Ok(()) => {
            #[cfg(unix)]
            File::open(&base)?.sync_all()?;
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e),
    }
    let directory = folder.child("assets".as_ref())?;
    let dir = directory.path();
    for asset in assets {
        let filename = asset
            .url()
            .strip_prefix("assets/")
            .expect("generated image URL");
        let dest = dir.join(filename);
        match fs::symlink_metadata(&dest) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let mut tmp = NamedTempFile::new_in(&dir)?;
                tmp.write_all(asset.bytes())?;
                tmp.as_file().sync_all()?;
                if let Err(err) = check_stage(&tmp) {
                    tmp.disable_cleanup(true);
                    return Err(err);
                }
                match tmp.persist_noclobber(&dest) {
                    Ok(_) => continue,
                    Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => (),
                    Err(e) => return Err(e.error),
                }
            }
            Err(e) => return Err(e),
            Ok(_) => (),
        }
        if read_file(&dest)? != asset.bytes() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "A different image already exists at the attachment destination",
            ));
        }
    }
    #[cfg(unix)]
    File::open(dir)?.sync_all()?;
    Ok(())
}
