//! Filesystem policy and small platform-specific primitives missing from std.

use super::require;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Result};
use std::path::{Component, Path, PathBuf};
use tempfile::NamedTempFile;

/// Retain the error kind (notably AlreadyExists and NotFound), as well as
/// the platform's explanation. Never retry a possibly completed mutation.
pub(super) fn storage_error(action: &str, err: io::Error) -> io::Error {
    let hint = match err.kind() {
        io::ErrorKind::AlreadyExists => "Choose a different name.",
        io::ErrorKind::StorageFull => "Free space on the disk and check your sync quota.",
        io::ErrorKind::PermissionDenied | io::ErrorKind::WouldBlock => {
            "Check permissions, close other editors and wait for sync to finish."
        }
        #[cfg(windows)]
        _ if matches!(err.raw_os_error(), Some(32 | 33 | 1175..=1177)) => {
            "Check the note, close other editors and wait for sync to finish."
        }
        _ => "Check the file on disk and try a copy in a local, non-synced folder.",
    };
    io::Error::new(err.kind(), format!("{action}: {err}. {hint}"))
}

pub(super) fn create_private_dir(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(path)
    }
    #[cfg(not(unix))]
    fs::create_dir(path)
}

pub(super) fn absolute(path: &Path) -> Result<PathBuf> {
    require(
        !path.as_os_str().is_empty() && path.to_str().is_some(),
        "A UTF-8 path is required",
    )?;
    for part in path.components() {
        require(
            part != Component::ParentDir,
            "Parent traversal is not permitted",
        )?;
        #[cfg(windows)]
        match part {
            Component::Normal(name) => valid_component(name.to_str().unwrap_or_default())?,
            Component::Prefix(p) => {
                use std::path::Prefix;
                require(
                    matches!(
                        p.kind(),
                        Prefix::Disk(_)
                            | Prefix::VerbatimDisk(_)
                            | Prefix::UNC(_, _)
                            | Prefix::VerbatimUNC(_, _)
                    ),
                    "Device paths are not supported",
                )?;
            }
            _ => {}
        }
    }
    std::path::absolute(path)
}

pub(super) fn dir_of(path: &Path) -> Result<&Path> {
    path.parent()
        .ok_or_else(|| io::Error::other("Expected a parent folder"))
}

fn valid_component(name: &str) -> Result<()> {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let device = matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|prefix| {
        stem.strip_prefix(prefix).is_some_and(|n| {
            matches!(
                n,
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    });
    require(
        !name.is_empty()
            && !name.ends_with(['.', ' '])
            && !device
            && !name.contains(['/', '\\', ':', '<', '>', '"', '|', '?', '*'])
            && !name.chars().any(char::is_control),
        "Invalid file or folder name",
    )
}

pub(super) fn child_name(name: &str) -> Result<&str> {
    valid_component(name)?;
    require(
        !name.starts_with('.') && name.trim() == name,
        "Choose a visible, non-empty name",
    )?;
    Ok(name)
}

fn real(path: &Path) -> Result<Metadata> {
    let meta = fs::symlink_metadata(path)?;
    require(
        !meta.is_symlink(),
        "Symbolic links are read-only. Open the real file or folder instead.",
    )?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        require(
            meta.file_attributes() & 0x400 == 0,
            "Cannot follow a junction or cloud placeholder. Open a regular local copy instead.",
        )?;
    }
    Ok(meta)
}

#[cfg(target_os = "linux")]
fn fd_path(file: &File) -> PathBuf {
    use std::os::fd::AsRawFd;
    PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()))
}

// Resolve one component at a time so even a concurrent swap of an ancestor
// cannot trick us into opening a directory through a symlink. O_PATH avoids
// requiring directory enumeration rights on every ancestor.
#[cfg(target_os = "linux")]
fn open_directory(path: &Path) -> Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut handle = File::open("/")?;
    let mut opts = OpenOptions::new();
    opts.read(true).custom_flags(crate::file_flags::DIRECTORY);
    for part in path.components() {
        if let Component::Normal(name) = part {
            handle = opts.open(fd_path(&handle).join(name))?;
        }
    }
    File::open(fd_path(&handle))
}

/// Hold the directory open across staging and publication. Linux operations
/// are relative to the pinned descriptor even if an ancestor is replaced.
/// On Windows deny delete sharing for the directory and its ancestors.
pub(super) struct Dir {
    path: PathBuf,
    #[cfg(unix)]
    handle: File,
    #[cfg(windows)]
    _handles: Vec<File>,
}

