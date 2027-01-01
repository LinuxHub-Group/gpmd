use super::*;
use tempfile::TempDir;

struct Library {
    _tmp: TempDir,
    root: PathBuf,
    config: PathBuf,
    note: PathBuf,
}

impl Library {
    fn new(data: &[u8]) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let root = base.join("book");
        let config = base.join("config");
        fs::create_dir(&root).unwrap();
        let note = root.join("笔记.Md");
        fs::write(&note, data).unwrap();
        recovery::TEST_CONFIG.with(|p| p.replace(Some(config.clone())));
        Self {
            _tmp: tmp,
            root,
            config,
            note,
        }
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot::from_bytes(&self.note, fs::read(&self.note).unwrap())
    }

    fn store(&self) -> PathBuf {
        self.config.join("recovery-v1")
    }

    fn record_file(&self) -> PathBuf {
        fs::read_dir(self.store())
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.extension().is_some_and(|e| e == "gpmd"))
            .unwrap()
    }
}

#[test]
fn copy_preflight_checks_the_parent_even_if_a_folder_replaces_the_note() {
    let lib = Library::new(b"note");
    let base = lib.snapshot();
    fs::remove_file(&lib.note).unwrap();
    fs::create_dir(&lib.note).unwrap();
    assert!(
        save_copy_with(&lib.note, &lib.note, "outside", &base, "draft", || {
            panic!("must not publish attachments outside the selected root")
        })
        .is_err()
    );
    assert!(!lib.root.join("outside.md").exists());
}

#[test]
fn conflict_copy_only_publishes_after_validating_the_destination_and_text() {
    let lib = Library::new(b"note");
    let base = lib.snapshot();
    let dest = lib.root.join("copy.md");
    let copy = |title: &str, text: &str, publish: fn() -> Result<()>| {
        save_copy_with(&lib.root, &lib.note, title, &base, text, publish)
    };
    let never = || panic!("unexpected attachment publication");
    assert!(copy("invalid", "draft\r", never).is_err());
    assert!(copy("copy", "draft", || Err(io::Error::other(
        "failed attachment"
    )))
    .is_err());
    assert!(!dest.exists());
    assert!(
        save_copy_with(&lib.root, &lib.note, "copy", &base, "draft", || {
            fs::write(&dest, b"late writer")
        })
        .is_err()
    );
    assert!(copy("copy", "draft", never).is_err());
    assert_eq!(fs::read(dest).unwrap(), b"late writer");
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("absent", lib.root.join("dangling.md")).unwrap();
        assert!(copy("dangling", "draft", never).is_err());
        assert!(!lib.root.join("absent").exists());
    }
}

#[test]
fn read_only_rescue_requires_an_exact_round_trip() {
    for (raw, allowed) in [
        (&b"\xef\xbb\xbfA\r\n"[..], true),
        (b"invalid\xff", false),
        (b"mixed\r\nline\n", false),
        (b"control\0", false),
    ] {
        let lib = Library::new(raw);
        let path = lib.root.join("lost.markdown");
        fs::rename(&lib.note, &path).unwrap();
        let base = read(&path).unwrap();
        assert!(base.read_only.is_some());
        fs::remove_file(&path).unwrap();
        assert!(save_copy(&lib.root, &path, "changed", &base, "other").is_err());
        let copy = save_copy(&lib.root, &path, "rescue", &base, &base.text);
        assert_eq!(copy.is_ok(), allowed);
        if let Ok(file) = copy {
            assert_eq!(fs::read(file).unwrap(), raw);
        }
    }
}

#[test]
fn conflict_copies_keep_the_draft_format_not_the_other_writers_format() {
    for (original, expected) in [
        (&b"\xef\xbb\xbfA\r\n"[..], &b"\xef\xbb\xbfA\r\nB\r\n"[..]),
        (b"A\r\n", b"A\r\nB\r\n"),
        (b"\xef\xbb\xbfA\n", b"\xef\xbb\xbfA\nB\n"),
        (b"A\n", b"A\nB\n"),
    ] {
        let lib = Library::new(original);
        let base = lib.snapshot();
        fs::write(&lib.note, b"external\n").unwrap();
        let copy = save_copy(&lib.root, &lib.note, "副本", &base, "A\nB\n").unwrap();
        assert!(save_copy(&lib.root, &lib.note, "副本", &base, "replace").is_err());
        assert!(save_copy(&lib.root, &copy, "other", &base, "wrong base").is_err());
        assert!(save_copy(&lib.config, &lib.note, "outside", &base, "text").is_err());
        assert!(save_copy(&lib.root, &lib.note, "../escape", &base, "text").is_err());
        assert_eq!(fs::read(copy).unwrap(), expected);
        assert_eq!(fs::read(&lib.note).unwrap(), b"external\n");
        fs::remove_file(&lib.note).unwrap();
        assert!(save_copy(&lib.root, &lib.note, "笔记.Md", &base, "restore").is_err());
        assert!(!lib.note.exists());
        let rescued = save_copy(&lib.root, &lib.note, "rescue", &base, "A\nB\n").unwrap();
        assert_eq!(fs::read(rescued).unwrap(), expected);
    }
}

#[test]
fn bounded_reads_use_the_open_handle_and_allow_read_only_preview() {
    let lib = Library::new(b"\xef\xbb\xbfline\r\n");
    let opened = read(&lib.note).unwrap();
    assert!(opened.same_version(&lib.snapshot()));
    assert_eq!(opened.text.as_ref(), "line\n");
    assert!(opened.read_only.is_none());
    let original = lib.note.metadata().unwrap().permissions();
    let mut permissions = original.clone();
    permissions.set_readonly(true);
    fs::set_permissions(&lib.note, permissions).unwrap();
    let preview = read(&lib.note).unwrap();
    assert!(preview.read_only.is_some());
    assert_eq!(preview.text, opened.text);
    fs::set_permissions(&lib.note, original).unwrap();
    let link = lib.root.join("other.md");
    fs::hard_link(&lib.note, &link).unwrap();
    let linked = read(&link).unwrap();
    assert!(linked.read_only.is_some());
    assert_eq!(linked.text, opened.text);
    assert!(read_preview_bytes(&link, MAX_NOTE).is_err());
    let preview = lib.root.join("a.markdown");
    fs::write(&preview, [0xff]).unwrap();
    let invalid = read(&preview).unwrap();
    assert!(invalid.lossy() && invalid.read_only.is_some());
    assert!(read(&lib.root).is_err());
    let oversized = lib.root.join("huge.md");
    File::create(&oversized)
        .unwrap()
        .set_len(MAX_NOTE as u64 + 1)
        .unwrap();
    assert!(read(&oversized).unwrap_err().to_string().contains("32 MiB"));
    assert!(!lib.config.exists());
}

