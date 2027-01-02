#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Entry point for `mdview` — a native, folder-based Markdown knowledge base.

mod about;
mod app;
mod diagram;
mod icons;
mod inline_math;
mod note_input;
mod paste;
mod render;
mod scrollbar;
mod search_highlights;
mod selectable_text;
mod settings;
mod watch;

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use gpui::{
    point, px, size, App, AppContext, AsyncApp, Bounds, TaskExt, TitlebarOptions, WindowBounds,
    WindowDecorations, WindowOptions,
};
use gpui_platform::application;
use mdview::config::{AppConfig, StorageProfile};

use crate::app::{MdViewApp, PendingOpen, Session};
use crate::icons::Icons;

/// Coordinates macOS `application:openURLs:` events across cold launch (before `run` fires)
/// and warm/late delivery (after `on_finish_launching` has created the `App`).
enum OpenUrlState {
    Launching(Vec<PathBuf>),
    Launched(AsyncApp),
}

fn launch_options(
    mut args: impl Iterator<Item = std::ffi::OsString>,
) -> (StorageProfile, Option<std::ffi::OsString>) {
    match args.next() {
        Some(flag) if flag == "--legacy-profile" => (StorageProfile::Reader, args.next()),
        other => (StorageProfile::Workspace, other),
    }
}