impl Dir {
    pub(super) fn open(path: &Path) -> Result<Self> {
        require(path.is_absolute(), "Expected an absolute folder")?;
        #[cfg(windows)]
        let mut handles = Vec::new();
        #[cfg(not(target_os = "linux"))]
        for parent in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
            if !parent.is_absolute() {
                continue;
            }
            let meta = real(parent)?;
            require(meta.is_dir(), "Not a real directory")?;
            #[cfg(windows)]
            {
                use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
                // Attribute-only opens don't participate in Windows sharing
                // checks. Request TRAVERSE (not LIST_DIRECTORY) as well, so
                // denying DELETE actually pins each component against moves.
                let handle = OpenOptions::new()
                    .access_mode(0x80 | 0x20) // READ_ATTRIBUTES | TRAVERSE
                    .share_mode(3) // READ | WRITE
                    .custom_flags(0x02200000) // BACKUP_SEMANTICS | OPEN_REPARSE_POINT
                    .open(parent)
                    .map_err(|e| storage_error(&format!("Cannot pin {}", parent.display()), e))?;
                let opened = handle.metadata()?;
                require(
                    opened.is_dir() && opened.file_attributes() & 0x400 == 0,
                    "Folder changed or is a reparse point. Open a regular local copy instead.",
                )?;
                handles.push(handle);
                real(parent)?;
            }
        }
        let dir = Self {
            path: path.to_owned(),
            #[cfg(target_os = "linux")]
            handle: open_directory(path)?,
            #[cfg(all(unix, not(target_os = "linux")))]
            handle: File::open(path)?,
            #[cfg(windows)]
            _handles: handles,
        };
        dir.check()?;
        Ok(dir)
    }

    pub(super) fn location(&self) -> PathBuf {
        #[cfg(target_os = "linux")]
        {
            fd_path(&self.handle)
        }
        #[cfg(not(target_os = "linux"))]
        self.path.clone()
    }

    pub(super) fn child(&self, path: &Path) -> Result<PathBuf> {
        require(
            path.parent() == Some(&self.path),
            "Unexpected parent directory",
        )?;
        Ok(self.location().join(
            path.file_name()
                .ok_or_else(|| io::Error::other("Missing file name"))?,
        ))
    }

    pub(super) fn check(&self) -> Result<()> {
        #[cfg(unix)]
        {
            for parent in self.path.ancestors() {
                real(parent)?;
            }
            same_file(&self.handle.metadata()?, &real(&self.path)?)?;
        }
        Ok(())
    }

    pub(super) fn check_private(&self) -> Result<()> {
        self.check()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            require(
                self.handle.metadata()?.permissions().mode() & 0o077 == 0,
                "Cannot isolate the note transaction directory. Use a local folder that supports private permissions.",
            )?;
        }
        Ok(())
    }

    pub(super) fn writable(&self) -> Result<()> {
        #[cfg(unix)]
        require(
            !self.handle.metadata()?.permissions().readonly(),
            "Folder is read-only",
        )?;
        Ok(())
    }

    pub(super) fn sync(&self) -> Result<()> {
        #[cfg(unix)]
        self.handle
            .sync_all()
            .map_err(|e| storage_error("Cannot sync directory changes", e))?;
        Ok(())
    }
}

#[cfg(unix)]
fn same_file(a: &Metadata, b: &Metadata) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    require(
        (a.dev(), a.ino()) == (b.dev(), b.ino()),
        "File or directory was replaced",
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Identity {
    volume: u64,
    index: u64,
    #[cfg(unix)]
    permissions: (u32, u32, u32),
}

/// Check the entry *and* the open handle. Separate regular-file checks
/// (required even for preview) from the stricter single-link editing policy.
fn open_regular(path: &Path, writable: bool, preview: bool) -> Result<File> {
    let mut opts = OpenOptions::new();
    opts.read(true).write(writable);
    #[cfg(windows)]
    if preview {
        use std::os::windows::fs::OpenOptionsExt;
        opts.share_mode(3); // No rename/unlink during a read.
    }
    #[cfg(not(windows))]
    let _ = preview;
    open_checked(path, writable, &mut opts)
}

fn open_checked(path: &Path, writable: bool, opts: &mut OpenOptions) -> Result<File> {
    let entry = real(path)?;
    require(entry.is_file(), "Expected a regular file")?;
    require(
        !writable || !entry.permissions().readonly(),
        "File is read-only",
    )?;
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(crate::file_flags::REGULAR);
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Darwin rejects O_NOFOLLOW_ANY | O_NOFOLLOW with EINVAL. ANY
        // already covers the leaf as well as every ancestor in the path.
        opts.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW_ANY);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.custom_flags(0x00200000); // OPEN_REPARSE_POINT
    }
    let file = opts.open(path)?;
    let meta = file.metadata()?;
    require(
        meta.is_file() && !(writable && meta.permissions().readonly()),
        "Unsafe file type or permissions",
    )?;
    #[cfg(unix)]
    same_file(&entry, &meta)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        require(
            meta.file_attributes() & 0x400 == 0,
            "Reparse points cannot be opened",
        )?;
    }
    Ok(file)
}