#[test]
fn preview_bytes_preserve_binary_data_without_writes_or_recovery() {
    let lib = Library::new(b"note");
    let path = lib.root.join("图.bin");
    let bytes = b"\xef\xbb\xbf\x00\xff\r\n\x80";
    fs::write(&path, bytes).unwrap();
    let original = path.metadata().unwrap().permissions();
    let mut permissions = original.clone();
    permissions.set_readonly(true);
    fs::set_permissions(&path, permissions).unwrap();
    assert_eq!(read_preview_bytes(&path, bytes.len()).unwrap(), bytes);
    assert!(path.metadata().unwrap().permissions().readonly());
    fs::set_permissions(&path, original).unwrap();
    assert_eq!(fs::read(&path).unwrap(), bytes);
    assert!(read_preview_bytes(&lib.root, MAX_NOTE).is_err());
    assert!(read_preview_bytes(&lib.root.join("missing.bin"), MAX_NOTE).is_err());
    assert_eq!(fs::read_dir(&lib.root).unwrap().count(), 2);
    assert!(!lib.config.exists());
}

#[test]
fn preview_bytes_reject_oversize_instead_of_truncating() {
    let lib = Library::new(b"");
    let path = lib.root.join("data.bin");
    fs::write(&path, []).unwrap();
    assert!(read_preview_bytes(&path, 0).unwrap().is_empty());
    fs::write(&path, b"abc").unwrap();
    for limit in [0, 2] {
        assert_eq!(
            read_preview_bytes(&path, limit).unwrap_err().kind(),
            io::ErrorKind::FileTooLarge
        );
    }
    assert_eq!(read_preview_bytes(&path, usize::MAX).unwrap(), b"abc");
    File::create(&path)
        .unwrap()
        .set_len(MAX_NOTE as u64 + 1)
        .unwrap();
    assert_eq!(
        read_preview_bytes(&path, usize::MAX).unwrap_err().kind(),
        io::ErrorKind::FileTooLarge
    );
    assert!(!lib.config.exists());
}

#[cfg(target_os = "linux")]
#[test]
fn preview_bytes_enforce_limit_even_when_metadata_reports_zero() {
    // A nonempty proc file with st_size == 0 exercises the EOF probe without a race.
    let path = PathBuf::from(format!("/proc/{}/stat", std::process::id()));
    assert_eq!(path.metadata().unwrap().len(), 0);
    assert_eq!(
        read_preview_bytes(&path, 1).unwrap_err().kind(),
        io::ErrorKind::FileTooLarge
    );
}

#[cfg(unix)]
#[test]
fn preview_rejects_symlinks_fifos_and_swapped_identities() {
    use std::os::unix::fs::symlink;
    let lib = Library::new(b"note");
    let alias = lib.root.join("alias.md");
    symlink(&lib.note, &alias).unwrap();
    assert!(read(&alias).is_err());
    assert!(read_preview_bytes(&alias, MAX_NOTE).is_err());
    let folder = lib.root.with_file_name("linked");
    symlink(&lib.root, &folder).unwrap();
    let indirect = folder.join(lib.note.file_name().unwrap());
    assert!(read(&indirect).is_err());
    assert!(read_preview_bytes(&indirect, MAX_NOTE).is_err());
    let pipe = lib.root.join("pipe.md");
    assert!(std::process::Command::new("mkfifo")
        .arg(&pipe)
        .status()
        .unwrap()
        .success());
    assert!(read(&pipe).is_err());
    assert!(read_preview_bytes(&pipe, MAX_NOTE).is_err());
    let (opened, _) = fsutil::open_preview(&lib.note, Ok(())).unwrap();
    let before = opened.metadata().unwrap();
    fs::rename(&lib.note, lib.root.join("old.md")).unwrap();
    fs::write(&lib.note, b"note").unwrap();
    assert!(fsutil::check_read(&lib.note, &before, &opened.metadata().unwrap()).is_err());
}

#[test]
fn prevalidation_and_renamed_snapshot_preserve_identity_not_slot() {
    let lib = Library::new(b"old");
    let base = read(&lib.note).unwrap();
    assert_eq!(note_name("a.b").unwrap(), "a.b.md");
    assert_eq!(note_name("topic.MD").unwrap(), "topic.MD");
    assert!(note_name("../escape").is_err());
    assert!(note_name(&"a".repeat(253)).is_err());
    let path = rename_note(&lib.root, &lib.note, "topic", &base).unwrap();
    let renamed = base.renamed(&path);
    assert!(renamed.same_version(&read(&path).unwrap()));
    assert_ne!(renamed.slot, base.slot);
    assert!(save(&path, &base, "lost").is_err());
    assert!(base.renamed(&lib.root.join("bad.txt")).read_only.is_some());
    save(&path, &renamed, "new").unwrap();
    assert_eq!(fs::read(path).unwrap(), b"new");
}

#[test]
fn attachment_callback_requires_preflight_and_can_abort() {
    let lib = Library::new(b"old");
    let base = read(&lib.note).unwrap();
    assert!(save_with(&lib.note, &base, "\0", || panic!("invalid input")).is_err());
    let err = save_with(&lib.note, &base, "new", || {
        Err(io::Error::other("cannot publish"))
    })
    .unwrap_err();
    assert!(err.to_string().contains("cannot publish"));
    assert_eq!(fs::read(&lib.note).unwrap(), b"old");
    assert_eq!(fs::read_dir(&lib.root).unwrap().count(), 1);
    let mut calls = 0;
    save_with(&lib.note, &base, "old", || {
        calls += 1;
        Ok(())
    })
    .unwrap();
    save_with(&lib.note, &base, "new", || {
        calls += 1;
        Ok(())
    })
    .unwrap();
    assert_eq!(calls, 2);
    assert!(save_with(&lib.note, &base, "later", || panic!("stale base")).is_err());
}

