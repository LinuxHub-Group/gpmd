//! Customizable keyboard shortcut definitions, canonical normalization, OS defaults,
//! human display formatting, validation, and conflict detection.
//!
//! Uses GPUI keystroke syntax (e.g. `"ctrl-o"`, `"cmd-shift-t"`, `"alt-z"`, `"ctrl--"`).

use std::collections::BTreeMap;

/// Every user-customizable keyboard action in `mdview`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum KeyAction {
    NewNote,
    NewFolder,
    OpenFile,
    SaveNote,
    CloseNote,
    EditFile,
    ReloadFile,
    Recovery,
    SearchLibrary,
    Find,
    Back,
    Forward,
    CycleView,
    ToggleOutline,
    ToggleCodeWrap,
    ToggleTheme,
    ToggleSettings,
    ZoomIn,
    ZoomOut,
    ResetZoom,
    ScrollToTop,
    ScrollToBottom,
    Quit,
}

impl KeyAction {
    /// All customizable actions in display order.
    pub const ALL: &'static [KeyAction] = &[
        Self::NewNote,
        Self::NewFolder,
        Self::OpenFile,
        Self::SaveNote,
        Self::CloseNote,
        Self::EditFile,
        Self::ReloadFile,
        Self::Recovery,
        Self::SearchLibrary,
        Self::Find,
        Self::Back,
        Self::Forward,
        Self::CycleView,
        Self::ToggleOutline,
        Self::ToggleCodeWrap,
        Self::ToggleTheme,
        Self::ToggleSettings,
        Self::ZoomIn,
        Self::ZoomOut,
        Self::ResetZoom,
        Self::ScrollToTop,
        Self::ScrollToBottom,
        Self::Quit,
    ];

    /// Stable snake_case key persisted under `[keybindings]` in `config.toml`.
    #[inline]
    pub const fn config_key(self) -> &'static str {
        match self {
            Self::NewNote => "new_note",
            Self::NewFolder => "new_folder",
            Self::OpenFile => "open_file",
            Self::SaveNote => "save_note",
            Self::CloseNote => "close_note",
            Self::EditFile => "edit_file",
            Self::ReloadFile => "reload_file",
            Self::Recovery => "recovery",
            Self::SearchLibrary => "search_library",
            Self::Find => "find",
            Self::Back => "back",
            Self::Forward => "forward",
            Self::CycleView => "cycle_view",
            Self::ToggleOutline => "toggle_outline",
            Self::ToggleCodeWrap => "toggle_code_wrap",
            Self::ToggleTheme => "toggle_theme",
            Self::ToggleSettings => "toggle_settings",
            Self::ZoomIn => "zoom_in",
            Self::ZoomOut => "zoom_out",
            Self::ResetZoom => "reset_zoom",
            Self::ScrollToTop => "scroll_to_top",
            Self::ScrollToBottom => "scroll_to_bottom",
            Self::Quit => "quit",
        }
    }

    /// Parses a `[keybindings]` config key into a [`KeyAction`].
    pub fn from_config_key(key: &str) -> Option<Self> {
        match key.trim() {
            "new_note" => Some(Self::NewNote),
            "new_folder" => Some(Self::NewFolder),
            "open_file" => Some(Self::OpenFile),
            "save_note" => Some(Self::SaveNote),
            "close_note" => Some(Self::CloseNote),
            "edit_file" => Some(Self::EditFile),
            "reload_file" => Some(Self::ReloadFile),
            "recovery" => Some(Self::Recovery),
            "search_library" => Some(Self::SearchLibrary),
            "find" => Some(Self::Find),
            "back" => Some(Self::Back),
            "forward" => Some(Self::Forward),
            "cycle_view" => Some(Self::CycleView),
            "toggle_outline" => Some(Self::ToggleOutline),
            "toggle_code_wrap" => Some(Self::ToggleCodeWrap),
            "toggle_theme" => Some(Self::ToggleTheme),
            "toggle_settings" => Some(Self::ToggleSettings),
            "zoom_in" => Some(Self::ZoomIn),
            "zoom_out" => Some(Self::ZoomOut),
            "reset_zoom" => Some(Self::ResetZoom),
            "scroll_to_top" => Some(Self::ScrollToTop),
            "scroll_to_bottom" => Some(Self::ScrollToBottom),
            "quit" => Some(Self::Quit),
            _ => None,
        }
    }

    /// Human-readable description shown in Settings and the Keyboard Shortcuts modal.
    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::NewNote => "New note",
            Self::NewFolder => "New folder",
            Self::OpenFile => "Open Markdown file",
            Self::SaveNote => "Save note",
            Self::CloseNote => "Close note",
            Self::EditFile => "Edit in external editor",
            Self::ReloadFile => "Reload current file",
            Self::Recovery => "Open Recovery",
            Self::SearchLibrary => "Search library",
            Self::Find => "Find in document",
            Self::Back => "Go back",
            Self::Forward => "Go forward",
            Self::CycleView => "Cycle Preview, Split and Source",
            Self::ToggleOutline => "Toggle sidebar",
            Self::ToggleCodeWrap => "Toggle code line wrap",
            Self::ToggleTheme => "Toggle Light / Dark theme",
            Self::ToggleSettings => "Open Settings",
            Self::ZoomIn => "Zoom in",
            Self::ZoomOut => "Zoom out",
            Self::ResetZoom => "Reset zoom",
            Self::ScrollToTop => "Scroll to top",
            Self::ScrollToBottom => "Scroll to bottom",
            Self::Quit => "Quit mdview",
        }
    }

    /// Default canonical GPUI keystroke for the given platform.
    #[inline]
    pub const fn default_keystroke(self, is_macos: bool) -> &'static str {
        match (self, is_macos) {
            (Self::NewNote, true) => "cmd-n",
            (Self::NewNote, false) => "ctrl-n",
            (Self::NewFolder, true) => "cmd-shift-n",
            (Self::NewFolder, false) => "ctrl-shift-n",
            (Self::OpenFile, true) => "cmd-o",
            (Self::OpenFile, false) => "ctrl-o",
            (Self::SaveNote, true) => "cmd-s",
            (Self::SaveNote, false) => "ctrl-s",
            (Self::CloseNote, true) => "cmd-w",
            (Self::CloseNote, false) => "ctrl-w",
            (Self::EditFile, true) => "cmd-e",
            (Self::EditFile, false) => "ctrl-e",
            (Self::ReloadFile, true) => "cmd-r",
            (Self::ReloadFile, false) => "ctrl-r",
            (Self::Recovery, true) => "cmd-shift-h",
            (Self::Recovery, false) => "ctrl-shift-h",
            (Self::SearchLibrary, true) => "cmd-shift-f",
            (Self::SearchLibrary, false) => "ctrl-shift-f",
            (Self::Find, true) => "cmd-f",
            (Self::Find, false) => "ctrl-f",
            (Self::Back, _) => "alt-left",
            (Self::Forward, _) => "alt-right",
            (Self::CycleView, true) => "cmd-shift-m",
            (Self::CycleView, false) => "ctrl-shift-m",
            (Self::ToggleOutline, true) => "cmd-shift-o",
            (Self::ToggleOutline, false) => "ctrl-shift-o",
            (Self::ToggleCodeWrap, _) => "alt-z",
            (Self::ToggleTheme, true) => "cmd-shift-t",
            (Self::ToggleTheme, false) => "ctrl-shift-t",
            (Self::ToggleSettings, true) => "cmd-,",
            (Self::ToggleSettings, false) => "ctrl-,",
            (Self::ZoomIn, true) => "cmd-=",
            (Self::ZoomIn, false) => "ctrl-=",
            (Self::ZoomOut, true) => "cmd--",
            (Self::ZoomOut, false) => "ctrl--",
            (Self::ResetZoom, true) => "cmd-0",
            (Self::ResetZoom, false) => "ctrl-0",
            (Self::ScrollToTop, _) => "home",
            (Self::ScrollToBottom, _) => "end",
            (Self::Quit, true) => "cmd-q",
            (Self::Quit, false) => "ctrl-q",
        }
    }
}

