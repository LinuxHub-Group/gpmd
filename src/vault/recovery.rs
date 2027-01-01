//! Local recovery store. Each record is one atomically published file:
//! SHA-256 line, JSON header line, original note bytes, then raw asset bytes.
//! Listing reads only headers. Quotas apply globally, not per open library.

use super::{
    absolute, child_name, create_file, dir_of, inside, markdown, open_file, require, Dir, Snapshot,
    MAX_ATTACHMENTS, MAX_ATTACHMENT_BYTES, MAX_NOTE,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::hash_map::RandomState;
use std::fmt;
use std::fs::{self, File};
use std::hash::BuildHasher;
use std::io::{self, BufRead, BufReader, Read, Result, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use tempfile::NamedTempFile;

const HEADER_LIMIT: usize = 64 * 1024;
const CORRUPT: &str = "Damaged or changed recovery record";
const FULL: &str = "Local recovery storage is full. Original and existing drafts kept.";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Draft,
    History,
    Trash,
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Draft => "Draft",
            Self::History => "History",
            Self::Trash => "Trash",
        })
    }
}

impl Kind {
    fn limits(self) -> (usize, u64) {
        match self {
            Self::Draft => (256, 512 << 20),
            Self::History => (512, 256 << 20),
            Self::Trash => (1024, 1024 << 20),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub path: PathBuf,
    pub kind: Kind,
    pub modified: SystemTime,
    note_bytes: usize,
    has_pdf: bool,
    name: String,
    digest: String,
    size: u64,
}

impl Record {
    /// Original note payload, excluding the recovery envelope and staged assets.
    pub fn note_bytes(&self) -> usize {
        self.note_bytes
    }

    /// Derived from the listed asset names, not PDF-like links in the note.
    /// Restore rechecks this flag against the verified record before writing.
    pub fn has_pdf(&self) -> bool {
        self.has_pdf
    }
}

#[derive(Serialize, Deserialize)]
struct Header {
    path: PathBuf,
    kind: Kind,
    len: usize,
    assets: Vec<(String, usize)>,
}

impl Header {
    // Only for verified bodies: check_assets and the total length check bound
    // each slice before either payload validation or exclusive publication.
    fn payloads<'a>(&'a self, body: &'a [u8]) -> impl Iterator<Item = (&'a str, &'a [u8])> {
        let mut offset = self.len;
        self.assets.iter().map(move |(key, len)| {
            let start = offset;
            offset += len;
            (key.as_str(), &body[start..offset])
        })
    }
}

fn is_pdf(key: &str) -> bool {
    key.rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("pdf"))
}

fn check_payload(key: &str, bytes: &[u8]) -> Result<()> {
    if is_pdf(key) {
        super::validate_pdf(bytes)?;
    }
    Ok(())
}

fn check_assets<'a>(assets: impl Iterator<Item = (&'a str, usize)>) -> Result<usize> {
    let mut seen = Vec::new();
    let mut total: usize = 0;
    for (key, len) in assets {
        let name = key
            .strip_prefix("assets/")
            .ok_or_else(|| io::Error::other("Invalid attachment path"))?;
        child_name(name)?;
        let lower = name.to_ascii_lowercase();
        require(
            lower.rsplit_once('.').is_some_and(|(_, ext)| {
                matches!(ext, "png" | "jpg" | "jpeg" | "gif" | "webp" | "pdf")
            }) && !seen.contains(&lower),
            "Invalid or duplicate draft attachment",
        )?;
        seen.push(lower);
        total = total.saturating_add(len);
        require(
            seen.len() <= MAX_ATTACHMENTS && total <= MAX_ATTACHMENT_BYTES,
            "Draft attachments exceed 32 items or 16 MiB",
        )?;
    }
    Ok(total)
}

// Validate before opening (and possibly creating) the recovery store.
#[derive(Default)]
struct CheckedAssets<'a> {
    files: &'a [(&'a str, &'a [u8])],
    total: usize,
}

