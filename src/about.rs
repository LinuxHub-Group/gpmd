//! Centered About and Keyboard Shortcuts modals matching the Zed-inspired design language.

use std::rc::Rc;

use gpui::{
    div, img, point, prelude::*, px, relative, rgba, AnyElement, App, BoxShadow, FontWeight,
    MouseButton, SharedString, Window,
};
use mdview::keybindings::{KeyAction, Keybindings};
use mdview::theme::Theme;

use crate::icons::{icon_svg, Icon, APP_ICON_PATH};
use crate::render::hsla_from_rgb;

/// Canonical GitHub repository URL for `mdview`.
pub const GITHUB_REPO_URL: &str = "https://github.com/Xakura/mdview";

/// GitHub Issues URL for reporting bugs or requesting features.
pub const GITHUB_ISSUES_URL: &str = "https://github.com/Xakura/mdview/issues";

/// Package version compiled into the binary.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Product description shown beneath the app name and version.
const APP_DESCRIPTION: &str =
    "A native local Markdown knowledge base with compact file tabs, linked reading and editing panes, GitHub-style alerts, expanded HTML summaries, a shared tab cache and read-only previews for text, images and simple SVG drawings.";

/// GPUI version displayed in the About metadata card.
pub const GPUI_VERSION: &str = "0.3.0";

/// Which Help-menu modal dialog is currently open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelpModal {
    About,
    Shortcuts,
}

/// Single keyboard shortcut row displayed inside the Keyboard Shortcuts modal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortcutRow {
    pub label: &'static str,
    /// Empty for instructional text that has no keyboard binding.
    pub keys: Vec<String>,
}

/// Section grouping related keyboard shortcuts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortcutGroup {
    pub title: &'static str,
    pub rows: Vec<ShortcutRow>,
}

