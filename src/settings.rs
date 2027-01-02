//! Centered, Zed-inspired Settings modal for `mdview`.
//!
//! Organized into four categories (`Appearance`, `Typography`, `General`, `Shortcuts`) with:
//! - GitHub Dark, Light, and System theme preview cards
//! - Reading column width presets (`720px` / `880px` / `1080px` / `1280px`)
//! - Live typography preview updating immediately with font family, size, and theme
//! - Searchable Display and Monospace font pickers with virtualized [`uniform_list`] rendering
//! - External editor configuration (Auto + lazily-detected editors + custom command input)
//!   and code block line-wrapping toggle
//! - Interactive keyboard shortcut customizer with live key recording and conflict detection

use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    div, point, prelude::*, px, relative, rgb, rgba, uniform_list, AnyElement, App, BoxShadow, Div,
    FontFallbacks, FontWeight, Hsla, KeyDownEvent, MouseButton, SharedString, Stateful,
    UniformListScrollHandle, Window,
};
use mdview::config::{AppConfig, DEFAULT_FONT_SIZE, MAX_FONT_SIZE, MIN_FONT_SIZE};
use mdview::editor::{detected_editors, DetectedEditor};
use mdview::i18n::{LanguagePreference, Locale};
use mdview::keybindings::{canonical_from_parts, KeyAction};
use mdview::theme::{Rgb, Theme, ThemeMode, ThemePreference};
use mdview::update::UpdateStatus;

use crate::icons::{icon_svg, Icon};

const MAX_SEARCH_QUERY_CHARS: usize = 64;
const MAX_EDITOR_COMMAND_CHARS: usize = 256;
const FONT_SIZE_PRESETS: [f32; 4] = [13.0, 15.0, 17.0, 19.0];
const COLUMN_WIDTH_PRESETS: [(&str, &str, f32); 4] = [
    ("Compact", "720px", 720.0),
    ("Standard", "880px", 880.0),
    ("Wide", "1080px", 1080.0),
    ("Full", "1280px", 1280.0),
];

// Unified layout & geometry tokens for the Settings modal.
const MODAL_WIDTH: f32 = 740.0;
const MODAL_HEIGHT: f32 = 560.0;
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
    General,
    Shortcuts,
}

/// Which font family is currently being selected in the expandable Typography font picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontPickerTarget {
    Body,
    Mono,
}

/// Which Settings interactive control currently owns keyboard input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsKeyboardMode {
    None,
    FontSearch,
    EditorInput,
    RecordingShortcut,
}

/// Result of routing a [`KeyDownEvent`] into [`SettingsState`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsKeyOutcome {
    /// Event was not consumed by Settings.
    Ignored,
    /// Event was handled internally; caller should stop propagation and refresh.
    Consumed,
    /// User pressed Enter in the custom editor command field; persist this command.
    CommitEditorCommand(String),
    /// User recorded a candidate shortcut for `action`.
    AssignShortcut { action: KeyAction, keystroke: String },
    /// User pressed Backspace while recording `action` to reset it to default.
    ResetShortcut(KeyAction),
}

/// Inline validation/test feedback displayed beneath the External Editor command field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorTestFeedback {
    pub ok: bool,
    pub message: String,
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
    default_ui_fallback: SharedString,
    default_mono_fallback: SharedString,
    editor_input: String,
    editor_cursor: usize,
    editor_focused: bool,
    editor_feedback: Option<EditorTestFeedback>,
    recording_action: Option<KeyAction>,
    shortcut_warning: Option<String>,
}