#[cfg(unix)]
#[test]
fn attachments_cannot_bypass_the_final_check() {
    for draft in ["old", "new"] {
        let lib = Library::new(b"old");
        let base = read(&lib.note).unwrap();
        let result = save_with(&lib.note, &base, draft, || {
            fs::write(&lib.note, b"external")
        });
        assert!(result.is_err());
        assert_eq!(fs::read(&lib.note).unwrap(), b"external");
        assert_eq!(fs::read_dir(&lib.root).unwrap().count(), 1);
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
#[test]
fn late_replacements_survive_exchange_and_trash_without_rollback() {
    // Exercise the gap between the final successful check and syscall
    // deterministically, rather than racing a writer with a sleep.
    for trash in [false, true] {
        for (in_place, external) in [
            (false, &b"external"[..]),
            (false, b"saved"),
            #[cfg(unix)] // Windows denies writes for the guard's lifetime.
            (true, b"external"),
        ] {
            let lib = Library::new(b"saved");
            let base = read(&lib.note).unwrap();
            let note = LockedNote::open(&lib.note, &base).unwrap();
            let result = note.transaction(|note, work| {
                note.verify()?;
                if !in_place {
                    fs::rename(&lib.note, lib.root.join("former.md"))?;
                }
                fs::write(&lib.note, external)?;
                if trash {
                    note.move_to_trash(work)
                } else {
                    let tmp = staged(work, b"draft")?;
                    note.exchange(work, tmp, b"draft").map(drop)
                }
            });
            let err = result.unwrap_err().to_string();
            let preserved = fs::read_dir(&lib.root)
                .unwrap()
                .map(|e| e.unwrap().path())
                .find(|p| p.is_dir())
                .unwrap();
            assert!(err.contains(preserved.to_str().unwrap()));
            let moved = fs::read_dir(preserved)
                .unwrap()
                .next()
                .unwrap()
                .unwrap()
                .path();
            assert_eq!(fs::read(moved).unwrap(), external);
            if trash {
                assert!(!lib.note.exists());
            } else {
                assert_eq!(fs::read(&lib.note).unwrap(), b"draft");
            }
        }
    }
}

#[cfg(unix)]
#[test]
fn foreign_staged_content_is_neither_published_nor_cleaned_up() {
    for replace in [true, false] {
        let lib = Library::new(b"old");
        let base = read(&lib.note).unwrap();
        let mut stage = PathBuf::new();
        let err = save_with(&lib.note, &base, "draft", || {
            let work = fs::read_dir(&lib.root)?
                .map(|e| e.unwrap().path())
                .find(|p| p.is_dir())
                .unwrap();
            stage = fs::read_dir(work)?.next().unwrap()?.path();
            if replace {
                fs::remove_file(&stage)?;
            }
            fs::write(&stage, b"unrelated")
        })
        .unwrap_err();
        assert!(err.to_string().contains("mdview-recover-"));
        assert_eq!(fs::read(stage).unwrap(), b"unrelated");
        assert_eq!(fs::read(&lib.note).unwrap(), b"old");
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
#[test]
fn external_write_at_original_name_is_not_a_cleanup_target() {
    let lib = Library::new(b"saved");
    let base = read(&lib.note).unwrap();
    let note = LockedNote::open(&lib.note, &base).unwrap();
    note.transaction(|note, work| {
        let displaced = work.location().join("original.md");
        fsutil::rename_new(&note.source, &displaced)?;
        fs::write(&lib.note, b"concurrent new file")?;
        note.finish_move(work, &displaced)
    })
    .unwrap();
    assert_eq!(fs::read(&lib.note).unwrap(), b"concurrent new file");
}

#[test]
fn storage_errors_preserve_kind_and_suggest_a_local_copy() {
    let cause = io::Error::new(io::ErrorKind::Unsupported, "no atomic swap");
    let err = fsutil::storage_error("Cannot save", cause);
    assert_eq!(err.kind(), io::ErrorKind::Unsupported);
    assert!(err.to_string().contains("no atomic swap"));
    assert!(err.to_string().contains("local, non-synced folder"));
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn refused_exchange_never_falls_back_or_leaves_an_unchanged_stage() {
    for modified in [false, true] {
        let lib = Library::new(b"saved");
        let base = read(&lib.note).unwrap();
        let note = LockedNote::open(&lib.note, &base).unwrap();
        let former = lib.root.join("former.md");
        let mut stage = PathBuf::new();
        let err = note
            .transaction(|note, work| {
                let tmp = staged(work, b"draft")?;
                stage = tmp.path().canonicalize()?;
                note.verify()?;
                fs::rename(&lib.note, &former)?; // EXCHANGE must fail, not recreate.
                if modified {
                    fs::write(tmp.path(), b"foreign")?;
                }
                note.exchange(work, tmp, b"draft")
            })
            .unwrap_err();
        assert!(err.to_string().contains("Atomic note exchange failed"));
        assert!(!lib.note.exists());
        assert_eq!(fs::read(former).unwrap(), b"saved");
        if modified {
            assert!(err.to_string().contains("mdview-recover-"));
            assert_eq!(fs::read(stage).unwrap(), b"foreign");
        } else {
            assert_eq!(fs::read_dir(&lib.root).unwrap().count(), 1);
        }
    }
}

#[cfg(windows)]
mod windows {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;

    fn deny_delete(path: &Path) -> File {
        File::options().read(true).share_mode(3).open(path).unwrap()
    }

    #[test]
    fn guard_excludes_writers_but_allows_save_rename_and_trash() {
        let lib = Library::new(b"base");
        let base = read(&lib.note).unwrap();
        let saved = save_with(&lib.note, &base, "draft", || {
            assert!(File::options().write(true).open(&lib.note).is_err());
            assert!(LockedNote::open(&lib.note, &base).is_err());
            // A second read handle sharing deletion is compatible, but
            // cannot acquire a second exclusive byte-range lock.
            let reader = File::open(&lib.note)?;
            assert!(reader.try_lock().is_err());
            Ok(())
        })
        .unwrap();
        assert_ne!(base.identity, saved.identity);
        assert!(saved.same_version(&read(&lib.note).unwrap()));
        assert_eq!(fs::read_dir(&lib.root).unwrap().count(), 1);
        let moved = rename_note(&lib.root, &lib.note, "改名", &saved).unwrap();
        let renamed = saved.renamed(&moved);
        assert!(renamed.same_version(&read(&moved).unwrap()));
        trash_note(&lib.root, &moved, &renamed).unwrap();
        assert_eq!(fs::read_dir(&lib.root).unwrap().count(), 0);
        let records = recovery(&lib.root).unwrap();
        assert_eq!(records.len(), 2);
        for (kind, expected) in [(Kind::History, "base"), (Kind::Trash, "draft")] {
            let record = records.iter().find(|r| r.kind == kind).unwrap();
            let restored = restore(&lib.root, record).unwrap();
            assert_eq!(fs::read_to_string(restored).unwrap(), expected);
        }
    }

    #[test]
    fn external_deny_delete_blocks_all_mutations_before_publication() {
        let lib = Library::new(b"original");
        let base = read(&lib.note).unwrap();
        let blocker = deny_delete(&lib.note);
        let save_err =
            save_with(&lib.note, &base, "draft", || panic!("must not publish")).unwrap_err();
        let rename_err = rename_note(&lib.root, &lib.note, "taken", &base).unwrap_err();
        let trash_err = trash_note(&lib.root, &lib.note, &base).unwrap_err();
        for err in [save_err, rename_err, trash_err] {
            assert!(err.to_string().contains("close other editors"), "{err}");
        }
        assert!(!lib.config.exists());
        assert_eq!(fs::read_dir(&lib.root).unwrap().count(), 1);
        assert_eq!(fs::read(&lib.note).unwrap(), b"original");
        drop(blocker);
        save(&lib.note, &base, "draft").unwrap();
        assert_eq!(fs::read_dir(&lib.root).unwrap().count(), 1);
    }

    #[test]
    fn failed_replace_after_keep_removes_only_our_unchanged_stage() {
        // Bypass normal preflight to exercise the native API failure path.
        for modified in [false, true] {
            let lib = Library::new(b"original");
            let dir = Dir::open(&lib.root).unwrap();
            let blocker = deny_delete(&lib.note);
            let tmp = staged(&dir, b"draft").unwrap();
            let path = tmp.path().to_owned();
            if modified {
                fs::write(&path, b"foreign").unwrap();
            }
            let err = fsutil::replace(tmp, &lib.note, &blocker, b"draft").unwrap_err();
            assert!(err.to_string().contains("replacement failed"), "{err}");
            assert_eq!(fs::read(&lib.note).unwrap(), b"original");
            if modified {
                assert_eq!(fs::read(path).unwrap(), b"foreign");
            } else {
                assert!(!path.exists());
            }
        }
    }

    #[test]
    fn shared_delete_does_not_let_a_path_swap_bypass_final_verification() {
        for draft in ["old", "new"] {
            let lib = Library::new(b"old");
            let base = read(&lib.note).unwrap();
            let former = lib.root.join("former.md");
            let err = save_with(&lib.note, &base, draft, || {
                fs::rename(&lib.note, &former)?;
                fs::write(&lib.note, b"old")
            })
            .unwrap_err();
            assert!(err.to_string().contains(CONFLICT), "{err}");
            assert_eq!(fs::read(&lib.note).unwrap(), b"old");
            assert_eq!(fs::read(&former).unwrap(), b"old");
            assert_eq!(fs::read_dir(&lib.root).unwrap().count(), 2);
        }
    }

    #[test]
    fn ancestor_guards_pin_names_but_allow_normal_directory_access() {
        let lib = Library::new(b"note");
        let nested = create_folder(&lib.root, &lib.root, "nested").unwrap();
        let guard = Dir::open(&nested).unwrap();
        let moved = lib.root.with_file_name("moved");
        assert!(fs::rename(&lib.root, &moved).is_err());
        assert!(fs::rename(&nested, &moved).is_err());
        create_note(&lib.root, &nested, "child", "note").unwrap();
        drop(guard);
        fs::rename(&lib.root, &moved).unwrap();
    }
}

#[test]
fn save_preserves_bytes_style_and_permissions_and_restores_as_new() {
    let bytes = "\u{feff}# 初稿\r\n\r\n正文".as_bytes();
    let lib = Library::new(bytes);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&lib.note, fs::Permissions::from_mode(0o640)).unwrap();
    }
    let base = lib.snapshot();
    assert_eq!(&*base.text, "# 初稿\n\n正文");
    assert!(!base.lossy());
    assert_eq!(base.read_only, None);
    let saved = save(&lib.note, &base, "正文\nновый\n").unwrap();
    assert!(saved.same_version(&lib.snapshot()));
    assert!(!saved.same_version(&base));
    assert_eq!(
        fs::read(&lib.note).unwrap(),
        "\u{feff}正文\r\nновый\r\n".as_bytes()
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&lib.note).unwrap().permissions().mode() & 0o777,
            0o640
        );
    }
    save(&lib.note, &saved, &saved.text).unwrap();
    assert_eq!(fs::read_dir(&lib.root).unwrap().count(), 1);
    let records = recovery(&lib.root).unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].kind, Kind::History);
    let restored = restore(&lib.root, &records[0]).unwrap();
    let again = restore(&lib.root, &records[0]).unwrap();
    assert_ne!(restored, again);
    assert_eq!(fs::read(restored).unwrap(), bytes);
    assert!(saved.same_version(&lib.snapshot()));
    assert!(discard_recovered_draft(&records[0]).is_err());
}

