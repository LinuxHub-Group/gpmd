//! Zed-styled right-side Settings drawer for theme, font size, display font, and code font.
//!
//! Installed system fonts are enumerated ONCE on startup (`window.text_system().all_font_names()`)
//! and rendered via GPUI's virtualized [`uniform_list`] so even 300+ system fonts stay instant.

use std::sync::Arc;

use gpui::{
    div, prelude::*, px, uniform_list, AnyElement, Context, FontWeight, SharedString,
    UniformListScrollHandle,
};
use mdview::config::{AppConfig, DEFAULT_FONT_SIZE, MAX_FONT_SIZE, MIN_FONT_SIZE};
use mdview::theme::{Theme, ThemeMode};

use crate::app::MdViewApp;
use crate::render::hsla_from_rgb;

/// Active font list tab inside the Settings drawer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontPickerTab {
    Body,
    Mono,
}

/// Cached system font lists and UI state for the Settings drawer.
pub struct SettingsState {
    pub all_fonts: Arc<Vec<String>>,
    pub mono_fonts: Arc<Vec<String>>,
    pub active_tab: FontPickerTab,
    pub show_all_for_mono: bool,
    pub body_scroll: UniformListScrollHandle,
    pub mono_scroll: UniformListScrollHandle,
    default_mono_fallback: SharedString,
}

impl SettingsState {
    /// Builds [`SettingsState`] from the sorted, deduplicated font list returned by GPUI.
    pub fn from_font_names(mut all_fonts: Vec<String>) -> Self {
        all_fonts.retain(|name| !name.trim().is_empty());
        let mono_fonts: Vec<String> = all_fonts
            .iter()
            .filter(|name| is_likely_monospace(name))
            .cloned()
            .collect();

        let default_mono_fallback = pick_default_mono_font(&mono_fonts);

        Self {
            all_fonts: Arc::new(all_fonts),
            mono_fonts: Arc::new(mono_fonts),
            active_tab: FontPickerTab::Body,
            show_all_for_mono: false,
            body_scroll: UniformListScrollHandle::new(),
            mono_scroll: UniformListScrollHandle::new(),
            default_mono_fallback,
        }
    }

    /// Resolves the effective prose font family (`".SystemUIFont"` when using System Default).
    pub fn effective_body_font(&self, config: &AppConfig) -> SharedString {
        if config.body_font.trim().is_empty() {
            SharedString::from(".SystemUIFont")
        } else {
            SharedString::from(config.body_font.clone())
        }
    }

    /// Resolves the effective monospace font family for code blocks and inline code.
    pub fn effective_mono_font(&self, config: &AppConfig) -> SharedString {
        if config.mono_font.trim().is_empty() {
            self.default_mono_fallback.clone()
        } else {
            SharedString::from(config.mono_font.clone())
        }
    }
}

/// Returns `true` if a system font family name matches common monospace font naming patterns.
pub fn is_likely_monospace(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    const KEYWORDS: &[&str] = &[
        "mono",
        "code",
        "consolas",
        "menlo",
        "monaco",
        "courier",
        "fira",
        "jetbrains",
        "hack",
        "iosevka",
        "inconsolata",
        "source code",
        "cascadia",
        "sf mono",
        "victor",
        "fantasque",
        "hermit",
        "terminus",
        "fixed",
        "anonymous pro",
        "meslo",
        "maple",
        "zed",
        "geist mono",
        "ibm plex mono",
        "berkeley",
        "monaspace",
    ];
    KEYWORDS.iter().any(|kw| lower.contains(kw))
}

fn pick_default_mono_font(mono_fonts: &[String]) -> SharedString {
    const PREFERRED: &[&str] = &[
        "JetBrains Mono",
        "Fira Code",
        "SF Mono",
        "Menlo",
        "Cascadia Mono",
        "Consolas",
        "Ubuntu Mono",
        "DejaVu Sans Mono",
        "Liberation Mono",
        "Noto Sans Mono",
        "Courier New",
    ];
    for preferred in PREFERRED {
        if let Some(found) = mono_fonts
            .iter()
            .find(|name| name.eq_ignore_ascii_case(preferred))
        {
            return SharedString::from(found.clone());
        }
    }
    if let Some(first) = mono_fonts.first() {
        SharedString::from(first.clone())
    } else {
        SharedString::from("monospace")
    }
}

