//! Blocking persistence for worker threads. Only `.md` notes are editable.
//!
//! A writer locks the opened file and checks both its identity and its bytes,
//! including a final check *after* staging and syncing any recovery data.
//! Save exchanges the entry (Windows: ReplaceFile with backup). Trash moves it
//! aside exclusively. Both check what was actually displaced before cleanup.
//! If a race is detected, report the recovery directory, never blindly roll
//! back over the current pathname. A failed operation may have published.
//!
//! Advisory locks cannot fence writers with existing handles. In particular,
//! POSIX has no conditional unlink: cleanup assumes other processes don't
//! tamper with a fresh, private transaction directory or write through an old
//! descriptor after verification. Unix transaction directories are mode 0700;
//! Windows inherits the parent ACL. Call on a worker, not the UI thread.

mod fsutil;
mod recovery;
#[cfg(test)]
mod tests;

use fsutil::{absolute, child_name, dir_of, open_file, Dir, Identity};
pub use recovery::{
    backup_draft, discard_draft, discard_recovered_draft, has_draft, recovery, restore, Kind,
    Record,
};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Read, Result, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tempfile::NamedTempFile;

/// Images and PDFs share one attachment budget per draft.
pub const MAX_ATTACHMENTS: usize = 32;
pub const MAX_ATTACHMENT_BYTES: usize = 16 * 1024 * 1024;
const MAX_NOTE: usize = 32 * 1024 * 1024;
const BOM: &[u8] = b"\xef\xbb\xbf";
const CONFLICT: &str = "Note changed on disk. Keep your draft and reload or save a copy.";

fn require(ok: bool, message: &'static str) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(io::Error::other(message))
    }
}

fn markdown(path: &Path) -> Result<()> {
    require(
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("md")),
        "Only .md notes can be edited",
    )
}

fn plain_text(text: &str) -> bool {
    !text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\t' | '\r' | '\n'))
}

/// Version evidence only. Keeping this in a parse cache neither pins the
/// source text nor grants a write handle or ownership of a recovery slot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoteVersion {
    path: PathBuf,
    identity: Option<Identity>,
    digest: [u8; 32],
    read_only: Option<String>,
}

impl NoteVersion {
    pub fn matches(&self, other: &Snapshot) -> bool {
        other.matches_version(
            &self.path,
            self.identity,
            &self.digest,
            self.read_only.as_deref(),
        )
    }

    /// Owned allocations, excluding the inline fields of the stamp itself.
    pub fn heap_bytes(&self) -> usize {
        self.path.capacity() + self.read_only.as_ref().map_or(0, String::capacity)
    }
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub text: Arc<str>,
    pub read_only: Option<String>,
    path: PathBuf,
    identity: Option<Identity>,
    // Deliberately not part of same_version: identical reads in two tabs
    // must have independent backup slots, while worker clones share one.
    slot: String,
    digest: [u8; 32],
    lossy: bool,
    bom: bool,
    crlf: bool,
}

/// Open a real regular file without following links or blocking on a FIFO.
/// Preview remains available for read-only files, hard links and non-editable
/// encodings. No metadata directory is created. Regular disk I/O can block.
pub fn read(path: &Path) -> Result<Snapshot> {
    read_guarded(path, ReadMode::Note, |path, bytes, file, editable| {
        Snapshot::decode(path, bytes, |_| {
            editable?;
            fsutil::identity(file, true)
        })
    })
}

/// Read a regular, single-link file on a worker without probing write access.
/// Returns the original bytes or `FileTooLarge` above `min(limit, 32 MiB)`.
pub fn read_preview_bytes(path: &Path, limit: usize) -> Result<Vec<u8>> {
    read_guarded(path, ReadMode::Preview(limit), |_, bytes, _, _| bytes)
}