#[test]
fn plain_lf_and_empty_notes_round_trip_without_a_bom_or_final_newline() {
    let lib = Library::new(b"");
    let saved = save(&lib.note, &lib.snapshot(), "one\ntwo").unwrap();
    assert_eq!(fs::read(&lib.note).unwrap(), b"one\ntwo");
    let record = recovery(&lib.root).unwrap().pop().unwrap();
    assert!(fs::read(restore(&lib.root, &record).unwrap())
        .unwrap()
        .is_empty());
    assert!(save(&lib.note, &saved, "").unwrap().text.is_empty());
}

#[cfg(unix)]
#[test]
fn revalidation_catches_changes_even_while_locked_and_staging() {
    let lib = Library::new(b"before");
    let base = lib.snapshot();
    let mut locked = LockedNote::open(&lib.note, &base).unwrap();
    // POSIX advisory locks do not prevent non-cooperating writers.
    fs::write(&lib.note, b"after!").unwrap();
    assert!(locked.verify().is_err());
    fs::write(&lib.note, b"before").unwrap();
    locked.verify().unwrap();
    fs::hard_link(&lib.note, lib.root.join("unrelated.txt")).unwrap();
    assert!(locked.verify().is_err());
    let mut temp = staged(&locked.dir, b"ours").unwrap();
    let sibling = temp.path().to_owned();
    fs::remove_file(&sibling).unwrap();
    fs::write(&sibling, b"not ours").unwrap();
    assert!(fsutil::check_stage(&mut temp).is_err());
    drop(temp);
    assert_eq!(fs::read(sibling).unwrap(), b"not ours");
}