/// Renders the 300px Zed-styled right-side Settings drawer.
pub fn render_settings_drawer(
    state: &SettingsState,
    config: &AppConfig,
    theme: Theme,
    cx: &mut Context<MdViewApp>,
) -> AnyElement {
    let chrome = theme.chrome;

    let body_label = if config.body_font.is_empty() {
        "System Default".to_string()
    } else {
        config.body_font.clone()
    };
    let mono_label = if config.mono_font.is_empty() {
        "System Default".to_string()
    } else {
        config.mono_font.clone()
    };

    let active_tab = state.active_tab;
    let show_all_for_mono = state.show_all_for_mono;
    let fonts_source: Arc<Vec<String>> = match active_tab {
        FontPickerTab::Body => Arc::clone(&state.all_fonts),
        FontPickerTab::Mono => {
            if show_all_for_mono || state.mono_fonts.is_empty() {
                Arc::clone(&state.all_fonts)
            } else {
                Arc::clone(&state.mono_fonts)
            }
        }
    };
    let item_count = fonts_source.len() + 1; // index 0 = System Default
    let selected_font = match active_tab {
        FontPickerTab::Body => config.body_font.clone(),
        FontPickerTab::Mono => config.mono_font.clone(),
    };
    let scroll_handle = match active_tab {
        FontPickerTab::Body => &state.body_scroll,
        FontPickerTab::Mono => &state.mono_scroll,
    };

    let app_weak = cx.entity().downgrade();
    let fonts_for_list = Arc::clone(&fonts_source);
    let font_list = uniform_list(
        match active_tab {
            FontPickerTab::Body => "settings-body-font-list",
            FontPickerTab::Mono => "settings-mono-font-list",
        },
        item_count,
        move |range, _window, _cx| {
            range
                .map(|ix| {
                    let is_default = ix == 0;
                    let font_name = if is_default {
                        String::new()
                    } else {
                        fonts_for_list.get(ix - 1).cloned().unwrap_or_default()
                    };
                    let display = if is_default {
                        "System Default".to_string()
                    } else {
                        font_name.clone()
                    };
                    let is_selected = selected_font == font_name;
                    let app_click = app_weak.clone();
                    let chosen = font_name.clone();

                    div()
                        .id(SharedString::from(format!("font-opt-{active_tab:?}-{ix}")))
                        .w_full()
                        .h(px(28.))
                        .px(px(10.))
                        .rounded(px(4.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .cursor_pointer()
                        .bg(hsla_from_rgb(if is_selected {
                            chrome.active_bg
                        } else {
                            chrome.panel_bg
                        }))
                        .hover(move |s| s.bg(hsla_from_rgb(chrome.hover_bg)))
                        .on_click(move |_, _, cx| {
                            let value = chosen.clone();
                            let _ = app_click.update(cx, |view, cx| match active_tab {
                                FontPickerTab::Body => view.set_body_font(value, cx),
                                FontPickerTab::Mono => view.set_mono_font(value, cx),
                            });
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(px(12.5))
                                .font_weight(if is_selected {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(hsla_from_rgb(if is_selected {
                                    chrome.text
                                } else {
                                    chrome.text_muted
                                }))
                                .child(display),
                        )
                        .when(is_selected, |el| {
                            el.child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(hsla_from_rgb(chrome.accent))
                                    .child("✓"),
                            )
                        })
                })
                .collect::<Vec<_>>()
        },
    )
    .track_scroll(scroll_handle)
    .size_full();

    let can_zoom_out = config.font_size > MIN_FONT_SIZE + 0.01;
    let can_zoom_in = config.font_size < MAX_FONT_SIZE - 0.01;
    let is_default_zoom = (config.font_size - DEFAULT_FONT_SIZE).abs() < 0.01;

    div()
        .w(px(300.))
        .flex_shrink_0()
        .h_full()
        .flex()
        .flex_col()
        .bg(hsla_from_rgb(chrome.panel_bg))
        .border_l_1()
        .border_color(hsla_from_rgb(chrome.border))
        .text_color(hsla_from_rgb(chrome.text))
        // Drawer header
        .child(
            div()
                .w_full()
                .h(px(38.))
                .flex_shrink_0()
                .px(px(14.))
                .flex()
                .items_center()
                .justify_between()
                .border_b_1()
                .border_color(hsla_from_rgb(chrome.border_subtle))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Settings"),
                )
                .child(
                    div()
                        .id("settings-close-btn")
                        .px(px(6.))
                        .py(px(2.))
                        .rounded(px(4.))
                        .cursor_pointer()
                        .text_size(px(13.))
                        .text_color(hsla_from_rgb(chrome.text_muted))
                        .hover(move |s| {
                            s.bg(hsla_from_rgb(chrome.hover_bg))
                                .text_color(hsla_from_rgb(chrome.text))
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.close_drawers(cx);
                        }))
                        .child("×"),
                ),
        )
        // Theme & Font Size controls
        .child(
            div()
                .w_full()
                .flex_shrink_0()
                .px(px(14.))
                .py(px(12.))
                .flex()
                .flex_col()
                .gap(px(14.))
                .border_b_1()
                .border_color(hsla_from_rgb(chrome.border_subtle))
                // Theme section
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(section_label("Theme", theme))
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .gap(px(6.))
                                .child(mode_button(
                                    "settings-theme-light",
                                    "Light",
                                    config.theme_mode == ThemeMode::Light,
                                    theme,
                                    cx.listener(|this, _, _, cx| {
                                        this.set_theme_mode(ThemeMode::Light, cx);
                                    }),
                                ))
                                .child(mode_button(
                                    "settings-theme-dark",
                                    "Dark",
                                    config.theme_mode == ThemeMode::Dark,
                                    theme,
                                    cx.listener(|this, _, _, cx| {
                                        this.set_theme_mode(ThemeMode::Dark, cx);
                                    }),
                                )),
                        ),
                )
                // Font size section
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(section_label("Font Size", theme))
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(size_step_button(
                                    "settings-font-dec",
                                    "−",
                                    can_zoom_out,
                                    theme,
                                    cx.listener(|this, _, _, cx| {
                                        this.zoom_out(cx);
                                    }),
                                ))
                                .child(
                                    div()
                                        .flex_1()
                                        .h(px(28.))
                                        .rounded(px(4.))
                                        .border_1()
                                        .border_color(hsla_from_rgb(chrome.border_subtle))
                                        .bg(hsla_from_rgb(chrome.titlebar_bg))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(format!("{} px", config.font_size.round() as i32)),
                                )
                                .child(size_step_button(
                                    "settings-font-inc",
                                    "+",
                                    can_zoom_in,
                                    theme,
                                    cx.listener(|this, _, _, cx| {
                                        this.zoom_in(cx);
                                    }),
                                ))
                                .child(size_step_button(
                                    "settings-font-reset",
                                    "Reset",
                                    !is_default_zoom,
                                    theme,
                                    cx.listener(|this, _, _, cx| {
                                        this.reset_zoom(cx);
                                    }),
                                )),
                        ),
                ),
        )
        // Font Picker section (fills remaining drawer height with virtualized list)
        .child(
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .px(px(14.))
                .py(px(12.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(section_label("Typography", theme))
                // Active summary pills
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .px(px(8.))
                        .py(px(6.))
                        .rounded(px(4.))
                        .bg(hsla_from_rgb(chrome.titlebar_bg))
                        .border_1()
                        .border_color(hsla_from_rgb(chrome.border_subtle))
                        .child(font_summary_row("Display", &body_label, theme))
                        .child(font_summary_row("Code", &mono_label, theme)),
                )
                // Picker tabs
                .child(
                    div()
                        .w_full()
                        .flex()
                        .gap(px(6.))
                        .child(mode_button(
                            "settings-tab-body",
                            "Display Font",
                            active_tab == FontPickerTab::Body,
                            theme,
                            cx.listener(|this, _, _, cx| {
                                this.set_font_picker_tab(FontPickerTab::Body, cx);
                            }),
                        ))
                        .child(mode_button(
                            "settings-tab-mono",
                            "Code Font",
                            active_tab == FontPickerTab::Mono,
                            theme,
                            cx.listener(|this, _, _, cx| {
                                this.set_font_picker_tab(FontPickerTab::Mono, cx);
                            }),
                        )),
                )
                // Mono filter toggle / font count header
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .text_size(px(11.))
                        .text_color(hsla_from_rgb(chrome.text_muted))
                        .child(format!("{} fonts", fonts_source.len()))
                        .when(active_tab == FontPickerTab::Mono, |el| {
                            el.child(
                                div()
                                    .id("settings-mono-show-all")
                                    .px(px(6.))
                                    .py(px(2.))
                                    .rounded(px(3.))
                                    .cursor_pointer()
                                    .text_color(hsla_from_rgb(if show_all_for_mono {
                                        chrome.accent
                                    } else {
                                        chrome.text_muted
                                    }))
                                    .hover(move |s| {
                                        s.bg(hsla_from_rgb(chrome.hover_bg))
                                            .text_color(hsla_from_rgb(chrome.text))
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_show_all_mono_fonts(cx);
                                    }))
                                    .child(if show_all_for_mono {
                                        "Mono only"
                                    } else {
                                        "Show all"
                                    }),
                            )
                        }),
                )
                // Virtualized font list
                .child(
                    div()
                        .flex_1()
                        .min_h(px(120.))
                        .w_full()
                        .rounded(px(4.))
                        .border_1()
                        .border_color(hsla_from_rgb(chrome.border_subtle))
                        .p(px(4.))
                        .overflow_hidden()
                        .child(font_list),
                ),
        )
        .into_any_element()
}

