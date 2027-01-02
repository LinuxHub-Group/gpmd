# Platform & GPUI Notes

Known platform-specific quirks and GPUI `0.3.0` behaviors for `mdview`. Read this document only when modifying OS integration, window chrome, packaging, or media loading — keeping these notes out of `AGENT.md` keeps default session context lean.

## macOS (`gpui_platform_macos 0.3.0`)

- **Traffic light vertical alignment (`src/main.rs`)**:
  - `MacWindowState::move_traffic_light` sizes `NSTitlebarContainerView` to `button_height + 2 * y` and sets each standard button's `origin.y = y` (vertically centered in that container).
  - With the ~16pt standard `NSWindowButton` frame height (12pt dot + 2pt top/bottom padding), `traffic_light_position = point(px(12.), px(9.5))` yields a 35pt container and 17.5pt center, matching the 35pt inner row above the 1px bottom border of our 36pt titlebar (`TITLEBAR_HEIGHT`).
  - Keep `traffic_light_position: None` on Windows and Linux so their window chrome is untouched.
  - Horizontal spacing: GPUI preserves AppKit's button spacing. The green dot can reach x=72pt (144 backing pixels at 2×). `titlebar_controls_start` in `src/app.rs` starts the sidebar hit box at 84pt and also positions the menu dropdowns. Check the hover background and File menu alignment at Default and More Space, and after leaving full screen.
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

## Workspace field checks

Use **disposable copies** and a normal user account. Record the commit, OS/build, architecture, input method or storage provider, filesystem, display scale, and the exact operation and message. Never attach private note contents or recovery records to a public issue. Run `cargo test --locked` and `cargo clippy --locked --all-targets -- -D warnings` separately from these interactive checks.

1. **Native input.** In a new library, use the Windows and macOS Chinese, Japanese and Korean IMEs in New Note, search, Split and Source. Compose after `🙂` and a tab, across a soft wrap, then after scrolling and resizing. Check the underline, candidate location on the active line and readable glyphs at two scale factors. Backspace must edit the composition; Esc must cancel it without closing the dialog; Enter must commit once, not submit the dialog or add a newline. Undo must restore the original selection. On Windows check the dialog and source fonts separately, including an explicit monospace font.
2. **Clipboard and drop.** With a writable `.md` in the open folder, paste a screenshot (Windows `Win+Shift+S`, macOS `Cmd+Ctrl+Shift+4`, Linux an `image/png` clipboard). Drop a local image as a second reference. Check preview before saving, remove one reference and save. Only the remaining image should appear in `assets/`. Reopen, verify bytes or decoded pixels, then repeat with undo and discard. Plain-text paste must not create a file. An empty clipboard must not replace a selection.
3. **Local control.** Start with a BOM/CRLF file and a second note. Save, rename, move to Trash, recover as a copy and compare bytes. Check history and verify there are no new `mdview-recover-*` folders after routine successes. Edit externally with a same-size replacement while dirty; Save must not silently overwrite it. Verify both versions before retrying.
4. **Provider matrix.** Repeat the control on fully downloaded and online-only OneDrive, iCloud Drive and Dropbox paths, with normal antivirus scanning, then on WSL, SMB and FUSE mounts where available. Test a junction/symlink separately: redirection must not permit writes. Hold a competing Windows deny-delete handle, release it and retry after verifying disk state. Record refusals separately from data loss. If notifications are missing, refresh manually. On uncertain publication preserve the named transaction folder, compare the original and Recovery, and use a regular local copy. Never disable protection or force a non-atomic overwrite to pass this check.

5. **Window restore.** Open a folder and a note outside it. Expand two nested folders, collapse the root, switch to Split and move to a distinct line. Quit normally, then launch without a path. Check placement, sidebar, tabs, preview and source position, including after unplugging a second monitor or changing display scale. Check that an explicit path wins and that turning off Restore Session returns to Home. A forced OS shutdown is not a normal close: GPUI 0.3 limits its quit-handler wait to 200 ms.
6. **File selection and saves.** Open same-named notes inside and outside the library. Edit both, then hover and click the inactive note's M in Files. Check that only that file changes on disk and the current note and its unsaved text stay in place. Repeat after modifying the inactive note externally: the save must fail without overwriting either note. Switch folders and then close the folder; tabs must stay open. Check PDF and hidden filenames under Show All, Markdown Only, and Name search.

7. **Text antialiasing.** On Windows and Linux, compare the same Chinese, Latin and code samples at 100% and a fractional scale in light and dark themes. Change Settings → Appearance → Text Rendering with two windows open. Check that both repaint, then restart and verify the preference in Help → About. `Auto` can match an explicit mode; GPUI 0.3 also falls back to grayscale when subpixel blending is unavailable. This switch controls antialiasing, not DirectWrite's independent glyph rendering mode. On macOS verify that no unsupported switch appears.

8. **Windows rich paste.** Open the [offline HTML sample](fixtures/clipboard.html) locally and copy each box separately. In Source, paste with `Ctrl+V`, undo once and compare `Ctrl+Shift+V`. Check code indentation, `&&` and `<` in the first box. The second should keep three columns, an empty cell and the literal pipe. The third should fall back to plain text when the source advertises merged cells. Repeat the tables in Excel and record the application versions. The converter tests share this fixture but cannot verify native clipboard negotiation.
9. **PDF attachments.** Drop a small local PDF into the source pane of a note inside the open folder. Check that a draft does not publish it. Remove the link and save: no PDF should appear. Insert again and save with the link intact. Verify the file bytes in `assets/` and require an explicit action before launching a separate reader.
10. **Reading and recovery.** Try the [reading fixtures](reading-bench.md#disposable-fixtures) with a wide and a stacked Split view. Scroll both ways, switch views and tabs, then reopen the session. Check that following a scroll does not change a selection. While saving to slow storage, continue typing. The disk must contain only the requested snapshot; later edits must stay marked `M`. Verify the corresponding draft, then restore a history entry as a new file and check the original is unchanged.

Implementation notes: Windows mutation handles allow read/delete sharing but deny competing writes. Directory handles request traverse access so denying delete sharing actually pins the path. Keep Unix flags target-specific: Linux ARM and x86 differ; Darwin's `O_NOFOLLOW_ANY` must not be combined with `O_NOFOLLOW`.

## Images & Offline-First Behavior

- `resolve_local_image_path` (`src/render.rs`) intentionally returns `None` for `http://`, `https://`, and `data:` URLs so `mdview` stays offline-first; remote images render as placeholder cards showing `[alt]` and the raw URL.
- `src/main.rs` does not configure `.with_http_client(...)`, so GPUI uses `NullHttpClient` and cannot fetch remote URLs.
- Inline images inside paragraphs degrade to clickable links in `push_image_as_inline` (`src/markdown.rs`).
