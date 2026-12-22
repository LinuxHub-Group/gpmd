# Changelog

All notable changes to `mdview` are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added
- MIT `LICENSE` and complete `Cargo.toml` package metadata.
- Minimal geometric app icon (`assets/icon.svg`, `assets/icon.png`, `assets/icon.ico`) with Windows executable icon embedding via `build.rs`.
- Project screenshot, Roadmap / Non-Goals, and Pure Vibe Coding notice in `README.md`.
- Split GitHub Actions into lightweight Linux-only `ci.yml` and tag/manual `release.yml` with platform selection and single-runner macOS universal builds.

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

[Unreleased]: https://github.com/Xakura/mdview/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/Xakura/mdview/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/Xakura/mdview/releases/tag/v0.1.0
