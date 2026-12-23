//! Centered, Zed-inspired Settings modal for `mdview`.
//!
//! Organized into three categories (`Appearance`, `Typography`, `Reading`) with:
//! - Live GitHub Dark / Light wireframe theme preview cards
//! - Reading column width presets (`720px` / `880px` / `1080px` / `1280px`)
//! - Live typography preview updating immediately with font family, size, and theme
//! - Searchable Display and Monospace font pickers with virtualized [`uniform_list`] rendering
//! - Code block line-wrapping toggle and keyboard shortcut reference table

use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    div, point, prelude::*, px, relative, rgb, rgba, uniform_list, AnyElement, App, BoxShadow, Div,
    FontWeight, Hsla, KeyDownEvent, MouseButton, SharedString, Stateful, UniformListScrollHandle,
    Window,
};
use mdview::config::{AppConfig, DEFAULT_FONT_SIZE, MAX_FONT_SIZE, MIN_FONT_SIZE};
use mdview::theme::{Rgb, Theme, ThemeMode};

use crate::icons::{icon_svg, Icon};

const MAX_SEARCH_QUERY_CHARS: usize = 64;
const FONT_SIZE_PRESETS: [f32; 4] = [13.0, 15.0, 17.0, 19.0];
const COLUMN_WIDTH_PRESETS: [(&str, &str, f32); 4] = [
    ("Compact", "720px", 720.0),
    ("Standard", "880px", 880.0),
    ("Wide", "1080px", 1080.0),
    ("Full", "1280px", 1280.0),
];

// Unified layout & geometry tokens for the Settings modal.
const MODAL_WIDTH: f32 = 720.0;
const MODAL_HEIGHT: f32 = 540.0;
const HEADER_HEIGHT: f32 = 44.0;
const SIDEBAR_WIDTH: f32 = 160.0;
const CONTENT_PAD_X: f32 = 22.0;
const CONTENT_PAD_Y: f32 = 18.0;
const SECTION_GAP: f32 = 16.0;
const RADIUS_MODAL: f32 = 8.0;
const RADIUS_CARD: f32 = 6.0;
const RADIUS_CONTROL: f32 = 4.0;
const CONTROL_HEIGHT: f32 = 26.0;
const SEGMENT_HEIGHT: f32 = 22.0;
const SEARCH_HEIGHT: f32 = 30.0;

/// Active category tab in the Settings modal's left navigation rail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsTab {
    #[default]
    Appearance,
    Typography,
    Reading,
}

/// Which font family is currently being selected in the expandable Typography font picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontPickerTarget {
    Body,
    Mono,
}

/// Self-contained UI state and cached system font lists for the Settings modal.
pub struct SettingsState {
    all_fonts: Arc<Vec<String>>,
    mono_fonts: Arc<Vec<String>>,
    filtered_body: Arc<Vec<String>>,
    filtered_mono: Arc<Vec<String>>,
    active_tab: SettingsTab,
    active_picker: Option<FontPickerTarget>,
    search_query: String,
    search_focused: bool,
    show_all_for_mono: bool,
    body_scroll: UniformListScrollHandle,
    mono_scroll: UniformListScrollHandle,
    default_mono_fallback: SharedString,
}

impl SettingsState {
    /// Builds [`SettingsState`] from the installed font list returned by GPUI's text system.
    pub fn new(mut all_fonts: Vec<String>) -> Self {
        all_fonts.retain(|name| !name.trim().is_empty());
        let mono_fonts: Vec<String> = all_fonts
            .iter()
            .filter(|name| is_likely_monospace(name))
            .cloned()
            .collect();

        let default_mono_fallback = pick_default_mono_font(&mono_fonts);
        let all_fonts = Arc::new(all_fonts);
        let mono_fonts = Arc::new(mono_fonts);
        let filtered_body = Arc::clone(&all_fonts);
        let filtered_mono = if mono_fonts.is_empty() {
            Arc::clone(&all_fonts)
        } else {
            Arc::clone(&mono_fonts)
        };

        Self {
            all_fonts,
            mono_fonts,
            filtered_body,
            filtered_mono,
            active_tab: SettingsTab::Appearance,
            active_picker: None,
            search_query: String::new(),
            search_focused: false,
            show_all_for_mono: false,
            body_scroll: UniformListScrollHandle::new(),
            mono_scroll: UniformListScrollHandle::new(),
            default_mono_fallback,
        }
    }

    /// Alias for [`Self::new`] preserving compatibility with earlier callers.
    #[allow(dead_code)]
    pub fn from_font_names(all_fonts: Vec<String>) -> Self {
        Self::new(all_fonts)
    }

    /// Returns the currently active Settings category tab.
    #[inline]
    #[allow(dead_code)]
    pub fn active_tab(&self) -> SettingsTab {
        self.active_tab
    }

    /// Switches the active Settings category tab, dismissing any open font search when leaving
    /// the Typography tab.
    pub fn set_active_tab(&mut self, tab: SettingsTab) {
        if self.active_tab == tab {
            return;
        }
        self.active_tab = tab;
        if tab != SettingsTab::Typography {
            self.active_picker = None;
            self.search_focused = false;
            self.clear_font_search();
        }
    }

    /// Returns the currently expanded font picker target, if any.
    #[inline]
    #[allow(dead_code)]
    pub fn active_font_picker(&self) -> Option<FontPickerTarget> {
        self.active_picker
    }

    /// Opens, switches, focuses, or closes the expandable font picker.
    ///
    /// Passing the already-open target preserves the current search query and focuses the search
    /// box; passing a different target clears the search query and focuses the new picker;
    /// passing `None` closes the picker and blurs search.
    pub fn set_font_picker(&mut self, target: Option<FontPickerTarget>) {
        match target {
            None => {
                self.active_picker = None;
                self.search_focused = false;
                self.clear_font_search();
            }
            Some(t) if self.active_picker == Some(t) => {
                self.search_focused = true;
            }
            Some(t) => {
                self.active_tab = SettingsTab::Typography;
                self.active_picker = Some(t);
                self.search_focused = true;
                self.clear_font_search();
            }
        }
    }

    /// Returns `true` while keyboard input should be routed to the font search filter box.
    #[inline]
    pub fn is_search_focused(&self) -> bool {
        self.search_focused && self.active_picker.is_some()
    }

    /// Focuses the font search box if a font picker is currently open.
    #[allow(dead_code)]
    pub fn focus_search(&mut self) {
        if self.active_picker.is_some() {
            self.search_focused = true;
        }
    }

    /// Removes keyboard focus from the font search filter box.
    #[allow(dead_code)]
    pub fn blur_search(&mut self) {
        self.search_focused = false;
    }

    /// Returns the current font filter search query string.
    #[inline]
    #[allow(dead_code)]
    pub fn font_search_query(&self) -> &str {
        &self.search_query
    }

    /// Clears the font filter search query and restores the unfiltered font slices.
    pub fn clear_font_search(&mut self) {
        if !self.search_query.is_empty() {
            self.search_query.clear();
        }
        self.rebuild_filtered_lists();
    }

    /// Returns whether the monospace font picker currently shows all installed fonts.
    #[inline]
    #[allow(dead_code)]
    pub fn show_all_for_mono(&self) -> bool {
        self.show_all_for_mono
    }

    /// Toggles between monospace-only and all-fonts mode for the code font picker.
    pub fn toggle_mono_show_all(&mut self) {
        self.show_all_for_mono = !self.show_all_for_mono;
        self.rebuild_filtered_lists();
    }