/// Returns every keyboard shortcut active in `mdview`, reflecting user customizations in
/// `keybindings` and formatted for the target OS.
pub fn shortcut_groups(keybindings: &Keybindings, is_macos: bool) -> Vec<ShortcutGroup> {
    let mod_key = if is_macos { "Cmd" } else { "Ctrl" };
    let action = |action: KeyAction| ShortcutRow {
        label: action.label(),
        keys: vec![keybindings.display_for_os(action, is_macos)],
    };
    let with_alias = |binding: KeyAction, alias: &str, label: &str| {
        let mut row = action(binding);
        if !keybindings.is_overridden(binding) && !keybindings.is_keystroke_in_use(alias, is_macos)
        {
            row.keys.push(label.into());
        }
        row
    };
    let zoom_plus = if is_macos { "cmd-+" } else { "ctrl-+" };

    vec![
        ShortcutGroup {
            title: "NOTES & LIBRARY",
            rows: vec![
                action(KeyAction::NewNote),
                action(KeyAction::NewFolder),
                action(KeyAction::OpenFile),
                ShortcutRow {
                    label: "A launch path takes priority. If it fails, close Home to keep the last session.",
                    keys: Vec::new(),
                },
                action(KeyAction::SaveNote),
                ShortcutRow {
                    label: "Save again if M remains. Shutdown backups of newer edits are best effort.",
                    keys: Vec::new(),
                },
                ShortcutRow {
                    label: "Drafts: queued after 600 ms idle or 2 seconds of continuous typing.",
                    keys: Vec::new(),
                },
                ShortcutRow {
                    label: "A line above the filename marks the active tab. Click M on a tab, in the sidebar or in the file switcher to save.",
                    keys: Vec::new(),
                },
                action(KeyAction::CloseNote),
                action(KeyAction::Back),
                action(KeyAction::Forward),
                action(KeyAction::Recovery),
                ShortcutRow {
                    label: "Recovery: expand a path for older copies. Dismiss keeps the draft and restores focus.",
                    keys: Vec::new(),
                },
                ShortcutRow {
                    label: "Save copy uses a new name and keeps the BOM and line endings.",
                    keys: Vec::new(),
                },
                action(KeyAction::EditFile),
                action(KeyAction::ReloadFile),
            ],
        },
        ShortcutGroup {
            title: "SOURCE EDITOR",
            rows: vec![
                action(KeyAction::CycleView),
                ShortcutRow {
                    label: "Split: scroll either pane. Preview waits for a short pause; Save does not.",
                    keys: Vec::new(),
                },
                ShortcutRow {
                    label: "Undo",
                    keys: vec![format!("{mod_key}+Z")],
                },
                ShortcutRow {
                    label: "Redo",
                    keys: vec![format!("{mod_key}+Shift+Z"), format!("{mod_key}+Y")],
                },
                ShortcutRow {
                    label: "Indent / outdent",
                    keys: vec!["Tab".into(), "Shift+Tab".into()],
                },
                ShortcutRow {
                    label: "Select all",
                    keys: vec![format!("{mod_key}+A")],
                },
                ShortcutRow {
                    label: "Cut selected text",
                    keys: vec![format!("{mod_key}+X")],
                },
                ShortcutRow {
                    label: "Paste text or image; Windows converts simple HTML and unmerged tables",
                    keys: vec![format!("{mod_key}+V")],
                },
                ShortcutRow {
                    label: "Paste as plain text",
                    keys: vec![format!("{mod_key}+Shift+V")],
                },
                ShortcutRow {
                    label: "Paste table: bottom-left, up to 10,000 cells / 1 MiB. Attach images or PDFs beside it.",
                    keys: Vec::new(),
                },
            ],
        },
        ShortcutGroup {
            title: "VIEW & NAVIGATION",
            rows: vec![
                action(KeyAction::ToggleOutline),
                #[cfg(target_os = "macos")]
                ShortcutRow {
                    label: "The sidebar button sits to the right of the macOS window controls.",
                    keys: Vec::new(),
                },
                ShortcutRow {
                    label: "View → Jump to Heading lists chapters. Find also locates alert titles.",
                    keys: Vec::new(),
                },
                action(KeyAction::ToggleTheme),
                action(KeyAction::ToggleCodeWrap),
                ShortcutRow {
                    label: "Preview refreshes reuse highlighting for unchanged code blocks.",
                    keys: Vec::new(),
                },
                with_alias(KeyAction::ZoomIn, zoom_plus, &format!("{mod_key}++")),
                action(KeyAction::ZoomOut),
                action(KeyAction::ResetZoom),
                with_alias(KeyAction::ScrollToTop, "g", "g"),
                with_alias(KeyAction::ScrollToBottom, "shift-g", "Shift+G"),
                ShortcutRow {
                    label: "Page down / up",
                    keys: vec!["PageDown".to_string(), "PageUp".to_string()],
                },
                ShortcutRow {
                    label: "Scroll down / up",
                    keys: vec!["j / ↓".to_string(), "k / ↑".to_string()],
                },
            ],
        },
        ShortcutGroup {
            title: "FIND & SELECTION",
            rows: vec![
                action(KeyAction::Find),
                ShortcutRow {
                    label: "Find: click within IME text to move, Enter to confirm, Esc to cancel.",
                    keys: Vec::new(),
                },
                ShortcutRow {
                    label: "Extend a preview selection across paragraphs, inline equations, code and tables",
                    keys: vec!["Shift+Click".to_string()],
                },
                ShortcutRow {
                    label: "Back and Forward remember the visible block or source line, not the caret.",
                    keys: Vec::new(),
                },
                action(KeyAction::SearchLibrary),
                ShortcutRow {
                    label: "Find in Files scans saved notes. Turn off Aa to ignore case.",
                    keys: Vec::new(),
                },
                ShortcutRow {
                    label: "Find works in text and code previews. Find in Files searches saved Markdown only.",
                    keys: Vec::new(),
                },
                ShortcutRow {
                    label: "Next / previous match in Find",
                    keys: vec!["Enter".into(), "Shift+Enter".into()],
                },
                ShortcutRow {
                    label: "Copy selected text",
                    keys: vec![format!("{mod_key}+C")],
                },
            ],
        },
        ShortcutGroup {
            title: "APP",
            rows: vec![
                ShortcutRow {
                    label: "File switcher: choose a file, open it or cancel",
                    keys: vec!["↑ / ↓".into(), "Enter".into(), "Esc".into()],
                },
                action(KeyAction::ToggleSettings),
                ShortcutRow {
                    label: "Settings → General → Rendering: toggle line numbers. Source editing supports notes up to 4 MiB.",
                    keys: vec![],
                },
                ShortcutRow {
                    label: "Settings → Shortcuts: scroll or drag the scrollbar, then click a key combination to change it.",
                    keys: Vec::new(),
                },
                ShortcutRow {
                    label: "Close menu, modal, or selection",
                    keys: vec!["Esc".to_string()],
                },
                action(KeyAction::Quit),
            ],
        },
    ]
}

/// Callback invoked to close a Help modal.
pub type ModalCloseCallback = Rc<dyn Fn(&mut Window, &mut App)>;

