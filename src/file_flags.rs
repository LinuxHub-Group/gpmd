//! Flags for `OpenOptionsExt::custom_flags`, from the target's libc headers.
//! In particular `O_NOFOLLOW` and `O_DIRECTORY` differ on Linux ARM vs x86.

/// Reject a final symlink and never wait on a raced-in FIFO. The caller must
/// still verify that the returned descriptor refers to a regular file.
pub const REGULAR: i32 = libc::O_NOFOLLOW | libc::O_NONBLOCK;

/// On Linux, O_PATH | O_NOFOLLOW alone could return the link itself. Require
/// a directory at each step of a descriptor-relative walk as well.
#[cfg(target_os = "linux")]
pub const DIRECTORY: i32 = libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW;

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::fs::{self, OpenOptions};
    use std::os::unix::fs::{symlink, OpenOptionsExt};

    #[test]
    fn native_open_flags_reject_symlinks_and_non_directories() {
        let dir = tempfile::tempdir().unwrap();
        let regular = dir.path().join("note.md");
        fs::write(&regular, b"test").unwrap();
        let link = dir.path().join("note-link");
        let alias = dir.path().join("dir-link");
        symlink(&regular, &link).unwrap();
        symlink(dir.path(), &alias).unwrap();
        let mut opts = OpenOptions::new();
        opts.read(true).custom_flags(REGULAR);
        assert!(opts.open(&regular).is_ok());
        assert_eq!(
            opts.open(&link).unwrap_err().raw_os_error(),
            Some(libc::ELOOP)
        );
        opts.custom_flags(DIRECTORY);
        assert!(opts.open(dir.path()).is_ok());
        assert!(opts.open(&regular).is_err());
        assert!(opts.open(&alias).is_err());
    }
}