/// Parsed canonical modifier + key parts of a single GPUI keystroke.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedKeystroke {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub cmd: bool,
    pub key: String,
}

impl ParsedKeystroke {
    /// Formats into canonical GPUI keystroke string (`[ctrl-][cmd-][alt-][shift-]key`).
    pub fn to_canonical(&self) -> String {
        let mut out = String::with_capacity(24);
        if self.ctrl {
            out.push_str("ctrl-");
        }
        if self.cmd {
            out.push_str("cmd-");
        }
        if self.alt {
            out.push_str("alt-");
        }
        if self.shift {
            out.push_str("shift-");
        }
        out.push_str(&self.key);
        out
    }

    /// Returns `true` if any modifier (`ctrl`, `alt`, or `cmd`) is active.
    #[inline]
    pub const fn has_primary_modifier(&self) -> bool {
        self.ctrl || self.alt || self.cmd
    }

    /// Returns individual human-readable keycap labels (e.g. `["Ctrl", "Shift", "O"]`).
    pub fn display_parts(&self) -> Vec<String> {
        let mut parts = Vec::with_capacity(5);
        if self.ctrl {
            parts.push("Ctrl".to_string());
        }
        if self.cmd {
            parts.push("Cmd".to_string());
        }
        if self.alt {
            parts.push("Alt".to_string());
        }
        if self.shift {
            parts.push("Shift".to_string());
        }
        parts.push(format_key_name(&self.key));
        parts
    }

