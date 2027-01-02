# Changelog

All notable changes to `mdview` are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added
- Render GitHub-style quote alerts as native, searchable titles while keeping the original marker in Source.
- Attach a local PDF using the source pane or attachment picker. The note gets a relative link. Referenced PDFs share the staged image budget and are published only by Save, Save Copy or confirmed recovery inside an open library. PDF viewing remains external.
- Windows keyboard paste reads explicitly offered Markdown, web selections and simple spreadsheet tables without a browser. Unsupported HTML falls back to plain text when available. Ctrl+Shift+V stays plain, and the manual TSV button remains available.
- Drag across preview paragraphs, code and table cells, including offscreen content. Hold near the edge to scroll or Shift-click to extend. Copy joins virtual chunks and preserves table columns as tabs.
- Browse Drafts, History and Trash separately in Recovery. Expand older versions by path, compare note sizes and confirm the exact version before restoring or discarding a draft.
- Developer tooling: generate four offline reading fixtures and measure the Markdown parser, heading index, height estimate and editor buffer independently of GPUI.
- Keep your reading position when switching Read / Split / Source. Scrolling either Split pane now guides the other using source lines and measured block heights, without selecting text or moving the caret.
- Open TXT, source files, logs and other plain text in read-only tabs with literal rendering, syntax highlighting for known languages, selection, copy, wrapping and Find. UTF-8 and BOM-marked UTF-16 are supported.
- View PNG, JPEG, GIF, WebP and BMP as fitted still images. File previews support relative links, navigation, manual reload and lazy session restore, without enabling note editing or adding files to full-text scans. Unsupported content offers an explicit external-open action.
- Windows and Linux: Settings → Appearance → Text Rendering now offers Auto, Grayscale and Subpixel text antialiasing, a live prose/code preview and immediate updates across windows. `text_antialiasing` defaults to `"auto"`; macOS keeps native smoothing.
- **Dismiss** beside **Open recovery** hides the earlier-draft reminder for the current tab without removing the draft or suppressing conflict warnings.
- Optional last-window restoration on launch without a path. `session-v1.json` stores paths and layout, not text. Background tabs load on demand. Settings → General → Restore Session opts out.
- Open notes outside the folder now appear above its collapsible tree. Click a modified note's **M** in the sidebar or on a tab to save just that note without switching views.
- Optional case-insensitive library Text search. The **Aa** (Match case) control is on by default.
- Experimental workspace CI runs locked tests and Clippy on Linux x86-64 and ARM64, Windows and macOS.
- Library home with quick actions, pinned paths and recent notes. The built-in showcase is still available under Help → Welcome Guide.
- Personal Markdown libraries: pinned and recent paths, tabs, heading picker, Back / Forward, relative Markdown link copying and asynchronous search by name, saved text, tags or backlinks.
- Native Source and Split views for `.md` notes, including IME, selection, undo/redo, indentation, source wrapping, virtualized line numbers, debounced preview, searchable frontmatter and source-line navigation.
- Create notes or folders, rename notes, use recoverable Trash, paste TSV as Markdown, and stage screenshots or local raster images until save. Added configurable library and note shortcuts.
- Explicit version-checked saves, local draft backups with staged images, revision history, conflict actions, close prompts and non-destructive recovery of copies. See README for plaintext storage and limits.

