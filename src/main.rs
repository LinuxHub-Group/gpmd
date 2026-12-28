#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Entry point for `mdview` — a lightweight, read-only, Zed-styled Markdown viewer built with GPUI.

mod about;
mod app;
mod diagram;
mod icons;
mod inline_math;
mod render;
mod scrollbar;
mod selectable_text;
mod settings;

use std::path::PathBuf;

use gpui::{
    point, px, size, App, AppContext, Bounds, TaskExt, TitlebarOptions, WindowBounds,
    WindowDecorations, WindowOptions,
};
use gpui_platform::application;

use mdview::config::AppConfig;

use crate::app::{bind_keys, MdViewApp, Quit};
use crate::icons::Icons;

fn parse_cli_arg() -> Option<PathBuf> {
    let arg = std::env::args_os().nth(1)?;
    if let Some(s) = arg.to_str() {
        match s {
            "-h" | "--help" => {
                println!(
                    "mdview {} — Lightweight, read-only, Zed-styled Markdown viewer\n\n\
                     USAGE:\n    mdview [FILE.md]\n\n\
                     OPTIONS:\n    -h, --help       Show this help message\n    -V, --version    Show version",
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

fn main() {
    let initial_path = parse_cli_arg();

    application().with_assets(Icons).run(move |cx: &mut App| {
        let initial_config = AppConfig::load();
        bind_keys(cx, &initial_config.keybindings);
        cx.on_action(|_: &Quit, cx| cx.quit());

        let bounds = Bounds::centered(None, size(px(1060.), px(760.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("mdview".into()),
                appears_transparent: true,
                traffic_light_position: Some(point(px(12.), px(12.))),
            }),
            window_decorations: Some(WindowDecorations::Client),
            focus: true,
            ..Default::default()
        };

        let path = initial_path.clone();
        cx.open_window(options, move |window, cx| {
            cx.new(|cx| MdViewApp::new(path, window, cx))
        })
        .detach_and_log_err(cx);

        cx.activate(true);
    });
}
