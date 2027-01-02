# <img src="assets/icon.png" alt="mdview icon" width="28" align="absmiddle" /> mdview

[![CI](https://github.com/LinuxHub-Group/gpmd/actions/workflows/ci.yml/badge.svg)](https://github.com/LinuxHub-Group/gpmd/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/LinuxHub-Group/gpmd)](https://github.com/LinuxHub-Group/gpmd/releases/latest)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

A lightweight, read-only, Zed-styled Markdown viewer built with **Rust** and **GPUI**.

> [!NOTE]
> **Pure Vibe Coding**: This repository is 100% vibe-coded with AI agents. It is shared as-is for exploration, learning, and daily lightweight reading—issues and PRs are welcome!

![mdview screenshot](docs/screenshot.png)

## Download

Prebuilt binaries for **Windows (x86_64)**, **macOS (Apple Silicon)**, and **Linux (x86_64)** are available on the [Releases](https://github.com/LinuxHub-Group/gpmd/releases/latest) page.

## Features

- **GitHub README aesthetic & frameless titlebar** — crisp Light and Dark themes paired with a custom 36px Zed-style titlebar featuring reorganized **File | View | Options | Help** dropdown menus, a top-right **Edit** button to open the active file in your external editor, platform-appropriate window controls (Windows/Linux Min/Max/Close with Windows Snap Layouts support; macOS traffic-light inset), and a clean drag region.
- **Interactive status bar** — click the bottom-right controls directly to toggle **Wrap / Scroll**, cycle reading column width (`720px → 880px → 1080px → 1280px → 720px`), open the anchored **font size** popover (`−` / `px` / `+` / `Reset` / `Fonts…`), or switch **Light / Dark** theme.
- **Pure-Rust offline LaTeX math & Mermaid diagrams** — both inline math (`$...$`, with exact typographic baseline alignment via custom `InlineMathFlow`) and display math (`$$...$$` / ```` ```math ```` floating borderless and background-free on the canvas) are typeset via **RaTeX**, while ```` ```mermaid ```` diagrams render via **mermaid-rs-renderer** + **resvg** with CJK font support, smart auto-fit scaling, vibrant Light/Dark pie palettes, and CRLF/BOM normalization. All math and diagram assets render viewport-lazily on a background thread into a bounded LRU cache (`256` entries / `24 MB`), with hover-only floating SVG icon controls (**Source / Preview**, **Copy**), horizontal scrolling, and graceful error fallback.
- **External editor integration** — open the active file from the titlebar **Edit** button, `File → Edit in External Editor`, the right-click context menu, or `Ctrl+E` / `Cmd+E`. Includes lazy installed-editor detection, a custom command template with `{file}` substitution, and loop-safe **Auto** mode (never invokes plain `xdg-open` / `open` on `.md` files).
- **Virtualized rendering, overflow-safe tables & custom scrollbars** — GPUI `ListState` / `list()` lays out only visible blocks (huge GFM tables are split into 64-row chunks with content-proportional columns and synced horizontal scrollbars), paired with minimal Zed-styled custom scrollbars for the document viewport, sidebar, and overflowing code/table/math/diagram blocks.
- **Tree-view folder browser with auto-refresh** — choose **File → Open Folder…**, drop a folder, or pass a directory on the command line. The resizable sidebar uses compact **Files** and **Outline** icon tabs and renders an expandable Zed/VSCode-style directory tree with indent guides, disclosure chevrons, Markdown (`M↓`) icons, and automatic `notify`-backed directory refresh (no manual refresh button or polling). Hidden and non-Markdown files are filtered by default; enable **Show All Files** under **Options** or **Settings → General** to display everything. Selecting an unsupported non-Markdown file opens a clean prompt to launch it in your default system app.
- **Find in document** — press `Ctrl+F` / `Cmd+F` or choose **View → Find in Document…**. Search is literal and case-insensitive. Use **Prev / Next**, `Shift+Enter` / `Enter` or `Shift+F3` / `F3` in the field to cycle through highlighted matches. Search covers prose, headings, list items, quotes, code, table cells and displayed diagram/math source, not text inside rasterized previews. The field holds up to 4,096 UTF-8 bytes; results are capped at 250,000 matches.
- **Live reload** — native filesystem events refresh the open file in the background, including when an editor saves by renaming a temporary file. Reload keeps the current block and scroll offset where possible. If a file disappears, the last good document stays visible. Use manual reload on network mounts or other filesystems that do not deliver notifications.
- **System appearance** — choose **Options → Settings → Appearance → System** (`theme_mode = "system"`) to follow Light/Dark changes reported by the desktop. The status bar, menu and theme shortcut switch to a fixed palette. Existing settings and the Dark default are preserved.
- **Resizable sidebar** — drag the divider between `160px` and `420px` (default `230px`); double-click to reset to default, with width persisted once on mouse-up to `config.toml` and CJK-aware UI typography.
- **Real text selection & copy** — drag to select, double-click words (UTF-8/CJK aware), triple-click paragraphs or code blocks, Shift+click to extend, and copy with `Ctrl+C` / `Cmd+C` while preserving clickable Markdown links.
- **Lazy syntax highlighting with hover-only icon toolbar** — zero-dependency highlighter covering 16 languages on a soft borderless GitHub-style surface, computed on demand per visible code block with a bounded LRU cache (`128` entries / `2 MB`), horizontal scrolling (zero truncation), and a hover-only floating top-right icon pill for per-block **Wrap** and one-click **Copy** (plus global `Alt+Z`).
- **Multi-language UI (`i18n`)** — zero-dependency compile-time localization supporting **English**, **简体中文**, **繁體中文**, **日本語**, and **한국어**. Defaults to `Auto` (`language = "auto"`) to follow your system locale (OS API on Windows/macOS, `LC_ALL`/`LC_MESSAGES`/`LANG` on Linux) and switches immediately in **Options → Settings → General → Language**.
- **4-tab Settings modal & persistence** — a structured `740×560` modal with clear visual hierarchy (**Appearance** with compact theme swatch cards & reading column width, **Typography** with live preview & searchable font pickers, **General** with language, editor, file browser, rendering & network/update controls, and **Shortcuts** with live key recording & conflict detection). Preferences persist atomically to:
  - Linux: `$XDG_CONFIG_HOME/mdview/config.toml` (or `~/.config/mdview/config.toml`)
  - macOS: `~/Library/Application Support/mdview/config.toml`
  - Windows: `%APPDATA%\mdview\config.toml`
- **Online images & automatic update checks** — displays embedded `http://` and `https://` Markdown and HTML `<img>` images asynchronously via a lean `rustls`-backed HTTP client with a bounded LRU cache (`64` entries / `16 MB`) and environment proxy support (`HTTP_PROXY` / `HTTPS_PROXY`), plus an optional one-shot startup GitHub Releases update check (`auto_check_updates`, **Help → Check for Updates…**, and **Settings → General → Network & Updates**). Both **Online Images** (`load_remote_images`) and **Automatically Check for Updates** (`auto_check_updates`) can be toggled off anytime for strict offline use.
- **Async background loading** — file reads, Markdown parsing, editor detection, and math/diagram rasterization run lazily on GPUI's background executor so the UI never freezes on large files.
- **Navigation & drag-and-drop** — heading Outline sidebar, `#anchor` jumps, relative `.md` links, external URLs, drag-and-drop `.md` files, and local + online image rendering with graceful `[alt]` fallback.
- **0% idle CPU/GPU** — event-driven rendering with no polling loops, idle timers, or continuous animations.

## Usage

```sh
# Open the built-in showcase document
mdview

# Open a Markdown file directly
mdview path/to/README.md

# Browse Markdown files in a folder
mdview ./docs

# CLI flags
mdview --help
mdview --version
```

## Keyboard Shortcuts

Core shortcuts listed below can be customized interactively in **Options → Settings… → Shortcuts** and are persisted under `[keybindings]` in `config.toml`.

| Action | Linux / Windows | macOS | Customizable |
| :--- | :---: | :---: | :---: |
| Open Markdown file | `Ctrl+O` | `Cmd+O` | Yes |
| Edit in external editor | `Ctrl+E` | `Cmd+E` | Yes |
| Reload current file | `Ctrl+R` | `Cmd+R` | Yes |
| Find in document | `Ctrl+F` | `Cmd+F` | Yes |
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

## Roadmap & Non-Goals

### Non-Goals
- **Read-only by design**: `mdview` intentionally does not aim to become a Markdown editor or note-taking suite. Keeping it strictly read-only keeps startup instant, memory low, and the UI focused (use `Ctrl+E` / `Cmd+E` to jump to your preferred external editor).
- **No Electron / bundled browser runtime**: everything renders natively via GPUI with event-driven updates (0% idle CPU/GPU).

### Planned
- [x] Optional LaTeX math and Mermaid diagram rendering (offline, pure-Rust)
- [x] Windows installer with `.md` file association & macOS `.app` bundle packaging
- [x] Sidebar directory file browser for opening a folder and switching between `.md` files
- [x] In-document search (`Ctrl+F` / `Cmd+F`) with match highlighting and next/prev navigation
- [x] Automatic live reload via native OS filesystem watcher (`inotify` / `FSEvents` / `ReadDirectoryChangesW`)
- [x] Follow system Light/Dark appearance automatically

## Changelog

See [CHANGELOG.md](CHANGELOG.md) for release history.

## License

Licensed under the [MIT License](LICENSE).