pub(super) fn identity(file: &File, writable: bool) -> Result<Identity> {
    let meta = file.metadata()?;
    require(
        !writable || !meta.permissions().readonly(),
        "File is read-only",
    )?;
    #[cfg(unix)]
    let id = {
        use std::os::unix::fs::MetadataExt;
        require(meta.nlink() == 1, "Hard links are read-only")?;
        require(
            !writable || meta.mode() & 0o7000 == 0,
            "Special permissions are read-only",
        )?;
        Identity {
            volume: meta.dev(),
            index: meta.ino(),
            permissions: (meta.uid(), meta.gid(), meta.mode()),
        }
    };
    #[cfg(windows)]
    let id = windows::identity(file)?;
    Ok(id)
}

pub(super) fn open_file(path: &Path, writable: bool) -> Result<(File, Identity)> {
    let file = open_regular(path, writable, false)?;
    let id = identity(&file, writable)?;
    Ok((file, id))
}

/// Windows needs a *different* handle for the lifetime of the transaction.
/// Probe write access without truncation, then close that handle. Hold only
/// READ + DELETE access, sharing READ + DELETE: this fences data writers,
/// fails early on external deny-delete handles, and allows ReplaceFileW and
/// MoveFileExW to rename the original. Check identity across the reopen.
pub(super) fn open_note(path: &Path) -> Result<(File, Identity)> {
    let (file, id) = open_file(path, true)?;
    #[cfg(windows)]
    let file = {
        use std::os::windows::fs::OpenOptionsExt;
        drop(file);
        let guard = open_checked(
            path,
            true,
            OpenOptions::new()
                .access_mode(0x8000_0000 | 0x0001_0000) // GENERIC_READ | DELETE
                .share_mode(1 | 4),
        )?;
        require(identity(&guard, true)? == id, super::CONFLICT)?;
        guard
    };
    Ok((file, id))
}

/// Probe effective write access without truncation. If denied, still allow a
/// safe preview. The bytes and identity always come from one successful open.
pub(super) fn open_preview(path: &Path, editable: Result<()>) -> Result<(File, Result<()>)> {
    match editable.and_then(|()| open_regular(path, true, true)) {
        Ok(file) => Ok((file, Ok(()))),
        Err(err) => Ok((open_regular(path, false, true)?, Err(err))),
    }
}

pub(super) fn check_read(path: &Path, before: &Metadata, after: &Metadata) -> Result<()> {
    require(
        before.len() == after.len() && before.modified()? == after.modified()?,
        super::CONFLICT,
    )?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        same_file(after, &real(path)?)?;
        require(
            (before.ctime(), before.ctime_nsec()) == (after.ctime(), after.ctime_nsec()),
            super::CONFLICT,
        )?;
    }
    #[cfg(windows)]
    real(path)?;
    Ok(())
}

/// A sibling temp name is visible to other programs. If it was replaced,
/// neither publish nor clean up someone else's file under our former name.
pub(super) fn check_stage(tmp: &mut NamedTempFile) -> Result<()> {
    let check = (|| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let meta = tmp.as_file().metadata()?;
            same_file(&meta, &real(tmp.path())?)?;
            require(meta.nlink() == 1, "Staged file was linked")?;
        }
        #[cfg(windows)]
        {
            let (_, current) = open_file(tmp.path(), false)?;
            require(
                current == windows::identity(tmp.as_file())?,
                "Staged file was replaced",
            )?;
        }
        Ok(())
    })();
    if check.is_err() {
        tmp.disable_cleanup(true);
    }
    check
}

// Group mode bits may represent only a mask on a file with an extended ACL.
// Copying those bits alone can *grant* access, including when the staging
// file inherited a default ACL from its parent. Refuse that conversion.
#[cfg(target_os = "linux")]
fn check_acl(file: &File) -> Result<()> {
    use std::ffi::{c_char, c_void};
    use std::os::fd::AsRawFd;
    unsafe extern "C" {
        fn fgetxattr(fd: i32, name: *const c_char, value: *mut c_void, size: usize) -> isize;
    }
    // SAFETY: the live descriptor and static NUL-terminated key are valid;
    // size zero requests only the length and does not dereference value.
    let n = unsafe {
        fgetxattr(
            file.as_raw_fd(),
            c"system.posix_acl_access".as_ptr(),
            std::ptr::null_mut(),
            0,
        )
    };
    if n < 0 {
        let err = io::Error::last_os_error();
        if !matches!(err.raw_os_error(), Some(61 | 95)) {
            return Err(err);
        } // ENODATA | ENOTSUP
    }
    require(
        n <= 0,
        "Cannot safely replace a note with an extended ACL. Save a copy in a private local folder.",
    )
}