impl<'a> CheckedAssets<'a> {
    fn new(files: &'a [(&'a str, &'a [u8])]) -> Result<Self> {
        let total = check_assets(files.iter().map(|(key, b)| (*key, b.len())))?;
        for (key, bytes) in files {
            check_payload(key, bytes)?;
        }
        Ok(Self { files, total })
    }
}

pub(super) fn unique() -> String {
    let random = RandomState::new();
    format!("{:016x}{:016x}", random.hash_one(0), random.hash_one(1))
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(DIGITS[(b >> 4) as usize] as char);
        out.push(DIGITS[(b & 15) as usize] as char);
    }
    out
}

fn prefix(path: &Path, kind: Kind) -> String {
    format!(
        "{}-{kind}-",
        hex(&Sha256::digest(path.as_os_str().as_encoded_bytes()))
    )
}

fn filename(path: &Path, kind: Kind, slot: &str) -> String {
    format!("{}{slot}.gpmd", prefix(path, kind))
}

#[cfg(test)]
thread_local! { pub(super) static TEST_CONFIG: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) }; }

fn store_path() -> Result<PathBuf> {
    #[cfg(test)]
    let config = TEST_CONFIG.with(|p| p.borrow().clone());
    #[cfg(not(test))]
    let config = crate::AppConfig::config_dir();
    let config =
        config.ok_or_else(|| io::Error::other("No local recovery directory configured"))?;
    require(config.is_absolute(), "Recovery directory must be absolute")?;
    Ok(absolute(&config)?.join("recovery-v1"))
}

fn ensure_dir(path: &Path) -> Result<Dir> {
    match Dir::open(path) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            let parent = ensure_dir(dir_of(path)?)?;
            if let Err(e) = super::fsutil::create_private_dir(&parent.child(path)?) {
                if e.kind() != io::ErrorKind::AlreadyExists {
                    return Err(e);
                }
            }
            parent.sync()?;
            Dir::open(path)
        }
        result => result,
    }
}

#[derive(Default)]
struct Scan {
    records: Vec<Record>,
    // Unreadable records occupy storage but are never eviction candidates.
    damaged_count: usize,
    damaged_bytes: u64,
}

/// A single cross-process lock serializes draft replacement, quota accounting,
/// history eviction and restore. It is never created in the document folder.
pub(super) struct Store {
    dir: Dir,
    _lock: File,
}