fn section_label(label: &'static str, theme: Theme) -> AnyElement {
    div()
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(hsla_from_rgb(theme.chrome.text_muted))
        .child(label)
        .into_any_element()
}

fn font_summary_row(label: &'static str, value: &str, theme: Theme) -> AnyElement {
    div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .text_size(px(11.5))
        .child(
            div()
                .flex_shrink_0()
                .text_color(hsla_from_rgb(theme.chrome.text_muted))
                .child(label),
        )
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .font_weight(FontWeight::MEDIUM)
                .text_color(hsla_from_rgb(theme.chrome.text))
                .child(value.to_string()),
        )
        .into_any_element()
}

fn mode_button(
    id: &'static str,
    label: &'static str,
    active: bool,
    theme: Theme,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let chrome = theme.chrome;
    div()
        .id(id)
        .flex_1()
        .h(px(28.))
        .rounded(px(4.))
        .border_1()
        .border_color(hsla_from_rgb(if active {
            chrome.accent
        } else {
            chrome.border_subtle
        }))
        .bg(hsla_from_rgb(if active {
            chrome.active_bg
        } else {
            chrome.titlebar_bg
        }))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_size(px(12.))
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::NORMAL
        })
        .text_color(hsla_from_rgb(if active {
            chrome.text
        } else {
            chrome.text_muted
        }))
        .hover(move |s| {
            s.bg(hsla_from_rgb(chrome.hover_bg))
                .text_color(hsla_from_rgb(chrome.text))
        })
        .on_click(on_click)
        .child(label)
        .into_any_element()
}