    /// Formats into a compact human-readable label (e.g. `"Ctrl+Shift+O"`).
    pub fn display(&self) -> String {
        self.display_parts().join("+")
    }
}

/// Validates and normalizes a raw GPUI keystroke string into canonical lowercase form.
///
/// Examples:
/// - `"Ctrl-Shift-O"` -> `Ok("ctrl-shift-o")`
/// - `"cmd--"` -> `Ok("cmd--")`
/// - `"super-e"` -> `Ok("cmd-e")`
/// - `"F5"` -> `Ok("f5")`
pub fn parse_keystroke(raw: &str) -> Result<ParsedKeystroke, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Keystroke cannot be empty".to_string());
    }
    if trimmed.chars().any(char::is_whitespace) {
        return Err("Multi-chord or whitespace keystrokes are not supported".to_string());
    }

    let mut ctrl = false;
    let mut alt = false;
    let mut shift = false;
    let mut cmd = false;
    let mut key: Option<String> = None;

    let mut parts = trimmed.split('-').peekable();
    while let Some(part) = parts.next() {
        if part.is_empty() {
            // Handles bare `"-"` or trailing `"-"` as the key itself (e.g. `"ctrl--"`).
            if parts.peek().is_some_and(|next| next.is_empty()) && parts.clone().count() == 1 {
                parts.next();
                key = Some("-".to_string());
                break;
            }
            return Err(format!("Invalid keystroke syntax: \"{trimmed}\""));
        }

        if parts.peek().is_some() {
            match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => {
                    ctrl = true;
                    continue;
                }
                "alt" | "option" => {
                    alt = true;
                    continue;
                }
                "shift" => {
                    shift = true;
                    continue;
                }
                "cmd" | "super" | "win" | "meta" | "platform" => {
                    cmd = true;
                    continue;
                }
                "secondary" => {
                    if cfg!(target_os = "macos") {
                        cmd = true;
                    } else {
                        ctrl = true;
                    }
                    continue;
                }
                _ => {
                    return Err(format!("Unknown modifier \"{part}\" in \"{trimmed}\""));
                }
            }
        }

        let lower = part.to_ascii_lowercase();
        if is_modifier_only_name(&lower) {
            return Err("Shortcut must include a non-modifier key".to_string());
        }
        if !is_valid_key_name(&lower) {
            return Err(format!("Unsupported key \"{part}\""));
        }
        // Preserve uppercase single ASCII letters in hand-edited configs as `shift-<lower>`.
        if part.len() == 1 && part.as_bytes()[0].is_ascii_uppercase() {
            shift = true;
        }
        key = Some(lower);
    }

    let key = key.ok_or_else(|| "Shortcut must include a non-modifier key".to_string())?;

    if !ctrl && !alt && !shift && !cmd && key == "escape" {
        return Err("Escape is reserved for closing menus and dialogs".to_string());
    }

    Ok(ParsedKeystroke {
        ctrl,
        alt,
        shift,
        cmd,
        key,
    })
}

/// Normalizes and validates a keystroke string, returning its canonical GPUI representation.
pub fn normalize_keystroke(raw: &str) -> Result<String, String> {
    parse_keystroke(raw).map(|p| p.to_canonical())
}