    /// Handles keyboard input for the font filter search box.
    ///
    /// Returns `true` when the keystroke was consumed by the search input (typing, Backspace,
    /// clearing via `Ctrl/Cmd+Backspace` or `Ctrl+U`, `Enter`, or `Escape` while filtering),
    /// so the parent view can skip document shortcuts and trigger `cx.notify()`.
    pub fn handle_key_down(&mut self, event: &KeyDownEvent) -> bool {
        if !self.is_search_focused() {
            return false;
        }

        let ks = &event.keystroke;
        let mods = ks.modifiers;
        let key_lower = ks.key.to_ascii_lowercase();

        match key_lower.as_str() {
            "escape" => {
                if !self.search_query.is_empty() {
                    self.clear_font_search();
                } else {
                    self.active_picker = None;
                    self.search_focused = false;
                }
                return true;
            }
            "enter" | "return" => {
                self.search_focused = false;
                return true;
            }
            "backspace" => {
                if mods.control || mods.platform || mods.alt {
                    self.clear_font_search();
                } else if self.search_query.pop().is_some() {
                    self.rebuild_filtered_lists();
                }
                return true;
            }
            "u" if mods.control && !mods.platform && !mods.alt => {
                self.clear_font_search();
                return true;
            }
            _ => {}
        }

        // Allow global app shortcuts (Cmd/Ctrl+, Cmd/Ctrl+Q, etc.) to pass through.
        if (mods.control || mods.platform || mods.alt) && !event.prefer_character_input {
            return false;
        }

        let text_to_insert: Option<&str> = if let Some(ref key_char) = ks.key_char {
            Some(key_char.as_str())
        } else if key_lower == "space" {
            Some(" ")
        } else if ks.key.chars().count() == 1 {
            Some(ks.key.as_str())
        } else {
            None
        };

        if let Some(fragment) = text_to_insert {
            let mut appended = false;
            for ch in fragment.chars() {
                if !ch.is_control() && self.search_query.chars().count() < MAX_SEARCH_QUERY_CHARS {
                    self.search_query.push(ch);
                    appended = true;
                }
            }
            if appended {
                self.rebuild_filtered_lists();
                return true;
            }
        }

        false
    }

    /// Returns the currently filtered list of installed display fonts.
    #[inline]
    #[allow(dead_code)]
    pub fn filtered_body_fonts(&self) -> &[String] {
        self.filtered_body.as_slice()
    }

    /// Returns the currently filtered list of installed monospace (or all) code fonts.
    #[inline]
    #[allow(dead_code)]
    pub fn filtered_mono_fonts(&self) -> &[String] {
        self.filtered_mono.as_slice()
    }

    /// Returns all installed system fonts discovered at startup.
    #[inline]
    #[allow(dead_code)]
    pub fn all_fonts(&self) -> &[String] {
        self.all_fonts.as_slice()
    }

    /// Returns the heuristic subset of installed monospace fonts.
    #[inline]
    #[allow(dead_code)]
    pub fn mono_fonts(&self) -> &[String] {
        self.mono_fonts.as_slice()
    }

    /// Returns the automatically chosen fallback monospace font family used when
    /// `config.mono_font` is empty.
    #[inline]
    #[allow(dead_code)]
    pub fn default_mono_fallback(&self) -> &SharedString {
        &self.default_mono_fallback
    }

    /// Resolves the effective prose font family (`".SystemUIFont"` when using System Default).
    pub fn effective_body_font(&self, config: &AppConfig) -> SharedString {
        resolve_body_font_family(&config.body_font)
    }

    /// Resolves the effective monospace font family for code blocks and inline code.
    pub fn effective_mono_font(&self, config: &AppConfig) -> SharedString {
        let trimmed = config.mono_font.trim();
        if trimmed.is_empty() {
            self.default_mono_fallback.clone()
        } else {
            SharedString::from(trimmed.to_string())
        }
    }

    fn rebuild_filtered_lists(&mut self) {
        let query = self.search_query.trim().to_ascii_lowercase();
        let mono_source = if self.show_all_for_mono || self.mono_fonts.is_empty() {
            &self.all_fonts
        } else {
            &self.mono_fonts
        };

        if query.is_empty() {
            self.filtered_body = Arc::clone(&self.all_fonts);
            self.filtered_mono = Arc::clone(mono_source);
            return;
        }

        let tokens: Vec<&str> = query.split_whitespace().collect();
        let filter_list = |source: &[String]| -> Arc<Vec<String>> {
            Arc::new(
                source
                    .iter()
                    .filter(|name| {
                        let lower = name.to_ascii_lowercase();
                        tokens.iter().all(|tok| lower.contains(tok))
                    })
                    .cloned()
                    .collect(),
            )
        };

        self.filtered_body = filter_list(&self.all_fonts);
        self.filtered_mono = filter_list(mono_source);
    }
}

/// Zero-argument UI callback invoked by the Settings modal.
pub type SettingsAction = Rc<dyn Fn(&mut Window, &mut App)>;

/// Single-argument UI callback invoked by the Settings modal.
pub type SettingsCallback<T> = Rc<dyn Fn(T, &mut Window, &mut App)>;

/// Typed callbacks invoked by the Settings modal so it remains cleanly decoupled from `MdViewApp`.
pub struct SettingsCallbacks {
    pub on_close: SettingsAction,
    pub on_select_tab: SettingsCallback<SettingsTab>,
    pub on_select_theme: SettingsCallback<ThemeMode>,
    pub on_set_content_width: SettingsCallback<f32>,
    pub on_set_font_size: SettingsCallback<f32>,
    pub on_zoom_in: SettingsAction,
    pub on_zoom_out: SettingsAction,
    pub on_reset_zoom: SettingsAction,
    pub on_select_body_font: SettingsCallback<String>,
    pub on_select_mono_font: SettingsCallback<String>,
    pub on_toggle_code_wrap: SettingsCallback<bool>,
    pub on_open_font_picker: SettingsCallback<Option<FontPickerTarget>>,
    pub on_toggle_mono_show_all: SettingsAction,
    pub on_clear_font_search: SettingsAction,
}

/// Resolves the effective prose font family (`".SystemUIFont"` when `configured` is empty).
pub fn resolve_body_font_family(configured: &str) -> SharedString {
    let trimmed = configured.trim();
    if trimmed.is_empty() {
        SharedString::from(".SystemUIFont")
    } else {
        SharedString::from(trimmed.to_string())
    }
}

/// Resolves the effective monospace font family, picking a curated installed fallback when
/// `configured` is empty.
#[allow(dead_code)]
pub fn resolve_mono_font_family(configured: &str, available_mono_fonts: &[String]) -> SharedString {
    let trimmed = configured.trim();
    if !trimmed.is_empty() {
        return SharedString::from(trimmed.to_string());
    }
    pick_default_mono_font(available_mono_fonts)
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
    mono_fonts
        .first()
        .cloned()
        .map(SharedString::from)
        .unwrap_or_else(|| SharedString::from("monospace"))
}

#[inline]
fn hsla_rgb(color: Rgb) -> Hsla {
    rgb(color.hex()).into()
}

#[inline]
fn hsla_rgba(color: Rgb, alpha: u8) -> Hsla {
    rgba(color.with_alpha(alpha)).into()
}

#[inline]
fn transparent() -> Hsla {
    rgba(0x0000_0000).into()
}

/// Renders the centered Settings modal over a subtle translucent backdrop.
pub fn render_settings_modal(
    state: &SettingsState,
    config: &AppConfig,
    theme: Theme,
    callbacks: SettingsCallbacks,
) -> AnyElement {
    let chrome = theme.chrome;
    let on_close_backdrop = Rc::clone(&callbacks.on_close);
    let on_close_header = Rc::clone(&callbacks.on_close);

    let body_content = match state.active_tab {
        SettingsTab::Appearance => render_appearance_tab(config, theme, &callbacks),
        SettingsTab::Typography => render_typography_tab(state, config, theme, &callbacks),
        SettingsTab::Reading => render_reading_tab(state, config, theme, &callbacks),
    };

    let modal_shadows = vec![
        BoxShadow {
            color: rgba(0x0000_005C).into(),
            offset: point(px(0.), px(18.)),
            blur_radius: px(44.),
            spread_radius: px(-4.),
            inset: false,
        },
        BoxShadow {
            color: rgba(0x0000_0033).into(),
            offset: point(px(0.), px(4.)),
            blur_radius: px(12.),
            spread_radius: px(0.),
            inset: false,
        },
    ];

    div()
        .id("settings-modal-layer")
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
                .id("settings-modal-backdrop")
                .absolute()
                .inset_0()
                .size_full()
                .bg(rgba(0x0000_0078))
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    on_close_backdrop(window, cx);
                }),
        )
        .child(
            div()
                .id("settings-modal-surface")
                .relative()
                .w(px(MODAL_WIDTH))
                .max_w(relative(1.0))
                .h(px(MODAL_HEIGHT))
                .max_h(relative(1.0))
                .rounded(px(RADIUS_MODAL))
                .border_1()
                .border_color(hsla_rgb(chrome.border))
                .bg(hsla_rgb(chrome.menu_bg))
                .shadow(modal_shadows)
                .overflow_hidden()
                .flex()
                .flex_col()
                .text_color(hsla_rgb(chrome.text))
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .child(render_modal_header(theme, on_close_header))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .flex()
                        .overflow_hidden()
                        .child(render_sidebar(state.active_tab, theme, &callbacks))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .rounded_br(px(RADIUS_MODAL - 1.))
                                .bg(hsla_rgb(chrome.panel_bg))
                                .flex()
                                .flex_col()
                                .overflow_hidden()
                                .child(body_content),
                        ),
                ),
        )
        .into_any_element()
}