/// Check the envelope only. Never interpret or render the PDF body. Require a
/// standard header line and a final EOF line within the last KiB, including
/// for recovery payloads whose checksum is valid.
pub fn validate_pdf(bytes: &[u8]) -> Result<()> {
    let header = bytes.strip_prefix(b"%PDF-").is_some_and(|version| {
        matches!(
            version,
            [b'1', b'.', b'0'..=b'7', b'\r' | b'\n', ..] | [b'2', b'.', b'0', b'\r' | b'\n', ..]
        )
    });
    let tail = &bytes[bytes.len().saturating_sub(1024)..];
    let eof = tail
        .trim_ascii_end()
        .strip_suffix(b"%%EOF")
        .is_some_and(|body| matches!(body.last(), Some(b'\r' | b'\n')));
    require(
        bytes.len() <= MAX_ATTACHMENT_BYTES && header && eof,
        "Expected a PDF with a valid header and end marker, at most 16 MiB",
    )
}

enum ReadMode {
    Note,
    Preview(usize),
}

fn read_guarded<T>(
    path: &Path,
    mode: ReadMode,
    finish: impl FnOnce(&Path, Vec<u8>, &File, Result<()>) -> T,
) -> Result<T> {
    let path = absolute(path)?;
    let dir = Dir::open(dir_of(&path)?)?;
    let entry = dir.child(&path)?;
    let editable = match mode {
        ReadMode::Note => markdown(&path).and_then(|()| dir.writable()),
        // An error tells open_preview to skip the write open entirely.
        ReadMode::Preview(_) => Err(io::ErrorKind::PermissionDenied.into()),
    };
    let (mut file, editable) = fsutil::open_preview(&entry, editable)?;
    let before = file.metadata()?;
    let limit = match mode {
        ReadMode::Note => MAX_NOTE,
        ReadMode::Preview(limit) => {
            fsutil::identity(&file, false)?;
            limit.min(MAX_NOTE)
        }
    } as u64;
    let too_large = || match mode {
        ReadMode::Note => io::Error::other("Note exceeds the 32 MiB reading limit"),
        ReadMode::Preview(_) => io::ErrorKind::FileTooLarge.into(),
    };
    if before.len() > limit {
        return Err(too_large());
    }
    let mut bytes = Vec::with_capacity(before.len() as usize);
    Read::by_ref(&mut file)
        .take(limit)
        .read_to_end(&mut bytes)?;
    if file.read(&mut [0])? != 0 {
        return Err(too_large());
    }
    require(bytes.len() as u64 == before.len(), CONFLICT)?;
    let after = file.metadata()?;
    if matches!(mode, ReadMode::Preview(_)) && after.len() > limit {
        return Err(too_large());
    }
    fsutil::check_read(&entry, &before, &after)?;
    dir.check()?;
    Ok(finish(&path, bytes, &file, editable))
}

impl Snapshot {
    /// For caller-supplied bytes. Prefer `read` for files on disk: this
    /// compatibility constructor can only stat the entry after the fact.
    pub fn from_bytes(path: &Path, bytes: Vec<u8>) -> Self {
        Self::decode(path, bytes, |path| {
            let dir = Dir::open(dir_of(path)?)?;
            dir.writable()?;
            Ok(open_file(&dir.child(path)?, true)?.1)
        })
    }

    fn decode(
        path: &Path,
        bytes: Vec<u8>,
        identify: impl FnOnce(&Path) -> Result<Identity>,
    ) -> Self {
        let bom = bytes.starts_with(BOM);
        let body = bytes.strip_prefix(BOM).unwrap_or(&bytes);
        let raw = String::from_utf8_lossy(body);
        let lossy = matches!(raw, std::borrow::Cow::Owned(_));
        let crlf = raw.contains("\r\n");
        let normalized = if crlf {
            raw.replace("\r\n", "\n").into()
        } else {
            raw
        };
        let editable = (|| {
            markdown(path)?;
            require(
                bytes.len() <= MAX_NOTE,
                "Note exceeds the 32 MiB editing limit",
            )?;
            require(!lossy, "Not valid UTF-8")?;
            require(plain_text(&normalized), "Binary or control characters")?;
            require(
                !normalized.contains('\r')
                    && (!crlf
                        || normalized.matches('\n').count()
                            == body.iter().filter(|&&b| b == b'\r').count()),
                "Mixed line endings or standalone CR",
            )?;
            let path = absolute(path)?;
            let identity = identify(&path)?;
            Ok::<_, io::Error>((path, identity))
        })();
        let (path, identity, read_only) = match editable {
            Ok((path, id)) => (path, Some(id), None),
            Err(e) => (path.to_owned(), None, Some(e.to_string())),
        };
        let text = if normalized.contains('\r') {
            Arc::from(normalized.replace('\r', "\n"))
        } else {
            Arc::from(normalized.as_ref())
        };
        Self {
            text,
            read_only,
            path,
            identity,
            slot: recovery::unique(),
            digest: Sha256::digest(&bytes).into(),
            lossy,
            bom,
            crlf,
        }
    }