/// Builds a canonical keystroke string from live keyboard event modifiers and key name.
///
/// Returns `Ok(None)` when the pressed key is a standalone modifier (still waiting for a real key),
/// `Ok(Some(canonical))` when valid, or `Err(reason)` if the key is unsupported or reserved.
pub fn canonical_from_parts(
    ctrl: bool,
    alt: bool,
    shift: bool,
    cmd: bool,
    raw_key: &str,
) -> Result<Option<String>, String> {
    let key = normalize_live_key_name(raw_key);
    if key.is_empty() || is_modifier_only_name(&key) {
        return Ok(None);
    }
    if !is_valid_key_name(&key) {
        return Err(format!("Unsupported key \"{raw_key}\""));
    }
    // For shifted symbols like `+` or `?`, GPUI sometimes sets `shift: true` alongside `key: "+"`.
    // Keep shift explicit unless it's redundant, matching GPUI's `Keystroke` matching behavior.
    let parsed = ParsedKeystroke {
        ctrl,
        alt,
        shift,
        cmd,
        key,
    };
    if !parsed.ctrl && !parsed.alt && !parsed.shift && !parsed.cmd && parsed.key == "escape" {
        return Err("Escape is reserved for closing menus and dialogs".to_string());
    }
    Ok(Some(parsed.to_canonical()))
}

/// Formats a canonical GPUI keystroke string for menus and dialogs (e.g. `"Ctrl+Shift+O"`).
pub fn format_keystroke_display(keystroke: &str) -> String {
    match parse_keystroke(keystroke) {
        Ok(parsed) => parsed.display(),
        Err(_) => keystroke.to_string(),
    }
}

/// Splits a canonical GPUI keystroke string into individual keycap labels (e.g. `["Ctrl", "O"]`).
pub fn keystroke_display_parts(keystroke: &str) -> Vec<String> {
    match parse_keystroke(keystroke) {
        Ok(parsed) => parsed.display_parts(),
        Err(_) => vec![keystroke.to_string()],
    }
}

/// Returns `true` if `keystroke` includes at least one primary modifier (`ctrl`, `alt`, or `cmd`).
pub fn keystroke_has_primary_modifier(keystroke: &str) -> bool {
    parse_keystroke(keystroke)
        .map(|p| p.has_primary_modifier())
        .unwrap_or(false)
}

fn normalize_live_key_name(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed == " " {
        return "space".to_string();
    }
    let lower = trimmed.to_ascii_lowercase();
    match lower.as_str() {
        "return" => "enter".to_string(),
        "esc" => "escape".to_string(),
        "del" => "delete".to_string(),
        "pgup" | "page_up" => "pageup".to_string(),
        "pgdn" | "pgdown" | "page_down" => "pagedown".to_string(),
        "arrowup" => "up".to_string(),
        "arrowdown" => "down".to_string(),
        "arrowleft" => "left".to_string(),
        "arrowright" => "right".to_string(),
        _ => lower,
    }
}

fn is_modifier_only_name(lower: &str) -> bool {
    matches!(
        lower,
        "ctrl"
            | "control"
            | "lcontrol"
            | "rcontrol"
            | "alt"
            | "lalt"
            | "ralt"
            | "option"
            | "shift"
            | "lshift"
            | "rshift"
            | "cmd"
            | "command"
            | "super"
            | "lsuper"
            | "rsuper"
            | "win"
            | "meta"
            | "platform"
            | "fn"
            | "function"
            | "capslock"
            | "numlock"
            | "scrolllock"
    )
}

fn is_valid_key_name(lower: &str) -> bool {
    if lower.len() == 1 {
        let b = lower.as_bytes()[0];
        return b.is_ascii_graphic();
    }
    matches!(
        lower,
        "home"
            | "end"
            | "pageup"
            | "pagedown"
            | "up"
            | "down"
            | "left"
            | "right"
            | "enter"
            | "tab"
            | "space"
            | "backspace"
            | "delete"
            | "insert"
            | "escape"
            | "f1"
            | "f2"
            | "f3"
            | "f4"
            | "f5"
            | "f6"
            | "f7"
            | "f8"
            | "f9"
            | "f10"
            | "f11"
            | "f12"
    )
}