fn render_modal_header(theme: Theme, on_close: SettingsAction) -> AnyElement {
    let chrome = theme.chrome;

    div()
        .w_full()
        .h(px(HEADER_HEIGHT))
        .flex_shrink_0()
        .px(px(16.))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .rounded_t(px(RADIUS_MODAL - 1.))
        .bg(hsla_rgb(chrome.titlebar_bg))
        .border_b_1()
        .border_color(hsla_rgb(chrome.border_subtle))
        .child(
            div()
                .text_size(px(13.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(hsla_rgb(chrome.text))
                .child("Settings"),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(badge_pill("Esc", theme))
                .child(icon_close_button(
                    "settings-close-btn",
                    24.0,
                    12.0,
                    true,
                    theme,
                    move |window, cx| on_close(window, cx),
                )),
        )
        .into_any_element()
}

fn render_sidebar(
    active_tab: SettingsTab,
    theme: Theme,
    callbacks: &SettingsCallbacks,
) -> AnyElement {
    let chrome = theme.chrome;
    const TABS: [(&str, &str, SettingsTab); 3] = [
        (
            "settings-nav-appearance",
            "Appearance",
            SettingsTab::Appearance,
        ),
        (
            "settings-nav-typography",
            "Typography",
            SettingsTab::Typography,
        ),
        ("settings-nav-reading", "Reading", SettingsTab::Reading),
    ];

    div()
        .w(px(SIDEBAR_WIDTH))
        .flex_shrink_0()
        .h_full()
        .rounded_bl(px(RADIUS_MODAL - 1.))
        .bg(hsla_rgb(chrome.titlebar_bg))
        .border_r_1()
        .border_color(hsla_rgb(chrome.border_subtle))
        .p(px(10.))
        .flex()
        .flex_col()
        .justify_between()
        .child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(2.))
                .children(TABS.into_iter().map(|(id, label, tab)| {
                    let active = active_tab == tab;
                    let on_select = Rc::clone(&callbacks.on_select_tab);

                    div()
                        .id(id)
                        .w_full()
                        .h(px(32.))
                        .px(px(10.))
                        .rounded(px(RADIUS_CARD))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .bg(if active {
                            hsla_rgb(chrome.active_bg)
                        } else {
                            transparent()
                        })
                        .hover(move |s| {
                            s.bg(hsla_rgb(if active {
                                chrome.active_bg
                            } else {
                                chrome.hover_bg
                            }))
                            .text_color(hsla_rgb(chrome.text))
                        })
                        .on_click(move |_, window, cx| on_select(tab, window, cx))
                        .child(
                            div()
                                .w(px(2.))
                                .h(px(14.))
                                .flex_shrink_0()
                                .rounded_full()
                                .bg(if active {
                                    hsla_rgb(chrome.accent)
                                } else {
                                    transparent()
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(if active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(hsla_rgb(if active {
                                    chrome.text
                                } else {
                                    chrome.text_muted
                                }))
                                .child(label),
                        )
                })),
        )
        .child(
            div()
                .w_full()
                .px(px(10.))
                .pt(px(8.))
                .border_t_1()
                .border_color(hsla_rgb(chrome.border_subtle))
                .text_size(px(10.5))
                .text_color(hsla_rgba(chrome.text_muted, 0xCC))
                .child("Saved automatically"),
        )
        .into_any_element()
}

// ---------------------------------------------------------------------------
// Tab 1 — Appearance
// ---------------------------------------------------------------------------

fn render_appearance_tab(
    config: &AppConfig,
    theme: Theme,
    callbacks: &SettingsCallbacks,
) -> AnyElement {
    tab_scroll_pane("settings-appearance-scroll")
        .child(tab_header(
            "Appearance",
            "Choose a GitHub palette and comfortable reading column width.",
            theme,
        ))
        .child(hairline_divider(theme))
        .child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(setting_label(
                    "Theme Mode",
                    "Switch between GitHub Dark and GitHub Light palettes.",
                    theme,
                ))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .gap(px(12.))
                        .child(render_theme_preview_card(
                            "settings-theme-card-dark",
                            "Dark",
                            "GitHub Dark",
                            ThemeMode::Dark,
                            Theme::dark(),
                            config.theme_mode == ThemeMode::Dark,
                            theme,
                            Rc::clone(&callbacks.on_select_theme),
                        ))
                        .child(render_theme_preview_card(
                            "settings-theme-card-light",
                            "Light",
                            "GitHub Light",
                            ThemeMode::Light,
                            Theme::light(),
                            config.theme_mode == ThemeMode::Light,
                            theme,
                            Rc::clone(&callbacks.on_select_theme),
                        )),
                ),
        )
        .child(hairline_divider(theme))
        .child(render_column_width_picker(
            config.content_max_width,
            theme,
            Rc::clone(&callbacks.on_set_content_width),
        ))
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_theme_preview_card(
    id: &'static str,
    title: &'static str,
    subtitle: &'static str,
    mode: ThemeMode,
    preview: Theme,
    selected: bool,
    host_theme: Theme,
    on_select: SettingsCallback<ThemeMode>,
) -> AnyElement {
    let chrome = host_theme.chrome;
    let p_chrome = preview.chrome;
    let p_md = preview.markdown;
    let p_syn = preview.syntax;

    let mut card = div()
        .id(id)
        .flex_1()
        .min_w_0()
        .rounded(px(RADIUS_CARD))
        .border_1()
        .border_color(hsla_rgb(if selected {
            chrome.accent
        } else {
            chrome.border
        }))
        .bg(hsla_rgb(chrome.titlebar_bg))
        .overflow_hidden()
        .cursor_pointer()
        .flex()
        .flex_col()
        .hover(move |s| {
            s.border_color(if selected {
                hsla_rgb(chrome.accent)
            } else {
                hsla_rgba(chrome.accent, 0x88)
            })
        })
        .on_click(move |_, window, cx| on_select(mode, window, cx));

    if selected {
        card = card.shadow(vec![BoxShadow {
            color: hsla_rgba(chrome.accent, 0x4D),
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(1.),
            inset: false,
        }]);
    }

    card.child(
        // Stylized mini GitHub README wireframe using real theme colors.
        div()
            .w_full()
            .h(px(110.))
            .flex()
            .flex_col()
            .bg(hsla_rgb(p_md.canvas_bg))
            .child(
                div()
                    .w_full()
                    .h(px(18.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .bg(hsla_rgb(p_chrome.titlebar_bg))
                    .border_b_1()
                    .border_color(hsla_rgb(p_chrome.border))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(3.))
                            .child(wire_dot(hsla_rgba(p_chrome.text_muted, 0x80)))
                            .child(wire_dot(hsla_rgba(p_chrome.text_muted, 0x55)))
                            .child(wire_dot(hsla_rgba(p_chrome.text_muted, 0x3D))),
                    )
                    .child(wire_bar(44.0, 4.0, hsla_rgba(p_chrome.text_muted, 0x55)))
                    .child(div().w(px(16.))),
            )
            .child(
                div()
                    .flex_1()
                    .w_full()
                    .px(px(12.))
                    .py(px(10.))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .w_full()
                            .pb(px(4.))
                            .border_b_1()
                            .border_color(hsla_rgb(p_md.heading_border))
                            .child(wire_bar(84.0, 6.0, hsla_rgb(p_md.text))),
                    )
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.))
                                    .child(wire_pct(0.62, 4.0, hsla_rgba(p_md.text, 0xB0)))
                                    .child(wire_pct(0.24, 4.0, hsla_rgb(p_md.link))),
                            )
                            .child(wire_pct(0.74, 4.0, hsla_rgba(p_md.text_muted, 0xB8))),
                    )
                    .child(
                        div()
                            .w_full()
                            .mt(px(2.))
                            .px(px(8.))
                            .py(px(6.))
                            .rounded(px(RADIUS_CONTROL))
                            .bg(hsla_rgb(p_md.code_block_bg))
                            .border_1()
                            .border_color(hsla_rgb(p_md.code_block_border))
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .flex()
                                    .gap(px(4.))
                                    .child(wire_bar(20.0, 4.0, hsla_rgb(p_syn.keyword)))
                                    .child(wire_bar(34.0, 4.0, hsla_rgb(p_syn.function)))
                                    .child(wire_bar(24.0, 4.0, hsla_rgba(p_syn.plain, 0xB0))),
                            )
                            .child(
                                div()
                                    .pl(px(10.))
                                    .flex()
                                    .gap(px(4.))
                                    .child(wire_bar(48.0, 4.0, hsla_rgb(p_syn.string)))
                                    .child(wire_bar(24.0, 4.0, hsla_rgb(p_syn.comment))),
                            ),
                    ),
            ),
    )
    .child(
        div()
            .w_full()
            .h(px(40.))
            .px(px(12.))
            .border_t_1()
            .border_color(hsla_rgb(chrome.border_subtle))
            .bg(hsla_rgb(chrome.titlebar_bg))
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(if selected {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(hsla_rgb(chrome.text))
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(hsla_rgb(chrome.text_muted))
                            .child(subtitle),
                    ),
            )
            .child(check_badge(selected, host_theme)),
    )
    .into_any_element()
}