    /// Keep the same guarded file identity and encoding, but reserve a draft
    /// that cannot be retired by a concurrent Save of the previous revision.
    pub fn independent_draft(&self) -> Self {
        Self {
            slot: recovery::unique(),
            ..self.clone()
        }
    }

    /// Rebind after a successful exclusive rename, without I/O. Keep the old
    /// identity and digest so a later external replacement still conflicts.
    pub fn renamed(&self, new_path: &Path) -> Self {
        let mut updated = self.independent_draft();
        match absolute(new_path).and_then(|p| {
            markdown(&p)?;
            Ok(p)
        }) {
            Ok(path) => updated.path = path,
            Err(err) => {
                updated.path = new_path.to_owned();
                updated.identity = None;
                updated.read_only = Some(err.to_string());
            }
        }
        updated
    }

    pub fn version(&self) -> NoteVersion {
        NoteVersion {
            path: self.path.clone(),
            identity: self.identity,
            digest: self.digest,
            read_only: self.read_only.clone(),
        }
    }

    pub fn same_version(&self, other: &Self) -> bool {
        other.matches_version(
            &self.path,
            self.identity,
            &self.digest,
            self.read_only.as_deref(),
        )
    }

    fn matches_version(
        &self,
        path: &Path,
        identity: Option<Identity>,
        digest: &[u8; 32],
        read_only: Option<&str>,
    ) -> bool {
        &self.digest == digest
            && self.path == path
            && self.identity == identity
            && self.read_only.as_deref() == read_only
    }

    pub fn lossy(&self) -> bool {
        self.lossy
    }

    fn check_path(&self, path: &Path) -> Result<Identity> {
        markdown(path)?;
        require(
            self.path == path && self.read_only.is_none(),
            "Read-only note or wrong snapshot",
        )?;
        self.identity
            .ok_or_else(|| io::Error::other("Not an editable note"))
    }

    fn encode(&self, text: &str) -> Result<Vec<u8>> {
        encode(text, self.bom, self.crlf)
    }
}

fn encode(text: &str, bom: bool, crlf: bool) -> Result<Vec<u8>> {
    require(
        text.len() <= MAX_NOTE && plain_text(text),
        "Invalid or oversized note",
    )?;
    let lf = text.replace("\r\n", "\n");
    require(!lf.contains('\r'), "Standalone CR is not supported")?;
    let mut bytes = Vec::new();
    if bom {
        bytes.extend_from_slice(BOM);
    }
    if crlf {
        bytes.extend_from_slice(lf.replace('\n', "\r\n").as_bytes());
    } else {
        bytes.extend_from_slice(lf.as_bytes());
    }
    require(bytes.len() <= MAX_NOTE, "Note exceeds 32 MiB")?;
    Ok(bytes)
}

fn verify_bytes(file: &mut File, bytes: &[u8]) -> Result<()> {
    file.rewind()?;
    let mut buf = [0u8; 16384];
    for expected in bytes.chunks(buf.len()) {
        file.read_exact(&mut buf[..expected.len()])?;
        require(expected == &buf[..expected.len()], CONFLICT)?;
    }
    require(file.read(&mut buf)? == 0, CONFLICT)
}

/// Never truncate the original, including on disk-full, permission or sync errors.
fn staged(dir: &Dir, data: &[u8]) -> Result<NamedTempFile> {
    dir.writable()?;
    let mut tmp = NamedTempFile::new_in(dir.location())?;
    tmp.write_all(data)?;
    tmp.as_file().sync_all()?;
    Ok(tmp)
}

fn create_file(dir: &Dir, dest: &Path, data: &[u8]) -> Result<()> {
    create_file_with(dir, dest, data, || Ok(()))
}