fn parse_cli_arg() -> Option<PathBuf> {
    let (profile, arg) = launch_options(std::env::args_os().skip(1));
    profile.select().expect("select storage before startup");
    let arg = arg?;
    if let Some(s) = arg.to_str() {
        match s {
            "-h" | "--help" => {
                println!(
                    "mdview {} — Local Markdown knowledge base\n\n\
                     USAGE:\n    mdview [--legacy-profile] [FILE | FOLDER]\n\n\
                     OPTIONS:\n    --legacy-profile  Use the original mdview settings, shelf and drafts instead of mdview-workspace\n    -h, --help        Show this help message\n    -V, --version     Show version",
                    env!("CARGO_PKG_VERSION")
                );
                std::process::exit(0);
            }
            "-V" | "--version" => {
                println!("mdview {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            _ => {}
        }
    }
    Some(PathBuf::from(arg))
}

fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn percent_decode(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if input[i] == b'%' && i + 2 < input.len() {
            if let (Some(hi), Some(lo)) = (hex_val(input[i + 1]), hex_val(input[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(input[i]);
        i += 1;
    }
    out
}

/// Converts a `file://` URL (as delivered by macOS `application:openURLs:`) into a local
/// [`PathBuf`], decoding percent-encoded UTF-8 sequences such as spaces and CJK characters.
fn file_url_to_path(url: &str) -> Option<PathBuf> {
    let rest = url
        .strip_prefix("file://localhost")
        .or_else(|| url.strip_prefix("file://"))?;
    if !rest.starts_with('/') {
        return None;
    }
    let encoded_path = rest.split(['?', '#']).next().unwrap_or(rest);
    let bytes = percent_decode(encoded_path.as_bytes());
    if bytes.is_empty() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        Some(PathBuf::from(OsString::from_vec(bytes)))
    }
    #[cfg(not(unix))]
    {
        String::from_utf8(bytes).ok().map(PathBuf::from)
    }
}

fn open_viewer_window(initial_path: Option<PathBuf>, cx: &mut App) {
    if initial_path.is_some() {
        create_window(initial_path, AppConfig::load(), None, cx);
        return;
    }
    // Read only bounded local metadata before choosing the window bounds.
    // A late Finder open takes precedence over the implicit startup window.
    cx.spawn(async move |cx| {
        let (config, session) = cx
            .background_executor()
            .spawn(async {
                let config = AppConfig::load();
                let session = config.restore_session.then(Session::load).flatten();
                (config, session)
            })
            .await;
        cx.update(|cx| {
            if cx.windows().is_empty() {
                create_window(None, config, session, cx);
                cx.activate(true);
            }
        });
    })
    .detach();
}

fn create_window(
    initial_path: Option<PathBuf>,
    config: AppConfig,
    session: Option<Session>,
    cx: &mut App,
) {
    let placement = session.as_ref().and_then(|s| s.window_bounds(cx));
    let options = WindowOptions {
        display_id: placement.map(|(_, display)| display),
        window_bounds: Some(placement.map(|(bounds, _)| bounds).unwrap_or_else(|| {
            WindowBounds::Windowed(Bounds::centered(None, size(px(1060.), px(760.)), cx))
        })),
        titlebar: Some(TitlebarOptions {
            title: Some("mdview".into()),
            appears_transparent: true,
            // On macOS, GPUI sizes `NSTitlebarContainerView` to `button_height + 2 * y`
            // (~16pt standard button frame). `y = 9.5pt` centers the traffic lights at
            // 17.5pt, matching the 35pt inner row above the 1px border of our 36pt titlebar.
            // Kept `None` on Windows/Linux so their window chrome is untouched.
            traffic_light_position: if cfg!(target_os = "macos") {
                Some(point(px(12.), px(9.5)))
            } else {
                None
            },
        }),
        window_decorations: Some(WindowDecorations::Client),
        focus: true,
        ..Default::default()
    };

    // Explicit files can be read while GPUI initializes the native window.
    // No-path launches still validate and restore only the saved active tab.
    let pending = initial_path.map(|path| PendingOpen::initial(path, &config, cx));
    cx.open_window(options, move |window, cx| {
        cx.new(|cx| MdViewApp::new(pending, config, session, window, cx))
    })
    .detach_and_log_err(cx);
}

fn open_paths_in_app(async_app: &AsyncApp, paths: Vec<PathBuf>) {
    let app = async_app.clone();
    async_app
        .foreground_executor()
        .spawn(async move {
            app.update(|cx| {
                let mut iter = paths.into_iter();
                if let Some(first) = iter.next() {
                    // Reuse an existing Welcome window (for example when macOS delivers
                    // `application:openURLs:` immediately after `applicationDidFinishLaunching:`).
                    let welcome_window = cx
                        .windows()
                        .into_iter()
                        .filter_map(|handle| handle.downcast::<MdViewApp>())
                        .find(|handle| {
                            handle
                                .read_with(cx, |view, _| view.is_showing_welcome())
                                .unwrap_or(false)
                        });

                    if let Some(handle) = welcome_window {
                        let _ = handle.update(cx, |view, window, cx| {
                            view.open_path(first, None, window, cx);
                            window.activate_window();
                        });
                    } else {
                        open_viewer_window(Some(first), cx);
                    }
                }
                for path in iter {
                    open_viewer_window(Some(path), cx);
                }
                cx.activate(true);
            });
        })
        .detach();
}

fn main() {
    let initial_path = parse_cli_arg();
    let app = application().with_assets(Icons);

    // Clicking the Dock icon on macOS after closing the last window fires `on_reopen`.
    app.on_reopen(|cx| {
        if cx.windows().is_empty() {
            open_viewer_window(None, cx);
        }
        cx.activate(true);
    });

    // Finder "Open With" / double-click / dropping files onto the Dock icon delivers
    // `file://` URLs via `application:openURLs:` instead of CLI `argv`.
    let open_url_state = Rc::new(RefCell::new(OpenUrlState::Launching(Vec::new())));
    let open_url_state_cb = Rc::clone(&open_url_state);
    app.on_open_urls(move |urls| {
        let paths: Vec<PathBuf> = urls
            .iter()
            .filter_map(|url| file_url_to_path(url))
            .collect();
        if paths.is_empty() {
            return;
        }

        let async_app = {
            let mut state = open_url_state_cb.borrow_mut();
            match &mut *state {
                OpenUrlState::Launching(pending) => {
                    pending.extend(paths);
                    return;
                }
                OpenUrlState::Launched(async_app) => async_app.clone(),
            }
        };

        open_paths_in_app(&async_app, paths);
    });

    app.run(move |cx: &mut App| {
        // Quit is handled per window so unsaved drafts are never bypassed.

        let mut startup_paths: Vec<PathBuf> = initial_path.into_iter().collect();
        {
            let mut state = open_url_state.borrow_mut();
            if let OpenUrlState::Launching(pending) = &mut *state {
                startup_paths.append(pending);
            }
            *state = OpenUrlState::Launched(cx.to_async());
        }

        if startup_paths.is_empty() {
            open_viewer_window(None, cx);
        } else {
            for path in startup_paths {
                open_viewer_window(Some(path), cx);
            }
        }

        cx.activate(true);
    });
}

#[cfg(test)]
mod tests {
    use super::{file_url_to_path, launch_options, StorageProfile};
    use std::path::PathBuf;

    #[test]
    fn workspace_profile_is_default_and_legacy_is_explicit() {
        let parse = |args: &[&str]| launch_options(args.iter().map(Into::into));
        assert_eq!(parse(&[]), (StorageProfile::Workspace, None));
        assert_eq!(
            parse(&["笔记.md"]),
            (StorageProfile::Workspace, Some("笔记.md".into()))
        );
        assert_eq!(
            parse(&["--legacy-profile", "notes"]),
            (StorageProfile::Reader, Some("notes".into()))
        );
    }

    #[test]
    fn file_url_to_path_decodes_spaces_and_cjk() {
        assert_eq!(
            file_url_to_path("file:///Users/alice/notes.md"),
            Some(PathBuf::from("/Users/alice/notes.md"))
        );
        assert_eq!(
            file_url_to_path("file://localhost/Users/alice/My%20Docs/%E4%B8%AD%E6%96%87.md"),
            Some(PathBuf::from("/Users/alice/My Docs/中文.md"))
        );
    }

    #[test]
    fn file_url_to_path_rejects_non_file_urls() {
        assert_eq!(file_url_to_path("https://example.com/a.md"), None);
        assert_eq!(file_url_to_path("file://"), None);
        assert_eq!(file_url_to_path("file://relative/path.md"), None);
    }
}
