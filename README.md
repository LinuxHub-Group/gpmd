# <img src="assets/icon.png" alt="mdview icon" width="28" align="absmiddle" /> mdview

[![CI](https://github.com/Xakura/mdview/actions/workflows/ci.yml/badge.svg)](https://github.com/Xakura/mdview/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/Xakura/mdview)](https://github.com/Xakura/mdview/releases/latest)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

A personal Markdown knowledge base built with **Rust** and **GPUI**. Open an ordinary folder, read first, edit notes when needed, and keep using your existing tools. There is no import step, background service, account or proprietary note format.

> [!IMPORTANT]
> **Experimental Branch (`exp/workspace`)**: This branch explores evolving `mdview` into a local-first Markdown knowledge workspace (potential full-featured sibling edition, name TBD) while `main` remains the strictly read-only, ultra-lightweight `mdview` viewer. Build this branch from source; see [docs/workspace-roadmap.md](docs/workspace-roadmap.md) for the dual-edition architecture plan and optimization priorities. The screenshot below shows the earlier reader.

> [!NOTE]
> **Pure Vibe Coding**: This repository is 100% vibe-coded with AI agents. It is shared as-is for exploration, learning, and daily lightweight reading—issues and PRs are welcome!

![mdview screenshot](docs/screenshot.png)

## Download

Prebuilt binaries for **Windows (x86_64)**, **macOS (Apple Silicon)**, and **Linux (x86_64)** are available on the [Releases](https://github.com/Xakura/mdview/releases/latest) page.

## Features

- **Home and startup** — an explicit path takes priority over session restore. Reading starts on a worker while the native window opens. If that path cannot be opened, closing the otherwise empty window preserves the previous session. Launch without a path to resume the last window, or start on Home with Open Folder, New Note, Open File and pinned or recent paths. Close the last note to return here. The Markdown showcase remains under **Help → Welcome Guide**.
- **Local library** — open a folder, browse a lazy, virtualized tree, pin notes and folders to the Library Shelf, and revisit recent paths. Switch between up to 20 tabs; an older clean tab may be evicted, never an unsaved one. Tabs remember their reading positions. Open notes outside the current folder sit above the tree, separated by a thin line. Switching or closing the folder regroups them without closing notes.
- **Connect notes** — search by name, saved source text, inline `#tags` or common YAML `tags:` forms. Inspect incoming relative Markdown links with Backlinks. Open a result at its source line, jump to a heading without hiding the file tree, or use Back / Forward. **Copy Markdown Link** in the tree generates a standard link relative to the active note.
- **Standalone reading** — `mdview README.md` puts the file name, Split (when available) and external editor in the title bar. The document bar returns when you open the sidebar, edit, navigate between notes or need to resolve a conflict. Use **File → Close Note** to return home.
- **Read / Split / Source** — view searchable frontmatter, read the live preview on the left and edit the source on the right, or focus on the text. Narrow windows put the preview above the source. Switching views keeps the top of the page in sight. In Split, scroll either pane and the other follows after a short delay, without moving the caret or changing your selection. Tables, diagrams and wrapped lines align approximately. Source shows live line and byte counts without rebuilding Markdown as you type. The heading picker, Read and Split request the latest draft on demand; backup and Save work independently. Split waits 160–320 ms after edits, adapting to typing speed to avoid rebuilding the preview between keystrokes. You can save immediately without waiting for the preview to catch up. Native text handling includes IME, grapheme navigation, line numbers, undo/redo, indentation and display-only wrapping.
- **Document tabs** — the compact tab bar keeps filenames and view controls on one line. A thin accent line marks the current tab, which joins the page. Scroll horizontally or use the mouse wheel over the tabs. With multiple files open, the down arrow beside the tabs lists them with their folders. Click a name or use `↑` / `↓` and `Enter` to switch; `Esc` cancels. Click `M` or `×` in the list to save or close a background tab without switching to it. Closing an unsaved note requires confirmation. Resizing the window or sidebar brings the selected note back into view. In narrow panes the Read / Split / Source switch uses icons, then a single button that cycles through the views.
- **Typing during a save** — a manual save writes the text captured when it started. Keep typing in the focused source editor; later edits stay marked `M` and need another save. The draft timer for that note restarts after the write finishes. If the OS requests shutdown during the write, the app attempts a separate recovery snapshot for newer edits. This is best effort, not a guarantee against forced termination. Navigation, further saves, attachment imports and closing still wait for the current operation.
- **Explicit saves and local recovery** — create notes and folders, rename notes, move notes to Trash, and recover drafts or older versions as new files. An **M** on a tab or in the sidebar marks unsaved edits. Hover it to reveal Save. Recovery is separate from the original files; see [Data and safety](#data-and-safety).

- **GitHub README aesthetic & frameless titlebar** — crisp Light and Dark themes paired with a custom 36px Zed-style titlebar featuring reorganized **File | View | Options | Help** dropdown menus, a single document bar for tabs and view modes, platform-appropriate window controls (Windows/Linux Min/Max/Close with Windows Snap Layouts support; macOS traffic lights with a separate sidebar toggle to their right), and a clean drag region.
- **Interactive status bar** — in Read view, click the bottom-right controls to toggle **Wrap / Scroll**, cycle reading column width (`720px → 880px → 1080px → 1280px → 720px`), open the anchored **font size** popover (`−` / `px` / `+` / `Reset` / `Fonts…`), or switch **Light / Dark** theme.
- **Selecting equations** — start or end a selection in a paragraph containing inline math, or drag across formulas and table cells. Double-click an inline formula to select it. Copying a complete expression restores `$LaTeX$`; partial fallback text copies as displayed. Search positions stay stable when the rendered equation replaces its Unicode fallback.
- **Pure-Rust offline LaTeX math & Mermaid diagrams** — both inline math (`$...$`, with exact typographic baseline alignment via custom `InlineMathFlow`) and display math (`$$...$$` / ```` ```math ```` floating borderless and background-free on the canvas) are typeset via **RaTeX**, while ```` ```mermaid ```` diagrams render via **mermaid-rs-renderer** + **resvg** with CJK font support, smart auto-fit scaling, vibrant Light/Dark pie palettes, and CRLF/BOM normalization. All math and diagram assets render viewport-lazily on a background thread into a bounded LRU cache (`256` entries / `24 MB`), with hover-only floating SVG icon controls (**Source / Preview**, **Copy**), horizontal scrolling, and graceful error fallback.
- **External editor integration** — open the active note or text file from the external-link icon on wide titlebars, `File → Edit in External Editor`, the right-click context menu, or `Ctrl+E` / `Cmd+E`. Includes lazy installed-editor detection, a custom command template with `{file}` substitution, and loop-safe **Auto** mode (never invokes plain `xdg-open` / `open` on `.md` files).
- **Virtualized rendering, overflow-safe tables & custom scrollbars** — GPUI `ListState` / `list()` lays out only visible blocks (huge GFM tables are split into 32-row chunks with content-proportional columns and synced horizontal scrollbars), paired with minimal Zed-styled custom scrollbars for the document viewport, sidebar, and overflowing code/table/math/diagram blocks.
- **Folder browser** — choose **File → Open Folder…**, drop a folder, or pass a directory on the command line. Click the folder name to collapse or expand the tree. Open subfolders on demand. Hidden entries and ordinary files including code, images and PDFs are shown by default; links and reparse points are skipped. Select **Settings → General → Show All Files → Markdown Only** to limit the tree to visible folders and `.md`, `.markdown`, `.mdown`, `.mkd`, `.mdx` notes. Unsupported files offer **Open with Default App**. Native notifications refresh the tree and active search.
- **Windows clipboard checks** — try the [local HTML sample](docs/fixtures/clipboard.html) with the [desktop checklist](docs/platform-notes.md#workspace-field-checks).
- **Library search performance** — exact searches and case-insensitive ASCII queries such as `TIM1_CCR4` can reject misses in 16 KiB batches. Unicode lowercase matching and original line numbers are preserved. Searches still scan saved files on demand, without a separate index. See the [offline search benchmark](docs/search-bench.md).
- **Find in document** — press `Ctrl+F` / `Cmd+F` or choose **View → Find in Document…**. Search is literal and case-insensitive. During IME composition you can click inside the marked text without confirming it. `Esc` restores the previous query selection and `Enter` confirms without advancing. Arrow keys and Backspace operate on whole graphemes, including combined emoji. Use **Prev / Next**, `Shift+Enter` / `Enter` or `Shift+F3` / `F3` in the field to cycle through highlighted matches. Search covers prose, headings, list items, quotes, code, table cells and displayed diagram/math source, not text inside rasterized previews. The field holds up to 4,096 UTF-8 bytes; results are capped at 250,000 matches.
- **GitHub-style alerts** — start a quote with `> [!NOTE]`, `> [!TIP]`, `> [!IMPORTANT]`, `> [!WARNING]` or `> [!CAUTION]` on its own line. The preview shows a bold, searchable title above the quoted text. Copying the preview uses the visible title, not the source marker.
- **Common HTML in Markdown** — `details` and `summary` stay expanded. Raw disclosure text is inert, not interpreted as a web page. For balanced text-only labels up to 256 bytes, `kbd` uses code styling, `mark` uses emphasis, and `sup` / `sub` use Unicode where possible. Unsupported characters remain readable. This is not a full HTML renderer.
- **Static SVG file tabs** — open a self-contained `.svg` waveform or drawing as a read-only image. The offline renderer accepts basic shapes, groups, paths and text (up to 512 KiB XML, 4,096 nodes, 32 levels and 16,384 logical pixels per edge; texture capped at 2,400 px per edge). Files with embedded images, references, scripts, animation, filters or stylesheets fall back to searchable SVG source within the normal text limits. This does not enable pasting SVG or change Markdown image handling.
- **Read-only file tabs** — open TXT, source code, logs, config files and extensionless text via the tree, file picker, relative links or command line. Text stays literal (including Markdown and HTML) with selection, copy, wrapping, **Find in Document** and syntax colors for known languages. Supports UTF-8 and BOM-marked UTF-16; rejects invalid encodings, binary controls and lines over 64 KiB. Open PNG, JPEG, GIF, WebP or BMP directly as a fitted still image (first frame or default image; up to 16 MP and 8192 px per side, downsampled above 4096 px per side). The file limit is 32 MiB. Switch back to a tab or use **File → Reload** to read the disk again. These tabs never create a note editor, draft or attachment. **Find in Files** still searches saved Markdown only.
- **Large-note editing** — compact UTF-8 / UTF-16 line coordinates halve index storage on 64-bit systems. Undoing a line-heavy paste releases excess index capacity. The 4 MiB editing limit is unchanged. See [buffer measurements](docs/reading-bench.md#editing-pressure).
- **Recent note cache** — the 20 open tabs share a 48 MiB estimated parse budget. The cache retains version information, not a separate copy of each note's source. Every return to a tab still reads the guarded disk snapshot and verifies its version. Drafts and manual reloads bypass reuse. Closing a tab releases its entry.
- **Live reload** — native filesystem events refresh the active clean note in the background, including atomic saves. Reload keeps the current block and offset where possible. If a file disappears, the last good document stays visible. A changed disk version never replaces a dirty editor automatically. Use manual reload on mounts that do not deliver notifications.
- **System appearance** — choose **Options → Settings → Appearance → System** (`theme_mode = "system"`) to follow Light/Dark changes reported by the desktop. The status bar, menu and theme shortcut switch to a fixed palette. Existing settings and the Dark default are preserved.
- **Resizable sidebar** — drag either side of the thin divider between `160px` and `420px` (default `230px`); double-click to reset to default, with width persisted once on mouse-up to `config.toml` and CJK-aware UI typography.
- **Real text selection & copy** — drag across paragraphs, code and table cells, holding near a vertical edge to scroll. Copy includes offscreen text, preserves code indentation and separates cells with tabs. Start or end a cross-block drag on regular text, not a rendered inline formula. You can also double-click words (UTF-8/CJK aware), triple-click paragraphs or code blocks, Shift+click to extend, and copy with `Ctrl+C` / `Cmd+C` while preserving clickable Markdown links.
- **Lazy syntax highlighting with hover-only icon toolbar** — on a preview refresh, keep highlighting only where the block index, code and language still match. A single result above the 2 MiB budget is rendered without caching. The zero-dependency highlighter covers 16 languages and processes visible blocks on demand (`128` entries / `2 MiB` LRU). Scroll horizontally without truncation, hover for **Wrap** and **Copy**, or press `Alt+Z` to toggle wrapping globally.
- **Text antialiasing** — on Windows and Linux, use **Settings → Appearance → Text Rendering** to compare your prose and code fonts. **Auto** (default) follows GPUI's platform recommendation. **Grayscale** avoids colored edges. **Subpixel** uses RGB smoothing (ClearType on Windows) and can sharpen small text on compatible LCDs. Unsupported backends fall back to grayscale. Changes apply immediately to native text across the app's windows. `config.toml` stores the requested `text_antialiasing` value (`"auto"`, `"grayscale"` or `"subpixel"`), not a detected display mode. macOS keeps native rendering and hides this control.
- **4-tab Settings modal & persistence** — a structured `740×560` modal with clear visual hierarchy (**Appearance** with compact theme swatch cards & reading column width, **Typography** with live preview & searchable font pickers, **General** with grouped editor, file browser & rendering cards, and **Shortcuts** with live key recording & conflict detection). Scroll the shortcut list or drag its scrollbar to reach all actions. The instructions and **Reset All** stay visible. Click a binding to record a replacement; press `Esc` to cancel or `Backspace` to restore its default. Preferences persist atomically to:
  - Linux: `$XDG_CONFIG_HOME/mdview-workspace/config.toml` (or `~/.config/mdview-workspace/config.toml`)
  - macOS: `~/Library/Application Support/mdview-workspace/config.toml`
  - Windows: `%APPDATA%\mdview-workspace\config.toml`
- **Async background loading** — file reads, Markdown parsing, editor detection, and math/diagram rasterization run lazily on GPUI's background executor so the UI never freezes on large files.
- **Reading history** — Back / Forward and tab switches restore the reading position without moving an existing selection. Session restore remembers the top line in Source and Split (or the end of the note), not the possibly off-screen caret. Read view restores a block offset even when multiple blocks share a source line. A new editor restored at the end places its caret after the final character, with or without a trailing newline.
- **Navigation & drag-and-drop** — heading picker on the right of the document bar or under **View → Jump to Heading**, **View → Back / Forward**, `#anchor` jumps, relative note and attachment links, external URLs, drag-and-drop files, and offline-safe local image rendering with graceful `[alt]` fallback.
- **0% idle CPU/GPU** — event-driven rendering with no polling loops, idle timers, or continuous animations.

## Usage

```sh
# Resume the last window, or start on Home
mdview

# Open a file directly (also works with main.c, notes.txt or scope.png)
mdview path/to/README.md

# Browse Markdown files in a folder
mdview ./docs

# Opt into the old, shared storage location for this process
mdview --legacy-profile ./notes

# CLI flags
mdview --help
mdview --version
```

### Resuming work

**Settings → General → Restore Session** is on by default. A normal last-window close saves the window layout, folder and expanded branches, sidebar visibility, tabs, views, wrapping and approximate reading positions. Starting with an explicit file or folder takes priority. Without a path, only the active file is read immediately; other tabs load on selection. Missing paths are skipped, and unavailable volumes can be retried on a later start. Restoring never launches another application or writes a draft into a note.

`session-v1.json` contains **plaintext paths and layout metadata**, not note contents. Turning restoration off and closing normally clears that snapshot, not recent paths or Recovery. Independent processes do not merge sessions. The last successful write wins. Display placement and maximization depend on the desktop. On upgrade, `sidebar_show_all_files` replaces the old `show_all_files` setting. Select Markdown Only again if desired.

### Working with a library

1. Open the folder containing your notes. Use **File → New Note** or the `…` menu on a subfolder. Enter a title such as `Hardware V1.2`; `.md` is appended if needed. A new note starts as an empty file in Split view. Renaming does **not** rewrite incoming links. Closing a folder leaves the open tabs available.
2. Click the magnifier just left of **+** on the root folder for **Name**. Choose **View → Find in Files…** (`Ctrl+Shift+F` / `Cmd+Shift+F`) for **Text** across saved Markdown notes in the folder. The search field opens below the folder row. Click the magnifier again to hide it. Switch to Tags or Backlinks from the inline menu. Empty Name and Text fields leave the tree in place. Name matches relative paths without reading contents and includes ordinary non-note and dot files in Show All. Recursive scans skip hidden folders and system/dependency directories. Text, Tags and Backlinks use visible saved notes only, not drafts or attachments. **Aa** (Match case) is on by default. Turn it off to compare Unicode lowercase characters (up to 4,096 UTF-8 query bytes; no normalization or locale-specific folding). Enter opens the first match; Esc in the field returns to the tree. Results stop at 200; excess matches and skipped entries are indicated. Content scans skip notes over 4 MiB. These scans do not build a persistent content index.
3. In Split or Source, the bottom-left controls attach images or a PDF, paste a table and wrap source lines. Hide the number gutter in **Settings → General → Rendering → Source Line Numbers** (`source_line_numbers = true` by default). The setting applies to both editing views and does not affect preview code wrapping. On Windows, `Ctrl+V` prefers explicit Markdown, then supported HTML or explicitly marked TSV, then plain text or a clipboard image. Simple webpage selections and rectangular Excel tables convert to Markdown. Merged cells, nested tables, unsupported HTML and oversized fragments fall back to plain text when available. No remote resources are loaded. `Ctrl+Shift+V` always requests plain text. Other platforms use the GPUI clipboard. Use the table button for rectangular tab-separated text (first row becomes headers); ordinary tabs in code never trigger automatic conversion. TSV conversion accepts up to 10,000 cells and 1 MiB each of input and generated Markdown, including escapes. Paste a clipboard image, use the image button or drop a PNG, JPEG, GIF or WebP while editing a note inside the open library. Drop one local PDF on the source pane to insert an ordinary `[PDF](assets/…)` link. Save the note before opening the link, then explicitly choose the default app in its file tab. Only referenced attachments are published to the sibling `assets/` folder on explicit save or when restoring a copy. Keep the note's library open for PDF publication. Up to 32 staged files / 16 MiB combined per note. The PDF envelope check is not a content safety check; only open trusted files. No automatic remote downloads or orphan deletion.
4. Click a note's **M** to save just that note without switching tabs. **File → Save** and `Ctrl+S` / `Cmd+S` save the active note, even in Read view. If an external edit conflicts, inspect **View disk**, **Save copy** or explicitly discard changes and reload. Saving a copy retains the draft's UTF-8 BOM and LF or CRLF convention, even if a different app changed the original. The original draft stays available for comparison. A missing read-only note can be copied only if its exact bytes can be reconstructed. **Dismiss** hides the earlier-draft reminder until you close and reopen the tab. It does not delete the draft. Dismissing a notice returns keyboard focus to the note or Home. **File → Recovery** restores a **new** file; it does not rewind an existing note.

### Data and safety

**File → Recovery** separates Drafts, History and Trash for the current folder. Expand a path to compare older entries. History lists the disk version *before* each save, not the current file. Version numbers are relative to retained copies; timestamps use UTC. Sizes are note bytes excluding recovery metadata and staged attachments. Restore creates a new file. Confirm the path and version before discarding a draft.

**Upgrading from an early workspace build?** This branch uses `mdview-workspace` by default, separate from the reader's `mdview` folder. Nothing is automatically copied, moved or deleted. To find earlier drafts, run `mdview --legacy-profile [FOLDER]` and open **File → Recovery**. This opts into **reading and writing** the old settings, shelf and recovery store for the entire process. Close the reader first to avoid competing settings writes. See **Help → About** for the active profile. The notes themselves stay in place. An absolute `XDG_CONFIG_HOME` overrides the platform config root.

- Only writable, regular `.md` notes (case insensitive) with valid UTF-8 and consistent line endings are editable. UTF-8 BOM and LF / CRLF are preserved on save. The editor opens notes up to 4 MiB; the reader rejects files larger than 32 MiB. Use an external editor for larger changes. Nonstandard files, links or unsuitable filesystem permissions can disable editing or prevent opening.
- The local config directory listed above contains `shelf-v1.json` (up to 24 pinned and 32 recent **paths**) and `recovery-v1/` (**plaintext** drafts, staged attachments, previous contents and removed notes). Keep these files private. They are not a substitute for a backup. No automatic upload, encryption, sync or database conversion is performed.
- **Draft timing:** each edited note queues a recovery snapshot after about 600 ms without typing or 2 seconds of continuous input, whichever comes first. This does not save the note or guarantee when the backup will reach disk. If the writer is busy, the next snapshot takes the latest edits once it is free. During manual Save, the timer for further edits to that note restarts only after the save finishes.
- **Closing and recovery:** closing a dirty note prompts to keep or discard it; closing the window offers to keep all drafts. A crash or forced OS shutdown before a backup completes can lose recent edits. A separate draft slot protects older sessions. Use **File → Recovery** for the active library or a standalone note's parent.
- **Local limits:** 256 drafts / 512 MiB, 512 revisions / 256 MiB and 1,024 Trash records / 1 GiB. Old revisions may be evicted; drafts and Trash are not automatically purged. A full or unavailable store can prevent saving, backing up or trashing.
- Saves check the file version independently of the watcher, take an advisory lock, archive the previous bytes and stage a replacement on the same filesystem. Do not rely on this for multi-user editing. Non-cooperating writers, network filesystems and power loss can still race a save. Save copy checks the destination and stages the new note before publishing attachments. The note and its attachments are not a single transaction: a late failure can leave new attachments. If a filesystem operation reports an uncertain result, inspect the disk and recovery copies before retrying. A late conflict can leave the displaced file in a private `mdview-recover-*` directory named in the error. Filesystems without atomic replacement support may reject writes. For cloud placeholders, junctions or persistent sharing errors, work on a regular, fully local copy. Do not delete `mdview-recover-*` before comparing its contents.

## Keyboard Shortcuts

Core shortcuts listed below can be customized interactively in **Options → Settings… → Shortcuts** and are persisted under `[keybindings]` in `config.toml`.

| Action | Linux / Windows | macOS | Customizable |
| :--- | :---: | :---: | :---: |
| Open file | `Ctrl+O` | `Cmd+O` | Yes |
| New note | `Ctrl+N` | `Cmd+N` | Yes |
| New folder | `Ctrl+Shift+N` | `Cmd+Shift+N` | Yes |
| Save note | `Ctrl+S` | `Cmd+S` | Yes |
| Close tab | `Ctrl+W` | `Cmd+W` | Yes |
| Back / Forward | `Alt+Left` / `Alt+Right` | `Alt+Left` / `Alt+Right` | Yes |
| Cycle Read / Split / Source | `Ctrl+Shift+M` | `Cmd+Shift+M` | Yes |
| Recovery | `Ctrl+Shift+H` | `Cmd+Shift+H` | Yes |
| Indent / outdent source | `Tab` / `Shift+Tab` | `Tab` / `Shift+Tab` | No |
| Paste plain text | `Ctrl+Shift+V` | `Cmd+Shift+V` | No |
| Edit in external editor | `Ctrl+E` | `Cmd+E` | Yes |
| Reload current file | `Ctrl+R` | `Cmd+R` | Yes |
| Find in document | `Ctrl+F` | `Cmd+F` | Yes |
| Find in files | `Ctrl+Shift+F` | `Cmd+Shift+F` | Yes |
| Next / previous match in Find | `Enter` / `Shift+Enter` | `Enter` / `Shift+Enter` | No |
| Copy selected text | `Ctrl+C` | `Cmd+C` | No |
| Toggle code line wrap | `Alt+Z` | `Alt+Z` | Yes |
| Toggle sidebar | `Ctrl+Shift+O` | `Cmd+Shift+O` | Yes |
| Toggle Light / Dark theme | `Ctrl+Shift+T` | `Cmd+Shift+T` | Yes |
| Open Settings | `Ctrl+,` | `Cmd+,` | Yes |
| Zoom In | `Ctrl+=` | `Cmd+=` | Yes |
| Zoom Out | `Ctrl+-` | `Cmd+-` | Yes |
| Reset Zoom (`15px`) | `Ctrl+0` | `Cmd+0` | Yes |
| Scroll to Top | `Home` | `Home` | Yes |
| Scroll to Bottom | `End` | `End` | Yes |
| Close menu / modal / selection | `Esc` | `Esc` | No |
| Quit mdview | `Ctrl+Q` | `Cmd+Q` | Yes |

## Building from Source

Requires the latest stable Rust toolchain (`rustc` / `cargo` with Edition 2021 support).

```sh
cargo build --release
```

The optimized, stripped binary is written to `target/release/mdview` (or `target\release\mdview.exe` on Windows).

### Platform Notes

- **Linux**: uses `gpui_platform` with `wayland`, `x11`, and `font-kit` enabled. System appearance changes require a desktop portal that reports `org.freedesktop.appearance` settings. Ensure system development headers for Wayland/X11, libxkbcommon, fontconfig, and GPU drivers (Vulkan) are installed.
- **macOS**: uses native Metal rendering and system font enumeration via GPUI.
- **Windows**: uses native DirectX/WGPU rendering and system font enumeration via GPUI.

### Tests & Linting

```sh
cargo test --release
cargo clippy --all-targets -- -D warnings

# Optional parser timings for multilingual text, HTML images and large galleries
cargo test --release --lib benchmark_markdown_parse -- --ignored --nocapture
```

For reproducible offline fixtures and separate timings for parsing, outlines, layout estimates and edits, see the [native reading benchmark](docs/reading-bench.md). It does not measure GPUI rendering or desktop startup.

## Roadmap & Non-Goals

### Non-Goals
- **Reading and personal notes, not an IDE**: no general code editing, shell, plugin platform, mandatory account or hosted vault. Use `Ctrl+E` / `Cmd+E` to hand off the on-disk file to a dedicated editor.
- **No Electron / bundled browser runtime**: everything renders natively via GPUI with event-driven updates (0% idle CPU/GPU).

### Experimental TODO (`exp/workspace`)

Active stabilization and optimization targets before deciding graduation into a dual-edition Cargo Workspace (see full technical plan in [docs/workspace-roadmap.md](docs/workspace-roadmap.md)):

- [x] **P0 — Multi-OS CI**: run locked tests and Clippy on Linux x86-64/ARM64, Windows and macOS for pushes and PRs targeting `exp/workspace`.
- [x] **P0 — Native file operations**: Windows save, rename, Trash and conflicts tested on local disk; shared Unix open flags tested on Linux x86-64 and ARM64.
- [x] **P1 — Reading and search**: compact standalone reading, linked Split scrolling, cross-block selection, read-only file previews and optional case-insensitive Text search.
- [x] **P1 — Input and storage safeguards**: improve preedit, Windows font fallback, clipboard handling, save diagnostics and conservative transaction cleanup.
- [ ] **P0/P1 — Field checks**: [test on real desktops and storage providers](docs/platform-notes.md#workspace-field-checks) for CJK input, screenshots, file drops, sync folders, scanner locks and network mounts. Native CI does not cover these.
- [x] **P2 — Dual-edition preparation**: decouple rendering and isolate config, shelf and recovery. A Cargo Workspace split is a separate decision.

### Completed on this branch

- [x] Optional last-window restoration, lazy background tabs, full folder listings, compact library search and per-note save controls

- [x] Personal folder library, pinned and recent paths, tabs and navigation history
- [x] Multilingual source editing, split preview, staged screenshots and TSV paste
- [x] Search across saved notes, tags, backlinks and source-line navigation
- [x] Library home and a single responsive document bar for tabs and view modes
- [x] Explicit saves, external conflict protection, drafts, revisions and Trash
- [x] Optional LaTeX math and Mermaid diagram rendering (offline, pure-Rust)
- [x] Windows installer with `.md` file association & macOS `.app` bundle packaging
- [x] Sidebar folder browser, Markdown notes and read-only text, source and image tabs
- [x] In-document search (`Ctrl+F` / `Cmd+F`) with match highlighting and next/prev navigation
- [x] Automatic live reload via native OS filesystem watcher (`inotify` / `FSEvents` / `ReadDirectoryChangesW`)
- [x] Follow system Light/Dark appearance automatically

## Changelog

See [CHANGELOG.md](CHANGELOG.md) for release history.

## License

Licensed under the [MIT License](LICENSE).

