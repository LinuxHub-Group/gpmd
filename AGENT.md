# AGENT.md

Engineering guidelines and invariants for AI agents and contributors working on `mdview`.

## Documentation Sync Rule (Mandatory)

Whenever code, features, UI chrome, configuration keys, or keyboard shortcuts change, update **all four** documentation sources before completing the task:

1. `README.md` — features, usage, shortcuts table, and roadmap.
2. `CHANGELOG.md` — `## [Unreleased]` in [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) format (do not alter released sections).
3. `WELCOME_MARKDOWN` in `src/app.rs` — built-in showcase document and shortcuts summary.
4. `src/about.rs` — `Help → Keyboard Shortcuts` modal and `About mdview` metadata.

## Architecture Map

Locate modules here first; for large files (`app.rs`, `settings.rs`, `markdown.rs`, `render.rs`), prefer `rg -n` plus line-range reads instead of loading entire files.

- **Core library (`src/lib.rs`, no GPUI dependency)**:
  - `src/markdown.rs` — GFM parser producing flat, virtualizable `Document` / `Block` / `TextSpan` (inline images degrade to links).
  - `src/catalog.rs` — cancellable library scans for names, literal or Unicode lowercase text, tags and backlinks.
  - `src/file_flags.rs` — Unix target ABI flags shared by the vault, catalog, shelf and attachments.
  - `src/vault.rs`, `src/vault/` — worker-only bounded reads, versioned `.md` saves, filesystem guards and recovery records.
  - `src/highlight.rs` — zero-dependency syntax tokenizer for code blocks.
  - `src/theme.rs` — Light/Dark GitHub + Zed chrome pure RGB palettes.
  - `src/config.rs` — atomic `config.toml` persistence and process-wide `StorageProfile` for preferences, shelf and recovery. Select before app startup; never implicitly merge profiles.
  - `src/keybindings.rs` — shortcut definitions, OS defaults, validation, and conflict detection.
  - `src/editor.rs` — lazy `OnceLock` external editor detection and non-blocking launch.
- **GPUI desktop app**:
  - `src/main.rs` — CLI args, window creation, app lifecycle hooks, and OS file-open dispatch.
  - `src/app.rs` — `MdViewApp`, titlebar & menus, Files sidebar and heading picker, status bar, async file loader, `WELCOME_MARKDOWN`.
  - `src/folder.rs`, `src/folder/` — lazy tree, recursive watch, library search and file menus.
  - `src/workspace/` — tabs, shelf, navigation, toolbars, dialogs, preview updates, guarded file operations and draft lifecycle. Never auto-evict a dirty tab. Only explicit saves can publish edits, and must target the selected note's own path and draft gate.
  - `src/workspace/session.rs` — bounded per-profile last-window metadata, no note contents. Explicit launches win; only load the active tab. Deferred tabs have no base snapshot until activation.
  - `src/note_input.rs`, `src/note_input/` — native source and prompt input, UTF-16 IME, edit buffer and virtual viewport.
  - `src/preview/` — guarded worker-only text and raster decoding, native still-image canvas. Non-Markdown tabs never have a note snapshot or editor; retain preview content only while active.
  - `src/paste.rs`, `src/paste/` — text, TSV, bounded image staging and publication.
  - `src/search.rs` — background streaming KMP in-document search, `EntityInputHandler` IME input, and host-side reveal handling.
  - `src/search_highlights.rs` — shared hit ranges, highlight painting and reveal callback. Keep rendering independent of `MdViewApp`; `RenderAction` effects are dispatched in `src/app.rs`.
  - `src/watch.rs` — native parent-directory `notify` watcher with coalesced live reload.
  - `src/render.rs` — virtualized block renderers, bounded caches (`HighlightCache`, `InlineRenderCache`, `ImagePathCache`), and `resolve_local_image_path`.
  - `src/diagram.rs` — lazy `RaTeX` math and `mermaid-rs-renderer` SVG rasterizer + `RichRenderCache`.
  - `src/inline_math.rs` — baseline-aligned inline `$...$` LaTeX flow renderer.
  - `src/selectable_text.rs` — drag/word/triple-click selection and link hit-testing element.
  - `src/scrollbar.rs` — `ListScrollbar`, `VerticalScrollbar`, `HorizontalScrollbar`.
  - `src/settings.rs` — 4-tab Settings modal (`Appearance`, `Typography`, `General`, `Shortcuts`).
  - `src/about.rs` — `About mdview` and `Keyboard Shortcuts` modals.
  - `src/icons.rs` — embedded monochrome SVG `AssetSource` (`assets/icons/`).
- **Packaging & CI**: `packaging/{macos,windows,linux}/`, `.github/workflows/{ci,release}.yml`.
- **Platform & GPUI known pitfalls**: see `docs/platform-notes.md` (read only when working on OS integration, window chrome, packaging, or remote media).
- **Experimental workspace roadmap (`exp/workspace`)**: see `docs/workspace-roadmap.md` for the dual-edition Cargo Workspace plan, P0/P1/P2 optimization priorities, and branch conventions.

## Performance & Architecture Invariants

- **Strict 0% idle CPU/GPU**: rendering is strictly event-driven. Never introduce background polling loops, idle timers, or continuous animations.
- **Virtualized rendering & compact types**:
  - Render documents with GPUI `ListState` / `list()` (splitting large GFM tables into 32-row chunks) and long lists (e.g. font pickers) with `uniform_list`.
  - Keep `Block` and `TextSpan` compact (`<= 48` bytes each, enforced by unit tests in `src/markdown.rs`).
