# mdview

A lightweight, read-only, Zed-styled Markdown viewer built with **Rust** and **GPUI**.

## Features

- **GitHub README aesthetic** — crisp Light and Dark themes paired with minimal Zed-inspired chrome.
- **Virtualized rendering** — GPUI `ListState` / `list()` and `uniform_list()` lay out only visible blocks, keeping scrolling smooth on multi-megabyte documents (huge GFM tables are split into 64-row chunks).
- **Async background loading** — file reads and Markdown parsing run on GPUI's background executor so the UI never freezes on large files.
- **Lazy syntax highlighting** — zero-dependency highlighter covering Rust, JavaScript, TypeScript, Python, Go, C, C++, Java, Shell, JSON, YAML, TOML, SQL, HTML, CSS, and Diff, computed on demand per visible code block with a 256-entry FIFO cache and one-click Copy.
- **Custom typography & persistence** — pick installed Display and Monospace fonts and adjust font size (`10px`–`28px`) from the Settings drawer. Preferences persist automatically to:
  - Linux: `$XDG_CONFIG_HOME/mdview/config.toml` (or `~/.config/mdview/config.toml`)
  - macOS: `~/Library/Application Support/mdview/config.toml`
  - Windows: `%APPDATA%\mdview\config.toml`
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
| Toggle Outline sidebar | `Ctrl+Shift+O` | `Cmd+Shift+O` |
| Toggle Light / Dark theme | `Ctrl+Shift+T` | `Cmd+Shift+T` |
| Open Settings drawer | `Ctrl+,` | `Cmd+,` |
| Zoom In | `Ctrl+=` / `Ctrl++` | `Cmd+=` / `Cmd++` |
| Zoom Out | `Ctrl+-` | `Cmd+-` |
| Reset Zoom (`15px`) | `Ctrl+0` | `Cmd+0` |
| Scroll to Top | `Home` / `g` | `Home` / `g` |
| Close drawer / dismiss error | `Esc` | `Esc` |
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
