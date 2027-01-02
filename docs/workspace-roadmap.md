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
- [x] **Windows file locking and atomic replacement on local storage**
  - After checking write access, `open_note` acquires a read/delete guard and revalidates identity. It denies writers without blocking `ReplaceFileW` or `MoveFileExW`. Ancestor handles request traverse access and deny delete sharing. Windows CI exercises save, rename, Trash, conflicting writers, deny-delete handles, ancestor moves and failed replacement cleanup.
- [ ] **Windows field verification**: repeat these operations under normal user permissions with sync clients and antivirus scanners. See [workspace field checks](platform-notes.md#workspace-field-checks).
- [x] **Architecture-specific Unix open flags**: `src/file_flags.rs` uses target `libc` constants for vault, catalog, attachments and shelf. Linux ARM64 and x86-64 CI exercise symlink and directory rejection. Darwin note opens use `O_NOFOLLOW_ANY` without `O_NOFOLLOW`.

### P1 — Native UX, IME, Storage Ergonomics & Polish

- [x] **Input safeguards**: UTF-16 composition, pre-paint caret geometry, grapheme handling and explicit Windows UI/monospace CJK fallbacks. Linux headless tests cover wrapped and scrolled candidate bounds.
- [ ] **Native CJK IME verification on Windows & macOS** (`src/note_input.rs`, `src/note_input/viewport.rs`)
  - Test real Chinese/Japanese/Korean IME candidate window positioning (`bounds_for_range`), composition underline styling, `Esc` cancel vs `Enter` commit, and Backspace during active composition.
  - Verify CJK font fallback in `NoteInput` on Windows (avoid relying on `".SystemUIFont"` alone where DirectWrite falls back poorly; see `docs/platform-notes.md`).
- [x] **Clipboard routing and staging**: test empty text, mixed entries, supported image formats and size limits. Linux X11 smoke checks covered PNG paste and file drop, preview before save and byte-identical publication.
- [ ] **Native clipboard image paste across all three OSes** (`src/paste.rs`, `src/note_input.rs`)
  - Verify screenshot paste (Snipping Tool / Win+Shift+S on Windows, Cmd+Ctrl+Shift+4 on macOS, wl-copy/xclip on Linux) and drag-and-drop image staging/publication.
- [x] **Storage safeguards**: report actionable storage errors, clean up verified untouched staging files and preserve ambiguous outcomes for recovery. No destructive fallback.
- [ ] **Sync-folder field verification** (`src/vault/`)
  - Evaluate whether the strict syscall-level replacement policy in `src/vault/fsutil.rs` causes false-positive save rejections on common user environments (OneDrive, iCloud Drive, Dropbox, WSL/SMB/FUSE mounts, Windows symlinks/junctions).
  - Ensure any fallback or refusal reports a clear, actionable message without leaving orphaned `mdview-recover-*` directories on routine saves.
- [x] **Reading continuity**: keep the visible source line or block across views, linked Split scrolling, tab switches, history and session restore. Copy across virtual blocks without keeping all views alive.
- [x] **Local file previews**: text, code, raster images and simple self-contained SVG files open in read-only tabs. PDFs remain external.
- [x] **Standalone reading**: omit the 33 px document bar for one clean standalone preview with no navigation history. Keep the filename, Split and external editor in the title bar. Safety notices remain independent.
- [x] **Cross-note search**: Text mode defaults to Match case. Turning off **Aa** uses streaming Unicode lowercase matching with a bounded pattern, original source lines, cancellation and no persistent index.

### P2 — Architecture Preparation for Phase 2 (Cargo Workspace)

Keep incremental changes on `exp/workspace` friendly to a future Cargo Workspace split:

- [x] **Reduce window coupling**: `Workspace` derives compact reader state. Renderers emit typed `RenderAction`s; the host owns navigation, UI effects and task dispatch.
- [x] **Prepare crate boundaries**: catalog and vault remain GPUI-free. Shared search highlighting uses a reveal callback. The renderer, diagrams, inline math, selectable text and scrollbars do not name `MdViewApp`.
- [x] **Isolate storage**: the binary selects a process-wide `StorageProfile` before opening windows or starting workers. Settings, shelf and recovery default to `mdview-workspace`; `--legacy-profile` explicitly reads and writes `mdview`. No automatic migration or second binary.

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
