# <img src="assets/icon.png" alt="mdview icon" width="28" align="absmiddle" /> mdview

[![CI](https://github.com/Xakura/mdview/actions/workflows/ci.yml/badge.svg)](https://github.com/Xakura/mdview/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/Xakura/mdview)](https://github.com/Xakura/mdview/releases/latest)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)

A lightweight, read-only, Zed-styled Markdown viewer built with **Rust** and **GPUI**.

> [!NOTE]
> **Pure Vibe Coding**: This repository is 100% vibe-coded with AI agents. It is shared as-is for exploration, learning, and daily lightweight reading—issues and PRs are welcome!

![mdview screenshot](docs/screenshot.png)

## Download

Prebuilt binaries for **Windows (x86_64)**, **macOS (Apple Silicon & Intel)**, and **Linux (x86_64)** are available on the [Releases](https://github.com/Xakura/mdview/releases/latest) page.

## Features

- **GitHub README aesthetic & frameless titlebar** — crisp Light and Dark themes paired with a custom 36px Zed-style titlebar featuring categorized **File** and **View** dropdown menus, a quick theme toggle, platform-appropriate window controls (Windows/Linux Min/Max/Close with Windows Snap Layouts support; macOS traffic-light inset), and a clean drag region.
- **Virtualized rendering & custom scrollbars** — GPUI `ListState` / `list()` lays out only visible blocks (huge GFM tables are split into 64-row chunks), paired with minimal Zed-styled custom scrollbars for the document viewport, Outline sidebar, and overflowing code blocks.
- **Real text selection & copy** — drag to select, double-click words (UTF-8/CJK aware), triple-click paragraphs or code blocks, Shift+click to extend, and copy with `Ctrl+C` / `Cmd+C` while preserving clickable Markdown links.
- **Lazy syntax highlighting with horizontal scroll & wrap** — zero-dependency highlighter covering Rust, JavaScript, TypeScript, Python, Go, C, C++, Java, Shell, JSON, YAML, TOML, SQL, HTML, CSS, and Diff, computed on demand per visible code block with a 256-entry FIFO cache, horizontal scrolling (zero truncation), per-block **Wrap** pill, global soft-wrap toggle (`Alt+Z`), and one-click **Copy**.
- **Centered Settings modal & persistence** — a clean `740×540` modal with **Appearance**, **Typography**, and **Reading** tabs for switching themes, adjusting reading column width (`640px`–`1280px`) and font size (`10px`–`28px`), toggling default code wrap, and choosing installed Display/Monospace fonts with live search and preview. Preferences persist automatically to:
  - Linux: `$XDG_CONFIG_HOME/mdview/config.toml` (or `~/.config/mdview/config.toml`)
  - macOS: `~/Library/Application Support/mdview/config.toml`
  - Windows: `%APPDATA%\mdview\config.toml`
- **Async background loading** — file reads and Markdown parsing run on GPUI's background executor so the UI never freezes on large files.
- **Navigation & drag-and-drop** — heading Outline sidebar, `#anchor` jumps, relative `.md` links, external URLs, drag-and-drop `.md` files, and offline-safe local image rendering with graceful `[alt]` fallback.
- **0% idle CPU/GPU** — strictly event-driven rendering with no polling loops, timers, or continuous animations.

## Usage

```sh
# Open the built-in showcase document
mdview

# Open a Markdown file directly
mdview path/to/README.md

# CLI flags
mdview --help
mdview --version
```

## Keyboard Shortcuts

| Action | Linux / Windows | macOS |
| :--- | :---: | ---: |
| Open Markdown file | `Ctrl+O` | `Cmd+O` |
| Reload current file | `Ctrl+R` | `Cmd+R` |
| Copy selected text | `Ctrl+C` | `Cmd+C` |
| Toggle code line wrap | `Alt+Z` | `Alt+Z` |
| Toggle Outline sidebar | `Ctrl+Shift+O` | `Cmd+Shift+O` |
| Toggle Light / Dark theme | `Ctrl+Shift+T` | `Cmd+Shift+T` |
| Open Settings modal | `Ctrl+,` | `Cmd+,` |
| Zoom In | `Ctrl+=` / `Ctrl++` | `Cmd+=` / `Cmd++` |
| Zoom Out | `Ctrl+-` | `Cmd+-` |
| Reset Zoom (`15px`) | `Ctrl+0` | `Cmd+0` |
| Scroll to Top | `Home` / `g` | `Home` / `g` |
| Close menu / modal / selection | `Esc` | `Esc` |
| Quit | `Ctrl+Q` | `Cmd+Q` |

## Building from Source

Requires a recent Rust toolchain (`rustc` / `cargo` with Edition 2021 support).

```sh
cargo build --release
```

The optimized, stripped binary is written to `target/release/mdview` (or `target\release\mdview.exe` on Windows).

### Platform Notes

- **Linux**: uses `gpui_platform` with `wayland`, `x11`, and `font-kit` enabled. Ensure system development headers for Wayland/X11, libxkbcommon, fontconfig, and GPU drivers (Vulkan) are installed.
- **macOS**: uses native Metal rendering and system font enumeration via GPUI.
- **Windows**: uses native DirectX/WGPU rendering and system font enumeration via GPUI.

### Tests & Linting

```sh
cargo test --release
cargo clippy --all-targets -- -D warnings
```

## Roadmap & Non-Goals

### Non-Goals
- **Read-only by design**: `mdview` intentionally does not aim to become a Markdown editor or note-taking suite. Keeping it strictly read-only keeps startup instant, memory low, and the UI focused.
- **No Electron / bundled browser runtime**: everything renders natively via GPUI with event-driven updates (0% idle CPU/GPU).

### Planned
- [ ] In-document search (`Ctrl+F` / `Cmd+F`) with match highlighting and next/prev navigation
- [ ] Automatic live reload via native OS filesystem watcher (`inotify` / `FSEvents` / `ReadDirectoryChangesW`)
- [ ] Follow system Light/Dark appearance automatically
- [ ] Optional LaTeX math and Mermaid diagram rendering (offline, zero-bloat)
- [ ] Windows installer with `.md` file association & macOS `.app` bundle packaging

## Changelog

See [CHANGELOG.md](CHANGELOG.md) for release history.

## License

Licensed under the [MIT License](LICENSE).