fn create_file_with(
    dir: &Dir,
    dest: &Path,
    data: &[u8],
    publish: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let path = dir.child(dest)?;
    // Avoid repeatedly staging a large payload when choosing a free name.
    // persist_noclobber, not this fast path, enforces exclusivity.
    match fs::symlink_metadata(&path) {
        Ok(_) => return Err(io::ErrorKind::AlreadyExists.into()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => (),
        Err(err) => return Err(err),
    }
    let mut tmp = staged(dir, data)?;
    fsutil::check_stage(&mut tmp)?;
    dir.check()?;
    let published = publish();
    // Also validate before cleanup on error. Never remove a substituted
    // stage. The final noclobber must still win a race with another writer.
    fsutil::check_stage(&mut tmp)?;
    dir.check()?;
    published?;
    tmp.persist_noclobber(path).map_err(|e| e.error)?;
    dir.sync()
}

struct LockedNote<'a> {
    dir: Dir,
    source: PathBuf,
    file: File,
    base: &'a Snapshot,
    original: Vec<u8>,
}

impl<'a> LockedNote<'a> {
    fn open(path: &Path, base: &'a Snapshot) -> Result<Self> {
        let identity = base.check_path(path)?;
        let dir = Dir::open(dir_of(path)?)?;
        dir.writable()?;
        let source = dir.child(path)?;
        let (file, current) = fsutil::open_note(&source)
            .map_err(|e| fsutil::storage_error("Cannot open note for changes", e))?;
        require(identity == current, CONFLICT)?;
        file.try_lock().map_err(|e| {
            fsutil::storage_error("Cannot lock note for changes", io::Error::from(e))
        })?;
        let original = base.encode(&base.text)?;
        require(
            <[u8; 32]>::from(Sha256::digest(&original)) == base.digest,
            CONFLICT,
        )?;
        let mut note = Self {
            dir,
            source,
            file,
            base,
            original,
        };
        note.verify()?;
        Ok(note)
    }

    fn verify(&mut self) -> Result<()> {
        verify_bytes(&mut self.file, &self.original)?;
        self.dir.check()?;
        self.dir.writable()?;
        // The Windows guard excludes other write opens (including our own).
        // Check the name via a shared read and permissions on the guard.
        let (_, current) = open_file(&self.source, !cfg!(windows))?;
        require(
            Some(current) == self.base.identity && fsutil::identity(&self.file, true)? == current,
            CONFLICT,
        )
    }

    /// A private, same-filesystem workspace for atomic moves. Never use
    /// TempDir's recursive cleanup: this directory may now hold someone
    /// else's last copy, including a directory or symlink swapped into place.
    fn transaction<T>(mut self, operation: impl FnOnce(&mut Self, &Dir) -> Result<T>) -> Result<T> {
        let path = self
            .base
            .path
            .with_file_name(format!("mdview-recover-{}", recovery::unique()));
        let location = self.dir.child(&path)?;
        self.dir.check()?;
        fsutil::create_private_dir(&location)
            .map_err(|e| fsutil::storage_error("Cannot create a private transaction folder", e))?;
        // Without a verified directory handle we cannot safely remove even
        // an apparently empty entry: somebody may have swapped the name.
        let work = Dir::open(&path).map_err(|e| {
            fsutil::storage_error(&format!("Cannot verify {}; inspect it", path.display()), e)
        })?;
        let result = (|| {
            self.dir.check()?;
            work.check_private()?;
            self.dir.sync()?;
            operation(&mut self, &work)
        })();
        // Do not even remove an empty directory if the name has changed.
        work.check().map_err(|e| {
            io::Error::other(format!(
                "Transaction folder changed: {}: {e}",
                path.display()
            ))
        })?;
        // Close the displaced file first (pending deletion on Windows).
        drop(self.file);
        drop(work);
        match fs::remove_dir(&location) {
            Ok(()) => {
                let synced = self.dir.sync();
                let value = result?;
                synced?;
                Ok(value)
            }
            Err(err) => {
                let reason = match result {
                    Ok(_) => "Note changed, but cleanup failed".to_owned(),
                    Err(e) => e.to_string(),
                };
                Err(io::Error::other(format!(
                    "{reason}. Check the original path and preserved files in {} ({err})",
                    path.display()
                )))
            }
        }
    }

