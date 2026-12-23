# Changelog

All notable changes to `mdview` are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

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

[Unreleased]: https://github.com/Xakura/mdview/compare/v0.3.1...HEAD
[0.3.1]: https://github.com/Xakura/mdview/compare/v0.3.0...v0.3.1
[0.3.0]: https://github.com/Xakura/mdview/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/Xakura/mdview/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/Xakura/mdview/releases/tag/v0.1.0