impl Store {
    pub(super) fn open() -> Result<Self> {
        let path = store_path()?;
        let dir = ensure_dir(&path).map_err(|e| {
            super::fsutil::storage_error(&format!("Cannot open recovery at {}", path.display()), e)
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            require(
                fs::metadata(dir.location())?.permissions().mode() & 0o077 == 0,
                "Recovery directory must be private",
            )?;
        }
        let path = dir.location().join("store.lock");
        let lock = match File::create_new(&path) {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => open_file(&path, true)?.0,
            Err(err) => return Err(err),
        };
        lock.lock()
            .map_err(|e| super::fsutil::storage_error("Cannot lock recovery storage", e))?;
        dir.check()?;
        Ok(Self { dir, _lock: lock })
    }

    fn entries(&self, kind: Option<Kind>) -> Result<Scan> {
        let mut scan = Scan::default();
        for entry in fs::read_dir(self.dir.location())? {
            let entry = entry?;
            let filename = entry.file_name();
            let name = filename.to_string_lossy();
            if !name.ends_with(".gpmd") {
                continue;
            }
            // If even the kind marker is lost, charge the file against every
            // quota rather than letting unclassified records bypass limits.
            let marker = match name.split('-').nth(1) {
                Some("Draft") => Some(Kind::Draft),
                Some("History") => Some(Kind::History),
                Some("Trash") => Some(Kind::Trash),
                _ => None,
            };
            if kind.is_some() && marker.is_some() && kind != marker {
                continue;
            }
            let result = filename
                .to_str()
                .ok_or_else(|| io::Error::other(CORRUPT))
                .and_then(|name| self.read(name, false));
            match result {
                Ok((record, _, _)) => scan.records.push(record),
                Err(err) => {
                    eprintln!("Skipping recovery record {filename:?}: {err}");
                    if kind.is_some() {
                        // DirEntry::metadata does not follow symlinks. If we
                        // cannot bound usage, fail the write, not the listing.
                        scan.damaged_count += 1;
                        scan.damaged_bytes =
                            scan.damaged_bytes.saturating_add(entry.metadata()?.len());
                    }
                }
            }
        }
        Ok(scan)
    }

    fn read(&self, name: &str, verify: bool) -> Result<(Record, Header, Vec<u8>)> {
        child_name(name)?;
        let (file, _) = open_file(&self.dir.location().join(name), false)?;
        let meta = file.metadata()?;
        let mut reader = BufReader::new(file);
        let mut checksum = [0u8; 65];
        reader.read_exact(&mut checksum)?;
        let digest = std::str::from_utf8(&checksum[..64]).map_err(|_| io::Error::other(CORRUPT))?;
        require(
            checksum[64] == b'\n' && digest.bytes().all(|b| b.is_ascii_hexdigit()),
            CORRUPT,
        )?;
        let mut line = Vec::new();
        reader
            .by_ref()
            .take(HEADER_LIMIT as u64)
            .read_until(b'\n', &mut line)?;
        require(line.ends_with(b"\n"), CORRUPT)?;
        let header: Header = serde_json::from_slice(&line)?;
        markdown(&header.path)?;
        require(
            header.path.is_absolute()
                && absolute(&header.path)? == header.path
                && header.len <= MAX_NOTE,
            CORRUPT,
        )?;
        let key = name
            .strip_prefix(&prefix(&header.path, header.kind))
            .and_then(|s| s.strip_suffix(".gpmd"));
        require(
            key.is_some_and(|k| k.len() == 32 && k.bytes().all(|b| b.is_ascii_hexdigit())),
            CORRUPT,
        )?;
        let assets = check_assets(header.assets.iter().map(|(key, len)| (key.as_str(), *len)))?;
        let len = header.len + assets;
        require(
            meta.len() == (len + line.len() + checksum.len()) as u64,
            CORRUPT,
        )?;
        let mut body = Vec::new();
        if verify {
            reader.take((len + 1) as u64).read_to_end(&mut body)?;
            let actual = Sha256::new()
                .chain_update(&line)
                .chain_update(&body)
                .finalize();
            require(body.len() == len && hex(&actual) == digest, CORRUPT)?;
            for (key, bytes) in header.payloads(&body) {
                check_payload(key, bytes)?;
            }
        }
        let record = Record {
            path: header.path.clone(),
            kind: header.kind,
            modified: meta.modified()?,
            note_bytes: header.len,
            has_pdf: header.assets.iter().any(|(key, _)| is_pdf(key)),
            name: name.to_owned(),
            digest: digest.to_owned(),
            size: meta.len(),
        };
        Ok((record, header, body))
    }

    fn checked(&self, record: &Record) -> Result<(Header, Vec<u8>)> {
        let (current, header, body) = self.read(&record.name, true)?;
        require(current == *record, CORRUPT)?;
        Ok((header, body))
    }

    fn remove(&self, record: &Record) -> Result<()> {
        self.checked(record)?;
        self.dir.check()?;
        fs::remove_file(self.dir.location().join(&record.name))?;
        self.dir.sync()
    }

    // History is a rolling cache. Trash and drafts *never* evict: refuse
    // the pending operation rather than destroy the only copy of user data.
    fn make_room(&self, kind: Kind, name: &str, size: u64) -> Result<bool> {
        let (count, bytes) = kind.limits();
        require(size <= bytes, FULL)?;
        let Scan {
            mut records,
            damaged_count,
            damaged_bytes,
        } = self.entries(Some(kind))?;
        require(damaged_count < count && damaged_bytes <= bytes - size, FULL)?;
        let mut replacing = false;
        if let Some(index) = records.iter().position(|e| e.name == name) {
            require(kind == Kind::Draft, CORRUPT)?;
            self.checked(&records.swap_remove(index))?;
            replacing = true;
        }
        let mut used = damaged_count + records.len();
        let mut total = records
            .iter()
            .fold(size + damaged_bytes, |sum, e| sum.saturating_add(e.size));
        if used >= count || total > bytes {
            require(kind == Kind::History, FULL)?;
            // Listing validates headers only. Plan the entire eviction before
            // deleting anything: a damaged body still occupies its slot, and
            // may make the reservation impossible even after rolling history.
            records.sort_by_key(|e| e.modified);
            let mut evict = Vec::new();
            for record in &records {
                if let Err(err) = self.checked(record) {
                    eprintln!("Keeping recovery record {:?}: {err}", record.name);
                    continue;
                }
                evict.push(record);
                used -= 1;
                total -= record.size;
                if used < count && total <= bytes {
                    break;
                }
            }
            require(used < count && total <= bytes, FULL)?;
            for record in evict {
                self.remove(record)?;
            }
        }
        Ok(replacing)
    }

    pub(super) fn archive(&self, path: &Path, kind: Kind, data: &[u8]) -> Result<()> {
        self.put(path, kind, &unique(), data, CheckedAssets::default())
            .map_err(|e| super::fsutil::storage_error("Cannot archive the original note", e))
    }

    fn put(
        &self,
        path: &Path,
        kind: Kind,
        slot: &str,
        data: &[u8],
        assets: CheckedAssets<'_>,
    ) -> Result<()> {
        let CheckedAssets { files, total } = assets;
        let header = Header {
            path: path.to_owned(),
            kind,
            len: data.len(),
            assets: files
                .iter()
                .map(|(s, b)| (s.to_string(), b.len()))
                .collect(),
        };
        let mut line = serde_json::to_vec(&header)?;
        line.push(b'\n');
        require(
            line.len() <= HEADER_LIMIT && data.len() <= MAX_NOTE,
            "Recovery record too large",
        )?;
        let mut hash = Sha256::new().chain_update(&line).chain_update(data);
        for (_, bytes) in files {
            hash.update(bytes);
        }
        let digest = hex(&hash.finalize());
        let name = filename(path, kind, slot);
        let mut temp = NamedTempFile::new_in(self.dir.location())?;
        writeln!(temp, "{digest}")?;
        temp.write_all(&line)?;
        temp.write_all(data)?;
        for (_, bytes) in files {
            temp.write_all(bytes)?;
        }
        temp.as_file().sync_all()?;
        // A staging failure (e.g. disk full) should not roll off old history.
        let replace = self.make_room(kind, &name, (65 + line.len() + data.len() + total) as u64)?;
        super::fsutil::check_stage(&mut temp)?;
        self.dir.check()?;
        let dest = self.dir.location().join(&name);
        if replace {
            temp.persist(dest).map_err(|e| e.error)?;
        } else {
            temp.persist_noclobber(dest).map_err(|e| e.error)?;
        }
        self.dir.sync()?;
        require(self.read(&name, true)?.0.digest == digest, CORRUPT)
    }
}

#[test]
fn quota_can_roll_history_but_never_evicts_drafts_or_trash() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    TEST_CONFIG.with(|p| p.replace(Some(root.join("config"))));
    let store = Store::open().unwrap();
    for kind in [Kind::Draft, Kind::Trash, Kind::History] {
        store
            .put(
                &root.join("n.md"),
                kind,
                &unique(),
                b"keep",
                CheckedAssets::default(),
            )
            .unwrap();
        // Simulate a reservation consuming the entire quota, without writing
        // gigabytes of test data. Only history may evict to accommodate it.
        let can_evict = kind == Kind::History;
        assert_eq!(
            store.make_room(kind, "another", kind.limits().1).is_ok(),
            can_evict
        );
        assert_eq!(
            store.entries(Some(kind)).unwrap().records.is_empty(),
            can_evict
        );
    }
    assert_eq!(store.entries(None).unwrap().records.len(), 2);
}