    fn verify_moved(&mut self, entry: &Path) -> Result<()> {
        // The locked handle remains open through the move. Read from that
        // handle (Windows locks prevent reads through a second handle), and
        // require the moved name still to designate that exact file.
        require(
            Some(open_file(entry, false)?.1) == self.base.identity,
            CONFLICT,
        )?;
        let before = self.file.metadata()?;
        verify_bytes(&mut self.file, &self.original)?;
        fsutil::check_read(entry, &before, &self.file.metadata()?)?;
        require(
            Some(open_file(entry, false)?.1) == self.base.identity,
            CONFLICT,
        )
    }

    fn finish_move(&mut self, work: &Dir, displaced: &Path) -> Result<()> {
        work.check_private()?;
        self.dir.check()?;
        work.sync()?;
        self.dir.sync()?;
        self.verify_moved(displaced)?;
        // Never unlink the user's path. The moved entry is in our private
        // workspace, and its exact contents are already durable in recovery.
        fs::remove_file(displaced)?;
        work.sync()
    }

    fn move_to_trash(&mut self, work: &Dir) -> Result<()> {
        let displaced = work.location().join("original.md");
        fsutil::rename_new(&self.source, &displaced)?;
        self.finish_move(work, &displaced)
    }

    fn exchange(&mut self, work: &Dir, tmp: NamedTempFile, bytes: &[u8]) -> Result<Snapshot> {
        let staged_id = fsutil::identity(tmp.as_file(), true)?;
        let displaced = fsutil::replace(tmp, &self.source, &self.file, bytes)?;
        let result = read(&self.base.path)?;
        require(
            result.identity == Some(staged_id)
                && result.digest == <[u8; 32]>::from(Sha256::digest(bytes)),
            CONFLICT,
        )?;
        self.finish_move(work, &displaced)?;
        Ok(result)
    }
}

pub fn save(path: &Path, base: &Snapshot, text: &str) -> Result<Snapshot> {
    save_with(path, base, text, || Ok(()))
}

/// Publish referenced attachments only after successful preflight, while the
/// note is locked. A callback error aborts the note write. If the final check
/// then conflicts, attachments already published are not deleted or rolled back.
pub fn save_with(
    path: &Path,
    base: &Snapshot,
    text: &str,
    publish: impl FnOnce() -> Result<()>,
) -> Result<Snapshot> {
    let path = absolute(path)?;
    let mut note = LockedNote::open(&path, base)?;
    let bytes = base.encode(text)?;
    if bytes == note.original {
        publish()?;
        note.verify()?;
        return Ok(base.renamed(&path));
    }
    note.transaction(|note, work| {
        let mut tmp = tempfile::Builder::new()
            .prefix("note-")
            .suffix(".md")
            .tempfile_in(work.location())
            .map_err(|e| fsutil::storage_error("Cannot stage note", e))?;
        tmp.write_all(&bytes)
            .map_err(|e| fsutil::storage_error("Cannot write staged note", e))?;
        fsutil::copy_permissions(&note.file, tmp.as_file())
            .map_err(|e| fsutil::storage_error("Cannot preserve note permissions", e))?;
        tmp.as_file()
            .sync_all()
            .map_err(|e| fsutil::storage_error("Cannot sync staged note", e))?;
        verify_bytes(tmp.as_file_mut(), &bytes)?;
        fsutil::check_stage(&mut tmp)?;
        let prepared = fsutil::identity(tmp.as_file(), true)?;
        // Don't hold the recovery-store lock while calling external code.
        recovery::Store::open()?.archive(&path, Kind::History, &note.original)?;
        note.verify()?;
        // Never drop-clean an entry modified by another program during
        // attachment publication, even if the callback itself fails.
        tmp.disable_cleanup(true);
        let published = publish();
        work.check_private()?;
        fsutil::check_stage(&mut tmp)?;
        require(fsutil::identity(tmp.as_file(), true)? == prepared, CONFLICT)?;
        verify_bytes(tmp.as_file_mut(), &bytes)?;
        tmp.disable_cleanup(false);
        published?;
        note.verify()?;
        fsutil::check_stage(&mut tmp)?;
        note.exchange(work, tmp, &bytes)
    })
}