### Changed
- Reduce the document tab bar from 41 to 33 px without shrinking filenames or buttons. Trim the padding around loose files in the sidebar to keep the rows aligned.
- Start opening explicit paths while the native window initializes. Keep file checks, change watching and stale-request cancellation on the same path as in-window navigation.
- Halve editor index storage on 64-bit systems, release excess capacity after large deletions and speed up long ASCII lines. Keep the 4 MiB editing limit and UTF-16 input semantics.
- Add an offline clipboard fixture shared by the Windows field checklist and converter tests.
- Preserve exact preview offsets and blank source lines on repeated navigation. Place the caret at EOF when resuming the end of a note without a trailing newline.
- On OS quit during Save, isolate newer edits from the older save’s draft cleanup. Keep input errors raised during the write visible.
- Let selections start or end in paragraphs with inline math. Copy complete formulas as Markdown math, including across table cells, and keep search and selection positions stable as formula images arrive.
- Keep disclosure summaries and body text visible in Markdown. Style short `kbd` and `mark` labels and display supported superscripts and subscripts without a browser.
- Render simple self-contained SVG files in read-only tabs, with a literal source fallback. Disable nested image loading for this preview and Mermaid diagrams. Scale very large diagrams to the raster budget instead of clipping their edges.
- Accept typing in the focused source editor while a manual save is in progress. Save only the requested snapshot; keep newer edits dirty and restart draft backup against the resulting file version.
- Reuse syntax highlighting for unchanged code chunks on preview refresh. Results larger than the entire 2 MiB cache budget no longer evict other entries or exceed the cache limit.
- Restore the visible reading position rather than an off-screen caret on Back, Forward, tab changes and session restore. Keep the source selection when returning to an unchanged tab.
- Skip unlikely files in batches for exact and case-insensitive ASCII queries in Find in Files. Preserve Unicode lowercase matching, original snippets and on-demand scanning without an index.
- List open files and their folders beside the tab strip. Switch with the mouse or arrow keys, or save and close background tabs directly. The unsaved-close prompt now shows the full path.
- Show or hide line numbers in Source and Split under Settings → General → Rendering. The default stays on; hiding them gives the space back to your text.
- Reuse clean Markdown parses across up to 20 tabs within a 48 MiB estimated budget. Keep a version stamp instead of retaining the source snapshot in the cache. Ignore late diagram results from earlier visits to a cached document. Recheck file content, identity and access on every open; never substitute a cached parse for an unsaved draft or explicit reload.
- Adapt the Split preview delay to recent keystrokes to avoid starting a full parse after every edit at moderate typing speeds. View switches and heading requests remain immediate.
- Defer full preview parsing while editing in Source. Live line and size counters use the editor index. Jump to Heading, Split and Read refresh from the latest edit, independently of backups and saves.
- Replaced floating tab buttons with a 41px document strip. The selected tab joins the page, the view modes form a single control, and very narrow panes have a cycle button. Save and Close keep separate, stable positions. Clicking a note's **M** no longer takes keyboard focus away when it disappears.
- Moved **File → Search Library** to **View → Find in Files** beside **Find in Document**. The folder magnifier starts a name search. The document shortcut no longer starts a folder-wide search on Home. Existing shortcut bindings are preserved.
- Show All Files is now the default, including hidden entries. `sidebar_show_all_files` supersedes `show_all_files`; reselect Markdown Only once after upgrading if preferred. Name search includes regular non-note files in Show All, without reading them.
- Removed the Files/Outline header. The magnifier beside **+** on the root folder toggles an inline search field, freeing a row when idle. Use the heading picker or View menu for chapters and the View menu or shortcuts for Back/Forward. Split displays the preview first. The document bar no longer shifts to make room for Save.
- Workspace settings, shelf and recovery now use a separate `mdview-workspace` directory. `--legacy-profile` opts into the original `mdview` directory without migrating files.
- Combined tabs and views into one document bar. Reading one clean standalone file hides this bar, keeping Split and the external editor in the title bar. Editing tools appear in the status bar only in Split and Source.
- Rendering and search highlights now request actions through callbacks instead of depending on the workspace window type.
- Reading remains the default, with lightweight in-app note editing and the existing external-editor handoff. Automatic reload does not overwrite a dirty tab.
- A recursive watcher refreshes library search even for notes inside collapsed folders. A manual refresh remains available for filesystems without reliable notifications.