#[test]
fn damaged_header_does_not_hide_recovery_or_block_another_library_save() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    TEST_CONFIG.with(|p| p.replace(Some(root.join("config"))));
    let library = root.join("library");
    fs::create_dir(&library).unwrap();
    let note = library.join("笔记.md");
    fs::write(&note, b"old").unwrap();
    let base = Snapshot::from_bytes(&note, b"old".to_vec());
    let other = root.join("other.md");
    let bad = store_path()
        .unwrap()
        .join(filename(&other, Kind::History, &unique()));
    let damaged = format!("{}\n{{invalid json\n", "0".repeat(64));
    backup_draft(&note, &base, "draft", &[]).unwrap();
    fs::write(&bad, &damaged).unwrap();
    let drafts = recovery(&library).unwrap();
    assert_eq!(drafts.len(), 1);
    assert_eq!(drafts[0].note_bytes(), b"draft".len());
    super::save(&note, &base, "new").unwrap();
    let records = recovery(&library).unwrap();
    assert_eq!(records.len(), 2);
    let history = records.iter().find(|r| r.kind == Kind::History).unwrap();
    assert_eq!(history.note_bytes(), b"old".len());
    assert_eq!(
        fs::read(restore(&library, history).unwrap()).unwrap(),
        b"old"
    );
    assert_eq!(fs::read_to_string(bad).unwrap(), damaged);
}