#[test]
fn preview_never_confers_write_access() {
    let lib = Library::new(b"");
    for (name, data) in [
        ("x.txt", &b"ok"[..]),
        ("x.markdown", b"ok"),
        ("x.md", b"abc\ndef\r\n"),
        ("x.md", b"abc\rdef"),
        ("x.md", b"\xff"),
        ("x.md", b"a\0b"),
        ("x.md", b"a\x07b"),
    ] {
        let path = lib.root.join(name);
        fs::write(&path, data).unwrap();
        let snapshot = Snapshot::from_bytes(&path, data.to_vec());
        assert!(snapshot.read_only.is_some());
        assert_eq!(snapshot.lossy(), data == b"\xff");
        assert!(!snapshot.text.contains('\r'));
        assert!(save(&path, &snapshot, "changed").is_err());
        assert!(trash_note(&lib.root, &path, &snapshot).is_err());
        assert!(rename_note(&lib.root, &path, "other", &snapshot).is_err());
        assert_eq!(fs::read(&path).unwrap(), data);
    }
    let base = lib.snapshot();
    let mut mode = fs::metadata(&lib.note).unwrap().permissions();
    let original = mode.clone();
    mode.set_readonly(true);
    fs::set_permissions(&lib.note, mode).unwrap();
    assert!(lib.snapshot().read_only.is_some());
    assert!(save(&lib.note, &base, "changed").is_err());
    fs::set_permissions(&lib.note, original).unwrap();
    assert!(save(&lib.note, &base, "\0").is_err());
    assert!(save(&lib.note, &base, "\r").is_err());
    assert!(!lib.config.exists());
}

#[test]
fn same_size_same_mtime_external_edit_or_removal_keeps_draft() {
    let lib = Library::new(b"before");
    let base = lib.snapshot();
    let stamp = lib.note.metadata().unwrap().modified().unwrap();
    fs::write(&lib.note, b"after!").unwrap();
    File::options()
        .write(true)
        .open(&lib.note)
        .unwrap()
        .set_modified(stamp)
        .unwrap();
    assert!(!base.same_version(&lib.snapshot()));
    assert!(save(&lib.note, &base, "local").is_err());
    assert!(rename_note(&lib.root, &lib.note, "new", &base).is_err());
    assert!(trash_note(&lib.root, &lib.note, &base).is_err());
    assert_eq!(fs::read(&lib.note).unwrap(), b"after!");
    fs::remove_file(&lib.note).unwrap();
    assert!(save(&lib.note, &base, "local").is_err());
    backup_draft(&lib.note, &base, "local", &[]).unwrap();
    assert!(!lib.note.exists());
    assert!(has_draft(&lib.note));
    let restored = restore(&lib.root, &recovery(&lib.root).unwrap()[0]).unwrap();
    assert_eq!(fs::read(restored).unwrap(), b"local");
}

#[test]
fn changed_inode_wrong_snapshot_or_writer_lock_aborts() {
    let lib = Library::new(b"same");
    let base = lib.snapshot();
    let locked = File::options().write(true).open(&lib.note).unwrap();
    locked.lock().unwrap();
    assert!(save(&lib.note, &base, "edit").is_err());
    drop(locked);
    let alt = lib.root.join("elsewhere.md");
    fs::rename(&lib.note, &alt).unwrap();
    fs::write(&lib.note, b"same").unwrap();
    assert!(save(&alt, &base, "edit").is_err());
    assert!(trash_note(&lib.root, &lib.note, &base).is_err());
    assert!(save(&lib.note, &base, "edit").is_err());
}