fn format_key_name(key: &str) -> String {
    if key.len() == 1 {
        let ch = key.chars().next().unwrap();
        if ch.is_ascii_alphabetic() {
            return ch.to_ascii_uppercase().to_string();
        }
        return ch.to_string();
    }
    match key {
        "home" => "Home".to_string(),
        "end" => "End".to_string(),
        "pageup" => "PageUp".to_string(),
        "pagedown" => "PageDown".to_string(),
        "up" => "↑".to_string(),
        "down" => "↓".to_string(),
        "left" => "←".to_string(),
        "right" => "→".to_string(),
        "enter" => "Enter".to_string(),
        "tab" => "Tab".to_string(),
        "space" => "Space".to_string(),
        "backspace" => "Backspace".to_string(),
        "delete" => "Delete".to_string(),
        "insert" => "Insert".to_string(),
        "escape" => "Esc".to_string(),
        other if other.starts_with('f') && other[1..].chars().all(|c| c.is_ascii_digit()) => {
            other.to_ascii_uppercase()
        }
        other => other.to_string(),
    }
}

/// Persistent collection of user keyboard shortcut overrides.
///
/// Only non-default bindings are stored so `config.toml` stays concise and OS defaults
/// remain intact for uncustomized actions.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Keybindings {
    overrides: BTreeMap<KeyAction, String>,
}

impl Keybindings {
    /// Returns the active canonical GPUI keystroke for `action` on the specified OS.
    pub fn binding(&self, action: KeyAction, is_macos: bool) -> &str {
        self.overrides
            .get(&action)
            .map(String::as_str)
            .unwrap_or_else(|| action.default_keystroke(is_macos))
    }

    /// Returns the active canonical GPUI keystroke for `action` on the current OS.
    #[inline]
    pub fn active(&self, action: KeyAction) -> &str {
        self.binding(action, cfg!(target_os = "macos"))
    }

    /// Returns the human-readable shortcut string for `action` on the specified OS.
    pub fn display_for_os(&self, action: KeyAction, is_macos: bool) -> String {
        format_keystroke_display(self.binding(action, is_macos))
    }

    /// Returns the human-readable shortcut string for `action` on the current OS.
    #[inline]
    pub fn display(&self, action: KeyAction) -> String {
        self.display_for_os(action, cfg!(target_os = "macos"))
    }

    /// Returns individual display keycap labels for `action` on the current OS.
    #[inline]
    pub fn display_parts(&self, action: KeyAction) -> Vec<String> {
        keystroke_display_parts(self.active(action))
    }

    /// Returns `true` if `action` currently has a custom override.
    #[inline]
    pub fn is_overridden(&self, action: KeyAction) -> bool {
        self.overrides.contains_key(&action)
    }

    /// Returns `true` if any action has a custom override.
    #[inline]
    pub fn has_any_overrides(&self) -> bool {
        !self.overrides.is_empty()
    }

    /// Returns the map of persisted non-default overrides.
    #[inline]
    pub fn overrides(&self) -> &BTreeMap<KeyAction, String> {
        &self.overrides
    }

    /// Returns another action already bound to `canonical_keystroke`, if any.
    pub fn find_conflict(
        &self,
        for_action: KeyAction,
        canonical_keystroke: &str,
        is_macos: bool,
    ) -> Option<KeyAction> {
        KeyAction::ALL
            .iter()
            .copied()
            .find(|&other| other != for_action && self.binding(other, is_macos) == canonical_keystroke)
    }

    /// Returns all pairs of actions currently sharing the same keystroke (e.g. from hand-edited config).
    pub fn all_conflicts(&self, is_macos: bool) -> Vec<(KeyAction, KeyAction)> {
        let mut conflicts = Vec::new();
        for (ix, &a) in KeyAction::ALL.iter().enumerate() {
            let ka = self.binding(a, is_macos);
            for &b in &KeyAction::ALL[ix + 1..] {
                if self.binding(b, is_macos) == ka {
                    conflicts.push((a, b));
                }
            }
        }
        conflicts
    }

    /// Checks whether any customizable action is currently bound to `canonical_keystroke`.
    pub fn is_keystroke_in_use(&self, canonical_keystroke: &str, is_macos: bool) -> bool {
        KeyAction::ALL
            .iter()
            .any(|&action| self.binding(action, is_macos) == canonical_keystroke)
    }