fn inside(root: &Path, path: &Path) -> Result<PathBuf> {
    let root = absolute(root)?;
    let path = absolute(path)?;
    require(path.starts_with(&root), "Outside the selected library")?;
    Dir::open(&root)?;
    Ok(path)
}

pub fn note_name(title: &str) -> Result<String> {
    let title = child_name(title)?;
    let name = if title.to_ascii_lowercase().ends_with(".md") {
        child_name(&title[..title.len() - 3])?;
        title.to_owned()
    } else {
        format!("{title}.md")
    };
    require(name.len() <= 255, "Note name is too long")?;
    Ok(name)
}

pub fn create_note(root: &Path, dir: &Path, title: &str, text: &str) -> Result<PathBuf> {
    let parent = inside(root, dir)?;
    let dest = parent.join(note_name(title)?);
    create_file(&Dir::open(&parent)?, &dest, &encode(text, false, false)?)?;
    Ok(dest)
}

/// Publish a conflict copy beside the original, using the draft's own
/// encoding even if another window changed or removed the disk version.
/// Never write back to the old name or replace an existing destination.
pub fn save_copy(
    root: &Path,
    path: &Path,
    title: &str,
    base: &Snapshot,
    text: &str,
) -> Result<PathBuf> {
    save_copy_with(root, path, title, base, text, || Ok(()))
}

/// Preflight and stage before publishing attachments. As with `save_with`,
/// a late race can leave published attachments but cannot replace a note.
pub fn save_copy_with(
    root: &Path,
    path: &Path,
    title: &str,
    base: &Snapshot,
    text: &str,
    publish: impl FnOnce() -> Result<()>,
) -> Result<PathBuf> {
    let path = absolute(path)?;
    // Authorize the common parent, not the vanished entry: a directory may
    // now occupy the old filename, including the selected root itself.
    let parent = inside(root, dir_of(&path)?)?;
    require(base.path == path, "Wrong snapshot for this copy")?;
    let dest = parent.join(note_name(title)?);
    require(
        dest != path
            && !(cfg!(any(windows, target_os = "macos"))
                && dest.as_os_str().eq_ignore_ascii_case(path.as_os_str())),
        "Choose a different name for the copy",
    )?;
    let bytes = base.encode(text)?;
    if base.read_only.is_some() {
        // Rescue a missing read-only note only if we still have its exact
        // bytes. Never silently export lossy decoding or mixed line endings.
        require(
            !base.lossy && <[u8; 32]>::from(Sha256::digest(&bytes)) == base.digest,
            "Cannot reconstruct this read-only file exactly. Copy the visible text manually.",
        )?;
    }
    create_file_with(&Dir::open(&parent)?, &dest, &bytes, publish)?;
    Ok(dest)
}

pub fn create_folder(root: &Path, dir: &Path, name: &str) -> Result<PathBuf> {
    let parent = inside(root, dir)?;
    let dir = Dir::open(&parent)?;
    let dest = parent.join(child_name(name)?);
    dir.writable()?;
    fs::create_dir(dir.child(&dest)?)?;
    dir.sync()?;
    Ok(dest)
}

pub fn rename_note(root: &Path, path: &Path, title: &str, base: &Snapshot) -> Result<PathBuf> {
    let path = inside(root, path)?;
    let dest = path.with_file_name(note_name(title)?);
    let mut note = LockedNote::open(&path, base)?;
    let moved = note.dir.child(&dest)?;
    fsutil::rename_new(&note.source, &moved)?;
    note.dir.sync()?;
    note.verify_moved(&moved)
        .map_err(|e| io::Error::other(format!("Rename conflict. Check {}: {e}", dest.display())))?;
    Ok(dest)
}

pub fn trash_note(root: &Path, path: &Path, base: &Snapshot) -> Result<()> {
    let path = inside(root, path)?;
    let note = LockedNote::open(&path, base)?;
    let store = recovery::Store::open()?;
    store.archive(&path, Kind::Trash, &note.original)?;
    note.transaction(|note, work| {
        note.verify()?;
        note.move_to_trash(work)
    })
}