#[test]
fn create_rename_and_trash_are_scoped_and_exclusive() {
    let lib = Library::new(b"existing");
    let sub = create_folder(&lib.root, &lib.root, "Notes").unwrap();
    let outside = lib.root.with_file_name("book-two");
    fs::create_dir(&outside).unwrap();
    for bad in [
        "",
        "..",
        "/absolute",
        "../file",
        "A\\B",
        "a/b",
        "a:b",
        "aux.md",
        "COM1.txt",
        "foo.",
        ".md",
        ".hidden",
        "x\n",
    ] {
        assert!(
            create_note(&lib.root, &lib.root, bad, "text").is_err(),
            "{bad}"
        );
        assert!(create_folder(&lib.root, &lib.root, bad).is_err());
    }
    assert!(create_note(&lib.root, &outside, "bad", "").is_err());
    // PathBuf::push/join normalizes `..` on verbatim Windows paths (as
    // returned by canonicalize). Preserve the actual input to the guard.
    let mut traversal = sub.as_os_str().to_owned();
    traversal.push(std::path::MAIN_SEPARATOR_STR);
    traversal.push("..");
    let traversal = PathBuf::from(traversal);
    assert_eq!(
        traversal.components().next_back(),
        Some(std::path::Component::ParentDir)
    );
    assert!(create_folder(&lib.root, &traversal, "bad").is_err());
    assert!(!lib.root.join("bad").exists());
    assert!(create_folder(&lib.root, &lib.root, "Notes").is_err());
    let path = create_note(&lib.root, &sub, "硬件 V1.2", "data").unwrap();
    assert_eq!(path, sub.join("硬件 V1.2.md"));
    assert!(create_note(&lib.root, &sub, "硬件 V1.2.md", "oops").is_err());
    let other = create_note(&lib.root, &sub, "x.MD", "other").unwrap();
    assert_eq!(other, sub.join("x.MD"));
    let snap = Snapshot::from_bytes(&path, b"data".to_vec());
    assert!(rename_note(&lib.root, &path, "x.MD", &snap).is_err());
    assert!(trash_note(&outside, &path, &snap).is_err());
    let dest = rename_note(&lib.root, &path, "new", &snap).unwrap();
    assert!(!path.exists());
    assert_eq!(fs::read(other).unwrap(), b"other");
    let snap = Snapshot::from_bytes(&dest, b"data".to_vec());
    trash_note(&lib.root, &dest, &snap).unwrap();
    assert!(!dest.exists());
    let records = recovery(&lib.root).unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].kind, Kind::Trash);
    assert_eq!(recovery(&sub).unwrap().len(), 1);
    assert!(recovery(&outside).unwrap().is_empty());
    assert!(restore(&outside, &records[0]).is_err());
    fs::write(&dest, b"new file").unwrap();
    let copy = restore(&sub, &records[0]).unwrap();
    assert_eq!(fs::read(copy).unwrap(), b"data");
    assert_eq!(fs::read(dest).unwrap(), b"new file");
}

#[test]
fn shutdown_draft_survives_either_order_of_manual_save_cleanup() {
    for first in [true, false] {
        let lib = Library::new(b"\xef\xbb\xbfbase\r\n");
        let base = lib.snapshot();
        let independent = base.independent_draft();
        assert!(independent.same_version(&base));
        assert_ne!(independent.slot, base.slot);
        backup_draft(&lib.note, &base, "saving\n", &[]).unwrap();
        let shutdown = || backup_draft(&lib.note, &independent, "latest\n", &[]).unwrap();
        if first {
            shutdown();
        }
        save(&lib.note, &base, "saving\n").unwrap();
        discard_draft(&lib.note, &base).unwrap();
        if !first {
            shutdown();
        }
        let records = recovery(&lib.root).unwrap();
        let mut drafts = records.iter().filter(|r| r.kind == Kind::Draft);
        let copy = restore(&lib.root, drafts.next().unwrap()).unwrap();
        assert!(drafts.next().is_none());
        assert_eq!(fs::read(copy).unwrap(), b"\xef\xbb\xbflatest\r\n");
        assert_eq!(fs::read(&lib.note).unwrap(), b"\xef\xbb\xbfsaving\r\n");
    }
}

#[test]
fn drafts_are_per_tab_and_discard_is_explicit() {
    let lib = Library::new(b"old");
    let base = lib.snapshot();
    let previous = lib.snapshot();
    assert!(base.same_version(&previous));
    assert!(!has_draft(&lib.note));
    assert!(recovery(&lib.root).unwrap().is_empty());
    assert!(!lib.config.exists());
    backup_draft(&lib.note, &previous, "prior session", &[]).unwrap();
    let prior = recovery(&lib.root).unwrap().pop().unwrap();
    backup_draft(&lib.note, &base, "new draft", &[]).unwrap();
    let stale = recovery(&lib.root)
        .unwrap()
        .into_iter()
        .find(|r| r != &prior)
        .unwrap();
    backup_draft(&lib.note, &base.clone(), "updated", &[]).unwrap();
    assert!(discard_recovered_draft(&stale).is_err());
    assert!(restore(&lib.root, &stale).is_err());
    assert_eq!(recovery(&lib.root).unwrap().len(), 2);
    let saved = save(&lib.note, &base, "updated").unwrap();
    discard_draft(&lib.note, &saved).unwrap();
    assert_eq!(recovery(&lib.root).unwrap().len(), 3);
    discard_draft(&lib.note, &base).unwrap();
    discard_draft(&lib.note, &base).unwrap();
    assert!(has_draft(&lib.note));
    assert_eq!(
        fs::read(restore(&lib.root, &prior).unwrap()).unwrap(),
        b"prior session"
    );
    discard_recovered_draft(&prior).unwrap();
    assert!(!has_draft(&lib.note));
}

const PDF: &[u8] = b"%PDF-1.7\n%\xff\xfe\x00\n1 0 obj\n<<>>\nendobj\n%%EOF\n";
const PDF_KEY: &str = "assets/pdf-0123456789abcdef0123456789abcdef.pdf";

#[test]
fn pdf_envelope_is_bounded_and_rejects_bad_versions_or_truncated_files() {
    for bytes in [PDF, b"%PDF-1.0\r%%EOF", b"%PDF-2.0\r\nbody\r\n%%EOF\r\n "] {
        validate_pdf(bytes).unwrap();
    }
    for bad in [
        &b""[..],
        b"not a PDF",
        b"prefix%PDF-1.7\n%%EOF",
        b"%PDF\n%%EOF",
        b"%PDF-1.x\n%%EOF",
        b"%PDF-1.70\n%%EOF",
        b"%PDF-1.8\n%%EOF",
        b"%PDF-2.1\n%%EOF",
        b"%PDF-3.0\n%%EOF",
        b"%PDF-1.7%%EOF",
        b"%PDF-1.7\ntruncated",
        b"%PDF-1.7\nnot-an-end%%EOF",
        b"%PDF-1.7\n%%EOF\nextra",
    ] {
        assert!(validate_pdf(bad).is_err(), "{bad:?}");
    }
    let mut padded = PDF.to_vec();
    padded.extend([b' '; 1024]);
    assert!(validate_pdf(&padded).is_err());
}

