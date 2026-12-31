//! Filesystem policy and small platform-specific primitives missing from std.

use super::require;
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Result};
use std::path::{Component, Path, PathBuf};
use tempfile::NamedTempFile;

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
    require(!meta.is_symlink(), "Symbolic links are read-only")?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        require(
            meta.file_attributes() & 0x400 == 0,
            "Reparse points are read-only",
        )?;
    }
    Ok(meta)
}

// Linux's ARM and PowerPC ABIs predate the generic open(2) flag values.
#[cfg(target_os = "linux")]
const LEGACY_FLAGS: bool = cfg!(any(
    target_arch = "arm",
    target_arch = "aarch64",
    target_arch = "powerpc",
    target_arch = "powerpc64"
));
#[cfg(target_os = "linux")]
const O_DIRECTORY: i32 = if LEGACY_FLAGS { 0x4000 } else { 0x10000 };
#[cfg(target_os = "linux")]
const O_NOFOLLOW: i32 = if LEGACY_FLAGS { 0x8000 } else { 0x20000 };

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
    opts.read(true)
        .custom_flags(0o10000000 | O_DIRECTORY | O_NOFOLLOW); // O_PATH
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
                use std::os::windows::fs::OpenOptionsExt;
                let handle = OpenOptions::new()
                    .access_mode(0x80)
                    .share_mode(3)
                    .custom_flags(0x02200000)
                    .open(parent)?; // BACKUP_SEMANTICS | OPEN_REPARSE_POINT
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
                "Cannot isolate the note transaction directory",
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
        self.handle.sync_all()?;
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
fn open_regular(path: &Path, writable: bool, _preview: bool) -> Result<File> {
    let entry = real(path)?;
    require(entry.is_file(), "Expected a regular file")?;
    require(
        !writable || !entry.permissions().readonly(),
        "File is read-only",
    )?;
    let mut opts = OpenOptions::new();
    opts.read(true).write(writable);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(O_NOFOLLOW | 0o4000); // O_NONBLOCK
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(0x20000000 | 0x0100 | 0x0004); // O_NOFOLLOW_ANY | O_NOFOLLOW | O_NONBLOCK
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.custom_flags(0x00200000); // OPEN_REPARSE_POINT
        if _preview {
            opts.share_mode(3);
        } // No rename/unlink during a read.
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
    require(n <= 0, "Cannot safely replace a note with an extended ACL")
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
pub(super) fn replace(mut tmp: NamedTempFile, path: &Path) -> Result<PathBuf> {
    let displaced = tmp.path().to_owned();
    tmp.disable_cleanup(true); // On success this name is no longer ours!
    if let Err(e) = rename_atomic(&displaced, path, true) {
        if check_stage(&mut tmp).is_ok() {
            tmp.disable_cleanup(false);
        }
        return Err(e);
    }
    Ok(displaced)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub(super) fn replace(_: NamedTempFile, _: &Path) -> Result<PathBuf> {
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
        Err(io::Error::last_os_error())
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
            "Links are read-only",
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
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(in crate::vault) fn replace(tmp: NamedTempFile, path: &Path) -> Result<PathBuf> {
        // ReplaceFileW lacks a no-clobber flag for its backup. Choose an
        // unpredictable name inside the just-created transaction directory.
        let backup = tmp
            .path()
            .with_file_name(format!("previous-{}.md", crate::vault::recovery::unique()));
        match fs::symlink_metadata(&backup) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            _ => return Err(io::Error::other("Unsafe replacement backup location")),
        }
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
            return Err(io::Error::last_os_error());
        }
        Ok(backup)
    }
}
