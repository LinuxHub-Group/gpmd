//! Centered About and Keyboard Shortcuts modals matching the Zed-inspired design language.

use std::rc::Rc;

use gpui::{
    div, img, point, prelude::*, px, relative, rgba, AnyElement, App, BoxShadow, FontWeight,
    MouseButton, SharedString, Window,
};
use mdview::i18n::Locale;
use mdview::keybindings::{KeyAction, Keybindings};
use mdview::theme::Theme;
use mdview::update::UpdateStatus;

use crate::icons::{icon_svg, Icon, APP_ICON_PATH};
use crate::render::hsla_from_rgb;

/// Canonical GitHub repository URL for `mdview`.
pub const GITHUB_REPO_URL: &str = "https://github.com/LinuxHub-Group/gpmd";

/// GitHub Issues URL for reporting bugs or requesting features.
pub const GITHUB_ISSUES_URL: &str = "https://github.com/LinuxHub-Group/gpmd/issues";

/// Package version compiled into the binary.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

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
    pub keys: Vec<String>,
}

/// Section grouping related keyboard shortcuts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortcutGroup {
    pub title: &'static str,
    pub rows: Vec<ShortcutRow>,
}

/// Returns every keyboard shortcut active in `mdview`, reflecting user customizations in
/// `keybindings` and formatted for the target OS and active `locale`.
pub fn shortcut_groups(
    keybindings: &Keybindings,
    is_macos: bool,
    locale: Locale,
) -> Vec<ShortcutGroup> {
    let t = locale.strings();
    let mod_key = if is_macos { "Cmd" } else { "Ctrl" };
    let action_keys = |action: KeyAction, extra_when_default: Option<&str>| {
        let mut keys = vec![keybindings.display_for_os(action, is_macos)];
        if !keybindings.is_overridden(action) {
            if let Some(extra) = extra_when_default {
                keys.push(extra.to_string());
            }
        }
        keys
    };

    let zoom_plus_alias = format!("{mod_key}++");

    vec![
        ShortcutGroup {
            title: t.shortcuts_group_file,
            rows: vec![
                ShortcutRow {
                    label: locale.action_label(KeyAction::OpenFile),
                    keys: action_keys(KeyAction::OpenFile, None),
                },
                ShortcutRow {
                    label: locale.action_label(KeyAction::EditFile),
                    keys: action_keys(KeyAction::EditFile, None),
                },
                ShortcutRow {
                    label: locale.action_label(KeyAction::ReloadFile),
                    keys: action_keys(KeyAction::ReloadFile, None),
                },
                ShortcutRow {
                    label: locale.action_label(KeyAction::ToggleSettings),
                    keys: action_keys(KeyAction::ToggleSettings, None),
                },
                ShortcutRow {
                    label: locale.action_label(KeyAction::Quit),
                    keys: action_keys(KeyAction::Quit, None),
                },
            ],
        },
        ShortcutGroup {
            title: t.shortcuts_group_view,
            rows: vec![
                ShortcutRow {
                    label: locale.action_label(KeyAction::ToggleOutline),
                    keys: action_keys(KeyAction::ToggleOutline, None),
                },
                ShortcutRow {
                    label: locale.action_label(KeyAction::ToggleTheme),
                    keys: action_keys(KeyAction::ToggleTheme, None),
                },
                ShortcutRow {
                    label: locale.action_label(KeyAction::ToggleCodeWrap),
                    keys: action_keys(KeyAction::ToggleCodeWrap, None),
                },
                ShortcutRow {
                    label: locale.action_label(KeyAction::ZoomIn),
                    keys: action_keys(KeyAction::ZoomIn, Some(&zoom_plus_alias)),
                },
                ShortcutRow {
                    label: locale.action_label(KeyAction::ZoomOut),
                    keys: action_keys(KeyAction::ZoomOut, None),
                },
                ShortcutRow {
                    label: locale.action_label(KeyAction::ResetZoom),
                    keys: action_keys(KeyAction::ResetZoom, None),
                },
                ShortcutRow {
                    label: locale.action_label(KeyAction::ScrollToTop),
                    keys: action_keys(KeyAction::ScrollToTop, Some("g")),
                },
                ShortcutRow {
                    label: locale.action_label(KeyAction::ScrollToBottom),
                    keys: action_keys(KeyAction::ScrollToBottom, Some("Shift+G")),
                },
                ShortcutRow {
                    label: t.shortcut_page_down_up,
                    keys: vec!["PageDown".to_string(), "PageUp".to_string()],
                },
                ShortcutRow {
                    label: t.shortcut_scroll_down_up,
                    keys: vec!["j / ↓".to_string(), "k / ↑".to_string()],
                },
            ],
        },
        ShortcutGroup {
            title: t.shortcuts_group_selection,
            rows: vec![
                ShortcutRow {
                    label: locale.action_label(KeyAction::Find),
                    keys: action_keys(KeyAction::Find, None),
                },
                ShortcutRow {
                    label: t.shortcut_find_next_prev,
                    keys: vec!["Enter".into(), "Shift+Enter".into()],
                },
                ShortcutRow {
                    label: t.shortcut_copy_selection,
                    keys: vec![format!("{mod_key}+C")],
                },
                ShortcutRow {
                    label: t.shortcut_close_overlay,
                    keys: vec!["Esc".to_string()],
                },
            ],
        },
    ]
}