#[test]
fn pdf_backup_checks_paths_payloads_and_shared_limits_before_creating_storage() {
    let lib = Library::new(b"original");
    let base = lib.snapshot();
    let put = |files: &[(&str, &[u8])]| backup_draft(&lib.note, &base, "draft", files);
    for key in [
        "file.pdf",
        "assets/../file.pdf",
        "assets/dir/file.pdf",
        "assets/a\\b.pdf",
        "assets/AUX.pdf",
        "assets/.hidden.pdf",
        "assets/file.pdf.exe",
    ] {
        assert!(put(&[(key, PDF)]).is_err(), "{key}");
    }
    assert!(put(&[("assets/file.PDF", b"%PDF-1.7\ntruncated")]).is_err());
    assert!(put(&[("assets/file.pdf", PDF), ("assets/FILE.PDF", PDF)]).is_err());
    let names: Vec<_> = (0..MAX_ATTACHMENTS)
        .map(|n| format!("assets/{n}.png"))
        .collect();
    let mut mixed: Vec<_> = names
        .iter()
        .map(|name| (name.as_str(), &b"img"[..]))
        .collect();
    mixed.push((PDF_KEY, PDF));
    assert!(put(&mixed).is_err());
    let large = vec![0; MAX_ATTACHMENT_BYTES - PDF.len() + 1];
    assert!(put(&[("assets/a.png", &large), (PDF_KEY, PDF)]).is_err());
    assert!(!lib.config.exists());
    assert_eq!(fs::read_dir(&lib.root).unwrap().count(), 1);
    mixed.remove(0);
    put(&mixed).unwrap();
    assert!(recovery(&lib.root).unwrap()[0].has_pdf());
}

#[test]
fn mixed_pdf_draft_restores_as_a_copy_and_removed_links_drop_the_payload() {
    let lib = Library::new(b"original");
    let base = lib.snapshot();
    let text = format!("![Image](assets/one.png)\n[数据手册]({PDF_KEY})");
    let files = [("assets/one.png", &b"image"[..]), (PDF_KEY, PDF)];
    backup_draft(&lib.note, &base, &text, &files).unwrap();
    assert!(!lib.root.join("assets").exists());
    let record = recovery(&lib.root).unwrap().pop().unwrap();
    assert_eq!(record.kind, Kind::Draft);
    assert!(record.has_pdf());
    assert_eq!(record.note_bytes(), text.len());
    let copy = restore(&lib.root, &record).unwrap();
    assert_ne!(copy, lib.note);
    assert_eq!(fs::read_to_string(&copy).unwrap(), text);
    assert_eq!(fs::read(&lib.note).unwrap(), b"original");
    assert_eq!(fs::read(lib.root.join(PDF_KEY)).unwrap(), PDF);
    assert_ne!(restore(&lib.root, &record).unwrap(), copy);
    let image = lib.root.join("assets/one.png");
    assert_eq!(fs::read(&image).unwrap(), b"image");
    fs::remove_file(&image).unwrap();
    fs::write(lib.root.join(PDF_KEY), b"foreign").unwrap();
    assert!(restore(&lib.root, &record).is_err());
    assert!(!image.exists());
    assert_eq!(fs::read(lib.root.join(PDF_KEY)).unwrap(), b"foreign");
    assert!(has_draft(&lib.note));
    backup_draft(&lib.note, &base, "plain text: assets/file.pdf", &[]).unwrap();
    assert!(restore(&lib.root, &record).is_err());
    let updated = recovery(&lib.root).unwrap().pop().unwrap();
    assert!(!updated.has_pdf());
    discard_recovered_draft(&updated).unwrap();
    assert!(!has_draft(&lib.note));
}

#[test]
fn a_header_only_listing_cannot_hide_a_pdf_at_restore_time() {
    let lib = Library::new(b"original");
    backup_draft(&lib.note, &lib.snapshot(), "draft", &[(PDF_KEY, PDF)]).unwrap();
    let path = lib.record_file();
    let original = fs::read(&path).unwrap();
    // Leave the digest, size and timestamp unchanged but present an image
    // extension to the metadata-only listing used for restore authorization.
    let mut masked = original.clone();
    let ext = masked.windows(4).rposition(|w| w == b".pdf").unwrap();
    masked[ext..ext + 4].copy_from_slice(b".png");
    fs::write(&path, masked).unwrap();
    let listed = recovery(&lib.root).unwrap().pop().unwrap();
    assert!(!listed.has_pdf());
    fs::write(&path, original).unwrap();
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(listed.modified)
        .unwrap();
    assert!(restore(&lib.root, &listed).is_err());
    assert!(!lib.root.join("assets").exists());
    assert!(recovery(&lib.root).unwrap()[0].has_pdf());
}

#[test]
fn invalid_pdf_with_recomputed_checksum_lists_but_never_creates_assets() {
    let lib = Library::new(b"original");
    let base = lib.snapshot();
    let files = [("assets/a.png", &b"image"[..]), ("assets/book.PDF", PDF)];
    backup_draft(&lib.note, &base, "[Book](assets/book.PDF)", &files).unwrap();
    let path = lib.record_file();
    let mut bytes = fs::read(&path).unwrap();
    let start = bytes.len() - PDF.len();
    bytes[start] = b'!';
    let digest = Sha256::digest(&bytes[65..]);
    for (pair, byte) in bytes[..64]
        .as_chunks_mut::<2>()
        .0
        .iter_mut()
        .zip(digest.iter())
    {
        pair.copy_from_slice(format!("{byte:02x}").as_bytes());
    }
    fs::write(&path, &bytes).unwrap();
    // Relist after tampering so the identity and checksum checks both pass.
    let record = recovery(&lib.root).unwrap().pop().unwrap();
    assert!(record.has_pdf());
    let err = restore(&lib.root, &record).unwrap_err();
    assert!(err.to_string().contains("PDF"), "{err}");
    assert_eq!(fs::read_dir(&lib.root).unwrap().count(), 1);
    assert_eq!(fs::read(&lib.note).unwrap(), b"original");
    assert_eq!(fs::read(&path).unwrap(), bytes);
}