### Fixed
- Queue recovery snapshots during continuous typing instead of waiting indefinitely for a pause. Keep a single scheduled writer per note, coalesce edits behind a slow backup and prevent a late backup or shutdown from recreating a discarded version. Manual Save still publishes only the requested version.
- Bound generated TSV tables to 1 MiB including Markdown escapes and separators; automatic paste falls back to plain text when available.
- Restore keyboard shortcuts and editor focus after dismissing an open error or an earlier-draft reminder.
- Keep the previous session if a command-line file fails to open and the empty window is closed without opening a replacement.
- Check the conflict copy's parent, destination and staged contents before publishing attachments. Allow exact rescue of a missing read-only note without overwriting a file.
- Keep Find composition active when clicking inside marked text, restore the previous selection on IME cancellation, confirm preedit without skipping a result, and move or delete whole graphemes instead of splitting emoji.
- Preserve the draft's UTF-8 BOM and line endings when saving a conflict copy, even if another process changed the original.
- Saving immediately after typing in Split no longer cancels the queued preview update. Editor text revisions are independent of draft cleanup.
- Settings → Shortcuts now scrolls all actions instead of compressing and clipping the rows. Drag the scrollbar or scroll the list. A conflict keeps the recording row visible below the warning.
- Remove the gap beside the sidebar without narrowing its resize target. Reveal the active tab when the window or sidebar changes width.
- macOS: leave extra space between the green window control and the sidebar toggle. Move the menu anchors with the buttons.
- Keep readable siblings when a directory entry fails. Refresh replaced subtrees and hidden entries, handle watcher overflow, and check ancestor directories before listing.
- Avoid assuming macOS temporary paths are link-free or that every volume accepts non-UTF-8 names in filesystem tests.
- Use target-specific Unix no-follow flags, including ARM Linux and Darwin. Preserve Windows verbatim paths, pin directories and allow guarded note replacement without holding a competing write handle.
- Keep uncertain replacements recoverable and report blocked storage operations without retrying with a destructive overwrite.
- Correct UTF-16 composition and candidate positioning across wrapping and scrolling. Add explicit Windows CJK fallbacks, prefer usable clipboard images, and ignore empty pastes instead of deleting selected text.

## [0.5.0] - 2026-12-31

### Added
- **Tree-view folder browser with auto-refresh**: open a directory via **File → Open Folder…**, drag-and-drop, or CLI; expand nested folders lazily in a virtualized Zed/VSCode-style tree with indent guides, disclosure chevrons, Markdown (`M↓`) icons, and `notify`-backed auto-refresh (no manual refresh button or polling).
- **Show All Files setting (`show_all_files`)**: hide dot-prefixed entries and non-Markdown files by default, with a toggle in **Options → Show All Files in Sidebar** and **Settings → General → File Browser**.
- **Unsupported file view**: selecting or dropping a non-Markdown file displays a clean prompt with **Open with Default App** instead of parsing binary/non-Markdown content.
- **Find in document**: customizable `Ctrl+F` / `Cmd+F`, multilingual input, background matching, visible highlights and wrapping next/previous navigation.
- **Live reload**: watch the active file's parent directory with native notifications, coalesce save bursts and keep the last readable document if a reload fails.
- **System theme**: select System in Appearance to follow desktop changes without polling. Manual toggles pin a Light or Dark palette.

### Changed
- **Reorganized menus**: split top-bar menus into **File | View | Options | Help**; moved **Find**, **Sidebar**, **Wrap Code Lines**, **Zoom**, and **Scroll to Top** into **View**, keeping **Theme**, **Show All Files**, and **Settings…** under **Options**.
- **Minimal icon-only sidebar tabs**: replaced `Files` / `Outline` text tabs with crisp vector icons (`Folder` / `ListTree`) and removed the redundant sidebar close (`×`) and manual refresh (`↻`) buttons.
- Preserve the reading position and refresh Find results when reloading the same file.
- Avoid repeated scans of accumulated whitespace in image galleries, reduce HTML attribute parsing allocations and avoid storing a second copy of each outline anchor. Add an opt-in Markdown parsing benchmark.
- Skip redundant full-list height-hint rebuilds on document switches and remeasurement. Changing wrap, fonts or rich previews no longer rescans the entire document to recompute an unchanged estimate.