fn size_step_button(
    id: &'static str,
    label: &'static str,
    enabled: bool,
    theme: Theme,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let chrome = theme.chrome;
    let mut el = div()
        .id(id)
        .h(px(28.))
        .px(px(10.))
        .rounded(px(4.))
        .border_1()
        .border_color(hsla_from_rgb(chrome.border_subtle))
        .bg(hsla_from_rgb(chrome.titlebar_bg))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(12.))
        .text_color(hsla_from_rgb(if enabled {
            chrome.text
        } else {
            chrome.text_muted
        }));

    if enabled {
        el = el
            .cursor_pointer()
            .hover(move |s| s.bg(hsla_from_rgb(chrome.hover_bg)))
            .on_click(on_click);
    }

    el.child(label).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monospace_font_filter_detects_common_families() {
        assert!(is_likely_monospace("JetBrains Mono"));
        assert!(is_likely_monospace("Fira Code"));
        assert!(is_likely_monospace("DejaVu Sans Mono"));
        assert!(is_likely_monospace("Menlo"));
        assert!(is_likely_monospace("Consolas"));
        assert!(is_likely_monospace("Iosevka Term"));
        assert!(!is_likely_monospace("Inter"));
        assert!(!is_likely_monospace("Roboto"));
        assert!(!is_likely_monospace("Noto Sans"));
    }

    #[test]
    fn settings_state_resolves_defaults_and_overrides() {
        let state = SettingsState::from_font_names(vec![
            "DejaVu Sans".into(),
            "DejaVu Sans Mono".into(),
            "JetBrains Mono".into(),
            "Inter".into(),
        ]);
        assert_eq!(state.mono_fonts.len(), 2);

        let mut cfg = AppConfig::default();
        assert_eq!(state.effective_body_font(&cfg).as_ref(), ".SystemUIFont");
        assert_eq!(state.effective_mono_font(&cfg).as_ref(), "JetBrains Mono");

        cfg.body_font = "Inter".into();
        cfg.mono_font = "DejaVu Sans Mono".into();
        assert_eq!(state.effective_body_font(&cfg).as_ref(), "Inter");
        assert_eq!(state.effective_mono_font(&cfg).as_ref(), "DejaVu Sans Mono");
    }
}