#[test]
fn staged_images_restore_without_clobbering_or_writing_on_backup() {
    let lib = Library::new(b"\xef\xbb\xbf# hi\r\n");
    let base = lib.snapshot();
    let text = "![图](assets/one.png)\n![](assets/two.webp)";
    let images: [(&str, &[u8]); 2] = [("assets/one.png", b"\x89PNG"), ("assets/two.webp", b"data")];
    backup_draft(&lib.note, &base, text, &images).unwrap();
    for bad in [
        "one.png",
        "assets/../bad.png",
        "assets/x\\y.png",
        "assets/x.md",
        "assets/s/x.jpg",
        "assets/CON.png",
    ] {
        assert!(backup_draft(&lib.note, &base, "lost", &[(bad, b"bad")]).is_err());
    }
    assert!(backup_draft(
        &lib.note,
        &base,
        "lost",
        &[("assets/x.jpg", &vec![1; 16 * 1024 * 1024 + 1])]
    )
    .is_err());
    let keys: Vec<_> = (0..33).map(|i| format!("assets/{i}.gif")).collect();
    let many: Vec<_> = keys.iter().map(|k| (k.as_str(), &b"img"[..])).collect();
    assert!(backup_draft(&lib.note, &base, "lost", &many).is_err());
    assert_eq!(fs::read_dir(&lib.root).unwrap().count(), 1);
    let record = recovery(&lib.root).unwrap().pop().unwrap();
    let copy = restore(&lib.root, &record).unwrap();
    assert_eq!(
        fs::read_to_string(copy).unwrap(),
        format!("\u{feff}{}", text.replace('\n', "\r\n"))
    );
    for (key, body) in images {
        assert_eq!(fs::read(lib.root.join(key)).unwrap(), body);
    }
    restore(&lib.root, &record).unwrap();
    let first = lib.root.join("assets/one.png");
    fs::write(&first, b"unrelated image").unwrap();
    assert!(restore(&lib.root, &record).is_err());
    assert_eq!(fs::read(&first).unwrap(), b"unrelated image");
    assert!(has_draft(&lib.note));
}

#[cfg(unix)]
#[test]
fn recovery_does_not_follow_config_or_image_symlinks() {
    use std::os::unix::fs::symlink;
    let lib = Library::new(b"note");
    let base = lib.snapshot();
    symlink(&lib.root, &lib.config).unwrap();
    assert!(backup_draft(&lib.note, &base, "draft", &[]).is_err());
    assert!(!lib.root.join("recovery-v1").exists());
    fs::remove_file(&lib.config).unwrap();
    backup_draft(
        &lib.note,
        &base,
        "![](assets/one.png) ![](assets/two.png)",
        &[("assets/one.png", b"first"), ("assets/two.png", b"note")],
    )
    .unwrap();
    let record = recovery(&lib.root).unwrap().pop().unwrap();
    let folder = create_folder(&lib.root, &lib.root, "assets").unwrap();
    symlink(&lib.note, folder.join("two.png")).unwrap();
    assert!(restore(&lib.root, &record).is_err());
    assert!(!folder.join("one.png").exists());
    assert_eq!(fs::read(&lib.note).unwrap(), b"note");
    assert!(has_draft(&lib.note));
}

#[test]
fn missing_history_store_or_corrupt_payload_fails_closed() {
    let lib = Library::new(b"old");
    let base = lib.snapshot();
    fs::write(&lib.config, b"not a folder").unwrap();
    assert!(save_with(&lib.note, &base, "new", || panic!("no history")).is_err());
    assert!(trash_note(&lib.root, &lib.note, &base).is_err());
    assert_eq!(fs::read(&lib.note).unwrap(), b"old");
    assert_eq!(fs::read_dir(&lib.root).unwrap().count(), 1);
    fs::remove_file(&lib.config).unwrap();
    backup_draft(&lib.note, &base, "draft", &[]).unwrap();
    let record = recovery(&lib.root).unwrap().pop().unwrap();
    let path = lib.record_file();
    let mut damaged = fs::read(&path).unwrap();
    *damaged.last_mut().unwrap() ^= 1;
    fs::write(&path, damaged).unwrap();
    assert!(restore(&lib.root, &record).is_err());
    assert!(discard_recovered_draft(&record).is_err());
    assert!(path.exists());
}

#[cfg(unix)]
#[test]
fn links_and_swapped_parents_never_redirect_operations() {
    use std::os::unix::fs::symlink;
    let lib = Library::new(b"safe");
    let base = lib.snapshot();
    let outside = lib.root.with_file_name("outside");
    fs::create_dir(&outside).unwrap();
    let target = outside.join("target.md");
    fs::hard_link(&lib.note, &target).unwrap();
    assert!(lib.snapshot().read_only.is_some());
    assert!(save(&lib.note, &base, "bad").is_err());
    assert!(trash_note(&lib.root, &lib.note, &base).is_err());
    fs::remove_file(&lib.note).unwrap();
    symlink(&target, &lib.note).unwrap();
    assert!(lib.snapshot().read_only.is_some());
    assert!(save(&lib.note, &base, "bad").is_err());
    assert!(trash_note(&lib.root, &lib.note, &base).is_err());
    let alias = lib.root.join("alias");
    symlink(&outside, &alias).unwrap();
    assert!(create_folder(&lib.root, &alias, "escaped").is_err());
    assert!(create_note(&alias, &alias, "escaped", "").is_err());
    assert!(
        Snapshot::from_bytes(&alias.join("target.md"), b"safe".to_vec())
            .read_only
            .is_some()
    );
    assert_eq!(fs::read(&target).unwrap(), b"safe");
    let inner = create_folder(&lib.root, &lib.root, "inner").unwrap();
    let note = create_note(&lib.root, &inner, "n", "body").unwrap();
    let snap = Snapshot::from_bytes(&note, b"body".to_vec());
    backup_draft(&note, &snap, "draft", &[("assets/x.gif", b"img")]).unwrap();
    let record = recovery(&lib.root).unwrap().pop().unwrap();
    symlink(&outside, inner.join("assets")).unwrap();
    assert!(restore(&lib.root, &record).is_err());
    fs::rename(&inner, lib.root.join("old")).unwrap();
    symlink(&outside, &inner).unwrap();
    assert!(save(&note, &snap, "bad").is_err());
    assert!(restore(&lib.root, &record).is_err());
    assert_eq!(fs::read_dir(outside).unwrap().count(), 1);
}