### Fixed
- **Sidebar menu checkmark & toggle**: renamed `Outline Sidebar` to `Sidebar` and fixed the bug where the menu checkmark disappeared (and the item became disabled) when switched to the Files tab or viewing a document without headings.
- **Top-bar menu hover + click**: hovering to another menu while one is already open and immediately clicking it now keeps the newly hovered menu open instead of closing it.

## [0.4.2] - 2026-12-30

### Fixed
- **Linux CSD window border, shadow, rounded corners, and edge resize (`src/app.rs`)**: wrapped the root view with Zed-style client-side decorations (`client_side_decorations`) for `Decorations::Client { tiling }` — adding a 1px theme outer border, drop shadow, 10px floating rounded corners (synced to the titlebar, Close button hover, and status bar), and untiled edge/corner resize handles, with automatic tiling/maximized adaptation, SSD duplicate-control deduplication, and inset-aware popup/context-menu coordinates (#1, #2).
- **Linux default CJK font rendering (`src/settings.rs`)**: preferred installed CJK-capable sans-serif families with full Regular+Bold weights (`Noto Sans CJK SC`, `Source Han Sans SC`, `Sarasa UI SC`, `IBM Plex Sans SC`, etc.) in `pick_default_ui_font` on Linux and added `Sarasa Mono SC` / `Noto Sans Mono CJK SC` to `pick_default_mono_font`, preventing `.SystemUIFont` from falling back through `DejaVu Sans` to single-weight `WenQuanYi Zen Hei Regular` (#1, #2).

## [0.4.1] - 2026-12-29

### Fixed
- **macOS titlebar traffic lights alignment (`src/main.rs`)**: adjusted `traffic_light_position` on macOS from `(12, 12)` to `(12, 9.5)` so the standard window buttons center vertically with the 35pt inner row of the 36pt titlebar (leaving Windows and Linux untouched).
- **macOS Dock reopen after closing last window (`src/main.rs`)**: registered `Application::on_reopen` so clicking the Dock icon when all windows are closed opens a new viewer window and activates the app.
- **macOS Finder "Open With" file loading (`src/main.rs`, `src/app.rs`)**: registered `Application::on_open_urls` with percent-decoded `file://` URL parsing and cold/warm launch buffering so opening a Markdown file from Finder opens the file directly instead of the Welcome showcase.

## [0.4.0] - 2026-12-28

### Added
- **Pure-Rust offline LaTeX math rendering (`src/markdown.rs`, `src/diagram.rs`, `src/inline_math.rs`, `src/render.rs`)**:
  - Enabled `Options::ENABLE_MATH` and added `Block::Math` for `$$...$$` display equations and fenced ```` ```math ```` blocks (keeping ```` ```latex ```` as syntax-highlighted code).
  - Rendered both display math (`MathStyle::Display`, floating cleanly borderless and background-free on the canvas) and inline math (`$...$`, `MathStyle::Text`) via `RaTeX` (`ratex-parser`, `ratex-layout`, `ratex-render` with `embed-fonts`, `ratex-types`) at `2.0` DPR with alpha-premultiplied BGRA conversion.
  - Added single-element [`InlineMathFlow`](src/inline_math.rs) GPUI renderer for blocks containing inline math, aligning `RaTeX` formulas to the exact typographic baseline using `DisplayList.{height, depth}` while supporting full drag/double-click/triple-click/Shift+click text selection, `Ctrl+C` copy (preserving `$...$` LaTeX), and clickable links.
- **Pure-Rust offline Mermaid diagram rendering (`src/markdown.rs`, `src/diagram.rs`, `src/render.rs`)**:
  - Added `Block::Mermaid` for fenced ```` ```mermaid ```` blocks rendered via `mermaid-rs-renderer` with CRLF/BOM normalization, lenient `parse_mermaid` fallback, CJK-aware font stacks, vibrant GitHub Light/Dark `pie_colors`, and smart auto-fit scaling (`0.70`–`1.0`) with horizontal scroll for panoramic diagrams.
  - Rasterized SVGs via `usvg 0.49` + `resvg 0.49` + `tiny-skia 0.12` (clamped to `2400×2400` max) using a lazy `OnceLock<Arc<usvg::fontdb::Database>>` with fast targeted Windows core font loading (`msyh.ttc`, `segoeui.ttf`, `arial.ttf`, `consola.ttf`) and explicit generic family registration.
- **Lazy async rich renderer & bounded LRU cache (`src/diagram.rs`)**:
  - Added `RichRenderCache` (max `256` entries / `24 MB` budget) tracking `Pending | Ready | Error` with exact `baseline_px` metrics, deduplicated viewport-lazy async dispatch, and per-block `block_ix..block_ix+1` remeasurement on completion.
  - Added hover-only borderless, background-free floating top-right SVG icon buttons (`copy.svg`, `wrap-text.svg`, `code.svg`, `eye.svg`, `check.svg`) for code blocks, display LaTeX, and Mermaid diagrams, with 1.5s automatic copy-checkmark reset.
- **Overflow-safe proportional GFM tables (`src/markdown.rs`, `src/render.rs`)**:
  - Computed content-proportional column widths across all rows of each table (`TableBlock::col_char_widths`, `group_id`) with safe minimum widths (`>= 96px`) and synchronized `HorizontalScrollbar` across split table chunks so long data never clips or disappears.
- **External editor integration (`src/editor.rs`, `src/config.rs`, `assets/icons/edit.svg`, `src/icons.rs`)**:
  - Added top-right `titlebar-edit-btn` (`Icon::Edit`, muted on the Welcome guide), `File → Edit in External Editor`, right-click context menu entry, and `Ctrl+E` / `Cmd+E` shortcut.
  - Implemented lazy `OnceLock` installed-editor detection, quoted command splitting with `{file}` substitution, non-blocking `Command::spawn()` with Windows `CREATE_NO_WINDOW` (eliminating console flashes when launching GUI editor CLI wrappers like `zed.exe` / `code.cmd`), and loop-safe **Auto** mode (never invoking plain `xdg-open` / `open` on `.md` files).
- **Customizable keyboard shortcuts (`src/keybindings.rs`, `src/settings.rs`, `src/app.rs`, `src/about.rs`)**:
  - Added 13 customizable actions with OS defaults, canonical validation, conflict detection, runtime GPUI re-binding (`cx.clear_key_bindings()` + `KeyBinding::load`), dynamic shortcut hints across menus and `Help → Keyboard Shortcuts`, and `[keybindings]` persistence in `config.toml`.
- **Resizable Outline sidebar (`src/app.rs`, `src/config.rs`)**:
  - Added 5px `SidebarResizeHandle` with `CursorStyle::ResizeLeftRight`, window-level drag listeners clamped to `160px`–`420px` (default `230px`), double-click reset, and single `config.toml` save on mouse-up.
- **New `config.toml` keys**: added `editor_command`, `sidebar_width`, `render_math`, `render_mermaid`, and `[keybindings]` while preserving backwards compatibility with v0.1 configs.
- Added a **Math & Diagrams** showcase section to `WELCOME_MARKDOWN` (`src/app.rs`).
- Added `AGENT.md` documenting mandatory documentation sync rules, performance/architecture invariants, AI-era vibe coding UI craft lessons, and the verification checklist.

### Changed
- **Borderless code blocks & hover-only icon controls (`src/render.rs`)**: replaced harsh code block outer borders and the permanent 26px top bar with a soft borderless `8px`-rounded surface, a subtle top-right language label, and hover-only floating SVG icon buttons (`Wrap` + `Copy`).
- **Streamlined titlebar, menus & CJK UI typography (`src/app.rs`, `src/settings.rs`)**: replaced the top-right theme toggle with the **Edit** button, consolidated dropdown menus into **File | Options | Help** (`Settings…` nested under **Options**), replaced Unicode `"✓"` menu/settings checkmarks with crisp vector `Icon::Check`, and applied CJK-aware default UI font fallback (`Microsoft YaHei UI` on Windows) across the root window and Outline sidebar.
- **Interactive status bar (`src/app.rs`)**: made **Wrap / Scroll**, reading column width (`720→880→1080→1280→720`), font size (anchored popover with `−` / `px` / `+` / `Reset` / `Fonts…`), and theme label clickable with hover states.
- **Overhauled 4-tab Settings modal (`src/settings.rs`)**: established a clear 3-tier hierarchy (`18px Bold` page titles with dividers, `10.5px` uppercase section eyebrows, and grouped rounded cards), compacted Theme Mode selectors into sleek `56px` horizontal swatch cards, and fixed Shortcuts row hover alignment with full-row subtle hover, flush-right tightly wrapped keycaps, and a compact `Icon::RotateCcw` reset button shown only when overridden.

## [0.3.1] - 2026-12-23

### Fixed
- **SVG icon rendering**: pass explicit `Hsla` color to GPUI `Svg::text_color` (and `.group_hover(...)` for hover tinting) so all titlebar, sidebar, theme, and modal icons render reliably; added real `SvgRenderer` rasterization unit test.
- **Task-list checkboxes**: replaced platform-dependent Unicode `☑`/`☐` glyphs with custom rounded GPUI checkboxes and a crisp vector `Icon::Check` (`assets/icons/check.svg`).
- **Windows maximize/restore**: let Windows native `HTCAPTION` and `HTMINBUTTON`/`HTMAXBUTTON`/`HTCLOSE` handlers toggle maximize ↔ restore cleanly on titlebar double-click and caption button clicks instead of forcing `SW_MAXIMIZE`.
- **Modal rounded corners**: matched inner header, footer, and sidebar corner radii (`7px`) to the outer modal border (`8px`) so inner backgrounds never poke past rounded corners.
- **Transient status bar notices**: auto-dismiss copy, anchor jump, and code-wrap toggle notices after 3 seconds instead of lingering permanently.

## [0.3.0] - 2026-12-23

### Added
- **Help menu, About & Keyboard Shortcuts modals**: added `Help` menu (`Welcome Guide`, `Keyboard Shortcuts`, `GitHub Repository`, `Report an Issue`, `About mdview`) with centered Zed-styled modals and full-color embedded app icon (`src/about.rs`).
- **Main-viewport right-click context menu**: viewport-clamped context menu preserving active text selections with `Copy`, `Open File…`, `Reload`, `Outline Sidebar`, `Wrap Code Lines`, Theme toggle, `Scroll to Top`, and `Settings…`.
- **Embedded monochrome SVG icon system**: zero-dependency `gpui::AssetSource` (`src/icons.rs`, `assets/icons/`) for sidebar toggle, theme toggle, close buttons, and uniform window control buttons.
- **Cross-platform installers & packaging (`packaging/`)**:
  - Windows NSIS installer (`mdview-windows-x86_64-setup.exe`) with Explorer right-click menu (`Open with mdview`), Windows 10/11 `Capabilities` + `RegisteredApplications` default-app registration, optional default-handler backup/restore, Start Menu/Desktop shortcuts, and clean uninstall.
  - macOS `.app` bundle, `.icns` icon generation, ad-hoc signing, `.dmg`, and `.zip` packaging (`x86_64` and `aarch64`).
  - Linux `.deb` and `.rpm` packages with `.desktop` file and `hicolor` icons.
- MIT `LICENSE` and complete `Cargo.toml` package metadata.
- Minimal geometric app icon (`assets/icon.svg`, `assets/icon.png`, `assets/icon.ico`) with Windows executable icon embedding via `build.rs`.
- Project screenshot, Roadmap / Non-Goals, and Pure Vibe Coding notice in `README.md`.
- Split GitHub Actions into lightweight Linux-only `ci.yml` and tag/manual `release.yml` with platform selection, single-runner macOS universal builds, and installer packaging.

### Changed
- Replaced titlebar `md` badge with a sidebar toggle button (`Icon::PanelLeft` / `Icon::PanelLeftOpen`).
- Replaced emoji theme toggle (`☾` / `☀`) and uneven Unicode window control glyphs (`— □ ❐ ✕`) with crisp vector SVG icons.
- Tightened code block topbar height (`26px`) and button sizing for a sleeker layout.
- Simplified and visually unified the Settings modal (`src/settings.rs`, −417 lines) while preserving all existing features and controls.
- Updated `build.rs` to inspect `CARGO_CFG_TARGET_OS` and warn clearly when targeting Windows from a non-Windows host.

### Fixed
- Fixed missing horizontal scrollbar on overflowing unwrapped code blocks by switching `code-scroll` from default `Display::Block` to `.flex()` so Taffy preserves unwrapped text width.


## [0.2.0] - 2026-12-22

### Added
- **Frameless Zed-style custom titlebar & categorized menus**: 36px client-side titlebar with `File` (`Open File…`, `Reload`, `Quit`), `View` (`Outline Sidebar`, `Wrap Code Lines`, `Light/Dark Theme`, `Zoom`, `Scroll to Top`), and `Settings` menus, drag/double-click maximize, macOS traffic-light inset, and Windows/Linux window controls with Windows Snap Layouts support.
- **Real text selection & copy**: drag-to-select, double-click word (UTF-8/CJK aware), triple-click paragraph/block, `Shift+Click` extend, and `Ctrl+C` / `Cmd+C` copy across headings, paragraphs, quotes, lists, tables, and code blocks while preserving clickable Markdown links.
- **Custom Zed-style scrollbars**: visible draggable and click-to-jump scrollbars for the virtualized document viewport (`ListScrollbar`), Outline sidebar (`VerticalScrollbar`), and overflowing code blocks (`HorizontalScrollbar`).
- **Code block horizontal scroll & soft wrap**: fixed long-line clipping; unwrapped code scrolls horizontally without hijacking vertical wheel scroll, with per-block `Wrap` pill and global `Alt+Z` toggle.
- **Redesigned centered Settings modal**: `740×540` 3-tab dialog (`Appearance`, `Typography`, `Reading`) featuring visual Dark/Light preview cards, reading width presets (`640px`–`1280px`), searchable system Display/Monospace font pickers, live typography preview, and keyboard shortcuts cheat-sheet.
- Persisted `code_wrap` and `content_max_width` options in `config.toml`.

### Changed
- Reduced per-frame scroll allocations by caching code block `SharedString` text and local image path lookups.

## [0.1.0] - 2026-12-22

### Added
- Initial release of `mdview` built on standalone **GPUI 0.3.0** (`gpui` + `gpui_platform`) and minimal `pulldown-cmark`.
- GitHub README Light and Dark themes with Zed-inspired minimal chrome.
- Virtualized `ListState` / `list()` document rendering (with 64-row GFM table chunking) and async background file loading/parsing.
- Zero-dependency lazy syntax highlighter (16 languages) with a bounded 256-entry FIFO cache.
- Heading Outline sidebar, `#anchor` jumps, relative `.md` links, drag-and-drop file loading, local image rendering with `[alt]` fallback, and TOML config persistence.
- Cross-platform release builds for Windows, macOS, and Linux.

[Unreleased]: https://github.com/LinuxHub-Group/gpmd/compare/v0.5.0...HEAD
[0.5.0]: https://github.com/LinuxHub-Group/gpmd/compare/v0.4.2...v0.5.0
[0.4.2]: https://github.com/LinuxHub-Group/gpmd/compare/v0.4.1...v0.4.2
[0.4.1]: https://github.com/LinuxHub-Group/gpmd/compare/v0.4.0...v0.4.1
[0.4.0]: https://github.com/LinuxHub-Group/gpmd/compare/v0.3.1...v0.4.0
[0.3.1]: https://github.com/Xakura/mdview/compare/v0.3.0...v0.3.1
[0.3.0]: https://github.com/Xakura/mdview/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/Xakura/mdview/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/Xakura/mdview/releases/tag/v0.1.0
