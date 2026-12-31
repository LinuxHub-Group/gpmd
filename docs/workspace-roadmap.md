# Experimental Workspace Roadmap & Dual-Edition Plan

> **Branch:** `exp/workspace` (branched from PR #7 on top of `main` v0.5.0)
> **Audience:** Maintainers, contributors, and AI agents iterating on the local-first Markdown knowledge workspace.

## 1. Product Positioning & Dual-Edition Strategy

We want to explore the local-first Markdown knowledge workspace **without compromising `mdview`'s core identity** as an ultra-lightweight, zero-write, read-only Markdown viewer.

- **`main` (`mdview`)**: stays strictly read-only, minimal dependencies, smallest binary footprint, instant startup, zero disk-write risk.
- **`exp/workspace` (Full-Featured Workspace — final name TBD)**: builds on the same high-performance Rust + GPUI rendering core to validate reading-first multi-tab navigation, cross-note discovery, lightweight inline editing, and local recovery.

### Two-Phase Graduation Plan

**Do not maintain two long-lived diverging git branches permanently** (cherry-picking rendering fixes across `src/app.rs` and `src/folder/` does not scale). Instead, follow a two-phase plan:

1. **Phase 1 — Validation & Stabilization on `exp/workspace` (Current)**
   - Fix cross-platform correctness issues (especially Windows & macOS) and add multi-OS CI coverage.
   - Dogfood daily on real personal notes across Linux, Windows, and macOS (CJK IME, clipboard images, OneDrive/Git repos, large folders).
   - Confirm whether the workspace experience justifies maintaining a second full-featured edition alongside `mdview`.

2. **Phase 2 — Graduation (Choose One Path After Phase 1)**
   - **Path A — Single-Branch Cargo Workspace (Dual Editions, Preferred if Phase 1 succeeds)**:
     Refactor the repository into a single `main` branch Cargo Workspace producing two independent binaries sharing 100% of the rendering engine:
     ```text
     gpmd/
     ├── crates/
     │   ├── gpmd-core/   # Pure Rust: markdown, highlight, theme, config, keybindings, editor, catalog
     │   └── gpmd-ui/     # Shared GPUI core: render, diagram (RaTeX/Mermaid), inline_math,
     │                    # selectable_text, scrollbar, icons, search, settings, watch
     └── apps/
         ├── mdview/      # Lightweight read-only viewer (no vault/editor/serde_json/sha2/jpeg-webp deps)
         └── <pro-name>/  # Full-featured local knowledge workspace (vault, note_input, paste, workspace;
                          # own binary name & isolated config/recovery directory)
     ```
   - **Path B — Cherry-Pick Read-Only Enhancements**:
     If embedded editing proves too costly to maintain across platforms, keep `exp/workspace` archived as an exploration and selectively port the zero-write reading improvements (`src/catalog.rs` cross-note search/tags/backlinks, multi-tab + Back/Forward navigation, Shelf/Recent, frontmatter & source-line navigation) into `main`.

---

## 2. Priority Optimization & Verification Backlog

### P0 — Cross-Platform Correctness & CI (Must Fix Before Dogfooding)

- [x] **Expand CI matrix to Windows & macOS** (`.github/workflows/ci.yml`)
  - Pushes and PRs targeting `exp/workspace` run locked tests and strict Clippy independently on Linux x86-64/ARM64, Windows and macOS. This checks native code paths, not interactive desktop or cloud sync behavior.
- [ ] **Audit and fix Windows file-locking / atomic replacement in `src/vault.rs` & `src/vault/fsutil.rs`**
  - `LockedNote::open` (`src/vault.rs:286`) keeps the target file open with `read+write` and an exclusive `file.try_lock()` while `LockedNote::exchange` (`src/vault.rs:396`) calls Windows `ReplaceFileW` (`src/vault/fsutil.rs:622`), and `rename_note` (`src/vault.rs:498`) / `move_to_trash` (`src/vault.rs:390`) call `MoveFileExW` (`src/vault/fsutil.rs:601`).
  - On Windows, `ReplaceFileW` / `MoveFileExW` can fail with `ERROR_SHARING_VIOLATION` / `ERROR_UNABLE_TO_REMOVE_REPLACED` when the target still has an open write handle or lock. Verify with native Windows tests (`cargo test`) covering save, rename, trash, and external-conflict flows.
  - Also verify `Dir::open` (`src/vault/fsutil.rs:146`) opening every ancestor directory with `share_mode(3)` (denying `FILE_SHARE_DELETE`) on Windows under normal user permissions, synced folders (OneDrive / Dropbox), and antivirus scanners.
- [ ] **Fix Linux `aarch64`/`arm` open(2) flag constants & deduplicate helpers**
  - `src/vault/fsutil.rs` correctly handles Linux `arm`/`aarch64`/`powerpc` `O_DIRECTORY` and `O_NOFOLLOW` differences (`LEGACY_FLAGS`), but `src/paste/storage.rs` (`:41`, `:84`) and `src/workspace/shelf.rs` (`:178`, `:206`) hardcode x86_64 octal constants (`0o400000`, `0o200000`), which have different meanings on Linux ARM64.
  - Extract a single shared platform-safe open-flag helper or reuse `src/vault/fsutil.rs` constants across `vault`, `paste`, and `shelf`.

### P1 — Native UX, IME, Storage Ergonomics & Polish

- [ ] **Native CJK IME verification on Windows & macOS** (`src/note_input.rs`, `src/note_input/viewport.rs`)
  - Test real Chinese/Japanese/Korean IME candidate window positioning (`bounds_for_range`), composition underline styling, `Esc` cancel vs `Enter` commit, and Backspace during active composition.
  - Verify CJK font fallback in `NoteInput` on Windows (avoid relying on `".SystemUIFont"` alone where DirectWrite falls back poorly; see `docs/platform-notes.md`).
- [ ] **Native clipboard image paste across all three OSes** (`src/paste.rs`, `src/note_input.rs`)
  - Verify screenshot paste (Snipping Tool / Win+Shift+S on Windows, Cmd+Ctrl+Shift+4 on macOS, wl-copy/xclip on Linux) and drag-and-drop image staging/publication.
- [ ] **Pragmatic storage & sync-folder resilience** (`src/vault/`)
  - Evaluate whether the strict syscall-level replacement policy in `src/vault/fsutil.rs` causes false-positive save rejections on common user environments (OneDrive, iCloud Drive, Dropbox, WSL/SMB/FUSE mounts, Windows symlinks/junctions).
  - Ensure any fallback or refusal reports a clear, actionable message without leaving orphaned `mdview-recover-*` directories on routine saves.
- [ ] **Keep single-file reading distraction-free** (`src/workspace/chrome.rs`, `src/app.rs`)
  - Audit the standalone single-file launch path (`mdview README.md`) so it feels nearly as light as v0.5.0 (e.g., evaluate whether a single-tab bar can stay subtle/compact, keep external-editor handoff discoverable, and ensure all new UI strictly uses monochrome SVG icons per `AGENT.md`).
- [ ] **Cross-note search ergonomics** (`src/catalog.rs`, `src/folder/`)
  - Consider optional case-insensitive toggle for full-text library search (currently strictly case-sensitive literal) while keeping zero-index speed and strict memory/result bounds.

### P2 — Architecture Preparation for Phase 2 (Cargo Workspace)

Keep incremental changes on `exp/workspace` friendly to a future Cargo Workspace split:

- [ ] **Avoid growing `MdViewApp` coupling** (`src/app.rs`, `src/workspace/`)
  - Prefer passing explicit state/handles into `workspace`, `folder`, and `render` helpers instead of adding more direct private-field dependencies on `MdViewApp`.
- [ ] **Prepare clean crate boundaries**
  - Keep `src/catalog.rs` and `src/vault/` strictly free of GPUI dependencies (already in `src/lib.rs`).
  - Gradually decouple `src/render.rs`, `src/diagram.rs`, `src/inline_math.rs`, `src/selectable_text.rs`, and `src/scrollbar.rs` from app-specific structs so they can move cleanly into `crates/gpmd-ui`.
- [ ] **Isolate storage/config namespace before shipping a second binary**
  - Parameterize the app config/data directory name (currently hardcoded to `mdview` for `config.toml`, `shelf-v1.json`, and `recovery-v1/`) so the future full-featured edition will not collide with `mdview` settings or recovery files.

---

## 3. Guidelines for Contributors & AI Agents on `exp/workspace`

1. **Target `exp/workspace`, not `main`**: open follow-up PRs or push experimental iterations against `exp/workspace` until Phase 2 graduation.
2. **Small, focused commits**: separate Windows/macOS fixes, CI updates, IME/UI polish, and architectural refactors into distinct commits or small PRs so each change can be reviewed and tested independently.
3. **Honor `AGENT.md` invariants**:
   - Strict 0% idle CPU/GPU (no background polling loops or idle timers).
   - Strictly bounded caches and memory budgets.
   - Monochrome embedded SVG icons only (no Unicode UI glyphs).
   - Verify UI changes visually in both Light and Dark themes with real multilingual CJK/Markdown/LaTeX/Mermaid documents.
4. **Update checkboxes here and in `README.md`** as items are verified on target platforms.