/// Callback invoked to close a Help modal.
pub type ModalCloseCallback = Rc<dyn Fn(&mut Window, &mut App)>;

/// Callback invoked to open an external URL in the system browser.
pub type OpenUrlCallback = Rc<dyn Fn(&str, &mut Window, &mut App)>;

/// Callback invoked to trigger a manual update check.
pub type CheckUpdatesCallback = Rc<dyn Fn(&mut Window, &mut App)>;

/// Renders the centered About `mdview` modal dialog.
pub fn render_about_modal(
    theme: Theme,
    locale: Locale,
    update_status: &UpdateStatus,
    on_close: ModalCloseCallback,
    on_open_url: OpenUrlCallback,
    on_check_updates: CheckUpdatesCallback,
) -> AnyElement {
    let t = locale.strings();
    let chrome = theme.chrome;
    let on_close_footer = Rc::clone(&on_close);
    let on_open_repo = Rc::clone(&on_open_url);
    let on_open_release = Rc::clone(&on_open_url);
    let on_open_issues = on_open_url;

    let meta_row = |label: &'static str, value: AnyElement| {
        div()
            .w_full()
            .px(px(14.))
            .py(px(9.))
            .flex()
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

    let update_banner: Option<AnyElement> = match update_status {
        UpdateStatus::Idle => None,
        UpdateStatus::Checking => Some(
            div()
                .text_size(px(11.5))
                .text_color(hsla_from_rgb(chrome.text_muted))
                .child(t.checking_updates)
                .into_any_element(),
        ),
        UpdateStatus::UpToDate => Some(
            div()
                .text_size(px(11.5))
                .text_color(hsla_from_rgb(chrome.text_muted))
                .child(t.update_up_to_date)
                .into_any_element(),
        ),
        UpdateStatus::Available(info) => {
            let url = info.html_url.clone();
            let badge = locale.fmt_update_available_badge(&info.tag_name);
            Some(
                div()
                    .id("about-download-update-btn")
                    .px(px(10.))
                    .py(px(4.))
                    .rounded(px(999.))
                    .border_1()
                    .border_color(hsla_from_rgb(chrome.accent))
                    .bg(hsla_from_rgb(chrome.active_bg))
                    .cursor_pointer()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(hsla_from_rgb(chrome.accent))
                    .hover(move |s| s.bg(hsla_from_rgb(chrome.hover_bg)))
                    .on_click(move |_, window, cx| {
                        on_open_release(&url, window, cx);
                    })
                    .child(format!("{badge} · {}", t.download_update))
                    .into_any_element(),
            )
        }
        UpdateStatus::Failed(err) => Some(
            div()
                .text_size(px(11.5))
                .text_color(hsla_from_rgb(chrome.text_muted))
                .child(locale.fmt_update_failed(err))
                .into_any_element(),
        ),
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
        .when_some(update_banner, |el, banner| el.child(banner))
        .child(
            div()
                .text_size(px(12.5))
                .text_color(hsla_from_rgb(chrome.text_muted))
                .child(t.about_tagline),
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
                    t.about_license,
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(hsla_from_rgb(chrome.text))
                        .child("MIT License")
                        .into_any_element(),
                ))
                .child(meta_divider())
                .child(meta_row(
                    t.about_built_with,
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(hsla_from_rgb(chrome.text))
                        .child(format!("Rust & GPUI {GPUI_VERSION}"))
                        .into_any_element(),
                ))
                .child(meta_divider())
                .child(meta_row(
                    t.about_repository,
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
                        .child("github.com/LinuxHub-Group/gpmd")
                        .into_any_element(),
                )),
        )
        .into_any_element();

    let is_checking = matches!(update_status, UpdateStatus::Checking);
    let check_btn_label = if is_checking {
        t.checking_updates
    } else {
        t.check_now
    };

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
                .flex()
                .items_center()
                .gap(px(10.))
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
                        .child(t.report_an_issue),
                )
                .child(
                    div()
                        .id("about-check-updates-btn")
                        .px(px(8.))
                        .py(px(4.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(hsla_from_rgb(chrome.border_subtle))
                        .bg(hsla_from_rgb(chrome.panel_bg))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(hsla_from_rgb(if is_checking {
                            chrome.text_muted
                        } else {
                            chrome.text
                        }))
                        .when(!is_checking, |el| {
                            el.cursor_pointer()
                                .hover(move |s| s.bg(hsla_from_rgb(chrome.hover_bg)))
                                .on_click(move |_, window, cx| {
                                    on_check_updates(window, cx);
                                })
                        })
                        .child(check_btn_label),
                ),
        )
        .child(close_button(
            "about-close-footer-btn",
            t.close,
            theme,
            on_close_footer,
        ))
        .into_any_element();

    modal_shell(
        "about-modal",
        420.,
        None,
        t.about_mdview,
        t.about_subtitle,
        theme,
        on_close,
        body,
        footer,
    )
}