- **Strictly bounded LRU caches (entry + memory caps)**:
  - `HighlightCache` (`src/render.rs`): `128` entries / `2 MB` max.
  - `InlineRenderCache` (`src/render.rs`): `512` entries max.
  - `ImagePathCache` (`src/render.rs`): `512` entries max.
  - `RichRenderCache` (`src/diagram.rs`): `256` entries / `24 MB` max, `2.0` DPR, `2400×2400` max raster dimension (shared across display math, inline math, and Mermaid diagrams).
  - Any new cache must enforce bounded eviction and must not grow unbounded across document switches or theme changes.
- **Lazy background execution**: never block startup or the UI thread with file I/O, Markdown parsing, font database scans, installed-editor detection, or diagram/math rasterization.
  - Run file reads, parsing, RaTeX math rendering, and Mermaid SVG/rasterization on GPUI's background executor.
  - Initialize `OnceLock` caches (such as installed editor detection in `src/editor.rs` and `usvg::fontdb::Database` in `src/diagram.rs`) lazily on first use off the startup path. On Windows, load core Latin + CJK system fonts directly instead of scanning all 500+ fonts in `%SYSTEMROOT%\Fonts`.
  - Dispatch rich block renders viewport-lazily (via `cx.defer`) and remeasure only the affected block range (`block_ix..block_ix + 1`) on completion.
- **Debounced / on-commit config persistence**:
  - Use the zero-dependency atomic write-and-rename `config.toml` persistence in `src/config.rs`.
  - Persist continuous drag changes (such as `sidebar_width`) once on commit (e.g., mouse-up), never on every drag frame.
  - Keep new config fields backwards compatible with earlier `config.toml` files by falling back to defaults for missing or malformed keys.
- **Lean, offline-first native stack**:
  - Zero Electron, WebView, or Node.js runtime dependencies.
  - Keep release binaries lean and offline-first; do not add network dependencies for rendering math, diagrams, fonts, or icons.
  - Prefer scoped GPUI key contexts when adding text inputs or shortcut recorders so typing never triggers global viewer shortcuts.

## AI Vibe Coding Lessons & UI Craft Consensus

Distilled from real-world human + AI iterations on `mdview` across Linux and Windows:

1. **Test against real user documents, not only synthetic happy paths**:
   - Toy ASCII snippets (`A --> B`) hide real-world failures: Windows CRLF + UTF-8 BOM line endings, Chinese/CJK text widths, `pie showData` color palettes, wide tables, and complex inline fractions/roots.
   - Always test with authentic multilingual documents and visually inspect actual rendered screenshots (both Light and Dark themes) before declaring a UI or rendering feature "done".
2. **Respect visual hierarchy and exercise restraint**:
   - Page titles (`18px Bold` + bottom divider), section eyebrows (`10.5px` uppercase muted), and setting item labels (`13px Medium` inside soft grouped cards) must be visually distinct at a glance.
   - Avoid giant decorative wireframes (e.g. `150px` preview cards) or permanent boxes/bars around content that should breathe: display LaTeX belongs borderless and background-free on the canvas; code blocks belong on a soft borderless surface with hover-only floating SVG icon actions.
3. **Never ship Unicode glyphs where vector SVG icons belong**:
   - Characters like `✓`, `☑`, `☾`, `✕`, and `—` render with inconsistent baselines, weights, and clipping across Windows DirectWrite, macOS CoreText, and Linux FreeType. Use monochrome embedded SVG assets (`assets/icons/`, `src/icons.rs`) everywhere in menus, checkboxes, modals, and floating toolbars.
4. **Match layout geometry to interactive hit targets**:
   - Never inflate a hover target with an arbitrary `min_w(...)` or pad a table row with an invisible fixed-width spacer column—hovering will reveal misaligned dark boxes. Hover highlights should either span the full row or tightly hug their visible control.
5. **Audit every container for overflow and cross-platform font fallback**:
   - Any element whose content can exceed the reading column (code blocks, wide/multi-column tables, wide equations, large Mermaid diagrams, unbroken URLs) must either auto-fit cleanly or expose a horizontal scrollbar (`HorizontalScrollbar` with `.flex()` + `.flex_none()` so Taffy preserves intrinsic width).
   - Never rely on `".SystemUIFont"` alone for CJK legibility on Windows (DirectWrite often falls back to thin bitmap/Songti glyphs); explicitly prefer crisp system UI CJK fonts (`Microsoft YaHei UI` on Windows) and explicitly configure `usvg::fontdb` generic `sans-serif` / `monospace` families for SVG rasterization.
6. **Invest in fast, repeatable verification loops**:
   - Automate headless Linux GUI screenshot checks (`linux-gui-debug`) and native Windows MSVC cross-compilation (`rust-windows-cross-compile`) as reusable skills so every iteration can be verified visually and delivered as a real `.exe` in minutes.

## Verification Checklist

Run these checks before completing a task:

```sh
cargo test
cargo clippy --all-targets -- -D warnings
```

For UI, icon, layout, or rendering changes, also perform a real headless GUI screenshot smoke check (verifying Light and Dark themes, CJK text, modals/menus, hover controls, inline/display math, Mermaid diagrams, and overflowing tables).
