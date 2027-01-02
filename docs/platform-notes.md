# Platform & GPUI Notes

Known platform-specific quirks and GPUI `0.3.0` behaviors for `mdview`. Read this document only when modifying OS integration, window chrome, packaging, or media loading — keeping these notes out of `AGENT.md` keeps default session context lean.

## macOS (`gpui_platform_macos 0.3.0`)

- **Traffic light vertical alignment (`src/main.rs`)**:
  - `MacWindowState::move_traffic_light` sizes `NSTitlebarContainerView` to `button_height + 2 * y` and sets each standard button's `origin.y = y` (vertically centered in that container).
  - With the ~16pt standard `NSWindowButton` frame height (12pt dot + 2pt top/bottom padding), `traffic_light_position = point(px(12.), px(9.5))` yields a 35pt container and 17.5pt center, matching the 35pt inner row above the 1px bottom border of our 36pt titlebar (`TITLEBAR_HEIGHT`).
  - Keep `traffic_light_position: None` on Windows and Linux so their window chrome is untouched.
- **Dock reopen after closing the last window (`src/main.rs`)**:
  - `QuitMode::Default` resolves to `QuitMode::Explicit` on macOS, so clicking the red close button keeps the app alive in the Dock (expected behavior).
  - `Application::on_reopen` must be registered to open a new window when `cx.windows().is_empty()` and call `cx.activate(true)`.
- **Finder "Open With" / double-click (`src/main.rs`, `src/app.rs`, `packaging/macos/Info.plist.template`)**:
  - LaunchServices does **not** pass opened file paths in `argv[1]`; it delivers percent-encoded `file://` URLs via `application:openURLs:`.
  - Register `Application::on_open_urls` with percent-decoding (`file_url_to_path`, handling spaces and UTF-8/CJK paths) and handle both timings:
    - Cold launch (callback runs before `app.run` closure): buffer paths in `OpenUrlState::Launching` and open them directly in the initial window(s).
    - Late/warm delivery (callback runs after launch): dispatch via `AsyncApp` on the foreground executor; reuse a window where `MdViewApp::is_showing_welcome()` is `true`, otherwise open a new window.
  - Document type associations are declared in `packaging/macos/Info.plist.template` (`CFBundleDocumentTypes`).

## Windows

- **Titlebar drag & double-click (`src/app.rs`)**: `WindowControlArea::Drag` (`HTCAPTION`) natively handles dragging and double-click maximize/restore via `DefWindowProcW`; do not call `window.zoom_window()` manually on double-click on Windows (it unconditionally calls `SW_MAXIMIZE`).
- **CJK font fallback**: Do not rely on `".SystemUIFont"` alone on Windows; prefer `Microsoft YaHei UI` for crisp UI rendering and load core Latin + CJK fonts directly into `usvg::fontdb` instead of scanning all fonts in `%SYSTEMROOT%\Fonts`.
- **External editor launch (`src/editor.rs`)**: Use `CREATE_NO_WINDOW` when spawning CLI wrapper editors (e.g. `code.cmd`, `zed.exe`) to avoid flashing a console window.

## Linux (`gpui_platform_linux 0.3.0`)

- **Window icon & desktop identity (`src/main.rs`, `src/icons.rs`, `packaging/linux/`)**:
  - `open_viewer_window` sets `WindowOptions::app_id = Some("mdview".to_string())`, which invokes `xdg_toplevel::set_app_id("mdview")` on Wayland and sets `WM_CLASS = ("mdview", "mdview")` on X11 — matching `/usr/share/applications/mdview.desktop` (`StartupWMClass=mdview`, `Icon=mdview`). Without `app_id`, Wayland compositors (such as KDE Plasma/KWin) cannot match the desktop entry and fall back to the generic Wayland `W` icon.
  - On Linux/FreeBSD, `open_viewer_window` also passes a cached `128×128` RGBA image decoded from embedded `assets/icon.png` via `WindowOptions::icon` (`crate::icons::window_icon`) so X11 windows populate `_NET_WM_ICON` (~64 KiB, well under X11's 256 KiB baseline request limit) even when launched outside a `.deb`/`.rpm` install.
  - `.deb` / `.rpm` post-install scripts touch `/usr/share/icons/hicolor` in addition to running `gtk-update-icon-cache` so Qt/KDE icon caches also invalidate when GTK tools are absent.

## Images & Network Support

- `src/main.rs` configures `.with_http_client(Arc::new(MdViewHttpClient::new()))` (`src/net.rs`), backed by `ureq` (`rustls` + `webpki-roots` + `proxy-from-env`), strictly allowing only `http://` / `https://` URLs with max 8 concurrent requests, 32 MiB per-response read cap, and a bounded LRU cache (`64` entries / `16 MB`).
- `resolve_local_image_path` (`src/render.rs`) handles local file paths; remote `http://` / `https://` images render via GPUI's `img(SharedUri)` when `config.load_remote_images` is `true` (default) and degrade to `[alt]` placeholder cards when disabled or offline.
- Inline images mixed with prose text inside paragraphs degrade to clickable links in `push_image_as_inline` (`src/markdown.rs`).