impl SettingsState {
    /// Builds [`SettingsState`] from the installed font list returned by GPUI's text system.
    ///
    /// Deliberately does NOT trigger external editor detection so startup remains zero-overhead.
    pub fn new(mut all_fonts: Vec<String>) -> Self {
        all_fonts.retain(|name| !name.trim().is_empty());
        let mono_fonts: Vec<String> = all_fonts
            .iter()
            .filter(|name| is_likely_monospace(name))
            .cloned()
            .collect();

        let default_ui_fallback = pick_default_ui_font(&all_fonts);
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
            default_ui_fallback,
            default_mono_fallback,
            editor_input: String::new(),
            editor_cursor: 0,
            editor_focused: false,
            editor_feedback: None,
            recording_action: None,
            shortcut_warning: None,
        }
    }

    /// Alias for [`Self::new`] preserving compatibility with earlier callers.
    #[allow(dead_code)]
    pub fn from_font_names(all_fonts: Vec<String>) -> Self {
        Self::new(all_fonts)
    }

    /// Returns the currently active Settings category tab.
    #[inline]
    pub fn active_tab(&self) -> SettingsTab {
        self.active_tab
    }

    /// Switches the active Settings category tab, clearing transient input/recording focus from
    /// the previous tab.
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
        if tab != SettingsTab::General {
            self.editor_focused = false;
        }
        if tab != SettingsTab::Shortcuts {
            self.recording_action = None;
            self.shortcut_warning = None;
        }
    }

    /// Resets transient modal interaction states when Settings is closed.
    pub fn reset_transient_focus(&mut self) {
        self.active_picker = None;
        self.search_focused = false;
        self.clear_font_search();
        self.editor_focused = false;
        self.recording_action = None;
        self.shortcut_warning = None;
    }

    /// Returns which Settings interactive widget currently captures keyboard events.
    pub fn keyboard_mode(&self) -> SettingsKeyboardMode {
        if self.recording_action.is_some() {
            SettingsKeyboardMode::RecordingShortcut
        } else if self.editor_focused && self.active_tab == SettingsTab::General {
            SettingsKeyboardMode::EditorInput
        } else if self.is_search_focused() {
            SettingsKeyboardMode::FontSearch
        } else {
            SettingsKeyboardMode::None
        }
    }

    /// Returns `true` when any Settings input or shortcut recorder is actively capturing keys.
    #[inline]
    pub fn captures_keyboard(&self) -> bool {
        self.keyboard_mode() != SettingsKeyboardMode::None
    }

    /// Returns the currently expanded font picker target, if any.
    #[inline]
    #[allow(dead_code)]
    pub fn active_font_picker(&self) -> Option<FontPickerTarget> {
        self.active_picker
    }

    /// Opens, switches, focuses, or closes the expandable font picker.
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
                self.editor_focused = false;
                self.recording_action = None;
                self.clear_font_search();
            }
        }
    }

    /// Returns `true` while keyboard input should be routed to the font search filter box.
    #[inline]
    pub fn is_search_focused(&self) -> bool {
        self.search_focused && self.active_picker.is_some()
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

    // --- External Editor draft input state ---

    /// Synchronizes the custom editor command draft buffer from persisted `AppConfig`.
    pub fn sync_editor_command(&mut self, command: &str) {
        self.editor_input = command.to_string();
        self.editor_cursor = self.editor_input.chars().count();
        self.editor_feedback = None;
    }

    /// Returns the current draft string in the custom editor command input.
    #[inline]
    pub fn editor_input(&self) -> &str {
        &self.editor_input
    }

    /// Returns the current character cursor position inside `editor_input`.
    #[inline]
    #[allow(dead_code)]
    pub fn editor_cursor(&self) -> usize {
        self.editor_cursor
    }

    /// Returns whether the custom editor command input currently has keyboard focus.
    #[inline]
    pub fn is_editor_focused(&self) -> bool {
        self.editor_focused && self.active_tab == SettingsTab::General
    }

    /// Focuses or blurs the custom editor command input.
    pub fn set_editor_focused(&mut self, focused: bool) {
        self.editor_focused = focused;
        if focused {
            self.active_tab = SettingsTab::General;
            self.search_focused = false;
            self.recording_action = None;
            let len = self.editor_input.chars().count();
            if self.editor_cursor > len {
                self.editor_cursor = len;
            }
        }
    }

    /// Sets or clears inline validation/test feedback beneath the custom editor input.
    pub fn set_editor_feedback(&mut self, feedback: Option<EditorTestFeedback>) {
        self.editor_feedback = feedback;
    }

    // --- Shortcut recording state ---

    /// Returns the action currently recording a new keyboard shortcut, if any.
    #[inline]
    pub fn recording_action(&self) -> Option<KeyAction> {
        self.recording_action
    }

    /// Starts or cancels shortcut recording for `action`.
    pub fn set_recording_action(&mut self, action: Option<KeyAction>) {
        self.recording_action = action;
        if action.is_some() {
            self.active_tab = SettingsTab::Shortcuts;
            self.search_focused = false;
            self.editor_focused = false;
            self.shortcut_warning = None;
        }
    }

    /// Sets or clears the inline shortcut conflict / validation warning banner.
    pub fn set_shortcut_warning(&mut self, warning: Option<String>) {
        self.shortcut_warning = warning;
    }

    /// Returns the current inline shortcut warning message, if any.
    #[inline]
    #[allow(dead_code)]
    pub fn shortcut_warning(&self) -> Option<&str> {
        self.shortcut_warning.as_deref()
    }

    /// Handles keyboard input for whichever Settings input/recorder is currently active.
    pub fn handle_key_down_with_clipboard(
        &mut self,
        event: &KeyDownEvent,
        clipboard_text: Option<&str>,
    ) -> SettingsKeyOutcome {
        match self.keyboard_mode() {
            SettingsKeyboardMode::RecordingShortcut => self.handle_shortcut_record_key(event),
            SettingsKeyboardMode::EditorInput => {
                self.handle_editor_input_key(event, clipboard_text)
            }
            SettingsKeyboardMode::FontSearch => {
                if self.handle_font_search_key(event) {
                    SettingsKeyOutcome::Consumed
                } else {
                    SettingsKeyOutcome::Ignored
                }
            }
            SettingsKeyboardMode::None => SettingsKeyOutcome::Ignored,
        }
    }

    /// Convenience wrapper used in tests when no clipboard payload is needed.
    #[allow(dead_code)]
    pub fn handle_key_down(&mut self, event: &KeyDownEvent) -> bool {
        self.handle_key_down_with_clipboard(event, None) != SettingsKeyOutcome::Ignored
    }

    fn handle_shortcut_record_key(&mut self, event: &KeyDownEvent) -> SettingsKeyOutcome {
        let Some(action) = self.recording_action else {
            return SettingsKeyOutcome::Ignored;
        };

        let ks = &event.keystroke;
        let mods = ks.modifiers;
        let key_lower = ks.key.to_ascii_lowercase();
        let no_mods = !mods.control && !mods.alt && !mods.shift && !mods.platform;

        if no_mods && key_lower == "escape" {
            self.recording_action = None;
            self.shortcut_warning = None;
            return SettingsKeyOutcome::Consumed;
        }

        if no_mods && key_lower == "backspace" {
            self.recording_action = None;
            self.shortcut_warning = None;
            return SettingsKeyOutcome::ResetShortcut(action);
        }

        match canonical_from_parts(
            mods.control,
            mods.alt,
            mods.shift,
            mods.platform,
            &ks.key,
        ) {
            Ok(None) => {
                // Modifier-only press; keep recording until a non-modifier key arrives.
                SettingsKeyOutcome::Consumed
            }
            Ok(Some(canonical)) => SettingsKeyOutcome::AssignShortcut {
                action,
                keystroke: canonical,
            },
            Err(err) => {
                self.shortcut_warning = Some(err);
                SettingsKeyOutcome::Consumed
            }
        }
    }

    fn handle_editor_input_key(
        &mut self,
        event: &KeyDownEvent,
        clipboard_text: Option<&str>,
    ) -> SettingsKeyOutcome {
        let ks = &event.keystroke;
        let mods = ks.modifiers;
        let key_lower = ks.key.to_ascii_lowercase();
        let char_len = self.editor_input.chars().count();
        self.editor_cursor = self.editor_cursor.min(char_len);

        match key_lower.as_str() {
            "escape" => {
                self.editor_focused = false;
                return SettingsKeyOutcome::Consumed;
            }
            "enter" | "return" => {
                self.editor_focused = false;
                return SettingsKeyOutcome::CommitEditorCommand(
                    self.editor_input.trim().to_string(),
                );
            }
            "left" | "arrowleft" => {
                if self.editor_cursor > 0 {
                    self.editor_cursor -= 1;
                }
                return SettingsKeyOutcome::Consumed;
            }
            "right" | "arrowright" => {
                if self.editor_cursor < char_len {
                    self.editor_cursor += 1;
                }
                return SettingsKeyOutcome::Consumed;
            }
            "home" => {
                self.editor_cursor = 0;
                return SettingsKeyOutcome::Consumed;
            }
            "end" => {
                self.editor_cursor = char_len;
                return SettingsKeyOutcome::Consumed;
            }
            "backspace" => {
                if mods.control || mods.platform || mods.alt {
                    self.editor_input.clear();
                    self.editor_cursor = 0;
                    self.editor_feedback = None;
                } else if self.editor_cursor > 0 {
                    let remove_idx = self.editor_cursor - 1;
                    remove_char_at(&mut self.editor_input, remove_idx);
                    self.editor_cursor = remove_idx;
                    self.editor_feedback = None;
                }
                return SettingsKeyOutcome::Consumed;
            }
            "delete" | "del" => {
                if self.editor_cursor < char_len {
                    remove_char_at(&mut self.editor_input, self.editor_cursor);
                    self.editor_feedback = None;
                }
                return SettingsKeyOutcome::Consumed;
            }
            "u" if mods.control && !mods.platform && !mods.alt => {
                self.editor_input.clear();
                self.editor_cursor = 0;
                self.editor_feedback = None;
                return SettingsKeyOutcome::Consumed;
            }
            "a" if (mods.control || mods.platform) && !mods.alt => {
                self.editor_cursor = char_len;
                return SettingsKeyOutcome::Consumed;
            }
            "v" if (mods.control || mods.platform) && !mods.alt => {
                if let Some(pasted) = clipboard_text {
                    let sanitized: String = pasted
                        .chars()
                        .filter(|c| !c.is_control())
                        .collect();
                    self.insert_into_editor_input(&sanitized);
                }
                return SettingsKeyOutcome::Consumed;
            }
            _ => {}
        }

        if (mods.control || mods.platform || mods.alt) && !event.prefer_character_input {
            return SettingsKeyOutcome::Consumed;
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
            self.insert_into_editor_input(fragment);
            return SettingsKeyOutcome::Consumed;
        }

        SettingsKeyOutcome::Consumed
    }

    fn insert_into_editor_input(&mut self, fragment: &str) {
        let mut current_chars = self.editor_input.chars().count();
        let mut inserted_any = false;
        for ch in fragment.chars() {
            if !ch.is_control() && current_chars < MAX_EDITOR_COMMAND_CHARS {
                insert_char_at(&mut self.editor_input, self.editor_cursor, ch);
                self.editor_cursor += 1;
                current_chars += 1;
                inserted_any = true;
            }
        }
        if inserted_any {
            self.editor_feedback = None;
        }
    }

    fn handle_font_search_key(&mut self, event: &KeyDownEvent) -> bool {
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

    /// Resolves the effective prose/UI font family, using a crisp CJK-aware platform fallback
    /// when `config.body_font` is empty.
    pub fn effective_body_font(&self, config: &AppConfig) -> SharedString {
        let trimmed = config.body_font.trim();
        if trimmed.is_empty() {
            self.default_ui_fallback.clone()
        } else {
            SharedString::from(trimmed.to_string())
        }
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

    /// Resolves the explicit [`FontFallbacks`] chain for prose/UI text (and inherited inline code
    /// spans), ensuring CJK glyphs stay crisp even when the active Display Font is Latin-only or
    /// when inline code switches to a Latin-only monospace family.
    pub fn effective_body_font_fallbacks(&self, config: &AppConfig) -> Option<FontFallbacks> {
        let body = self.effective_body_font(config);
        resolve_body_font_fallbacks(body.as_ref(), &self.all_fonts, config.language.resolve())
    }

    /// Resolves the explicit [`FontFallbacks`] chain for code blocks, raw source views, and
    /// monospace previews so CJK glyphs inside Latin-only monospace fonts fall back to a crisp
    /// static CJK monospace font or the active Display Font instead of OS default fallbacks
    /// (such as Linux variable Noto Sans CJK Thin 100 or Windows SimSun).
    pub fn effective_mono_font_fallbacks(&self, config: &AppConfig) -> Option<FontFallbacks> {
        let mono = self.effective_mono_font(config);
        let body = self.effective_body_font(config);
        resolve_mono_font_fallbacks(
            mono.as_ref(),
            body.as_ref(),
            &self.all_fonts,
            config.language.resolve(),
        )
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

fn byte_index_for_char(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(byte_idx, _)| byte_idx)
        .unwrap_or(s.len())
}

fn insert_char_at(s: &mut String, char_idx: usize, ch: char) {
    let byte_idx = byte_index_for_char(s, char_idx);
    s.insert(byte_idx, ch);
}

fn remove_char_at(s: &mut String, char_idx: usize) {
    let byte_idx = byte_index_for_char(s, char_idx);
    if byte_idx < s.len() {
        s.remove(byte_idx);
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
    pub on_select_theme: SettingsCallback<ThemePreference>,
    pub on_select_language: SettingsCallback<LanguagePreference>,
    pub on_set_content_width: SettingsCallback<f32>,
    pub on_set_font_size: SettingsCallback<f32>,
    pub on_zoom_in: SettingsAction,
    pub on_zoom_out: SettingsAction,
    pub on_reset_zoom: SettingsAction,
    pub on_select_body_font: SettingsCallback<String>,
    pub on_select_mono_font: SettingsCallback<String>,
    pub on_toggle_code_wrap: SettingsCallback<bool>,
    pub on_toggle_render_math: SettingsCallback<bool>,
    pub on_toggle_render_mermaid: SettingsCallback<bool>,
    pub on_toggle_show_all_files: SettingsCallback<bool>,
    pub on_toggle_load_remote_images: SettingsCallback<bool>,
    pub on_toggle_auto_check_updates: SettingsCallback<bool>,
    pub on_check_for_updates: SettingsAction,
    pub on_open_url: SettingsCallback<String>,
    pub on_open_font_picker: SettingsCallback<Option<FontPickerTarget>>,
    pub on_toggle_mono_show_all: SettingsAction,
    pub on_clear_font_search: SettingsAction,
    pub on_set_editor_command: SettingsCallback<String>,
    pub on_focus_editor_input: SettingsCallback<bool>,
    pub on_test_editor_command: SettingsAction,
    pub on_start_record_shortcut: SettingsCallback<Option<KeyAction>>,
    pub on_reset_shortcut: SettingsCallback<KeyAction>,
    pub on_reset_all_shortcuts: SettingsAction,
}

/// Resolves the effective prose font family (`".SystemUIFont"` when `configured` is empty).
#[allow(dead_code)]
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

fn pick_default_ui_font(all_fonts: &[String]) -> SharedString {
    #[cfg(target_os = "windows")]
    {
        const PREFERRED_WIN: &[&str] = &[
            "Microsoft YaHei UI",
            "Microsoft YaHei",
            "PingFang SC",
            "Noto Sans CJK SC",
            "Segoe UI",
        ];
        for preferred in PREFERRED_WIN {
            if let Some(found) = all_fonts
                .iter()
                .find(|name| name.eq_ignore_ascii_case(preferred))
            {
                return SharedString::from(found.clone());
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        // On Linux, `.SystemUIFont` frequently resolves to a Latin-only font (e.g. DejaVu Sans),
        // whose Fontconfig fallback chain often hits single-weight WenQuanYi Zen Hei Regular —
        // losing bold weights on headings and producing thin/fuzzy CJK strokes. Prefer crisp
        // CJK-capable sans-serif families with full Regular+Bold weights when installed.
        // Put typically-static CJK families ahead of Noto Sans CJK because distros such as
        // openSUSE and Fedora ship Noto Sans CJK as a variable font whose default Thin (100)
        // master is drawn at every weight until GPUI's Linux cosmic-text rasterizer honors `wght`.
        const PREFERRED_LINUX: &[&str] = &[
            "Source Han Sans SC",
            "Source Han Sans CN",
            "Sarasa UI SC",
            "IBM Plex Sans SC",
            "PingFang SC",
            "HarmonyOS Sans SC",
            "MiSans",
            "Noto Sans CJK SC",
            "Noto Sans CJK TC",
            "Noto Sans CJK JP",
            "Noto Sans CJK KR",
            "WenQuanYi Micro Hei",
        ];
        for preferred in PREFERRED_LINUX {
            if let Some(found) = all_fonts
                .iter()
                .find(|name| name.eq_ignore_ascii_case(preferred))
            {
                return SharedString::from(found.clone());
            }
        }
    }
    let _ = all_fonts;
    SharedString::from(".SystemUIFont")
}

fn pick_default_mono_font(mono_fonts: &[String]) -> SharedString {
    const PREFERRED: &[&str] = &[
        "JetBrains Mono",
        "Fira Code",
        "Sarasa Mono SC",
        "SF Mono",
        "Menlo",
        "Cascadia Mono",
        "Consolas",
        "Ubuntu Mono",
        "Noto Sans Mono CJK SC",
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

/// Maximum number of explicit fallback families passed to GPUI per font style.
/// Keeping the list short avoids unnecessary DirectWrite / CoreText / CosmicText lookups.
const MAX_FONT_FALLBACKS: usize = 6;

/// Applies an optional [`FontFallbacks`] chain to any GPUI [`Styled`] element without altering
/// its font weight, style, or OpenType features.
#[inline]
pub fn with_font_fallbacks<E: Styled>(mut el: E, fallbacks: Option<FontFallbacks>) -> E {
    if fallbacks.is_some() {
        el.text_style().font_fallbacks = fallbacks;
    }
    el
}

/// Returns `true` if `name` is a concrete installed font family rather than a GPUI/CSS generic
/// alias (DirectWrite and CoreText expect real family names in `FontFallbacks`).
fn is_real_font_family(name: &str) -> bool {
    let trimmed = name.trim();
    !trimmed.is_empty()
        && !trimmed.starts_with('.')
        && !trimmed.eq_ignore_ascii_case("monospace")
        && !trimmed.eq_ignore_ascii_case("sans-serif")
        && !trimmed.eq_ignore_ascii_case("serif")
        && !trimmed.eq_ignore_ascii_case("system-ui")
}

fn find_installed_font<'a>(all_fonts: &'a [String], candidate: &str) -> Option<&'a str> {
    all_fonts
        .iter()
        .find(|name| name.eq_ignore_ascii_case(candidate))
        .map(String::as_str)
}

fn push_unique_fallback(out: &mut Vec<String>, family: &str, exclude: Option<&str>) {
    if out.len() >= MAX_FONT_FALLBACKS {
        return;
    }
    if exclude.is_some_and(|ex| ex.eq_ignore_ascii_case(family)) {
        return;
    }
    if !out.iter().any(|existing| existing.eq_ignore_ascii_case(family)) {
        out.push(family.to_string());
    }
}

/// Dedicated static CJK-capable monospace fonts ordered by active locale.
///
/// Deliberately excludes `Noto Sans Mono CJK *` because distros such as openSUSE and Fedora ship
/// Noto Sans CJK as a variable font whose default Thin (100) master renders hairline-thin in
/// GPUI's Linux cosmic-text rasterizer; those families are considered only after static fonts.
fn cjk_mono_candidates(locale: Locale) -> &'static [&'static str] {
    match locale {
        Locale::ZhTw => &[
            "Sarasa Mono TC",
            "Sarasa Term TC",
            "Sarasa Fixed TC",
            "Sarasa Mono HC",
            "Source Han Mono TC",
            "Sarasa Mono SC",
            "Maple Mono CN",
            "Maple Mono NF CN",
            "Maple Mono SC NF",
            "LXGW WenKai Mono",
            "LXGW WenKai Mono Screen",
            "Source Han Mono SC",
            "Source Han Mono",
        ],
        Locale::Ja => &[
            "Sarasa Mono J",
            "Sarasa Term J",
            "Sarasa Fixed J",
            "HackGen",
            "HackGen Console",
            "UDEV Gothic",
            "Bizin Gothic",
            "PlemolJP",
            "Source Han Mono J",
            "Sarasa Mono SC",
            "Source Han Mono",
        ],
        Locale::Ko => &[
            "Sarasa Mono K",
            "Sarasa Term K",
            "Sarasa Fixed K",
            "D2Coding",
            "Source Han Mono K",
            "Sarasa Mono SC",
            "Source Han Mono",
        ],
        Locale::ZhCn | Locale::En => &[
            "Sarasa Mono SC",
            "Sarasa Term SC",
            "Sarasa Fixed SC",
            "Sarasa Mono CL",
            "Maple Mono CN",
            "Maple Mono NF CN",
            "Maple Mono SC NF",
            "Source Han Mono SC",
            "Source Han Mono",
            "LXGW WenKai Mono",
            "LXGW WenKai Mono Screen",
            "LXGW WenKai Mono GB",
            "Sarasa Mono TC",
            "Sarasa Mono J",
            "Sarasa Mono K",
        ],
    }
}

/// Platform- and locale-aware crisp CJK sans-serif fallback candidates.
fn cjk_sans_candidates(locale: Locale) -> &'static [&'static str] {
    #[cfg(target_os = "windows")]
    {
        match locale {
            Locale::ZhTw => &[
                "Microsoft JhengHei UI",
                "Microsoft JhengHei",
                "Microsoft YaHei UI",
                "Microsoft YaHei",
                "PingFang TC",
                "PingFang SC",
                "Source Han Sans TC",
                "Source Han Sans SC",
                "Noto Sans CJK TC",
                "Noto Sans CJK SC",
            ],
            Locale::Ja => &[
                "Yu Gothic UI",
                "Meiryo UI",
                "Meiryo",
                "Yu Gothic",
                "BIZ UDPGothic",
                "Source Han Sans JP",
                "Noto Sans CJK JP",
                "Microsoft YaHei UI",
            ],
            Locale::Ko => &[
                "Malgun Gothic",
                "Source Han Sans KR",
                "Noto Sans CJK KR",
                "Microsoft YaHei UI",
            ],
            Locale::ZhCn | Locale::En => &[
                "Microsoft YaHei UI",
                "Microsoft YaHei",
                "PingFang SC",
                "Source Han Sans SC",
                "Noto Sans CJK SC",
                "Microsoft JhengHei UI",
                "Yu Gothic UI",
                "Malgun Gothic",
            ],
        }
    }
    #[cfg(target_os = "macos")]
    {
        match locale {
            Locale::ZhTw => &[
                "PingFang TC",
                "PingFang HK",
                "PingFang SC",
                "Hiragino Sans",
                "Apple SD Gothic Neo",
            ],
            Locale::Ja => &[
                "Hiragino Sans",
                "Hiragino Kaku Gothic ProN",
                "PingFang SC",
                "PingFang TC",
                "Apple SD Gothic Neo",
            ],
            Locale::Ko => &[
                "Apple SD Gothic Neo",
                "PingFang SC",
                "Hiragino Sans",
            ],
            Locale::ZhCn | Locale::En => &[
                "PingFang SC",
                "PingFang TC",
                "Hiragino Sans GB",
                "Hiragino Sans",
                "Apple SD Gothic Neo",
            ],
        }
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        match locale {
            Locale::ZhTw => &[
                "Source Han Sans TC",
                "Source Han Sans TW",
                "Source Han Sans HK",
                "Sarasa UI TC",
                "Sarasa Gothic TC",
                "PingFang TC",
                "Source Han Sans SC",
                "Source Han Sans CN",
                "Sarasa UI SC",
                "Sarasa Gothic SC",
                "IBM Plex Sans SC",
                "PingFang SC",
                "HarmonyOS Sans SC",
                "MiSans",
                "OPPO Sans",
                "LXGW WenKai",
                "LXGW WenKai Screen",
                "Noto Sans CJK TC",
                "Noto Sans CJK HK",
                "Noto Sans CJK SC",
                "Noto Sans CJK JP",
                "Noto Sans CJK KR",
                "WenQuanYi Micro Hei",
            ],
            Locale::Ja => &[
                "Source Han Sans JP",
                "Source Han Sans",
                "Sarasa UI J",
                "Sarasa Gothic J",
                "IBM Plex Sans JP",
                "BIZ UDPGothic",
                "Hiragino Sans",
                "Source Han Sans SC",
                "Sarasa UI SC",
                "Noto Sans CJK JP",
                "Noto Sans CJK SC",
                "Noto Sans CJK TC",
                "Noto Sans CJK KR",
                "WenQuanYi Micro Hei",
            ],
            Locale::Ko => &[
                "Source Han Sans KR",
                "Source Han Sans K",
                "Sarasa UI K",
                "Sarasa Gothic K",
                "IBM Plex Sans KR",
                "Pretendard",
                "NanumGothic",
                "Source Han Sans SC",
                "Noto Sans CJK KR",
                "Noto Sans CJK SC",
                "Noto Sans CJK TC",
                "Noto Sans CJK JP",
                "WenQuanYi Micro Hei",
            ],
            Locale::ZhCn | Locale::En => &[
                "Source Han Sans SC",
                "Source Han Sans CN",
                "Sarasa UI SC",
                "Sarasa Gothic SC",
                "IBM Plex Sans SC",
                "PingFang SC",
                "HarmonyOS Sans SC",
                "MiSans",
                "OPPO Sans",
                "LXGW WenKai",
                "LXGW WenKai Screen",
                "Noto Sans CJK SC",
                "Noto Sans CJK TC",
                "Noto Sans CJK JP",
                "Noto Sans CJK KR",
                "WenQuanYi Micro Hei",
            ],
        }
    }
}

/// Builds the explicit [`FontFallbacks`] chain for prose/UI containers.
///
/// Includes `body_font` itself (when concrete and installed) ahead of platform CJK sans fallbacks
/// so inline code spans overridden via `StyledText::with_font_family_overrides` immediately fall
/// back to the active Display Font for CJK glyphs instead of OS default fallbacks.
pub fn resolve_body_font_fallbacks(
    body_font: &str,
    all_fonts: &[String],
    locale: Locale,
) -> Option<FontFallbacks> {
    let mut out = Vec::new();
    if is_real_font_family(body_font) {
        if let Some(installed) = find_installed_font(all_fonts, body_font.trim()) {
            push_unique_fallback(&mut out, installed, None);
        }
    }
    for candidate in cjk_sans_candidates(locale) {
        if let Some(installed) = find_installed_font(all_fonts, candidate) {
            push_unique_fallback(&mut out, installed, None);
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(FontFallbacks::from_fonts(out))
    }
}

/// Builds the explicit [`FontFallbacks`] chain for monospace code blocks and code previews.
///
/// Priority order (excluding `mono_font` itself):
/// 1. Installed dedicated static CJK monospace fonts (e.g. `Sarasa Mono SC`, `Maple Mono CN`,
///    `Source Han Mono SC`, `LXGW WenKai Mono`) for crisp 2:1 CJK code alignment.
/// 2. The active concrete `body_font` so code block CJK matches the document's prose font when
///    no dedicated static CJK monospace font is installed.
/// 3. Installed platform/locale-preferred CJK sans-serif fonts as a safety net when `body_font`
///    is Latin-only (e.g. `Inter`) or `.SystemUIFont`.
pub fn resolve_mono_font_fallbacks(
    mono_font: &str,
    body_font: &str,
    all_fonts: &[String],
    locale: Locale,
) -> Option<FontFallbacks> {
    let exclude = Some(mono_font.trim());
    let mut out = Vec::new();

    let mut added_cjk_mono = 0usize;
    for candidate in cjk_mono_candidates(locale) {
        if added_cjk_mono >= 2 {
            break;
        }
        if let Some(installed) = find_installed_font(all_fonts, candidate) {
            let before = out.len();
            push_unique_fallback(&mut out, installed, exclude);
            if out.len() > before {
                added_cjk_mono += 1;
            }
        }
    }

    if is_real_font_family(body_font) {
        if let Some(installed) = find_installed_font(all_fonts, body_font.trim()) {
            push_unique_fallback(&mut out, installed, exclude);
        }
    }

    for candidate in cjk_sans_candidates(locale) {
        if let Some(installed) = find_installed_font(all_fonts, candidate) {
            push_unique_fallback(&mut out, installed, exclude);
        }
    }

    if out.is_empty() {
        None
    } else {
        Some(FontFallbacks::from_fonts(out))
    }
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
    system_mode: ThemeMode,
    update_status: &UpdateStatus,
    callbacks: SettingsCallbacks,
) -> AnyElement {
    let chrome = theme.chrome;
    let locale = config.language.resolve();
    let on_close_backdrop = Rc::clone(&callbacks.on_close);
    let on_close_header = Rc::clone(&callbacks.on_close);

    let body_content = match state.active_tab {
        SettingsTab::Appearance => {
            render_appearance_tab(config, theme, system_mode, locale, &callbacks)
        }
        SettingsTab::Typography => render_typography_tab(state, config, theme, locale, &callbacks),
        SettingsTab::General => {
            render_general_tab(state, config, theme, locale, update_status, &callbacks)
        }
        SettingsTab::Shortcuts => render_shortcuts_tab(state, config, theme, locale, &callbacks),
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
                .child(render_modal_header(theme, locale, on_close_header))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .flex()
                        .overflow_hidden()
                        .child(render_sidebar(state.active_tab, theme, locale, &callbacks))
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

fn render_modal_header(theme: Theme, locale: Locale, on_close: SettingsAction) -> AnyElement {
    let chrome = theme.chrome;
    let t = locale.strings();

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
                .child(t.settings_title),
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
    locale: Locale,
    callbacks: &SettingsCallbacks,
) -> AnyElement {
    let chrome = theme.chrome;
    let t = locale.strings();
    let tabs: [(&str, &str, SettingsTab); 4] = [
        (
            "settings-nav-appearance",
            t.tab_appearance,
            SettingsTab::Appearance,
        ),
        (
            "settings-nav-typography",
            t.tab_typography,
            SettingsTab::Typography,
        ),
        ("settings-nav-general", t.tab_general, SettingsTab::General),
        (
            "settings-nav-shortcuts",
            t.tab_shortcuts,
            SettingsTab::Shortcuts,
        ),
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
                .children(tabs.into_iter().map(|(id, label, tab)| {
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
                .child(t.settings_saved_auto),
        )
        .into_any_element()
}

// ---------------------------------------------------------------------------
// Tab 1 — Appearance
// ---------------------------------------------------------------------------

fn render_appearance_tab(
    config: &AppConfig,
    theme: Theme,
    system_mode: ThemeMode,
    locale: Locale,
    callbacks: &SettingsCallbacks,
) -> AnyElement {
    let t = locale.strings();
    tab_scroll_pane("settings-appearance-scroll")
        .child(tab_header(t.tab_appearance, t.appearance_subtitle, theme))
        .child(section_group(
            t.section_theme,
            theme,
            div()
                .w_full()
                .p(px(12.))
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(setting_label(t.color_theme_title, t.color_theme_desc, theme))
                .child(
                    div().w_full().flex().gap(px(10.)).children(
                        [
                            ThemePreference::Fixed(ThemeMode::Dark),
                            ThemePreference::Fixed(ThemeMode::Light),
                            ThemePreference::System,
                        ]
                        .into_iter()
                        .map(|preference| {
                            render_theme_preview_card(
                                preference,
                                Theme::for_mode(preference.resolve(system_mode)),
                                config.theme_mode == preference,
                                theme,
                                locale,
                                Rc::clone(&callbacks.on_select_theme),
                            )
                        }),
                    ),
                ),
        ))
        .child(section_group(
            t.section_layout,
            theme,
            div()
                .w_full()
                .p(px(12.))
                .child(render_column_width_picker(
                    config.content_max_width,
                    theme,
                    locale,
                    Rc::clone(&callbacks.on_set_content_width),
                )),
        ))
        .into_any_element()
}

fn render_theme_preview_card(
    preference: ThemePreference,
    preview: Theme,
    selected: bool,
    host_theme: Theme,
    locale: Locale,
    on_select: SettingsCallback<ThemePreference>,
) -> AnyElement {
    let t = locale.strings();
    let (id, title, subtitle) = match preference {
        ThemePreference::Fixed(ThemeMode::Dark) => (
            "settings-theme-card-dark",
            t.theme_card_dark,
            t.theme_github_dark,
        ),
        ThemePreference::Fixed(ThemeMode::Light) => (
            "settings-theme-card-light",
            t.theme_card_light,
            t.theme_github_light,
        ),
        ThemePreference::System => (
            "settings-theme-card-system",
            t.theme_card_system,
            t.theme_card_auto_sub,
        ),
    };
    let chrome = host_theme.chrome;
    let p_chrome = preview.chrome;
    let p_md = preview.markdown;
    let p_syn = preview.syntax;

    // Compact 56px horizontal swatch card: mini palette swatch + title/subtitle + vector check.
    let swatch = div()
        .w(px(40.))
        .h(px(30.))
        .flex_shrink_0()
        .rounded(px(5.))
        .border_1()
        .border_color(hsla_rgb(p_chrome.border))
        .bg(hsla_rgb(p_md.canvas_bg))
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(
            div()
                .w_full()
                .h(px(8.))
                .px(px(4.))
                .bg(hsla_rgb(p_chrome.titlebar_bg))
                .border_b_1()
                .border_color(hsla_rgb(p_chrome.border))
                .flex()
                .items_center()
                .gap(px(2.))
                .child(
                    div()
                        .size(px(3.))
                        .rounded_full()
                        .bg(hsla_rgba(p_chrome.text_muted, 0x80)),
                )
                .child(
                    div()
                        .size(px(3.))
                        .rounded_full()
                        .bg(hsla_rgba(p_chrome.text_muted, 0x55)),
                ),
        )
        .child(
            div()
                .flex_1()
                .w_full()
                .px(px(4.))
                .py(px(4.))
                .flex()
                .flex_col()
                .justify_center()
                .gap(px(3.))
                .child(
                    div()
                        .w(px(22.))
                        .h(px(3.))
                        .rounded(px(1.5))
                        .bg(hsla_rgb(p_md.text)),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(3.))
                        .child(
                            div()
                                .w(px(10.))
                                .h(px(3.))
                                .rounded(px(1.5))
                                .bg(hsla_rgb(p_syn.keyword)),
                        )
                        .child(
                            div()
                                .w(px(14.))
                                .h(px(3.))
                                .rounded(px(1.5))
                                .bg(hsla_rgb(p_md.link)),
                        ),
                ),
        );

    div()
        .id(id)
        .flex_1()
        .min_w_0()
        .h(px(56.))
        .px(px(8.))
        .rounded(px(7.))
        .border_1()
        .border_color(hsla_rgb(if selected {
            chrome.accent
        } else {
            chrome.border_subtle
        }))
        .bg(hsla_rgb(if selected {
            chrome.active_bg
        } else {
            chrome.panel_bg
        }))
        .cursor_pointer()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(6.))
        .hover(move |s| {
            s.border_color(if selected {
                hsla_rgb(chrome.accent)
            } else {
                hsla_rgba(chrome.accent, 0x88)
            })
            .bg(hsla_rgb(if selected {
                chrome.active_bg
            } else {
                chrome.hover_bg
            }))
        })
        .on_click(move |_, window, cx| on_select(preference, window, cx))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(7.))
                .child(swatch)
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(1.))
                        .child(
                            div()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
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
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(px(10.5))
                                .text_color(hsla_rgb(chrome.text_muted))
                                .child(subtitle),
                        ),
                ),
        )
        .child(check_badge(selected, host_theme))
        .into_any_element()
}

fn render_column_width_picker(
    current_width: f32,
    theme: Theme,
    locale: Locale,
    on_set_width: SettingsCallback<f32>,
) -> AnyElement {
    let chrome = theme.chrome;
    let t = locale.strings();
    let width_labels = [
        t.width_compact,
        t.width_standard,
        t.width_wide,
        t.width_full,
    ];

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(setting_row(
            setting_label(t.reading_width_title, t.reading_width_desc, theme),
            badge_pill(format!("{} px", current_width.round() as i32), theme),
        ))
        .child(
            segmented_group(theme).children(COLUMN_WIDTH_PRESETS.iter().enumerate().map(
                |(ix, &(_, width_text, width_px))| {
                    let label = width_labels[ix];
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
    locale: Locale,
    callbacks: &SettingsCallbacks,
) -> AnyElement {
    let t = locale.strings();
    if let Some(target) = state.active_picker {
        return render_font_picker_view(state, config, theme, locale, target, callbacks);
    }

    let body_display = if config.body_font.trim().is_empty() {
        locale.fmt_system_default_font(&state.default_ui_fallback)
    } else {
        config.body_font.clone()
    };
    let mono_display = if config.mono_font.trim().is_empty() {
        locale.fmt_system_default_font(&state.default_mono_fallback)
    } else {
        config.mono_font.clone()
    };

    tab_scroll_pane("settings-typography-scroll")
        .child(tab_header(t.tab_typography, t.typography_subtitle, theme))
        .child(render_live_typography_preview(state, config, theme, locale))
        .child(section_group(
            t.section_scale,
            theme,
            div()
                .w_full()
                .p(px(12.))
                .child(render_font_size_section(config, theme, locale, callbacks)),
        ))
        .child(section_group(
            t.section_font_families,
            theme,
            div()
                .w_full()
                .flex()
                .flex_col()
                .child(render_font_family_row(
                    "settings-pick-body-font",
                    "settings-reset-body-font",
                    t.display_font_title,
                    t.display_font_desc,
                    &body_display,
                    state.effective_body_font(config),
                    !config.body_font.trim().is_empty(),
                    FontPickerTarget::Body,
                    theme,
                    locale,
                    Rc::clone(&callbacks.on_open_font_picker),
                    Rc::clone(&callbacks.on_select_body_font),
                ))
                .child(hairline_divider(theme))
                .child(render_font_family_row(
                    "settings-pick-mono-font",
                    "settings-reset-mono-font",
                    t.mono_font_title,
                    t.mono_font_desc,
                    &mono_display,
                    state.effective_mono_font(config),
                    !config.mono_font.trim().is_empty(),
                    FontPickerTarget::Mono,
                    theme,
                    locale,
                    Rc::clone(&callbacks.on_open_font_picker),
                    Rc::clone(&callbacks.on_select_mono_font),
                )),
        ))
        .into_any_element()
}

fn render_live_typography_preview(
    state: &SettingsState,
    config: &AppConfig,
    theme: Theme,
    locale: Locale,
) -> AnyElement {
    let t = locale.strings();
    let md = theme.markdown;
    let syn = theme.syntax;
    let body_font = state.effective_body_font(config);
    let body_fallbacks = state.effective_body_font_fallbacks(config);
    let mono_font = state.effective_mono_font(config);
    let mono_fallbacks = state.effective_mono_font_fallbacks(config);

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
                    with_font_fallbacks(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .font_family(body_font.clone()),
                        body_fallbacks.clone(),
                    )
                    .text_size(px(heading_px))
                    .font_weight(FontWeight::BOLD)
                    .text_color(hsla_rgb(md.text))
                    .child(t.preview_heading),
                )
                .child(badge_pill(t.preview_live, theme)),
        )
        .child(
            with_font_fallbacks(
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(4.))
                    .font_family(body_font),
                body_fallbacks,
            )
            .text_size(px(body_px))
            .text_color(hsla_rgb(md.text))
            .child(t.preview_body_prefix)
            .child(
                with_font_fallbacks(
                    div()
                        .px(px(5.))
                        .py(px(1.))
                        .rounded(px(RADIUS_CONTROL))
                        .bg(hsla_rgb(md.inline_code_bg))
                        .font_family(mono_font.clone()),
                    mono_fallbacks.clone(),
                )
                .text_size(px(code_px))
                .text_color(hsla_rgb(md.inline_code_text))
                .child("inline_code"),
            )
            .child(t.preview_body_suffix),
        )
        .child(
            with_font_fallbacks(
                div()
                    .w_full()
                    .rounded(px(RADIUS_CONTROL))
                    .bg(hsla_rgb(md.code_block_bg))
                    .border_1()
                    .border_color(hsla_rgb(md.code_block_border))
                    .px(px(10.))
                    .py(px(7.))
                    .font_family(mono_font),
                mono_fallbacks,
            )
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
    locale: Locale,
    callbacks: &SettingsCallbacks,
) -> AnyElement {
    let chrome = theme.chrome;
    let t = locale.strings();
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
            setting_label(t.base_font_size_title, t.base_font_size_desc, theme),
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
                    t.reset,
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
                        .child(t.quick_presets),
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
    locale: Locale,
    on_open_picker: SettingsCallback<Option<FontPickerTarget>>,
    on_reset_font: SettingsCallback<String>,
) -> AnyElement {
    let chrome = theme.chrome;
    let t = locale.strings();

    div()
        .w_full()
        .px(px(12.))
        .py(px(10.))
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
                        t.reset,
                        true,
                        false,
                        false,
                        theme,
                        move |window, cx| on_reset_font(String::new(), window, cx),
                    ))
                })
                .child(control_btn(
                    pick_id,
                    t.change_ellipsis,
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
    locale: Locale,
    target: FontPickerTarget,
    callbacks: &SettingsCallbacks,
) -> AnyElement {
    let chrome = theme.chrome;
    let t = locale.strings();

    let (title, selected_font, fonts_source, total_count, scroll_handle, default_hint) =
        match target {
            FontPickerTarget::Body => (
                t.display_font_title,
                config.body_font.clone(),
                Arc::clone(&state.filtered_body),
                state.all_fonts.len(),
                &state.body_scroll,
                locale.fmt_auto_font(&state.default_ui_fallback),
            ),
            FontPickerTarget::Mono => {
                let total = if state.show_all_for_mono || state.mono_fonts.is_empty() {
                    state.all_fonts.len()
                } else {
                    state.mono_fonts.len()
                };
                (
                    t.mono_font_title,
                    config.mono_font.clone(),
                    Arc::clone(&state.filtered_mono),
                    total,
                    &state.mono_scroll,
                    locale.fmt_auto_font(&state.default_mono_fallback),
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
    let system_default_label = t.system_default;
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
                    system_default_label.to_string()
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
                                    .when(is_selected, |el| {
                                        el.child(icon_svg(
                                            Icon::Check,
                                            11.,
                                            hsla_rgb(chrome.accent),
                                        ))
                                    }),
                            ),
                    )
            })
            .collect::<Vec<_>>()
    })
    .track_scroll(scroll_handle)
    .size_full();

    let (live_sample_family, live_sample_fallbacks, live_sample_text) = match target {
        FontPickerTarget::Body => (
            state.effective_body_font(config),
            state.effective_body_font_fallbacks(config),
            t.font_sample_prose,
        ),
        FontPickerTarget::Mono => (
            state.effective_mono_font(config),
            state.effective_mono_font_fallbacks(config),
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
                            t.back_with_arrow,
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
                                t.reset,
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
                                    t.font_tab_display,
                                    target == FontPickerTarget::Body,
                                    theme,
                                    move |window, cx| {
                                        on_switch_body(Some(FontPickerTarget::Body), window, cx)
                                    },
                                ))
                                .child(segment_btn(
                                    "settings-picker-switch-mono",
                                    t.font_tab_code,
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
            with_font_fallbacks(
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
                    .font_family(live_sample_family),
                live_sample_fallbacks,
            )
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
                                    t.search_fonts_placeholder.to_string()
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
                                t.monospace_only,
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
                                t.all_fonts,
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
// Tab 3 — General
// ---------------------------------------------------------------------------

fn render_general_tab(
    state: &SettingsState,
    config: &AppConfig,
    theme: Theme,
    locale: Locale,
    update_status: &UpdateStatus,
    callbacks: &SettingsCallbacks,
) -> AnyElement {
    let t = locale.strings();
    let chrome = theme.chrome;
    let on_scroll = Rc::clone(&callbacks.on_toggle_code_wrap);
    let on_wrap = Rc::clone(&callbacks.on_toggle_code_wrap);
    let on_math_on = Rc::clone(&callbacks.on_toggle_render_math);
    let on_math_off = Rc::clone(&callbacks.on_toggle_render_math);
    let on_mermaid_on = Rc::clone(&callbacks.on_toggle_render_mermaid);
    let on_mermaid_off = Rc::clone(&callbacks.on_toggle_render_mermaid);
    let on_files_md = Rc::clone(&callbacks.on_toggle_show_all_files);
    let on_files_all = Rc::clone(&callbacks.on_toggle_show_all_files);
    let on_remote_img_on = Rc::clone(&callbacks.on_toggle_load_remote_images);
    let on_remote_img_off = Rc::clone(&callbacks.on_toggle_load_remote_images);
    let on_auto_update_on = Rc::clone(&callbacks.on_toggle_auto_check_updates);
    let on_auto_update_off = Rc::clone(&callbacks.on_toggle_auto_check_updates);
    let on_check_now = Rc::clone(&callbacks.on_check_for_updates);
    let on_open_release = Rc::clone(&callbacks.on_open_url);

    let is_checking = matches!(update_status, UpdateStatus::Checking);
    let update_status_text = match update_status {
        UpdateStatus::Idle => format!("v{}", env!("CARGO_PKG_VERSION")),
        UpdateStatus::Checking => t.checking_updates.to_string(),
        UpdateStatus::UpToDate => t.update_up_to_date.to_string(),
        UpdateStatus::Available(info) => locale.fmt_update_available_status(&info.tag_name),
        UpdateStatus::Failed(err) => locale.fmt_update_failed(err),
    };
    let update_status_color = match update_status {
        UpdateStatus::Available(_) => chrome.accent,
        _ => chrome.text_muted,
    };
    let download_url = match update_status {
        UpdateStatus::Available(info) => Some(info.html_url.clone()),
        _ => None,
    };

    tab_scroll_pane("settings-general-scroll")
        .child(tab_header(t.tab_general, t.general_subtitle, theme))
        .child(section_group(
            t.section_language,
            theme,
            div()
                .w_full()
                .p(px(12.))
                .child(render_language_section(config, theme, locale, callbacks)),
        ))
        .child(section_group(
            t.section_external_editor,
            theme,
            div()
                .w_full()
                .p(px(12.))
                .child(render_external_editor_section(
                    state,
                    config,
                    detected_editors(),
                    theme,
                    locale,
                    callbacks,
                )),
        ))
        .child(section_group(
            t.section_file_browser,
            theme,
            div().w_full().px(px(12.)).py(px(10.)).child(setting_row(
                setting_label(t.show_all_files_title, t.show_all_files_desc, theme),
                segmented_group(theme)
                    .flex_shrink_0()
                    .child(segment_btn(
                        "settings-files-md-only",
                        t.markdown_only,
                        !config.show_all_files,
                        theme,
                        move |window, cx| on_files_md(false, window, cx),
                    ))
                    .child(segment_btn(
                        "settings-files-show-all",
                        t.show_all,
                        config.show_all_files,
                        theme,
                        move |window, cx| on_files_all(true, window, cx),
                    )),
            )),
        ))
        .child(section_group(
            t.section_rendering,
            theme,
            div()
                .w_full()
                .flex()
                .flex_col()
                .child(
                    div().w_full().px(px(12.)).py(px(10.)).child(setting_row(
                        setting_label(t.code_wrap_title, t.code_wrap_desc, theme),
                        segmented_group(theme)
                            .flex_shrink_0()
                            .child(segment_btn(
                                "settings-code-wrap-scroll",
                                t.horizontal_scroll,
                                !config.code_wrap,
                                theme,
                                move |window, cx| on_scroll(false, window, cx),
                            ))
                            .child(segment_btn(
                                "settings-code-wrap-soft",
                                t.soft_wrap,
                                config.code_wrap,
                                theme,
                                move |window, cx| on_wrap(true, window, cx),
                            )),
                    )),
                )
                .child(hairline_divider(theme))
                .child(
                    div().w_full().px(px(12.)).py(px(10.)).child(setting_row(
                        setting_label(t.latex_math_title, t.latex_math_desc, theme),
                        segmented_group(theme)
                            .flex_shrink_0()
                            .child(segment_btn(
                                "settings-render-math-on",
                                t.rendered,
                                config.render_math,
                                theme,
                                move |window, cx| on_math_on(true, window, cx),
                            ))
                            .child(segment_btn(
                                "settings-render-math-off",
                                t.raw_source,
                                !config.render_math,
                                theme,
                                move |window, cx| on_math_off(false, window, cx),
                            )),
                    )),
                )
                .child(hairline_divider(theme))
                .child(
                    div().w_full().px(px(12.)).py(px(10.)).child(setting_row(
                        setting_label(t.mermaid_title, t.mermaid_desc, theme),
                        segmented_group(theme)
                            .flex_shrink_0()
                            .child(segment_btn(
                                "settings-render-mermaid-on",
                                t.rendered,
                                config.render_mermaid,
                                theme,
                                move |window, cx| on_mermaid_on(true, window, cx),
                            ))
                            .child(segment_btn(
                                "settings-render-mermaid-off",
                                t.raw_source,
                                !config.render_mermaid,
                                theme,
                                move |window, cx| on_mermaid_off(false, window, cx),
                            )),
                    )),
                ),
        ))
        .child(section_group(
            t.section_network_updates,
            theme,
            div()
                .w_full()
                .flex()
                .flex_col()
                .child(
                    div().w_full().px(px(12.)).py(px(10.)).child(setting_row(
                        setting_label(t.remote_images_title, t.remote_images_desc, theme),
                        segmented_group(theme)
                            .flex_shrink_0()
                            .child(segment_btn(
                                "settings-remote-images-on",
                                t.toggle_on,
                                config.load_remote_images,
                                theme,
                                move |window, cx| on_remote_img_on(true, window, cx),
                            ))
                            .child(segment_btn(
                                "settings-remote-images-off",
                                t.toggle_off,
                                !config.load_remote_images,
                                theme,
                                move |window, cx| on_remote_img_off(false, window, cx),
                            )),
                    )),
                )
                .child(hairline_divider(theme))
                .child(
                    div()
                        .w_full()
                        .px(px(12.))
                        .py(px(10.))
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(setting_row(
                            setting_label(
                                t.auto_check_updates_title,
                                t.auto_check_updates_desc,
                                theme,
                            ),
                            segmented_group(theme)
                                .flex_shrink_0()
                                .child(segment_btn(
                                    "settings-auto-updates-on",
                                    t.toggle_on,
                                    config.auto_check_updates,
                                    theme,
                                    move |window, cx| on_auto_update_on(true, window, cx),
                                ))
                                .child(segment_btn(
                                    "settings-auto-updates-off",
                                    t.toggle_off,
                                    !config.auto_check_updates,
                                    theme,
                                    move |window, cx| on_auto_update_off(false, window, cx),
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
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .text_size(px(11.5))
                                        .text_color(hsla_rgb(update_status_color))
                                        .child(update_status_text),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .when_some(download_url, |el, url| {
                                            let on_open = Rc::clone(&on_open_release);
                                            el.child(control_btn(
                                                "settings-download-update-btn",
                                                t.download_update,
                                                true,
                                                true,
                                                false,
                                                theme,
                                                move |window, cx| {
                                                    on_open(url.clone(), window, cx);
                                                },
                                            ))
                                        })
                                        .child(control_btn(
                                            "settings-check-updates-now-btn",
                                            if is_checking {
                                                t.checking_updates
                                            } else {
                                                t.check_now
                                            },
                                            !is_checking,
                                            false,
                                            false,
                                            theme,
                                            move |window, cx| on_check_now(window, cx),
                                        )),
                                ),
                        ),
                ),
        ))
        .into_any_element()
}

fn render_language_section(
    config: &AppConfig,
    theme: Theme,
    locale: Locale,
    callbacks: &SettingsCallbacks,
) -> AnyElement {
    let chrome = theme.chrome;
    let t = locale.strings();
    let badge_text = match config.language {
        LanguagePreference::Auto => format!("{} · {}", t.language_auto, locale.native_name()),
        LanguagePreference::Fixed(loc) => loc.native_name().to_string(),
    };

    let chips = div().w_full().flex().flex_wrap().gap(px(6.)).children(
        LanguagePreference::ALL.iter().enumerate().map(|(ix, &pref)| {
            let active = config.language == pref;
            let on_pick = Rc::clone(&callbacks.on_select_language);
            let label = match pref {
                LanguagePreference::Auto => t.language_auto,
                LanguagePreference::Fixed(loc) => loc.native_name(),
            };

            div()
                .id(SharedString::from(format!("settings-lang-chip-{ix}")))
                .px(px(10.))
                .py(px(5.))
                .rounded(px(RADIUS_CONTROL))
                .border_1()
                .border_color(hsla_rgb(if active {
                    chrome.accent
                } else {
                    chrome.border_subtle
                }))
                .bg(hsla_rgb(if active {
                    chrome.active_bg
                } else {
                    chrome.panel_bg
                }))
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(px(5.))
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
                .hover(move |s| {
                    s.bg(hsla_rgb(if active {
                        chrome.active_bg
                    } else {
                        chrome.hover_bg
                    }))
                    .text_color(hsla_rgb(chrome.text))
                })
                .on_click(move |_, window, cx| on_pick(pref, window, cx))
                .child(label)
                .when(active, |el| {
                    el.child(icon_svg(Icon::Check, 10., hsla_rgb(chrome.accent)))
                })
        }),
    );

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(setting_row(
            setting_label(
                t.interface_language_title,
                t.interface_language_desc,
                theme,
            ),
            badge_pill(badge_text, theme),
        ))
        .child(chips)
        .into_any_element()
}

fn render_external_editor_section(
    state: &SettingsState,
    config: &AppConfig,
    editors: &[DetectedEditor],
    theme: Theme,
    locale: Locale,
    callbacks: &SettingsCallbacks,
) -> AnyElement {
    let chrome = theme.chrome;
    let t = locale.strings();
    let mono_font = state.effective_mono_font(config);
    let mono_fallbacks = state.effective_mono_font_fallbacks(config);
    let configured = config.editor_command.trim();
    let is_auto = configured.is_empty();
    let draft = state.editor_input();
    let draft_dirty = draft.trim() != configured;
    let focused = state.is_editor_focused();

    let on_select_auto = Rc::clone(&callbacks.on_set_editor_command);
    let on_focus_input = Rc::clone(&callbacks.on_focus_editor_input);
    let on_apply = Rc::clone(&callbacks.on_set_editor_command);
    let on_test = Rc::clone(&callbacks.on_test_editor_command);
    let on_reset = Rc::clone(&callbacks.on_set_editor_command);
    let draft_for_apply = draft.trim().to_string();

    let mut chips = div().w_full().flex().flex_wrap().gap(px(6.));
    chips = chips.child(render_editor_chip(
        "settings-editor-chip-auto",
        t.editor_auto,
        t.editor_system_text,
        is_auto,
        theme,
        move |window, cx| on_select_auto(String::new(), window, cx),
    ));

    for (ix, editor) in editors.iter().enumerate() {
        let active = configured == editor.command;
        let cmd = editor.command.clone();
        let on_pick = Rc::clone(&callbacks.on_set_editor_command);
        chips = chips.child(render_editor_chip(
            SharedString::from(format!("settings-editor-chip-{ix}")),
            editor.name,
            editor.binary,
            active,
            theme,
            move |window, cx| on_pick(cmd.clone(), window, cx),
        ));
    }

    let cursor_byte = byte_index_for_char(draft, state.editor_cursor);
    let (before_cursor, after_cursor) = draft.split_at(cursor_byte);
    let before_text = before_cursor.to_string();
    let after_text = after_cursor.to_string();

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(setting_row(
            setting_label(t.external_editor_title, t.external_editor_desc, theme),
            badge_pill(
                if is_auto {
                    t.editor_auto.to_string()
                } else {
                    t.editor_custom.to_string()
                },
                theme,
            ),
        ))
        .child(chips)
        .child(
            surface_card(theme)
                .p(px(11.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(hsla_rgb(chrome.text))
                                .child(t.custom_command),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(hsla_rgb(chrome.text_muted))
                                .child(t.custom_command_apply_hint),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            with_font_fallbacks(
                                div()
                                    .id("settings-editor-command-input")
                                    .flex_1()
                                    .min_w_0()
                                    .h(px(SEARCH_HEIGHT))
                                    .px(px(10.))
                                    .rounded(px(RADIUS_CONTROL))
                                    .bg(hsla_rgb(chrome.panel_bg))
                                    .border_1()
                                    .border_color(hsla_rgb(if focused {
                                        chrome.accent
                                    } else {
                                        chrome.border
                                    }))
                                    .cursor_text()
                                    .flex()
                                    .items_center()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .font_family(mono_font.clone()),
                                mono_fallbacks,
                            )
                            .text_size(px(11.5))
                                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                    cx.stop_propagation();
                                    on_focus_input(true, window, cx);
                                })
                                .child(if draft.is_empty() && !focused {
                                    div()
                                        .text_color(hsla_rgb(chrome.text_muted))
                                        .child(t.custom_command_placeholder)
                                        .into_any_element()
                                } else {
                                    div()
                                        .flex()
                                        .items_center()
                                        .text_color(hsla_rgb(chrome.text))
                                        .child(before_text)
                                        .when(focused, |el| {
                                            el.child(
                                                div()
                                                    .w(px(1.5))
                                                    .h(px(13.))
                                                    .flex_shrink_0()
                                                    .rounded_full()
                                                    .bg(hsla_rgb(chrome.accent)),
                                            )
                                        })
                                        .child(after_text)
                                        .into_any_element()
                                }),
                        )
                        .child(control_btn(
                            "settings-editor-apply",
                            t.apply,
                            draft_dirty,
                            true,
                            false,
                            theme,
                            move |window, cx| on_apply(draft_for_apply.clone(), window, cx),
                        ))
                        .child(control_btn(
                            "settings-editor-test",
                            t.test_btn,
                            true,
                            false,
                            false,
                            theme,
                            move |window, cx| on_test(window, cx),
                        ))
                        .child(control_btn(
                            "settings-editor-reset",
                            t.reset,
                            !is_auto || !draft.is_empty(),
                            false,
                            false,
                            theme,
                            move |window, cx| on_reset(String::new(), window, cx),
                        )),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(hsla_rgb(chrome.text_muted))
                        .child(t.custom_command_help),
                )
                .when_some(state.editor_feedback.as_ref(), |el, fb| {
                    let accent = if fb.ok {
                        hsla_rgb(chrome.accent)
                    } else {
                        hsla_rgb(chrome.close_hover_bg)
                    };
                    el.child(
                        div()
                            .w_full()
                            .px(px(8.))
                            .py(px(5.))
                            .rounded(px(RADIUS_CONTROL))
                            .border_1()
                            .border_color(accent.opacity(0.55))
                            .bg(accent.opacity(0.12))
                            .text_size(px(11.))
                            .text_color(hsla_rgb(chrome.text))
                            .child(fb.message.clone()),
                    )
                }),
        )
        .into_any_element()
}

fn render_editor_chip(
    id: impl Into<SharedString>,
    title: &'static str,
    subtitle: &'static str,
    selected: bool,
    theme: Theme,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let chrome = theme.chrome;
    div()
        .id(id.into())
        .px(px(10.))
        .py(px(6.))
        .rounded(px(RADIUS_CARD))
        .border_1()
        .border_color(hsla_rgb(if selected {
            chrome.accent
        } else {
            chrome.border_subtle
        }))
        .bg(hsla_rgb(if selected {
            chrome.active_bg
        } else {
            chrome.titlebar_bg
        }))
        .cursor_pointer()
        .flex()
        .items_center()
        .gap(px(6.))
        .hover(move |s| {
            s.bg(hsla_rgb(if selected {
                chrome.active_bg
            } else {
                chrome.hover_bg
            }))
        })
        .on_click(move |_, window, cx| on_click(window, cx))
        .child(
            div()
                .text_size(px(11.5))
                .font_weight(if selected {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(hsla_rgb(if selected {
                    chrome.text
                } else {
                    chrome.text_muted
                }))
                .child(title),
        )
        .child(
            div()
                .text_size(px(10.))
                .text_color(hsla_rgba(chrome.text_muted, 0xCC))
                .child(subtitle),
        )
        .into_any_element()
}

// ---------------------------------------------------------------------------
// Tab 4 — Shortcuts
// ---------------------------------------------------------------------------

fn render_shortcuts_tab(
    state: &SettingsState,
    config: &AppConfig,
    theme: Theme,
    locale: Locale,
    callbacks: &SettingsCallbacks,
) -> AnyElement {
    let chrome = theme.chrome;
    let t = locale.strings();
    let mono_font = state.effective_mono_font(config);
    let has_overrides = config.keybindings.has_any_overrides();
    let on_reset_all = Rc::clone(&callbacks.on_reset_all_shortcuts);

    let config_conflicts = config
        .keybindings
        .all_conflicts(cfg!(target_os = "macos"));
    let banner_message = state.shortcut_warning.clone().or_else(|| {
        config_conflicts.first().map(|&(a, b)| {
            locale.fmt_shortcut_conflict(
                locale.action_label(a),
                locale.action_label(b),
                &config.keybindings.display(a),
            )
        })
    });

    tab_scroll_pane("settings-shortcuts-scroll")
        .child(tab_header_with_action(
            t.tab_shortcuts,
            t.shortcuts_subtitle,
            control_btn(
                "settings-shortcuts-reset-all",
                t.reset_all,
                has_overrides,
                false,
                false,
                theme,
                move |window, cx| on_reset_all(window, cx),
            ),
            theme,
        ))
        .when_some(banner_message, |el, msg| {
            let warn = hsla_rgb(chrome.close_hover_bg);
            el.child(
                div()
                    .w_full()
                    .px(px(10.))
                    .py(px(7.))
                    .rounded(px(RADIUS_CARD))
                    .border_1()
                    .border_color(warn.opacity(0.65))
                    .bg(warn.opacity(0.14))
                    .text_size(px(11.5))
                    .text_color(hsla_rgb(chrome.text))
                    .child(msg),
            )
        })
        .child(render_customizable_shortcuts_table(
            state,
            config,
            mono_font,
            theme,
            locale,
            callbacks,
        ))
        .into_any_element()
}

fn render_customizable_shortcuts_table(
    state: &SettingsState,
    config: &AppConfig,
    mono_font: SharedString,
    theme: Theme,
    locale: Locale,
    callbacks: &SettingsCallbacks,
) -> AnyElement {
    let chrome = theme.chrome;
    let t = locale.strings();
    let total = KeyAction::ALL.len();

    div()
        .w_full()
        .rounded(px(8.))
        .border_1()
        .border_color(hsla_rgb(chrome.border_subtle))
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(
            div()
                .w_full()
                .h(px(28.))
                .px(px(12.))
                .bg(hsla_rgb(chrome.titlebar_bg))
                .border_b_1()
                .border_color(hsla_rgb(chrome.border_subtle))
                .flex()
                .items_center()
                .justify_between()
                .text_size(px(10.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(hsla_rgb(chrome.text_muted))
                .child(t.col_action)
                .child(t.col_shortcut),
        )
        .children(KeyAction::ALL.iter().enumerate().map(|(ix, &action)| {
            let is_last = ix + 1 == total;
            let is_recording = state.recording_action() == Some(action);
            let is_overridden = config.keybindings.is_overridden(action);
            let parts = config.keybindings.display_parts(action);
            let on_record = Rc::clone(&callbacks.on_start_record_shortcut);
            let on_reset = Rc::clone(&callbacks.on_reset_shortcut);

            // Tightly wrapped clickable keycap area (no giant min-width, no dead spacer).
            let shortcut_control = div()
                .id(SharedString::from(format!(
                    "settings-shortcut-bind-{}",
                    action.config_key()
                )))
                .h(px(24.))
                .px(px(6.))
                .rounded(px(RADIUS_CONTROL))
                .border_1()
                .border_color(if is_recording {
                    hsla_rgb(chrome.accent)
                } else {
                    transparent()
                })
                .bg(if is_recording {
                    hsla_rgba(chrome.accent, 0x1E)
                } else {
                    transparent()
                })
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_end()
                .hover(move |s| {
                    if is_recording {
                        s.bg(hsla_rgba(chrome.accent, 0x28))
                    } else {
                        s.border_color(hsla_rgb(chrome.border))
                            .bg(hsla_rgb(chrome.active_bg))
                    }
                })
                .on_click(move |_, window, cx| {
                    if is_recording {
                        on_record(None, window, cx);
                    } else {
                        on_record(Some(action), window, cx);
                    }
                })
                .child(if is_recording {
                    div()
                        .text_size(px(11.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(hsla_rgb(chrome.accent))
                        .child(t.press_shortcut)
                        .into_any_element()
                } else {
                    render_keycap_combo(&parts, mono_font.clone(), theme)
                });

            div()
                .id(SharedString::from(format!(
                    "settings-shortcut-row-{}",
                    action.config_key()
                )))
                .w_full()
                .h(px(36.))
                .px(px(12.))
                .bg(if is_recording {
                    hsla_rgba(chrome.accent, 0x0E)
                } else if ix % 2 == 1 {
                    hsla_rgba(chrome.titlebar_bg, 0x55)
                } else {
                    hsla_rgb(chrome.panel_bg)
                })
                .hover(move |s| {
                    if is_recording {
                        s.bg(hsla_rgba(chrome.accent, 0x14))
                    } else {
                        s.bg(hsla_rgba(chrome.hover_bg, 0x99))
                    }
                })
                .when(!is_last, |el| {
                    el.border_b_1().border_color(hsla_rgb(chrome.border_subtle))
                })
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .text_color(hsla_rgb(chrome.text))
                                .child(locale.action_label(action)),
                        )
                        .when(is_overridden, |el| {
                            el.child(
                                div()
                                    .w(px(5.))
                                    .h(px(5.))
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
                        .gap(px(4.))
                        .when(is_overridden, |el| {
                            el.child(
                                div()
                                    .id(SharedString::from(format!(
                                        "settings-shortcut-reset-{}",
                                        action.config_key()
                                    )))
                                    .size(px(22.))
                                    .rounded(px(RADIUS_CONTROL))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .hover(move |s| s.bg(hsla_rgb(chrome.hover_bg)))
                                    .on_click(move |_, window, cx| on_reset(action, window, cx))
                                    .child(icon_svg(
                                        Icon::RotateCcw,
                                        12.,
                                        hsla_rgb(chrome.text_muted),
                                    )),
                            )
                        })
                        .child(shortcut_control),
                )
        }))
        .into_any_element()
}

fn render_keycap_combo(
    keys: &[String],
    mono_font: SharedString,
    theme: Theme,
) -> AnyElement {
    let mut row = div().flex_shrink_0().flex().items_center().gap(px(4.));
    for (idx, key) in keys.iter().enumerate() {
        if idx > 0 {
            row = row.child(
                div()
                    .text_size(px(10.))
                    .text_color(hsla_rgb(theme.chrome.text_muted))
                    .child("+"),
            );
        }
        row = row.child(keycap_pill(key.clone(), mono_font.clone(), theme));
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

fn section_group(
    eyebrow: &'static str,
    theme: Theme,
    content: impl IntoElement,
) -> AnyElement {
    let chrome = theme.chrome;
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
                .text_color(hsla_rgb(chrome.text_muted))
                .child(eyebrow),
        )
        .child(
            div()
                .w_full()
                .rounded(px(8.))
                .border_1()
                .border_color(hsla_rgb(chrome.border_subtle))
                .bg(hsla_rgba(chrome.titlebar_bg, 0x60))
                .overflow_hidden()
                .child(content),
        )
        .into_any_element()
}

fn surface_card(theme: Theme) -> Div {
    div()
        .w_full()
        .rounded(px(RADIUS_CARD))
        .border_1()
        .border_color(hsla_rgb(theme.chrome.border_subtle))
        .bg(hsla_rgb(theme.chrome.panel_bg))
}

fn segmented_group(theme: Theme) -> Div {
    div()
        .p(px(2.))
        .rounded(px(RADIUS_CARD))
        .bg(hsla_rgb(theme.chrome.panel_bg))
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
        .pb(px(12.))
        .border_b_1()
        .border_color(hsla_rgb(chrome.border_subtle))
        .flex()
        .flex_col()
        .gap(px(3.))
        .child(
            div()
                .text_size(px(18.))
                .line_height(px(22.))
                .font_weight(FontWeight::BOLD)
                .text_color(hsla_rgb(chrome.text))
                .child(title),
        )
        .child(
            div()
                .text_size(px(12.))
                .text_color(hsla_rgb(chrome.text_muted))
                .child(subtitle),
        )
        .into_any_element()
}

fn tab_header_with_action(
    title: &'static str,
    subtitle: &'static str,
    action: impl IntoElement,
    theme: Theme,
) -> AnyElement {
    let chrome = theme.chrome;
    div()
        .w_full()
        .pb(px(12.))
        .border_b_1()
        .border_color(hsla_rgb(chrome.border_subtle))
        .flex()
        .items_end()
        .justify_between()
        .gap(px(12.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(
                    div()
                        .text_size(px(18.))
                        .line_height(px(22.))
                        .font_weight(FontWeight::BOLD)
                        .text_color(hsla_rgb(chrome.text))
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(hsla_rgb(chrome.text_muted))
                        .child(subtitle),
                ),
        )
        .child(action)
        .into_any_element()
}

fn setting_label(title: &'static str, description: &'static str, theme: Theme) -> AnyElement {
    let chrome = theme.chrome;
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            div()
                .text_size(px(13.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(hsla_rgb(chrome.text))
                .child(title),
        )
        .child(
            div()
                .text_size(px(11.5))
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
        .bg(hsla_rgb(chrome.panel_bg))
        .border_1()
        .border_color(hsla_rgb(chrome.border_subtle))
        .text_size(px(10.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(hsla_rgb(chrome.text_muted))
        .child(label.into())
        .into_any_element()
}

fn keycap_pill(
    label: impl Into<SharedString>,
    mono_font: SharedString,
    theme: Theme,
) -> AnyElement {
    let chrome = theme.chrome;
    div()
        .px(px(6.))
        .py(px(2.))
        .rounded(px(RADIUS_CONTROL))
        .bg(hsla_rgb(chrome.titlebar_bg))
        .border_1()
        .border_color(hsla_rgb(chrome.border))
        .font_family(mono_font)
        .text_size(px(10.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(hsla_rgb(chrome.text))
        .child(label.into())
        .into_any_element()
}

fn check_badge(selected: bool, theme: Theme) -> AnyElement {
    let chrome = theme.chrome;
    if selected {
        div()
            .w(px(16.))
            .h(px(16.))
            .flex_shrink_0()
            .rounded_full()
            .bg(hsla_rgb(chrome.accent))
            .flex()
            .items_center()
            .justify_center()
            .child(icon_svg(Icon::Check, 10., rgb(0xFFFFFF).into()))
            .into_any_element()
    } else {
        div()
            .w(px(16.))
            .h(px(16.))
            .flex_shrink_0()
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

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_default_fonts_prefer_cjk_capable_families() {
        let state = SettingsState::new(vec![
            "DejaVu Sans".into(),
            "DejaVu Sans Mono".into(),
            "WenQuanYi Zen Hei".into(),
            "Noto Sans CJK SC".into(),
            "Noto Sans Mono CJK SC".into(),
        ]);
        let cfg = AppConfig::default();
        assert_eq!(state.effective_body_font(&cfg).as_ref(), "Noto Sans CJK SC");
        assert_eq!(
            state.effective_mono_font(&cfg).as_ref(),
            "Noto Sans Mono CJK SC"
        );
    }

    #[test]
    fn mono_fallbacks_prefer_static_cjk_mono_then_body_font_and_exclude_primary() {
        let all_fonts = vec![
            "JetBrains Mono".to_string(),
            "Sarasa Mono SC".to_string(),
            "MyCustomCJK".to_string(),
            "Source Han Sans SC".to_string(),
            "Noto Sans CJK SC".to_string(),
        ];

        // Dedicated static CJK monospace font comes first, then body_font, never duplicating mono.
        let fallbacks = resolve_mono_font_fallbacks(
            "JetBrains Mono",
            "MyCustomCJK",
            &all_fonts,
            Locale::ZhCn,
        )
        .expect("should build fallback chain");
        let list = fallbacks.fallback_list();
        assert_eq!(list[0], "Sarasa Mono SC");
        assert_eq!(list[1], "MyCustomCJK");
        assert!(!list.iter().any(|f| f == "JetBrains Mono"));

        // When primary mono IS already Sarasa Mono SC, it is excluded from its own fallback list.
        let self_excluded = resolve_mono_font_fallbacks(
            "Sarasa Mono SC",
            "MyCustomCJK",
            &all_fonts,
            Locale::ZhCn,
        )
        .expect("should build fallback chain");
        assert_eq!(self_excluded.fallback_list()[0], "MyCustomCJK");
        assert!(!self_excluded
            .fallback_list()
            .iter()
            .any(|f| f == "Sarasa Mono SC"));
    }

    #[test]
    fn mono_fallbacks_match_body_font_when_no_static_cjk_mono_installed() {
        let all_fonts = vec![
            "JetBrains Mono".to_string(),
            "DejaVu Sans Mono".to_string(),
            "MiSans".to_string(),
            "Noto Sans CJK SC".to_string(),
            "Noto Sans Mono CJK SC".to_string(),
        ];
        // Even when Noto Sans Mono CJK SC is present (variable Thin 100 on Fedora/openSUSE),
        // the active static body_font (MiSans) must take precedence for code block CJK fallback.
        let fallbacks = resolve_mono_font_fallbacks(
            "JetBrains Mono",
            "MiSans",
            &all_fonts,
            Locale::ZhCn,
        )
        .expect("should build fallback chain");
        assert_eq!(fallbacks.fallback_list()[0], "MiSans");

        // Inline code inherits body_font_fallbacks, which starts with MiSans.
        let body_fallbacks =
            resolve_body_font_fallbacks("MiSans", &all_fonts, Locale::ZhCn)
                .expect("should build body fallbacks");
        assert_eq!(body_fallbacks.fallback_list()[0], "MiSans");
    }

    #[test]
    fn fallbacks_skip_generic_aliases_and_handle_locale_order() {
        let all_fonts = vec![
            "JetBrains Mono".to_string(),
            "Sarasa Mono SC".to_string(),
            "Sarasa Mono TC".to_string(),
            "Sarasa Mono J".to_string(),
            "D2Coding".to_string(),
        ];

        // Pseudo-aliases like `.SystemUIFont` / `monospace` must never appear in FontFallbacks.
        let fb_tw = resolve_mono_font_fallbacks(
            "monospace",
            ".SystemUIFont",
            &all_fonts,
            Locale::ZhTw,
        )
        .expect("should resolve TC fallback");
        assert_eq!(fb_tw.fallback_list()[0], "Sarasa Mono TC");
        assert!(!fb_tw
            .fallback_list()
            .iter()
            .any(|f| f.starts_with('.') || f == "monospace"));

        let fb_ja = resolve_mono_font_fallbacks(
            "JetBrains Mono",
            ".SystemUIFont",
            &all_fonts,
            Locale::Ja,
        )
        .expect("should resolve JA fallback");
        assert_eq!(fb_ja.fallback_list()[0], "Sarasa Mono J");

        let fb_ko = resolve_mono_font_fallbacks(
            "JetBrains Mono",
            ".SystemUIFont",
            &all_fonts,
            Locale::Ko,
        )
        .expect("should resolve KO fallback");
        assert_eq!(fb_ko.fallback_list()[0], "D2Coding");

        // Empty font catalog produces None cleanly.
        assert!(resolve_mono_font_fallbacks("JetBrains Mono", ".SystemUIFont", &[], Locale::En)
            .is_none());
        assert!(resolve_body_font_fallbacks(".SystemUIFont", &[], Locale::En).is_none());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_latin_body_font_still_gets_static_cjk_fallback() {
        let state = SettingsState::new(vec![
            "Inter".into(),
            "JetBrains Mono".into(),
            "Source Han Sans SC".into(),
            "Noto Sans CJK SC".into(),
        ]);
        let cfg = AppConfig {
            body_font: "Inter".into(),
            mono_font: "JetBrains Mono".into(),
            ..AppConfig::default()
        };
        let body_fb = state
            .effective_body_font_fallbacks(&cfg)
            .expect("body fallbacks");
        assert_eq!(
            body_fb.fallback_list(),
            &["Inter", "Source Han Sans SC", "Noto Sans CJK SC"]
        );

        let mono_fb = state
            .effective_mono_font_fallbacks(&cfg)
            .expect("mono fallbacks");
        assert_eq!(
            mono_fb.fallback_list(),
            &["Inter", "Source Han Sans SC", "Noto Sans CJK SC"]
        );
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
        state.set_active_tab(SettingsTab::General);
        assert_eq!(state.active_tab(), SettingsTab::General);
        assert_eq!(state.active_font_picker(), None);
        assert!(!state.is_search_focused());

        // Leaving Shortcuts clears active shortcut recording.
        state.set_recording_action(Some(KeyAction::EditFile));
        assert_eq!(state.active_tab(), SettingsTab::Shortcuts);
        assert_eq!(
            state.keyboard_mode(),
            SettingsKeyboardMode::RecordingShortcut
        );
        state.set_active_tab(SettingsTab::Appearance);
        assert_eq!(state.recording_action(), None);
        assert_eq!(state.keyboard_mode(), SettingsKeyboardMode::None);
    }

    #[test]
    fn editor_command_input_supports_typing_cursor_paste_and_commit() {
        let mut state = SettingsState::new(vec!["Inter".into()]);
        state.sync_editor_command("code");
        state.set_editor_focused(true);
        assert_eq!(state.keyboard_mode(), SettingsKeyboardMode::EditorInput);
        assert_eq!(state.editor_cursor(), 4);

        // Paste with Ctrl+V appends at cursor and strips control chars.
        let ctrl = Modifiers {
            control: true,
            ..Default::default()
        };
        assert_eq!(
            state.handle_key_down_with_clipboard(&key_event("v", None, ctrl), Some(" -n\n {file}")),
            SettingsKeyOutcome::Consumed
        );
        assert_eq!(state.editor_input(), "code -n {file}");

        // Move cursor to start, move right, and edit mid-string.
        state.handle_key_down_with_clipboard(&key_event("home", None, Modifiers::default()), None);
        assert_eq!(state.editor_cursor(), 0);
        state.handle_key_down_with_clipboard(&key_event("end", None, Modifiers::default()), None);
        state.handle_key_down_with_clipboard(&key_event("left", None, Modifiers::default()), None);
        state.handle_key_down_with_clipboard(
            &key_event("backspace", None, Modifiers::default()),
            None,
        );
        assert_eq!(state.editor_input(), "code -n {fil}");
        state.handle_key_down_with_clipboard(
            &key_event("e", Some("e"), Modifiers::default()),
            None,
        );
        assert_eq!(state.editor_input(), "code -n {file}");

        // Enter commits and blurs the input.
        assert_eq!(
            state.handle_key_down_with_clipboard(
                &key_event("enter", None, Modifiers::default()),
                None
            ),
            SettingsKeyOutcome::CommitEditorCommand("code -n {file}".to_string())
        );
        assert!(!state.is_editor_focused());
    }

    #[test]
    fn shortcut_recording_handles_modifiers_cancel_reset_and_assignment() {
        let mut state = SettingsState::new(vec!["Inter".into()]);
        state.set_recording_action(Some(KeyAction::EditFile));
        assert_eq!(
            state.keyboard_mode(),
            SettingsKeyboardMode::RecordingShortcut
        );

        // Lone modifier keeps recording active.
        let ctrl = Modifiers {
            control: true,
            ..Default::default()
        };
        assert_eq!(
            state.handle_key_down_with_clipboard(&key_event("control", None, ctrl), None),
            SettingsKeyOutcome::Consumed
        );
        assert_eq!(state.recording_action(), Some(KeyAction::EditFile));

        // Valid combo emits AssignShortcut.
        let ctrl_shift = Modifiers {
            control: true,
            shift: true,
            ..Default::default()
        };
        assert_eq!(
            state.handle_key_down_with_clipboard(&key_event("e", None, ctrl_shift), None),
            SettingsKeyOutcome::AssignShortcut {
                action: KeyAction::EditFile,
                keystroke: "ctrl-shift-e".to_string(),
            }
        );

        // Backspace emits ResetShortcut and clears recording state.
        assert_eq!(
            state.handle_key_down_with_clipboard(
                &key_event("backspace", None, Modifiers::default()),
                None
            ),
            SettingsKeyOutcome::ResetShortcut(KeyAction::EditFile)
        );
        assert_eq!(state.recording_action(), None);

        // Escape cancels recording cleanly.
        state.set_recording_action(Some(KeyAction::OpenFile));
        assert_eq!(
            state.handle_key_down_with_clipboard(
                &key_event("escape", None, Modifiers::default()),
                None
            ),
            SettingsKeyOutcome::Consumed
        );
        assert_eq!(state.recording_action(), None);
    }
}