#[test]
fn damaged_records_consume_quota_but_are_not_evicted_or_overwritten() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    TEST_CONFIG.with(|p| p.replace(Some(root.join("config"))));
    let store = Store::open().unwrap();
    let note = root.join("n.md");
    let slot = unique();
    let path = |kind| store.dir.location().join(filename(&note, kind, &slot));
    fs::write(path(Kind::Draft), b"broken").unwrap();
    assert!(store
        .put(&note, Kind::Draft, &slot, b"new", CheckedAssets::default())
        .is_err());
    assert_eq!(fs::read(path(Kind::Draft)).unwrap(), b"broken");

    fs::write(path(Kind::History), b"bad").unwrap();
    store.archive(&note, Kind::History, b"keep").unwrap();
    let scan = store.entries(Some(Kind::History)).unwrap();
    assert_eq!((scan.damaged_count, scan.damaged_bytes), (1, 3));
    let limit = Kind::History.limits().1;
    assert!(store.make_room(Kind::History, "new", limit - 2).is_err());
    store.checked(&scan.records[0]).unwrap();
    store.make_room(Kind::History, "new", limit - 3).unwrap();
    assert!(store.entries(None).unwrap().records.is_empty());
    assert_eq!(fs::read(path(Kind::History)).unwrap(), b"bad");
}

#[test]
fn history_rolls_past_a_bad_payload_without_deleting_it() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    TEST_CONFIG.with(|p| p.replace(Some(root.join("config"))));
    let store = Store::open().unwrap();
    let note = root.join("n.md");
    store.archive(&note, Kind::History, b"old").unwrap();
    let record = store.entries(None).unwrap().records.pop().unwrap();
    let path = store.dir.location().join(&record.name);
    let mut damaged = fs::read(&path).unwrap();
    *damaged.last_mut().unwrap() ^= 1;
    fs::write(&path, &damaged).unwrap();
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH)
        .unwrap();
    store.archive(&note, Kind::History, b"new").unwrap();
    let limit = Kind::History.limits().1;
    assert!(store.make_room(Kind::History, "next", limit).is_err());
    assert_eq!(store.entries(None).unwrap().records.len(), 2);
    store
        .make_room(Kind::History, "next", limit - record.size)
        .unwrap();
    assert_eq!(store.entries(None).unwrap().records.len(), 1);
    assert_eq!(fs::read(path).unwrap(), damaged);
}

/// Does not require the original note still to exist or match the snapshot.
/// Only this particular snapshot's slot is updated, never another tab's.
pub fn backup_draft(
    path: &Path,
    base: &Snapshot,
    text: &str,
    assets: &[(&str, &[u8])],
) -> Result<()> {
    let path = absolute(path)?;
    base.check_path(&path)?;
    let bytes = base.encode(text)?;
    let assets = CheckedAssets::new(assets)?;
    Store::open()?.put(&path, Kind::Draft, &base.slot, &bytes, assets)
}