/// Renders the centered Keyboard Shortcuts reference modal listing all active bindings.
pub fn render_shortcuts_modal(
    theme: Theme,
    locale: Locale,
    keybindings: &Keybindings,
    on_close: ModalCloseCallback,
) -> AnyElement {
    let t = locale.strings();
    let chrome = theme.chrome;
    let on_close_footer = Rc::clone(&on_close);
    let groups = shortcut_groups(keybindings, cfg!(target_os = "macos"), locale);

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

            let mut keycaps = div()
                .flex_shrink_0()
                .flex()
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
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        div()
                            .min_w_0()
                            .text_size(px(12.))
                            .text_color(hsla_from_rgb(chrome.text))
                            .child(row.label),
                    )
                    .child(keycaps),
            );
        }

        body = body.child(
            div()
                .w_full()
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
                .child(t.shortcuts_footer_tip),
        )
        .child(close_button(
            "shortcuts-close-footer-btn",
            t.close,
            theme,
            on_close_footer,
        ))
        .into_any_element();

    modal_shell(
        "shortcuts-modal",
        500.,
        Some(560.),
        t.keyboard_shortcuts,
        t.shortcuts_modal_subtitle,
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
                .h(px(52.))
                .flex_shrink_0()
                .px(px(18.))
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

fn close_button(
    id: &'static str,
    label: &'static str,
    theme: Theme,
    on_close: ModalCloseCallback,
) -> AnyElement {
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
        .child(label)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_groups_cover_all_bound_actions() {
        let kb = Keybindings::default();
        let groups = shortcut_groups(&kb, false, Locale::En);
        let labels: Vec<&str> = groups
            .iter()
            .flat_map(|g| g.rows.iter().map(|r| r.label))
            .collect();
        assert_eq!(labels.len(), 19);
        for expected in [
            "Open Markdown file",
            "Edit in external editor",
            "Reload current file",
            "Find in document",
            "Next / previous match in Find",
            "Open Settings",
            "Quit mdview",
            "Toggle sidebar",
            "Toggle Light / Dark theme",
            "Toggle code line wrap",
            "Zoom in",
            "Zoom out",
            "Reset zoom",
            "Scroll to top",
            "Scroll to bottom",
            "Page down / up",
            "Scroll down / up",
            "Copy selected text",
            "Close menu, modal, or selection",
        ] {
            assert!(labels.contains(&expected), "missing shortcut: {expected}");
        }

        // Verify non-English locales produce distinct localized labels of the same length.
        let zh_labels: Vec<&str> = shortcut_groups(&kb, false, Locale::ZhCn)
            .iter()
            .flat_map(|g| g.rows.iter().map(|r| r.label))
            .collect();
        assert_eq!(zh_labels.len(), 19);
        assert!(zh_labels.contains(&"打开设置"));
        let ja_labels: Vec<&str> = shortcut_groups(&kb, false, Locale::Ja)
            .iter()
            .flat_map(|g| g.rows.iter().map(|r| r.label))
            .collect();
        assert_eq!(ja_labels.len(), 19);
        assert!(ja_labels.contains(&"設定を開く"));
    }

    #[test]
    fn shortcut_groups_use_platform_modifier_labels_and_reflect_custom_overrides() {
        let mut kb = Keybindings::default();
        let linux_keys: Vec<String> = shortcut_groups(&kb, false, Locale::En)
            .into_iter()
            .flat_map(|g| g.rows)
            .flat_map(|r| r.keys)
            .collect();
        assert!(linux_keys.iter().any(|k| k == "Ctrl+O"));
        assert!(linux_keys.iter().any(|k| k == "Ctrl+E"));
        assert!(linux_keys.iter().any(|k| k == "Ctrl+F"));
        assert!(!linux_keys.iter().any(|k| k.contains("Cmd")));

        let mac_keys: Vec<String> = shortcut_groups(&kb, true, Locale::En)
            .into_iter()
            .flat_map(|g| g.rows)
            .flat_map(|r| r.keys)
            .collect();
        assert!(mac_keys.iter().any(|k| k == "Cmd+O"));
        assert!(mac_keys.iter().any(|k| k == "Cmd+E"));
        assert!(mac_keys.iter().any(|k| k == "Cmd+F"));
        assert!(!mac_keys.iter().any(|k| k.contains("Ctrl")));

        kb.set(KeyAction::EditFile, "ctrl-shift-e", false).unwrap();
        let custom_keys: Vec<String> = shortcut_groups(&kb, false, Locale::En)
            .into_iter()
            .flat_map(|g| g.rows)
            .flat_map(|r| r.keys)
            .collect();
        assert!(custom_keys.iter().any(|k| k == "Ctrl+Shift+E"));
        assert!(!custom_keys.iter().any(|k| k == "Ctrl+E"));
    }

    #[test]
    fn metadata_constants_match_package_and_repo() {
        assert_eq!(APP_VERSION, env!("CARGO_PKG_VERSION"));
        assert!(!APP_VERSION.is_empty());
        assert_eq!(GITHUB_REPO_URL, "https://github.com/LinuxHub-Group/gpmd");
        assert_eq!(
            GITHUB_ISSUES_URL,
            "https://github.com/LinuxHub-Group/gpmd/issues"
        );
    }
}