    /// Assigns a new shortcut to `action` after normalizing and validating it.
    ///
    /// Rejects duplicates if another action already uses the same keystroke, returning
    /// `Err(conflict_or_validation_message)`. If the new shortcut matches the OS default,
    /// removes the override cleanly.
    pub fn set(
        &mut self,
        action: KeyAction,
        raw_keystroke: &str,
        is_macos: bool,
    ) -> Result<String, String> {
        let canonical = normalize_keystroke(raw_keystroke)?;
        if let Some(conflict) = self.find_conflict(action, &canonical, is_macos) {
            return Err(format!(
                "{} is already assigned to \"{}\"",
                format_keystroke_display(&canonical),
                conflict.label()
            ));
        }
        if canonical == action.default_keystroke(is_macos) {
            self.overrides.remove(&action);
        } else {
            self.overrides.insert(action, canonical.clone());
        }
        Ok(canonical)
    }

    /// Inserts an override loaded from `config.toml` after validating syntax.
    ///
    /// Unlike [`Self::set`], this tolerates hand-edited conflicts on load so the user's file
    /// still parses and conflicts can be surfaced in Settings → Shortcuts.
    pub fn insert_from_config(&mut self, action: KeyAction, raw_keystroke: &str, is_macos: bool) {
        if let Ok(canonical) = normalize_keystroke(raw_keystroke) {
            if canonical == action.default_keystroke(is_macos) {
                self.overrides.remove(&action);
            } else {
                self.overrides.insert(action, canonical);
            }
        }
    }

    /// Resets `action` back to its OS default. Returns `true` if an override was removed.
    pub fn reset(&mut self, action: KeyAction) -> bool {
        self.overrides.remove(&action).is_some()
    }