pub fn has_draft(path: &Path) -> bool {
    let Ok(path) = absolute(path) else {
        return false;
    };
    // Discovery runs on ordinary opens. It must never create either a
    // metadata directory or a lock file, nor wait for an unrelated writer.
    let Ok(dir) = store_path().and_then(|p| Dir::open(&p)) else {
        return false;
    };
    let key = prefix(&path, Kind::Draft);
    fs::read_dir(dir.location()).is_ok_and(|mut entries| {
        entries.any(|entry| {
            entry.is_ok_and(|e| {
                e.file_name()
                    .to_str()
                    .is_some_and(|s| s.starts_with(&key) && s.ends_with(".gpmd"))
                    && e.file_type().is_ok_and(|t| t.is_file())
            })
        })
    })
}

/// Explicitly discard only this tab's live slot. After a save, pass the
/// previous base snapshot, not the one returned by `save`.
pub fn discard_draft(path: &Path, base: &Snapshot) -> Result<()> {
    let path = absolute(path)?;
    base.check_path(&path)?;
    if !store_path()?.try_exists()? {
        return Ok(());
    }
    let store = Store::open()?;
    let name = filename(&path, Kind::Draft, &base.slot);
    match store.read(&name, false) {
        Ok((record, _, _)) => discard(&store, &record),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn discard(store: &Store, record: &Record) -> Result<()> {
    require(record.kind == Kind::Draft, "Only drafts may be discarded")?;
    store.remove(record)
}

/// Explicit deletion of one selected draft, including from previous sessions.
pub fn discard_recovered_draft(record: &Record) -> Result<()> {
    discard(&Store::open()?, record)
}

pub fn recovery(root: &Path) -> Result<Vec<Record>> {
    let root = absolute(root)?;
    Dir::open(&root)?;
    if !store_path()?.try_exists()? {
        return Ok(Vec::new());
    }
    let mut records = Store::open()?.entries(None)?.records;
    records.retain(|e| e.path.starts_with(&root));
    records.sort_by_key(|e| std::cmp::Reverse(e.modified));
    Ok(records)
}

fn restore_assets(parent: &Path, header: &Header, body: &[u8]) -> Result<()> {
    if header.assets.is_empty() {
        return Ok(());
    }
    let location = parent.join("assets");
    match fs::symlink_metadata(&location) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            super::create_folder(parent, parent, "assets")?;
        }
        result => {
            result?;
        }
    }
    let dir = Dir::open(&location)?;
    let mut missing = Vec::new();
    for (key, data) in header.payloads(body) {
        let dest = parent.join(key);
        match open_file(&dir.child(&dest)?, false) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => missing.push((dest, data)),
            Err(err) => return Err(err),
            Ok((mut file, _)) => {
                // Reuse identical assets from a prior restore, never clobber
                // an unrelated file. Preflight the whole set before writing.
                super::verify_bytes(&mut file, data).map_err(|_| {
                    io::Error::other("A different file already exists at the recovery destination")
                })?;
            }
        }
    }
    for (dest, data) in missing {
        create_file(&dir, &dest, data)?;
    }
    Ok(())
}

/// Restore a copy, never consume the backup. Restore alongside the original
/// or in the selected root if its original directory no longer exists.
pub fn restore(root: &Path, record: &Record) -> Result<PathBuf> {
    let original = inside(root, &record.path)?;
    let (header, body) = Store::open()?.checked(record)?;
    let mut parent = dir_of(&original)?.to_owned();
    let dir = match Dir::open(&parent) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            parent = absolute(root)?;
            Dir::open(&parent)?
        }
        result => result?,
    };
    restore_assets(&parent, &header, &body)?;
    let stem = original
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| s.len() <= 200 && child_name(s).is_ok())
        .unwrap_or("Note");
    for i in 1..=10_000 {
        let suffix = if i == 1 {
            String::new()
        } else {
            format!(" {i}")
        };
        let dest = parent.join(format!("{stem} (recovered{suffix}).md"));
        match create_file(&dir, &dest, &body[..header.len]) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            result => {
                result?;
                return Ok(dest);
            }
        }
    }
    Err(io::Error::other("No free name for a recovered note"))
}