fn render_column_width_picker(
    current_width: f32,
    theme: Theme,
    on_set_width: SettingsCallback<f32>,
) -> AnyElement {
    let chrome = theme.chrome;

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(setting_row(
            setting_label(
                "Reading Column Width",
                "Maximum content width for centered Markdown prose and tables.",
                theme,
            ),
            badge_pill(format!("{} px", current_width.round() as i32), theme),
        ))
        .child(
            segmented_group(theme).children(COLUMN_WIDTH_PRESETS.iter().enumerate().map(
                |(ix, &(label, width_text, width_px))| {
                    let active = (current_width - width_px).abs() < 1.0;
                    let on_click = Rc::clone(&on_set_width);

                    div()
                        .id(SharedString::from(format!("settings-col-width-{ix}")))
                        .flex_1()
                        .py(px(6.))
                        .px(px(6.))
                        .rounded(px(RADIUS_CONTROL))
                        .border_1()
                        .border_color(if active {
                            hsla_rgb(chrome.accent)
                        } else {
                            transparent()
                        })
                        .bg(if active {
                            hsla_rgb(chrome.active_bg)
                        } else {
                            transparent()
                        })
                        .cursor_pointer()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(1.))
                        .hover(move |s| {
                            s.bg(hsla_rgb(if active {
                                chrome.active_bg
                            } else {
                                chrome.hover_bg
                            }))
                        })
                        .on_click(move |_, window, cx| on_click(width_px, window, cx))
                        .child(
                            div()
                                .text_size(px(12.))
                                .font_weight(if active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(hsla_rgb(if active {
                                    chrome.text
                                } else {
                                    chrome.text_muted
                                }))
                                .child(label),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(hsla_rgb(if active {
                                    chrome.accent
                                } else {
                                    chrome.text_muted
                                }))
                                .child(width_text),
                        )
                },
            )),
        )
        .into_any_element()
}

// ---------------------------------------------------------------------------
// Tab 2 — Typography
// ---------------------------------------------------------------------------

fn render_typography_tab(
    state: &SettingsState,
    config: &AppConfig,
    theme: Theme,
    callbacks: &SettingsCallbacks,
) -> AnyElement {
    if let Some(target) = state.active_picker {
        return render_font_picker_view(state, config, theme, target, callbacks);
    }

    let body_display = if config.body_font.trim().is_empty() {
        "System Default".to_string()
    } else {
        config.body_font.clone()
    };
    let mono_display = if config.mono_font.trim().is_empty() {
        format!("System Default ({})", state.default_mono_fallback)
    } else {
        config.mono_font.clone()
    };

    tab_scroll_pane("settings-typography-scroll")
        .child(tab_header(
            "Typography",
            "Tune prose scale and choose installed Display and Monospace fonts.",
            theme,
        ))
        .child(render_live_typography_preview(state, config, theme))
        .child(hairline_divider(theme))
        .child(render_font_size_section(config, theme, callbacks))
        .child(hairline_divider(theme))
        .child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(render_font_family_row(
                    "settings-pick-body-font",
                    "settings-reset-body-font",
                    "Display Font",
                    "Prose paragraphs, lists, tables, and headings",
                    &body_display,
                    state.effective_body_font(config),
                    !config.body_font.trim().is_empty(),
                    FontPickerTarget::Body,
                    theme,
                    Rc::clone(&callbacks.on_open_font_picker),
                    Rc::clone(&callbacks.on_select_body_font),
                ))
                .child(render_font_family_row(
                    "settings-pick-mono-font",
                    "settings-reset-mono-font",
                    "Code Monospace Font",
                    "Fenced code blocks and inline code spans",
                    &mono_display,
                    state.effective_mono_font(config),
                    !config.mono_font.trim().is_empty(),
                    FontPickerTarget::Mono,
                    theme,
                    Rc::clone(&callbacks.on_open_font_picker),
                    Rc::clone(&callbacks.on_select_mono_font),
                )),
        )
        .into_any_element()
}

fn render_live_typography_preview(
    state: &SettingsState,
    config: &AppConfig,
    theme: Theme,
) -> AnyElement {
    let md = theme.markdown;
    let syn = theme.syntax;
    let body_font = state.effective_body_font(config);
    let mono_font = state.effective_mono_font(config);

    let body_px = config.font_size.clamp(11.0, 20.0);
    let heading_px = (body_px * 1.25).clamp(13.5, 24.0);
    let code_px = (body_px * 0.87).clamp(10.5, 17.5);

    div()
        .w_full()
        .rounded(px(RADIUS_CARD))
        .border_1()
        .border_color(hsla_rgb(theme.chrome.border))
        .bg(hsla_rgb(md.canvas_bg))
        .px(px(14.))
        .py(px(11.))
        .flex()
        .flex_col()
        .gap(px(7.))
        .child(
            div()
                .w_full()
                .pb(px(5.))
                .border_b_1()
                .border_color(hsla_rgb(md.heading_border))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .font_family(body_font.clone())
                        .text_size(px(heading_px))
                        .font_weight(FontWeight::BOLD)
                        .text_color(hsla_rgb(md.text))
                        .child("Heading Preview"),
                )
                .child(badge_pill("LIVE", theme)),
        )
        .child(
            div()
                .w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(4.))
                .font_family(body_font)
                .text_size(px(body_px))
                .text_color(hsla_rgb(md.text))
                .child("Body text with")
                .child(
                    div()
                        .px(px(5.))
                        .py(px(1.))
                        .rounded(px(RADIUS_CONTROL))
                        .bg(hsla_rgb(md.inline_code_bg))
                        .font_family(mono_font.clone())
                        .text_size(px(code_px))
                        .text_color(hsla_rgb(md.inline_code_text))
                        .child("inline_code"),
                )
                .child("& 中文排版效果"),
        )
        .child(
            div()
                .w_full()
                .rounded(px(RADIUS_CONTROL))
                .bg(hsla_rgb(md.code_block_bg))
                .border_1()
                .border_color(hsla_rgb(md.code_block_border))
                .px(px(10.))
                .py(px(7.))
                .font_family(mono_font)
                .text_size(px(code_px))
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .flex()
                        .child(div().text_color(hsla_rgb(syn.keyword)).child("fn "))
                        .child(div().text_color(hsla_rgb(syn.function)).child("main"))
                        .child(div().text_color(hsla_rgb(syn.punctuation)).child("() {")),
                )
                .child(
                    div()
                        .pl(px(14.))
                        .flex()
                        .child(div().text_color(hsla_rgb(syn.function)).child("println!"))
                        .child(div().text_color(hsla_rgb(syn.punctuation)).child("("))
                        .child(div().text_color(hsla_rgb(syn.string)).child("\"Hello\""))
                        .child(div().text_color(hsla_rgb(syn.punctuation)).child("); }")),
                ),
        )
        .into_any_element()
}