    /// Resets all actions back to OS defaults. Returns `true` if any override was removed.
    pub fn reset_all(&mut self) -> bool {
        if self.overrides.is_empty() {
            false
        } else {
            self.overrides.clear();
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_valid_and_conflict_free_on_both_platforms() {
        for is_macos in [false, true] {
            let kb = Keybindings::default();
            assert!(
                kb.all_conflicts(is_macos).is_empty(),
                "default keybindings must not conflict (is_macos={is_macos})"
            );
            for &action in KeyAction::ALL {
                let raw = kb.binding(action, is_macos);
                let normalized = normalize_keystroke(raw).expect("default keystroke must be valid");
                assert_eq!(
                    normalized, raw,
                    "default keystroke for {action:?} should already be canonical"
                );
            }
        }
        let kb = Keybindings::default();
        assert_eq!(kb.display_for_os(KeyAction::EditFile, false), "Ctrl+E");
        assert_eq!(kb.display_for_os(KeyAction::EditFile, true), "Cmd+E");
        assert_eq!(kb.display_for_os(KeyAction::ZoomOut, false), "Ctrl+-");
        assert_eq!(kb.display_for_os(KeyAction::ToggleSettings, true), "Cmd+,");
    }

    #[test]
    fn workspace_actions_support_defaults_overrides_and_conflict_detection() {
        for (action, key, desktop, mac) in [
            (KeyAction::NewNote, "new_note", "ctrl-n", "cmd-n"),
            (
                KeyAction::NewFolder,
                "new_folder",
                "ctrl-shift-n",
                "cmd-shift-n",
            ),
            (KeyAction::SaveNote, "save_note", "ctrl-s", "cmd-s"),
            (KeyAction::CloseNote, "close_note", "ctrl-w", "cmd-w"),
            (
                KeyAction::SearchLibrary,
                "search_library",
                "ctrl-shift-f",
                "cmd-shift-f",
            ),
            (KeyAction::Back, "back", "alt-left", "alt-left"),
            (KeyAction::Forward, "forward", "alt-right", "alt-right"),
            (
                KeyAction::CycleView,
                "cycle_view",
                "ctrl-shift-m",
                "cmd-shift-m",
            ),
            (
                KeyAction::Recovery,
                "recovery",
                "ctrl-shift-h",
                "cmd-shift-h",
            ),
        ] {
            assert_eq!(KeyAction::from_config_key(key), Some(action));
            for (is_macos, default) in [(false, desktop), (true, mac)] {
                let mut kb = Keybindings::default();
                assert_eq!(kb.binding(action, is_macos), default);
                assert!(kb.set(KeyAction::OpenFile, default, is_macos).is_err());
                kb.insert_from_config(action, "escape", is_macos);
                assert!(!kb.is_overridden(action));
                kb.insert_from_config(action, "Option-F9", is_macos);
                assert_eq!(kb.binding(action, is_macos), "alt-f9");
                assert!(kb.set(KeyAction::OpenFile, "alt-f9", is_macos).is_err());
                kb.set(action, default, is_macos).unwrap();
                assert!(!kb.has_any_overrides());
            }
        }
    }

    #[test]
    fn parse_and_format_handles_modifiers_symbols_and_named_keys() {
        assert_eq!(normalize_keystroke("Ctrl-Shift-O").unwrap(), "ctrl-shift-o");
        assert_eq!(normalize_keystroke("super-e").unwrap(), "cmd-e");
        assert_eq!(normalize_keystroke("ctrl--").unwrap(), "ctrl--");
        assert_eq!(normalize_keystroke("cmd-=").unwrap(), "cmd-=");
        assert_eq!(normalize_keystroke("Alt-Z").unwrap(), "alt-shift-z");
        assert_eq!(normalize_keystroke("alt-z").unwrap(), "alt-z");
        assert_eq!(normalize_keystroke("F5").unwrap(), "f5");
        assert_eq!(normalize_keystroke("Home").unwrap(), "home");

        assert_eq!(format_keystroke_display("ctrl-shift-o"), "Ctrl+Shift+O");
        assert_eq!(format_keystroke_display("cmd-e"), "Cmd+E");
        assert_eq!(format_keystroke_display("ctrl--"), "Ctrl+-");
        assert_eq!(format_keystroke_display("pageup"), "PageUp");
        assert_eq!(format_keystroke_display("f12"), "F12");
        assert_eq!(
            keystroke_display_parts("ctrl-alt-shift-k"),
            vec!["Ctrl", "Alt", "Shift", "K"]
        );
    }

    #[test]
    fn rejects_invalid_or_reserved_keystrokes() {
        assert!(normalize_keystroke("").is_err());
        assert!(normalize_keystroke("   ").is_err());
        assert!(normalize_keystroke("ctrl").is_err());
        assert!(normalize_keystroke("ctrl-shift").is_err());
        assert!(normalize_keystroke("escape").is_err());
        assert!(normalize_keystroke("ctrl-o ctrl-p").is_err());
        assert!(normalize_keystroke("bogus-x").is_err());
    }

    #[test]
    fn set_detects_conflicts_and_resets_defaults() {
        let mut kb = Keybindings::default();
        // Conflict with OpenFile (`ctrl-o` on Linux/Windows).
        let err = kb
            .set(KeyAction::EditFile, "ctrl-o", false)
            .expect_err("duplicate shortcut should error");
        assert!(err.contains("Open Markdown file"));
        assert!(!kb.is_overridden(KeyAction::EditFile));

        // Valid custom shortcut stores override.
        assert_eq!(
            kb.set(KeyAction::EditFile, "ctrl-shift-e", false).unwrap(),
            "ctrl-shift-e"
        );
        assert!(kb.is_overridden(KeyAction::EditFile));
        assert_eq!(kb.binding(KeyAction::EditFile, false), "ctrl-shift-e");

        // Setting back to default clears override cleanly.
        assert_eq!(
            kb.set(KeyAction::EditFile, "ctrl-e", false).unwrap(),
            "ctrl-e"
        );
        assert!(!kb.is_overridden(KeyAction::EditFile));
        assert!(!kb.has_any_overrides());
    }

    #[test]
    fn canonical_from_parts_ignores_lone_modifiers_and_normalizes_keys() {
        assert_eq!(
            canonical_from_parts(true, false, false, false, "control").unwrap(),
            None
        );
        assert_eq!(
            canonical_from_parts(false, false, true, false, "shift").unwrap(),
            None
        );
        assert_eq!(
            canonical_from_parts(true, false, true, false, "E").unwrap(),
            Some("ctrl-shift-e".to_string())
        );
        assert_eq!(
            canonical_from_parts(false, false, false, false, "Return").unwrap(),
            Some("enter".to_string())
        );
        assert!(canonical_from_parts(false, false, false, false, "escape").is_err());
    }

    #[test]
    fn config_key_roundtrip_covers_all_actions() {
        for &action in KeyAction::ALL {
            let key = action.config_key();
            assert_eq!(KeyAction::from_config_key(key), Some(action));
        }
        assert_eq!(KeyAction::from_config_key("unknown_action"), None);
    }
}