/// Callback invoked to open an external URL in the system browser.
pub type OpenUrlCallback = Rc<dyn Fn(&'static str, &mut Window, &mut App)>;

/// Renders the centered About `mdview` modal dialog.
pub fn render_about_modal(
    theme: Theme,
    antialiasing: mdview::config::TextAntialiasing,
    on_close: ModalCloseCallback,
    on_open_url: OpenUrlCallback,
) -> AnyElement {
    let chrome = theme.chrome;
    let on_close_footer = Rc::clone(&on_close);
    let on_open_repo = Rc::clone(&on_open_url);
    let on_open_issues = on_open_url;

    let meta_row = |label: &'static str, value: AnyElement| {
        div()
            .w_full()
            .px(px(14.))
            .py(px(9.))
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .text_size(px(12.))
            .child(div().text_color(hsla_from_rgb(chrome.text_muted)).child(label))
            .child(value)
    };

    let meta_divider = || {
        div()
            .w_full()
            .h(px(1.))
            .bg(hsla_from_rgb(chrome.border_subtle))
    };

    let body = div()
        .w_full()
        .px(px(22.))
        .pt(px(24.))
        .pb(px(18.))
        .bg(hsla_from_rgb(chrome.panel_bg))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(10.))
        .child(
            img(SharedString::from(APP_ICON_PATH))
                .w(px(68.))
                .h(px(68.))
                .rounded(px(14.))
                .flex_shrink_0(),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .mt(px(2.))
                .child(
                    div()
                        .text_size(px(20.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(hsla_from_rgb(chrome.text))
                        .child("mdview"),
                )
                .child(
                    div()
                        .px(px(7.))
                        .py(px(2.))
                        .rounded(px(999.))
                        .border_1()
                        .border_color(hsla_from_rgb(chrome.border))
                        .bg(hsla_from_rgb(chrome.titlebar_bg))
                        .text_size(px(11.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(hsla_from_rgb(chrome.accent))
                        .child(format!("v{APP_VERSION}")),
                ),
        )
        .child(
            div()
                .text_size(px(12.5))
                .text_color(hsla_from_rgb(chrome.text_muted))
                .child(APP_DESCRIPTION),
        )
        .child(
            div()
                .w_full()
                .mt(px(10.))
                .rounded(px(6.))
                .border_1()
                .border_color(hsla_from_rgb(chrome.border_subtle))
                .bg(hsla_from_rgb(chrome.titlebar_bg))
                .flex()
                .flex_col()
                .child(meta_row(
                    "Storage profile",
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(hsla_from_rgb(chrome.text))
                        .child(mdview::config::StorageProfile::current().directory_name())
                        .into_any_element(),
                ))
                .when(crate::settings::HAS_TEXT_ANTIALIASING, |el| {
                    el.child(meta_divider()).child(meta_row(
                        "Text antialiasing preference",
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(hsla_from_rgb(chrome.text))
                            .child(antialiasing.label())
                            .into_any_element(),
                    ))
                })
                .child(meta_divider())
                .child(meta_row(
                    "License",
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(hsla_from_rgb(chrome.text))
                        .child("MIT License")
                        .into_any_element(),
                ))
                .child(meta_divider())
                .child(meta_row(
                    "Built with",
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(hsla_from_rgb(chrome.text))
                        .child(format!("Rust & GPUI {GPUI_VERSION}"))
                        .into_any_element(),
                ))
                .child(meta_divider())
                .child(meta_row(
                    "Repository",
                    div()
                        .id("about-github-link")
                        .px(px(6.))
                        .py(px(2.))
                        .mx(px(-6.))
                        .rounded(px(4.))
                        .cursor_pointer()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(hsla_from_rgb(chrome.accent))
                        .hover(move |s| s.bg(hsla_from_rgb(chrome.hover_bg)))
                        .on_click(move |_, window, cx| {
                            on_open_repo(GITHUB_REPO_URL, window, cx);
                        })
                        .child("github.com/Xakura/mdview")
                        .into_any_element(),
                )),
        )
        .into_any_element();

    let footer = div()
        .w_full()
        .px(px(18.))
        .py(px(12.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .rounded_b(px(7.))
        .bg(hsla_from_rgb(chrome.titlebar_bg))
        .border_t_1()
        .border_color(hsla_from_rgb(chrome.border_subtle))
        .child(
            div()
                .id("about-issues-link")
                .px(px(6.))
                .py(px(4.))
                .mx(px(-6.))
                .rounded(px(4.))
                .cursor_pointer()
                .text_size(px(11.5))
                .text_color(hsla_from_rgb(chrome.text_muted))
                .hover(move |s| {
                    s.bg(hsla_from_rgb(chrome.hover_bg))
                        .text_color(hsla_from_rgb(chrome.text))
                })
                .on_click(move |_, window, cx| {
                    on_open_issues(GITHUB_ISSUES_URL, window, cx);
                })
                .child("Report an Issue"),
        )
        .child(close_button("about-close-footer-btn", theme, on_close_footer))
        .into_any_element();

    modal_shell(
        "about-modal",
        420.,
        None,
        "About mdview",
        "Version, license, and project links",
        theme,
        on_close,
        div()
            .id("about-modal-body")
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .child(body)
            .into_any_element(),
        footer,
    )
}

/// Renders the centered Keyboard Shortcuts reference modal listing all active bindings.
pub fn render_shortcuts_modal(
    theme: Theme,
    keybindings: &Keybindings,
    on_close: ModalCloseCallback,
) -> AnyElement {
    let chrome = theme.chrome;
    let on_close_footer = Rc::clone(&on_close);
    let groups = shortcut_groups(keybindings, cfg!(target_os = "macos"));

    let mut body = div()
        .id("shortcuts-modal-body")
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_y_scroll()
        .px(px(18.))
        .py(px(14.))
        .bg(hsla_from_rgb(chrome.panel_bg))
        .flex()
        .flex_col()
        .gap(px(14.));

    for group in groups {
        let mut rows_card = div()
            .w_full()
            .rounded(px(6.))
            .border_1()
            .border_color(hsla_from_rgb(chrome.border_subtle))
            .bg(hsla_from_rgb(chrome.titlebar_bg))
            .flex()
            .flex_col();

        for (ix, row) in group.rows.into_iter().enumerate() {
            if ix > 0 {
                rows_card = rows_card.child(
                    div()
                        .w_full()
                        .h(px(1.))
                        .bg(hsla_from_rgb(chrome.border_subtle)),
                );
            }

            let is_hint = row.keys.is_empty();
            let mut keycaps = div()
                .max_w(relative(1.0))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(4.));

            for (key_ix, key_label) in row.keys.into_iter().enumerate() {
                if key_ix > 0 {
                    keycaps = keycaps.child(
                        div()
                            .text_size(px(10.5))
                            .text_color(hsla_from_rgb(chrome.text_muted))
                            .child("/"),
                    );
                }
                keycaps = keycaps.child(keycap_badge(key_label, theme));
            }

            rows_card = rows_card.child(
                div()
                    .w_full()
                    .px(px(12.))
                    .py(px(7.))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        div()
                            .min_w_0()
                            .text_size(px(12.))
                            .text_color(hsla_from_rgb(if is_hint {
                                chrome.text_muted
                            } else {
                                chrome.text
                            }))
                            .child(row.label),
                    )
                    .when(!is_hint, |row| row.child(keycaps)),
            );
        }

        body = body.child(
            div()
                .w_full()
                .flex_shrink_0()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .px(px(2.))
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(hsla_from_rgb(chrome.text_muted))
                        .child(group.title),
                )
                .child(rows_card),
        );
    }

    let footer = div()
        .w_full()
        .px(px(18.))
        .py(px(12.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .rounded_b(px(7.))
        .bg(hsla_from_rgb(chrome.titlebar_bg))
        .border_t_1()
        .border_color(hsla_from_rgb(chrome.border_subtle))
        .child(
            div()
                .text_size(px(11.5))
                .text_color(hsla_from_rgb(chrome.text_muted))
                .child("Right-click in the document for quick actions."),
        )
        .child(close_button(
            "shortcuts-close-footer-btn",
            theme,
            on_close_footer,
        ))
        .into_any_element();

    modal_shell(
        "shortcuts-modal",
        500.,
        Some(560.),
        "Keyboard Shortcuts",
        "Notes, editing and navigation",
        theme,
        on_close,
        body.into_any_element(),
        footer,
    )
}

#[allow(clippy::too_many_arguments)]
fn modal_shell(
    id_prefix: &'static str,
    width_px: f32,
    height_px: Option<f32>,
    title: &'static str,
    subtitle: &'static str,
    theme: Theme,
    on_close: ModalCloseCallback,
    body: AnyElement,
    footer: AnyElement,
) -> AnyElement {
    let chrome = theme.chrome;
    let on_close_backdrop = Rc::clone(&on_close);
    let on_close_backdrop_right = Rc::clone(&on_close);
    let on_close_header = on_close;

    let modal_shadows = vec![
        BoxShadow {
            color: rgba(0x0000005C).into(),
            offset: point(px(0.), px(18.)),
            blur_radius: px(44.),
            spread_radius: px(-4.),
            inset: false,
        },
        BoxShadow {
            color: rgba(0x00000033).into(),
            offset: point(px(0.), px(4.)),
            blur_radius: px(12.),
            spread_radius: px(0.),
            inset: false,
        },
    ];

    let mut card = div()
        .id(SharedString::from(format!("{id_prefix}-surface")))
        .relative()
        .w(px(width_px))
        .max_w(relative(1.0))
        .max_h(relative(1.0))
        .rounded(px(8.))
        .border_1()
        .border_color(hsla_from_rgb(chrome.border))
        .bg(hsla_from_rgb(chrome.menu_bg))
        .shadow(modal_shadows)
        .overflow_hidden()
        .flex()
        .flex_col()
        .text_color(hsla_from_rgb(chrome.text))
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        })
        .on_mouse_down(MouseButton::Right, |_, _, cx| {
            cx.stop_propagation();
        })
        .child(
            div()
                .w_full()
                .min_h(px(52.))
                .flex_shrink_0()
                .px(px(18.))
                .py(px(6.))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .rounded_t(px(7.))
                .bg(hsla_from_rgb(chrome.titlebar_bg))
                .border_b_1()
                .border_color(hsla_from_rgb(chrome.border_subtle))
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(1.))
                        .child(
                            div()
                                .text_size(px(14.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(hsla_from_rgb(chrome.text))
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(hsla_from_rgb(chrome.text_muted))
                                .child(subtitle),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(keycap_badge("Esc".to_string(), theme))
                        .child({
                            let close_group = SharedString::from(format!("{id_prefix}-close-btn"));
                            div()
                                .id(close_group.clone())
                                .group(close_group.clone())
                                .w(px(26.))
                                .h(px(26.))
                                .rounded(px(5.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(move |s| s.bg(hsla_from_rgb(chrome.close_hover_bg)))
                                .on_click(move |_, window, cx| {
                                    on_close_header(window, cx);
                                })
                                .child(
                                    icon_svg(
                                        Icon::WindowClose,
                                        12.,
                                        hsla_from_rgb(chrome.text_muted),
                                    )
                                    .group_hover(close_group, move |s| {
                                        s.text_color(hsla_from_rgb(chrome.close_hover_fg))
                                    }),
                                )
                        }),
                ),
        )
        .child(body)
        .child(footer);

    if let Some(h) = height_px {
        card = card.h(px(h));
    }

    div()
        .id(SharedString::from(format!("{id_prefix}-layer")))
        .absolute()
        .inset_0()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .p(px(20.))
        .occlude()
        .child(
            div()
                .id(SharedString::from(format!("{id_prefix}-backdrop")))
                .absolute()
                .inset_0()
                .size_full()
                .bg(rgba(0x00000080))
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    on_close_backdrop(window, cx);
                })
                .on_mouse_down(MouseButton::Right, move |_, window, cx| {
                    on_close_backdrop_right(window, cx);
                }),
        )
        .child(card)
        .into_any_element()
}

fn keycap_badge(label: String, theme: Theme) -> AnyElement {
    let chrome = theme.chrome;
    div()
        .px(px(6.))
        .py(px(2.))
        .rounded(px(4.))
        .border_1()
        .border_color(hsla_from_rgb(chrome.border_subtle))
        .bg(hsla_from_rgb(chrome.panel_bg))
        .text_size(px(10.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(hsla_from_rgb(chrome.text_muted))
        .child(label)
        .into_any_element()
}

fn close_button(id: &'static str, theme: Theme, on_close: ModalCloseCallback) -> AnyElement {
    let chrome = theme.chrome;
    div()
        .id(id)
        .px(px(14.))
        .py(px(5.))
        .rounded(px(5.))
        .border_1()
        .border_color(hsla_from_rgb(chrome.border))
        .bg(hsla_from_rgb(chrome.panel_bg))
        .cursor_pointer()
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(hsla_from_rgb(chrome.text))
        .hover(move |s| s.bg(hsla_from_rgb(chrome.hover_bg)))
        .on_click(move |_, window, cx| {
            on_close(window, cx);
        })
        .child("Close")
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys_for<'a>(rows: &'a [ShortcutRow], label: &str) -> &'a [String] {
        &rows.iter().find(|row| row.label == label).unwrap().keys
    }

    #[test]
    fn shortcut_groups_cover_all_bound_actions() {
        let kb = Keybindings::default();
        let groups = shortcut_groups(&kb, false);
        let labels: Vec<&str> = groups
            .iter()
            .flat_map(|g| g.rows.iter().map(|r| r.label))
            .collect();
        for action in KeyAction::ALL {
            let count = labels
                .iter()
                .filter(|&&label| label == action.label())
                .count();
            assert_eq!(count, 1, "expected exactly one shortcut for {action:?}");
        }
        for expected in [
            "Next / previous match in Find",
            "Page down / up",
            "Scroll down / up",
            "Copy selected text",
            "Close menu, modal, or selection",
        ] {
            assert!(labels.contains(&expected), "missing shortcut: {expected}");
        }
    }

    #[test]
    fn source_editing_shortcuts_use_platform_keys_and_explain_table_paste() {
        for (is_macos, modifier) in [(false, "Ctrl"), (true, "Cmd")] {
            let source = shortcut_groups(&Keybindings::default(), is_macos)
                .into_iter()
                .find(|group| group.title == "SOURCE EDITOR")
                .unwrap();
            assert_eq!(keys_for(&source.rows, "Undo"), &[format!("{modifier}+Z")]);
            assert!(keys_for(&source.rows, "Redo").contains(&format!("{modifier}+Shift+Z")));
            assert_eq!(
                keys_for(&source.rows, "Indent / outdent"),
                &["Tab", "Shift+Tab"]
            );
            assert!(source.rows.iter().any(|row| {
                row.label.contains("Paste table")
                    && row.label.contains("bottom-left")
                    && row.keys.is_empty()
            }));
        }
    }

    #[test]
    fn overridden_library_action_takes_precedence_over_navigation_alias() {
        let mut kb = Keybindings::default();
        kb.set(KeyAction::SearchLibrary, "g", false).unwrap();
        let rows: Vec<_> = shortcut_groups(&kb, false)
            .into_iter()
            .flat_map(|group| group.rows)
            .collect();
        assert_eq!(keys_for(&rows, KeyAction::SearchLibrary.label()), &["G"]);
        assert_eq!(keys_for(&rows, KeyAction::ScrollToTop.label()), &["Home"]);
    }

    #[test]
    fn shortcut_groups_use_platform_modifier_labels_and_reflect_custom_overrides() {
        let mut kb = Keybindings::default();
        let linux_keys: Vec<String> = shortcut_groups(&kb, false)
            .into_iter()
            .flat_map(|g| g.rows)
            .flat_map(|r| r.keys)
            .collect();
        assert!(linux_keys.iter().any(|k| k == "Ctrl+O"));
        assert!(linux_keys.iter().any(|k| k == "Ctrl+E"));
        assert!(linux_keys.iter().any(|k| k == "Ctrl+F"));
        assert!(!linux_keys.iter().any(|k| k.contains("Cmd")));

        let mac_keys: Vec<String> = shortcut_groups(&kb, true)
            .into_iter()
            .flat_map(|g| g.rows)
            .flat_map(|r| r.keys)
            .collect();
        assert!(mac_keys.iter().any(|k| k == "Cmd+O"));
        assert!(mac_keys.iter().any(|k| k == "Cmd+E"));
        assert!(mac_keys.iter().any(|k| k == "Cmd+F"));
        assert!(!mac_keys.iter().any(|k| k.contains("Ctrl")));

        kb.set(KeyAction::EditFile, "ctrl-shift-e", false).unwrap();
        let custom_keys: Vec<String> = shortcut_groups(&kb, false)
            .into_iter()
            .flat_map(|g| g.rows)
            .flat_map(|r| r.keys)
            .collect();
        assert!(custom_keys.iter().any(|k| k == "Ctrl+Shift+E"));
        assert!(!custom_keys.iter().any(|k| k == "Ctrl+E"));
    }

    #[test]
    fn metadata_constants_match_package_and_repo() {
        assert!(APP_DESCRIPTION.contains("native local Markdown knowledge base"));
        assert_eq!(APP_VERSION, env!("CARGO_PKG_VERSION"));
        assert!(!APP_VERSION.is_empty());
        assert_eq!(GITHUB_REPO_URL, "https://github.com/Xakura/mdview");
        assert_eq!(GITHUB_ISSUES_URL, "https://github.com/Xakura/mdview/issues");
    }
}