fn render_font_size_section(
    config: &AppConfig,
    theme: Theme,
    callbacks: &SettingsCallbacks,
) -> AnyElement {
    let chrome = theme.chrome;
    let can_zoom_out = config.font_size > MIN_FONT_SIZE + 0.01;
    let can_zoom_in = config.font_size < MAX_FONT_SIZE - 0.01;
    let is_default = (config.font_size - DEFAULT_FONT_SIZE).abs() < 0.01;

    let on_zoom_out = Rc::clone(&callbacks.on_zoom_out);
    let on_zoom_in = Rc::clone(&callbacks.on_zoom_in);
    let on_reset_zoom = Rc::clone(&callbacks.on_reset_zoom);
    let on_set_font_size = Rc::clone(&callbacks.on_set_font_size);

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(setting_row(
            setting_label(
                "Base Font Size",
                "Scales document prose, headings, and code proportionally.",
                theme,
            ),
            div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(control_btn(
                    "settings-font-dec",
                    "−",
                    can_zoom_out,
                    false,
                    true,
                    theme,
                    move |window, cx| on_zoom_out(window, cx),
                ))
                .child(
                    div()
                        .w(px(54.))
                        .h(px(CONTROL_HEIGHT))
                        .rounded(px(RADIUS_CONTROL))
                        .border_1()
                        .border_color(hsla_rgb(chrome.border_subtle))
                        .bg(hsla_rgb(chrome.titlebar_bg))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(hsla_rgb(chrome.text))
                        .child(format!("{} px", config.font_size.round() as i32)),
                )
                .child(control_btn(
                    "settings-font-inc",
                    "+",
                    can_zoom_in,
                    false,
                    true,
                    theme,
                    move |window, cx| on_zoom_in(window, cx),
                ))
                .child(control_btn(
                    "settings-font-reset",
                    "Reset",
                    !is_default,
                    false,
                    false,
                    theme,
                    move |window, cx| on_reset_zoom(window, cx),
                )),
        ))
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(hsla_rgb(chrome.text_muted))
                        .child("Quick presets"),
                )
                .child(
                    segmented_group(theme).children(FONT_SIZE_PRESETS.iter().enumerate().map(
                        |(ix, &size)| {
                            let active = (config.font_size - size).abs() < 0.25;
                            let on_pick = Rc::clone(&on_set_font_size);

                            segment_btn(
                                SharedString::from(format!("settings-font-preset-{ix}")),
                                format!("{} px", size as i32),
                                active,
                                theme,
                                move |window, cx| on_pick(size, window, cx),
                            )
                        },
                    )),
                ),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_font_family_row(
    pick_id: &'static str,
    reset_id: &'static str,
    title: &'static str,
    description: &'static str,
    current_label: &str,
    preview_family: SharedString,
    has_override: bool,
    target: FontPickerTarget,
    theme: Theme,
    on_open_picker: SettingsCallback<Option<FontPickerTarget>>,
    on_reset_font: SettingsCallback<String>,
) -> AnyElement {
    let chrome = theme.chrome;

    surface_card(theme)
        .px(px(12.))
        .py(px(9.))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(setting_label(title, description, theme))
                .child(
                    div()
                        .mt(px(2.))
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .font_family(preview_family)
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(hsla_rgb(if has_override {
                            chrome.accent
                        } else {
                            chrome.text
                        }))
                        .child(current_label.to_string()),
                ),
        )
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(6.))
                .when(has_override, |el| {
                    el.child(control_btn(
                        reset_id,
                        "Reset",
                        true,
                        false,
                        false,
                        theme,
                        move |window, cx| on_reset_font(String::new(), window, cx),
                    ))
                })
                .child(control_btn(
                    pick_id,
                    "Change…",
                    true,
                    true,
                    false,
                    theme,
                    move |window, cx| on_open_picker(Some(target), window, cx),
                )),
        )
        .into_any_element()
}