pub(super) fn copy_permissions(source: &File, target: &File) -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        check_acl(source)?;
        check_acl(target)?;
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::fd::AsRawFd;
        unsafe extern "C" {
            fn fcopyfile(from: i32, to: i32, state: *mut std::ffi::c_void, flags: u32) -> i32;
        }
        // SAFETY: live descriptors, null optional state, COPYFILE_ACL only.
        if unsafe {
            fcopyfile(
                source.as_raw_fd(),
                target.as_raw_fd(),
                std::ptr::null_mut(),
                1,
            )
        } != 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let old = source.metadata()?;
        let new = target.metadata()?;
        require(
            (old.uid(), old.gid()) == (new.uid(), new.gid()),
            "Cannot preserve owner or group",
        )?;
        target.set_permissions(old.permissions())?;
        require(
            target.metadata()?.mode() == old.mode(),
            "Cannot preserve permissions",
        )?;
    }
    // Windows ReplaceFileW below merges the destination's security descriptor.
    #[cfg(windows)]
    let _ = (source, target);
    Ok(())
}

/// Atomic exchange leaves the *actual* displaced entry at the staging name.
/// Never fall back to an overwriting rename on filesystems without exchange.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn replace(
    mut tmp: NamedTempFile,
    path: &Path,
    _original: &File,
    bytes: &[u8],
) -> Result<PathBuf> {
    let displaced = tmp.path().to_owned();
    tmp.disable_cleanup(true); // On success this name is no longer ours!
    if let Err(e) = rename_atomic(&displaced, path, true) {
        if check_stage(&mut tmp).is_ok() && super::verify_bytes(tmp.as_file_mut(), bytes).is_ok() {
            tmp.disable_cleanup(false);
        }
        return Err(e);
    }
    Ok(displaced)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub(super) fn replace(_: NamedTempFile, _: &Path, _: &File, _: &[u8]) -> Result<PathBuf> {
    Err(io::Error::other("Safe file exchange is unavailable"))
}

// No check-then-rename fallback: std::fs::rename would overwrite an entry
// created by someone else between the check and rename.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn rename_new(source: &Path, dest: &Path) -> Result<()> {
    rename_atomic(source, dest, false)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn rename_atomic(source: &Path, dest: &Path, exchange: bool) -> Result<()> {
    use std::ffi::{c_char, CString};
    use std::os::unix::ffi::OsStrExt;
    unsafe extern "C" {
        #[cfg(target_os = "linux")]
        fn renameat2(
            old_fd: i32,
            old: *const c_char,
            new_fd: i32,
            new: *const c_char,
            flags: u32,
        ) -> i32;
        #[cfg(target_os = "macos")]
        fn renamex_np(old: *const c_char, new: *const c_char, flags: u32) -> i32;
    }
    let old = CString::new(source.as_os_str().as_bytes())?;
    let new = CString::new(dest.as_os_str().as_bytes())?;
    // SAFETY: NUL-terminated paths live through the syscall; the flags are
    // AT_FDCWD and RENAME_NOREPLACE (Darwin EXCL) or EXCHANGE (Darwin SWAP).
    let status = unsafe {
        #[cfg(target_os = "linux")]
        {
            renameat2(
                -100,
                old.as_ptr(),
                -100,
                new.as_ptr(),
                if exchange { 2 } else { 1 },
            )
        }
        #[cfg(target_os = "macos")]
        {
            renamex_np(old.as_ptr(), new.as_ptr(), if exchange { 2 } else { 4 })
        }
    };
    if status == 0 {
        Ok(())
    } else {
        let err = io::Error::last_os_error();
        let action = if exchange {
            "Atomic note exchange failed"
        } else {
            "Exclusive rename failed"
        };
        Err(storage_error(action, err))
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub(super) fn rename_new(_: &Path, _: &Path) -> Result<()> {
    Err(io::Error::other("Exclusive rename is unavailable"))
}

#[cfg(windows)]
pub(super) use windows::{rename_new, replace};

#[cfg(windows)]
mod windows {
    use super::*;
    use std::ffi::c_void;
    use std::os::windows::{ffi::OsStrExt, io::AsRawHandle};
    use std::ptr::null_mut;

    #[repr(C)]
    #[derive(Default)]
    struct Info {
        attributes: u32,
        times: [u32; 6],
        volume: u32,
        size: [u32; 2],
        links: u32,
        high: u32,
        low: u32,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandle(handle: *mut c_void, info: *mut Info) -> i32;
        fn MoveFileExW(old: *const u16, new: *const u16, flags: u32) -> i32;
        fn SetFileInformationByHandle(
            handle: *mut c_void,
            class: i32,
            info: *const c_void,
            size: u32,
        ) -> i32;
        fn ReplaceFileW(
            orig: *const u16,
            new: *const u16,
            backup: *const u16,
            flags: u32,
            exclude: *mut c_void,
            reserved: *mut c_void,
        ) -> i32;
    }

    pub(super) fn identity(file: &File) -> Result<Identity> {
        let mut info = Info::default();
        // SAFETY: live file handle and writable BY_HANDLE_FILE_INFORMATION.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        require(
            info.links == 1 && info.attributes & 0x400 == 0,
            "Links are read-only. Save a separate local copy instead.",
        )?;
        Ok(Identity {
            volume: info.volume.into(),
            index: ((info.high as u64) << 32) | info.low as u64,
        })
    }

    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain([0]).collect()
    }

    pub(in crate::vault) fn rename_new(source: &Path, dest: &Path) -> Result<()> {
        // SAFETY: live NUL-terminated paths; deliberately omit REPLACE_EXISTING.
        if unsafe { MoveFileExW(wide(source).as_ptr(), wide(dest).as_ptr(), 8) } == 0 {
            return Err(storage_error(
                "Exclusive rename failed",
                io::Error::last_os_error(),
            ));
        }
        Ok(())
    }

    // After keep() the stage has no drop guard. On a clean refusal, delete
    // only the same single-link file with the exact bytes we prepared. Deny
    // both writes and renames while checking, then delete by handle, not name.
    fn discard_stage(path: &Path, expected: Identity, bytes: &[u8]) -> Result<()> {
        use std::os::windows::fs::OpenOptionsExt;
        let mut file = open_checked(
            path,
            true,
            OpenOptions::new()
                .access_mode(0x8000_0000 | 0x0001_0000) // GENERIC_READ | DELETE
                .share_mode(1),
        )?;
        require(identity(&file)? == expected, super::super::CONFLICT)?;
        super::super::verify_bytes(&mut file, bytes)?;
        let delete = 1u8;
        // SAFETY: FileDispositionInfo (4) takes a FILE_DISPOSITION_INFO
        // containing a single BOOLEAN. Both handle and byte are live.
        if unsafe {
            SetFileInformationByHandle(file.as_raw_handle(), 4, (&raw const delete).cast(), 1)
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(in crate::vault) fn replace(
        tmp: NamedTempFile,
        path: &Path,
        original: &File,
        bytes: &[u8],
    ) -> Result<PathBuf> {
        let original_id = identity(original)?;
        let stage_id = identity(tmp.as_file())?;
        // ReplaceFileW lacks a no-clobber flag for its backup. Choose an
        // unpredictable name inside the just-created transaction directory.
        let backup = tmp
            .path()
            .with_file_name(format!("previous-{}.md", crate::vault::recovery::unique()));
        match fs::symlink_metadata(&backup) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            _ => return Err(io::Error::other("Unsafe replacement backup location")),
        }
        // The *replacement* must be opened exclusively by ReplaceFileW.
        // keep also clears tempfile's FILE_ATTRIBUTE_TEMPORARY.
        let (file, staged) = tmp.keep().map_err(|e| e.error)?;
        drop(file);
        // SAFETY: NUL-terminated paths, optional arguments are null. Do not
        // ignore ACL merge errors. Keep intermediate files on partial failure.
        if unsafe {
            ReplaceFileW(
                wide(path).as_ptr(),
                wide(&staged).as_ptr(),
                wide(&backup).as_ptr(),
                0,
                null_mut(),
                null_mut(),
            )
        } == 0
        {
            let err = io::Error::last_os_error();
            // Failure can mean the original already moved to backup. Never
            // roll back or clean up an ambiguous/partially completed swap.
            if matches!(fs::symlink_metadata(&backup), Err(e) if e.kind() == io::ErrorKind::NotFound)
                && open_file(path, false).is_ok_and(|(_, id)| id == original_id)
            {
                // If this fails the transaction reports the preserved folder.
                let _ = discard_stage(&staged, stage_id, bytes);
            }
            return Err(storage_error("Atomic note replacement failed", err));
        }
        Ok(backup)
    }
}