fn render_font_picker_view(
    state: &SettingsState,
    config: &AppConfig,
    theme: Theme,
    target: FontPickerTarget,
    callbacks: &SettingsCallbacks,
) -> AnyElement {
    let chrome = theme.chrome;

    let (title, selected_font, fonts_source, total_count, scroll_handle, default_hint) =
        match target {
            FontPickerTarget::Body => (
                "Display Font",
                config.body_font.clone(),
                Arc::clone(&state.filtered_body),
                state.all_fonts.len(),
                &state.body_scroll,
                ".SystemUIFont".to_string(),
            ),
            FontPickerTarget::Mono => {
                let total = if state.show_all_for_mono || state.mono_fonts.is_empty() {
                    state.all_fonts.len()
                } else {
                    state.mono_fonts.len()
                };
                (
                    "Code Monospace Font",
                    config.mono_font.clone(),
                    Arc::clone(&state.filtered_mono),
                    total,
                    &state.mono_scroll,
                    format!("Auto · {}", state.default_mono_fallback),
                )
            }
        };

    let matched_count = fonts_source.len();
    let item_count = matched_count + 1;
    let has_override = !selected_font.trim().is_empty();
    let search_query = state.search_query.clone();
    let search_focused = state.is_search_focused();
    let show_all_for_mono = state.show_all_for_mono;

    let on_back = Rc::clone(&callbacks.on_open_font_picker);
    let on_focus_search = Rc::clone(&callbacks.on_open_font_picker);
    let on_clear_search = Rc::clone(&callbacks.on_clear_font_search);
    let on_toggle_mono = Rc::clone(&callbacks.on_toggle_mono_show_all);
    let on_switch_body = Rc::clone(&callbacks.on_open_font_picker);
    let on_switch_mono = Rc::clone(&callbacks.on_open_font_picker);
    let on_pick_font: SettingsCallback<String> = match target {
        FontPickerTarget::Body => Rc::clone(&callbacks.on_select_body_font),
        FontPickerTarget::Mono => Rc::clone(&callbacks.on_select_mono_font),
    };
    let on_reset_default = Rc::clone(&on_pick_font);

    let fonts_for_list = Arc::clone(&fonts_source);
    let default_hint_for_list = default_hint.clone();
    let list_id = match target {
        FontPickerTarget::Body => "settings-body-font-list",
        FontPickerTarget::Mono => "settings-mono-font-list",
    };

    let font_list = uniform_list(list_id, item_count, move |range, _window, _cx| {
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
                let on_select = Rc::clone(&on_pick_font);
                let chosen = font_name.clone();
                let sample_family = if is_default {
                    SharedString::from(".SystemUIFont")
                } else {
                    SharedString::from(font_name.clone())
                };

                div()
                    .id(SharedString::from(format!("font-opt-{target:?}-{ix}")))
                    .w_full()
                    .h(px(30.))
                    .px(px(10.))
                    .rounded(px(RADIUS_CONTROL))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .cursor_pointer()
                    .bg(if is_selected {
                        hsla_rgb(chrome.active_bg)
                    } else {
                        transparent()
                    })
                    .hover(move |s| s.bg(hsla_rgb(chrome.hover_bg)))
                    .on_click(move |_, window, cx| on_select(chosen.clone(), window, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(12.))
                                    .font_weight(if is_selected {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(hsla_rgb(if is_selected {
                                        chrome.text
                                    } else {
                                        chrome.text_muted
                                    }))
                                    .child(display),
                            )
                            .when(is_default, |el| {
                                el.child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(px(10.5))
                                        .text_color(hsla_rgba(chrome.text_muted, 0xCC))
                                        .child(default_hint_for_list.clone()),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .when(!is_default, |el| {
                                el.child(
                                    div()
                                        .font_family(sample_family)
                                        .text_size(px(11.5))
                                        .text_color(hsla_rgba(chrome.text_muted, 0xCC))
                                        .child("Aa 01"),
                                )
                            })
                            .child(
                                div()
                                    .w(px(14.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(hsla_rgb(chrome.accent))
                                    .child(if is_selected { "✓" } else { "" }),
                            ),
                    )
            })
            .collect::<Vec<_>>()
    })
    .track_scroll(scroll_handle)
    .size_full();

    let (live_sample_family, live_sample_text) = match target {
        FontPickerTarget::Body => (
            state.effective_body_font(config),
            "The quick brown fox jumps over the lazy dog · 中文排版效果",
        ),
        FontPickerTarget::Mono => (
            state.effective_mono_font(config),
            "fn parse(src: &str) -> Result<Doc, Error> { Ok(doc) }",
        ),
    };

    div()
        .flex_1()
        .min_h_0()
        .w_full()
        .px(px(CONTENT_PAD_X))
        .py(px(14.))
        .flex()
        .flex_col()
        .gap(px(10.))
        // Top navigation bar
        .child(
            div()
                .w_full()
                .flex_shrink_0()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(control_btn(
                            "settings-font-picker-back",
                            "← Back",
                            true,
                            false,
                            false,
                            theme,
                            move |window, cx| on_back(None, window, cx),
                        ))
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(hsla_rgb(chrome.text))
                                .child(title),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .when(has_override, |el| {
                            el.child(control_btn(
                                "settings-picker-reset-default",
                                "Reset",
                                true,
                                false,
                                false,
                                theme,
                                move |window, cx| on_reset_default(String::new(), window, cx),
                            ))
                        })
                        .child(
                            segmented_group(theme)
                                .child(segment_btn(
                                    "settings-picker-switch-body",
                                    "Display",
                                    target == FontPickerTarget::Body,
                                    theme,
                                    move |window, cx| {
                                        on_switch_body(Some(FontPickerTarget::Body), window, cx)
                                    },
                                ))
                                .child(segment_btn(
                                    "settings-picker-switch-mono",
                                    "Code",
                                    target == FontPickerTarget::Mono,
                                    theme,
                                    move |window, cx| {
                                        on_switch_mono(Some(FontPickerTarget::Mono), window, cx)
                                    },
                                )),
                        ),
                ),
        )
        // Compact live sample strip
        .child(
            div()
                .w_full()
                .flex_shrink_0()
                .px(px(12.))
                .py(px(7.))
                .rounded(px(RADIUS_CARD))
                .bg(hsla_rgb(theme.markdown.canvas_bg))
                .border_1()
                .border_color(hsla_rgb(chrome.border_subtle))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .font_family(live_sample_family)
                .text_size(px(config.font_size.clamp(12., 16.5)))
                .text_color(hsla_rgb(theme.markdown.text))
                .child(live_sample_text),
        )
        // Search input + monospace filter toggle
        .child(
            div()
                .w_full()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .id("settings-font-search-box")
                        .flex_1()
                        .min_w_0()
                        .h(px(SEARCH_HEIGHT))
                        .px(px(10.))
                        .rounded(px(RADIUS_CARD))
                        .bg(hsla_rgb(chrome.titlebar_bg))
                        .border_1()
                        .border_color(hsla_rgb(if search_focused {
                            chrome.accent
                        } else {
                            chrome.border
                        }))
                        .cursor_text()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .on_click(move |_, window, cx| {
                            on_focus_search(Some(target), window, cx);
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_size(px(12.))
                                .text_color(hsla_rgb(if search_query.is_empty() {
                                    chrome.text_muted
                                } else {
                                    chrome.text
                                }))
                                .child(if search_query.is_empty() {
                                    "Search installed fonts…".to_string()
                                } else {
                                    search_query.clone()
                                })
                                .when(search_focused, |el| {
                                    el.child(
                                        div()
                                            .ml(px(1.))
                                            .w(px(1.5))
                                            .h(px(13.))
                                            .flex_shrink_0()
                                            .rounded_full()
                                            .bg(hsla_rgb(chrome.accent)),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(hsla_rgb(chrome.text_muted))
                                        .child(format!("{matched_count} / {total_count}")),
                                )
                                .when(!search_query.is_empty(), |el| {
                                    el.child(icon_close_button(
                                        "settings-font-search-clear",
                                        18.0,
                                        10.0,
                                        false,
                                        theme,
                                        move |window, cx| on_clear_search(window, cx),
                                    ))
                                }),
                        ),
                )
                .when(target == FontPickerTarget::Mono, |el| {
                    let on_mono_only = Rc::clone(&on_toggle_mono);
                    let on_all_fonts = Rc::clone(&on_toggle_mono);
                    el.child(
                        segmented_group(theme)
                            .flex_shrink_0()
                            .child(segment_btn(
                                "settings-mono-filter-only",
                                "Monospace only",
                                !show_all_for_mono,
                                theme,
                                move |window, cx| {
                                    if show_all_for_mono {
                                        on_mono_only(window, cx);
                                    }
                                },
                            ))
                            .child(segment_btn(
                                "settings-mono-filter-all",
                                "All fonts",
                                show_all_for_mono,
                                theme,
                                move |window, cx| {
                                    if !show_all_for_mono {
                                        on_all_fonts(window, cx);
                                    }
                                },
                            )),
                    )
                }),
        )
        // Virtualized font list
        .child(
            div()
                .flex_1()
                .min_h(px(140.))
                .w_full()
                .rounded(px(RADIUS_CARD))
                .border_1()
                .border_color(hsla_rgb(chrome.border_subtle))
                .bg(hsla_rgb(chrome.panel_bg))
                .p(px(4.))
                .overflow_hidden()
                .child(font_list),
        )
        .into_any_element()
}

// ---------------------------------------------------------------------------
// Tab 3 — Reading
// ---------------------------------------------------------------------------

fn render_reading_tab(
    state: &SettingsState,
    config: &AppConfig,
    theme: Theme,
    callbacks: &SettingsCallbacks,
) -> AnyElement {
    let on_scroll = Rc::clone(&callbacks.on_toggle_code_wrap);
    let on_wrap = Rc::clone(&callbacks.on_toggle_code_wrap);
    let mono_font = state.effective_mono_font(config);

    tab_scroll_pane("settings-reading-scroll")
        .child(tab_header(
            "Reading",
            "Configure code block line wrapping and review keyboard shortcuts.",
            theme,
        ))
        .child(hairline_divider(theme))
        .child(setting_row(
            setting_label(
                "Code Block Line Wrapping",
                "Wrap long code lines instead of showing a horizontal scrollbar.",
                theme,
            ),
            segmented_group(theme)
                .flex_shrink_0()
                .child(segment_btn(
                    "settings-code-wrap-scroll",
                    "Horizontal Scroll",
                    !config.code_wrap,
                    theme,
                    move |window, cx| on_scroll(false, window, cx),
                ))
                .child(segment_btn(
                    "settings-code-wrap-soft",
                    "Soft Wrap",
                    config.code_wrap,
                    theme,
                    move |window, cx| on_wrap(true, window, cx),
                )),
        ))
        .child(hairline_divider(theme))
        .child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(setting_label(
                    "Keyboard Shortcuts",
                    "Quick reference for navigation, theme switching, and zoom controls.",
                    theme,
                ))
                .child(render_shortcuts_table(mono_font, theme)),
        )
        .into_any_element()
}

fn render_shortcuts_table(mono_font: SharedString, theme: Theme) -> AnyElement {
    let chrome = theme.chrome;

    const SHORTCUTS: &[(&str, &[&str])] = &[
        ("Open Markdown file", &["Ctrl/Cmd", "O"]),
        ("Copy selected text", &["Ctrl/Cmd", "C"]),
        ("Open Settings", &["Ctrl/Cmd", ","]),
        ("Toggle Light / Dark theme", &["Ctrl/Cmd", "Shift", "T"]),
        ("Toggle Outline sidebar", &["Ctrl/Cmd", "Shift", "O"]),
        ("Toggle code line wrap", &["Alt", "Z"]),
        ("Reload current file", &["Ctrl/Cmd", "R"]),
        ("Zoom in / out / reset", &["Ctrl/Cmd", "+", "-", "0"]),
        ("Scroll to top", &["Home"]),
        ("Close modal / sidebar", &["Esc"]),
    ];

    div()
        .w_full()
        .rounded(px(RADIUS_CARD))
        .border_1()
        .border_color(hsla_rgb(chrome.border_subtle))
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(
            div()
                .w_full()
                .h(px(26.))
                .px(px(12.))
                .bg(hsla_rgb(chrome.titlebar_bg))
                .border_b_1()
                .border_color(hsla_rgb(chrome.border_subtle))
                .flex()
                .items_center()
                .justify_between()
                .text_size(px(10.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(hsla_rgb(chrome.text_muted))
                .child("ACTION")
                .child("SHORTCUT"),
        )
        .children(SHORTCUTS.iter().enumerate().map(|(ix, &(action, keys))| {
            let is_last = ix + 1 == SHORTCUTS.len();
            let is_zoom_combo = keys.len() == 4 && keys[1] == "+";

            div()
                .w_full()
                .h(px(28.))
                .px(px(12.))
                .bg(if ix % 2 == 1 {
                    hsla_rgba(chrome.titlebar_bg, 0x66)
                } else {
                    hsla_rgb(chrome.panel_bg)
                })
                .when(!is_last, |el| {
                    el.border_b_1().border_color(hsla_rgb(chrome.border_subtle))
                })
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(hsla_rgb(chrome.text))
                        .child(action),
                )
                .child(render_keycap_combo(
                    keys,
                    is_zoom_combo,
                    mono_font.clone(),
                    theme,
                ))
        }))
        .into_any_element()
}

fn render_keycap_combo(
    keys: &[&'static str],
    is_zoom_combo: bool,
    mono_font: SharedString,
    theme: Theme,
) -> AnyElement {
    let mut row = div().flex_shrink_0().flex().items_center().gap(px(4.));
    for (idx, &key) in keys.iter().enumerate() {
        if idx > 0 {
            let sep = if is_zoom_combo && idx >= 2 { "/" } else { "+" };
            row = row.child(
                div()
                    .text_size(px(10.))
                    .text_color(hsla_rgb(theme.chrome.text_muted))
                    .child(sep),
            );
        }
        row = row.child(keycap_pill(key, mono_font.clone(), theme));
    }
    row.into_any_element()
}

// ---------------------------------------------------------------------------
// Shared UI Primitives
// ---------------------------------------------------------------------------

fn tab_scroll_pane(id: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_y_scroll()
        .px(px(CONTENT_PAD_X))
        .py(px(CONTENT_PAD_Y))
        .flex()
        .flex_col()
        .gap(px(SECTION_GAP))
}

fn surface_card(theme: Theme) -> Div {
    div()
        .w_full()
        .rounded(px(RADIUS_CARD))
        .border_1()
        .border_color(hsla_rgb(theme.chrome.border_subtle))
        .bg(hsla_rgb(theme.chrome.titlebar_bg))
}

fn segmented_group(theme: Theme) -> Div {
    div()
        .p(px(2.))
        .rounded(px(RADIUS_CARD))
        .bg(hsla_rgb(theme.chrome.titlebar_bg))
        .border_1()
        .border_color(hsla_rgb(theme.chrome.border_subtle))
        .flex()
        .gap(px(2.))
}

fn setting_row(label: impl IntoElement, control: impl IntoElement) -> AnyElement {
    div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(14.))
        .child(label)
        .child(control)
        .into_any_element()
}

fn tab_header(title: &'static str, subtitle: &'static str, theme: Theme) -> AnyElement {
    let chrome = theme.chrome;
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            div()
                .text_size(px(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(hsla_rgb(chrome.text))
                .child(title),
        )
        .child(
            div()
                .text_size(px(11.5))
                .text_color(hsla_rgb(chrome.text_muted))
                .child(subtitle),
        )
        .into_any_element()
}

fn setting_label(title: &'static str, description: &'static str, theme: Theme) -> AnyElement {
    let chrome = theme.chrome;
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(1.))
        .child(
            div()
                .text_size(px(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(hsla_rgb(chrome.text))
                .child(title),
        )
        .child(
            div()
                .text_size(px(11.))
                .text_color(hsla_rgb(chrome.text_muted))
                .child(description),
        )
        .into_any_element()
}

fn hairline_divider(theme: Theme) -> AnyElement {
    div()
        .w_full()
        .h(px(1.))
        .flex_shrink_0()
        .bg(hsla_rgb(theme.chrome.border_subtle))
        .into_any_element()
}

fn badge_pill(label: impl Into<SharedString>, theme: Theme) -> AnyElement {
    let chrome = theme.chrome;
    div()
        .flex_shrink_0()
        .px(px(6.))
        .py(px(2.))
        .rounded(px(RADIUS_CONTROL))
        .bg(hsla_rgb(chrome.titlebar_bg))
        .border_1()
        .border_color(hsla_rgb(chrome.border_subtle))
        .text_size(px(10.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(hsla_rgb(chrome.text_muted))
        .child(label.into())
        .into_any_element()
}

fn keycap_pill(label: &'static str, mono_font: SharedString, theme: Theme) -> AnyElement {
    let chrome = theme.chrome;
    div()
        .px(px(5.5))
        .py(px(1.5))
        .rounded(px(RADIUS_CONTROL))
        .bg(hsla_rgb(chrome.titlebar_bg))
        .border_1()
        .border_color(hsla_rgb(chrome.border))
        .font_family(mono_font)
        .text_size(px(10.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(hsla_rgb(chrome.text))
        .child(label)
        .into_any_element()
}

fn check_badge(selected: bool, theme: Theme) -> AnyElement {
    let chrome = theme.chrome;
    if selected {
        div()
            .w(px(16.))
            .h(px(16.))
            .rounded_full()
            .bg(hsla_rgb(chrome.accent))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(10.))
            .font_weight(FontWeight::BOLD)
            .text_color(rgb(0xFFFFFF))
            .child("✓")
            .into_any_element()
    } else {
        div()
            .w(px(16.))
            .h(px(16.))
            .rounded_full()
            .border_1()
            .border_color(hsla_rgb(chrome.border))
            .into_any_element()
    }
}

fn icon_close_button(
    id: &'static str,
    size_px: f32,
    icon_px: f32,
    danger_hover: bool,
    theme: Theme,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let chrome = theme.chrome;
    let hover_fg = if danger_hover {
        hsla_rgb(chrome.close_hover_fg)
    } else {
        hsla_rgb(chrome.text)
    };
    div()
        .id(id)
        .group(id)
        .w(px(size_px))
        .h(px(size_px))
        .rounded(px(RADIUS_CONTROL))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| {
            if danger_hover {
                s.bg(hsla_rgb(chrome.close_hover_bg))
            } else {
                s.bg(hsla_rgb(chrome.hover_bg))
            }
        })
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            on_click(window, cx);
        })
        .child(
            icon_svg(Icon::WindowClose, icon_px, hsla_rgb(chrome.text_muted))
                .group_hover(id, move |s| s.text_color(hover_fg)),
        )
        .into_any_element()
}

fn control_btn(
    id: &'static str,
    label: &'static str,
    enabled: bool,
    primary: bool,
    square: bool,
    theme: Theme,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let chrome = theme.chrome;
    let mut el = div()
        .id(id)
        .h(px(CONTROL_HEIGHT))
        .rounded(px(RADIUS_CONTROL))
        .border_1()
        .border_color(if primary && enabled {
            hsla_rgba(chrome.accent, 0x88)
        } else {
            hsla_rgb(chrome.border_subtle)
        })
        .bg(if primary && enabled {
            hsla_rgba(chrome.accent, 0x1E)
        } else {
            hsla_rgb(chrome.titlebar_bg)
        })
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(if square { 13. } else { 11.5 }))
        .font_weight(if primary {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_color(hsla_rgb(if !enabled {
            chrome.text_muted
        } else if primary {
            chrome.accent
        } else {
            chrome.text
        }));

    el = if square {
        el.w(px(CONTROL_HEIGHT))
    } else {
        el.px(px(10.))
    };

    if enabled {
        el = el
            .cursor_pointer()
            .hover(move |s| {
                if primary {
                    s.bg(hsla_rgba(chrome.accent, 0x30))
                        .border_color(hsla_rgb(chrome.accent))
                } else {
                    s.bg(hsla_rgb(chrome.hover_bg))
                        .border_color(hsla_rgb(chrome.border))
                }
            })
            .on_click(move |_, window, cx| on_click(window, cx));
    }

    el.child(label).into_any_element()
}

fn segment_btn(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    active: bool,
    theme: Theme,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let chrome = theme.chrome;
    div()
        .id(id.into())
        .h(px(SEGMENT_HEIGHT))
        .px(px(9.))
        .rounded(px(RADIUS_CONTROL))
        .bg(if active {
            hsla_rgb(chrome.active_bg)
        } else {
            transparent()
        })
        .cursor_pointer()
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(11.))
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_color(hsla_rgb(if active {
            chrome.text
        } else {
            chrome.text_muted
        }))
        .hover(move |s| {
            if active {
                s.bg(hsla_rgb(chrome.active_bg))
            } else {
                s.bg(hsla_rgb(chrome.hover_bg))
                    .text_color(hsla_rgb(chrome.text))
            }
        })
        .on_click(move |_, window, cx| on_click(window, cx))
        .child(label.into())
        .into_any_element()
}

#[inline]
fn wire_dot(color: Hsla) -> Div {
    div().w(px(5.)).h(px(5.)).rounded_full().bg(color)
}

#[inline]
fn wire_bar(w: f32, h: f32, color: Hsla) -> Div {
    div().w(px(w)).h(px(h)).rounded(px(2.)).bg(color)
}

#[inline]
fn wire_pct(w: f32, h: f32, color: Hsla) -> Div {
    div().w(relative(w)).h(px(h)).rounded(px(2.)).bg(color)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Keystroke, Modifiers};

    fn key_event(key: &str, key_char: Option<&str>, modifiers: Modifiers) -> KeyDownEvent {
        KeyDownEvent {
            keystroke: Keystroke {
                modifiers,
                key: key.to_string(),
                key_char: key_char.map(ToString::to_string),
            },
            is_held: false,
            prefer_character_input: false,
        }
    }

    #[test]
    fn monospace_font_filter_detects_common_families() {
        assert!(is_likely_monospace("JetBrains Mono"));
        assert!(is_likely_monospace("Fira Code"));
        assert!(is_likely_monospace("DejaVu Sans Mono"));
        assert!(is_likely_monospace("Menlo"));
        assert!(is_likely_monospace("Consolas"));
        assert!(is_likely_monospace("Iosevka Term"));
        assert!(is_likely_monospace("Cascadia Code"));
        assert!(!is_likely_monospace("Inter"));
        assert!(!is_likely_monospace("Roboto"));
        assert!(!is_likely_monospace("Noto Sans"));
    }

    #[test]
    fn font_resolution_helpers_and_defaults() {
        let fonts = vec![
            "DejaVu Sans".into(),
            "DejaVu Sans Mono".into(),
            "JetBrains Mono".into(),
            "Inter".into(),
        ];
        let state = SettingsState::new(fonts);
        assert_eq!(state.mono_fonts().len(), 2);

        assert_eq!(resolve_body_font_family("").as_ref(), ".SystemUIFont");
        assert_eq!(resolve_body_font_family("  ").as_ref(), ".SystemUIFont");
        assert_eq!(resolve_body_font_family("Inter").as_ref(), "Inter");

        assert_eq!(
            resolve_mono_font_family("", state.mono_fonts()).as_ref(),
            "JetBrains Mono"
        );
        assert_eq!(
            resolve_mono_font_family("Fira Code", state.mono_fonts()).as_ref(),
            "Fira Code"
        );
        assert_eq!(resolve_mono_font_family("", &[]).as_ref(), "monospace");

        let mut cfg = AppConfig::default();
        assert_eq!(state.effective_body_font(&cfg).as_ref(), ".SystemUIFont");
        assert_eq!(state.effective_mono_font(&cfg).as_ref(), "JetBrains Mono");

        cfg.body_font = "Inter".into();
        cfg.mono_font = "DejaVu Sans Mono".into();
        assert_eq!(state.effective_body_font(&cfg).as_ref(), "Inter");
        assert_eq!(state.effective_mono_font(&cfg).as_ref(), "DejaVu Sans Mono");
    }

    #[test]
    fn search_filtering_and_key_down_handling() {
        let mut state = SettingsState::new(vec![
            "Inter".into(),
            "IBM Plex Sans".into(),
            "IBM Plex Mono".into(),
            "JetBrains Mono".into(),
            "Fira Code".into(),
            "Noto Sans CJK SC".into(),
        ]);

        // Unfocused search ignores keystrokes.
        assert!(!state.is_search_focused());
        assert!(!state.handle_key_down(&key_event("j", Some("j"), Modifiers::default())));

        // Opening the font picker focuses search.
        state.set_font_picker(Some(FontPickerTarget::Body));
        assert!(state.is_search_focused());
        assert_eq!(state.filtered_body_fonts().len(), 6);

        // Typing filters case-insensitively and supports multi-token matching.
        for ch in ["i", "b", "m", " ", "o"] {
            assert!(state.handle_key_down(&key_event(ch, Some(ch), Modifiers::default())));
        }
        assert_eq!(state.font_search_query(), "ibm o");
        assert_eq!(state.filtered_body_fonts(), &["IBM Plex Mono".to_string()]);
        assert_eq!(state.filtered_mono_fonts(), &["IBM Plex Mono".to_string()]);

        // Global shortcuts (Ctrl+, / Cmd+Q) pass through unconsumed.
        let ctrl = Modifiers {
            control: true,
            ..Default::default()
        };
        assert!(!state.handle_key_down(&key_event(",", None, ctrl)));

        // Backspace trims one character and widens matches.
        assert!(state.handle_key_down(&key_event("backspace", None, Modifiers::default())));
        assert_eq!(state.font_search_query(), "ibm ");
        assert_eq!(
            state.filtered_body_fonts(),
            &["IBM Plex Sans".to_string(), "IBM Plex Mono".to_string()]
        );

        // First Escape clears the non-empty query; second Escape closes the picker.
        assert!(state.handle_key_down(&key_event("escape", None, Modifiers::default())));
        assert_eq!(state.font_search_query(), "");
        assert_eq!(state.filtered_body_fonts().len(), 6);
        assert_eq!(state.active_font_picker(), Some(FontPickerTarget::Body));

        assert!(state.handle_key_down(&key_event("escape", None, Modifiers::default())));
        assert_eq!(state.active_font_picker(), None);
        assert!(!state.is_search_focused());
    }

    #[test]
    fn mono_show_all_and_tab_switching() {
        let mut state = SettingsState::new(vec![
            "Inter".into(),
            "JetBrains Mono".into(),
            "Fira Code".into(),
        ]);

        assert_eq!(state.filtered_mono_fonts().len(), 2);
        state.toggle_mono_show_all();
        assert!(state.show_all_for_mono());
        assert_eq!(state.filtered_mono_fonts().len(), 3);

        state.set_font_picker(Some(FontPickerTarget::Mono));
        assert_eq!(state.active_tab(), SettingsTab::Typography);
        assert!(state.is_search_focused());

        // Leaving Typography closes the picker and blurs search.
        state.set_active_tab(SettingsTab::Reading);
        assert_eq!(state.active_tab(), SettingsTab::Reading);
        assert_eq!(state.active_font_picker(), None);
        assert!(!state.is_search_focused());
    }
}
