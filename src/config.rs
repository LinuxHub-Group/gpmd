//! Lightweight, zero-dependency configuration and TOML-style persistence.
//!
//! All stores (preferences, shelf and recovery) share one immutable profile
//! per process. A host selects it before creating its first window.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::keybindings::{KeyAction, Keybindings};
use crate::theme::{ThemeMode, ThemePreference};

/// Closed set of directory names, not arbitrary user-supplied paths.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StorageProfile {
    /// Original viewer and early experimental builds.
    Reader,
    Workspace,
}

static PROFILE: OnceLock<StorageProfile> = OnceLock::new();

impl StorageProfile {
    /// Select before spawning workers. Late switches must never redirect a
    /// pending save, draft discard, or recovery operation to another store.
    pub fn select(self) -> Result<(), Self> {
        PROFILE.set(self)
    }

    pub fn current() -> Self {
        *PROFILE.get_or_init(|| Self::Reader)
    }

    pub const fn directory_name(self) -> &'static str {
        match self {
            Self::Reader => "mdview",
            Self::Workspace => "mdview-workspace",
        }
    }

    pub fn under(self, root: &Path) -> PathBuf {
        root.join(self.directory_name())
    }
}

/// Default body font size in logical pixels.
pub const DEFAULT_FONT_SIZE: f32 = 15.0;
/// Minimum supported body font size in logical pixels.
pub const MIN_FONT_SIZE: f32 = 10.0;
/// Maximum supported body font size in logical pixels.
pub const MAX_FONT_SIZE: f32 = 28.0;

/// Default maximum document content column width in logical pixels.
pub const DEFAULT_CONTENT_WIDTH: f32 = 880.0;
/// Minimum supported document content column width in logical pixels.
pub const MIN_CONTENT_WIDTH: f32 = 640.0;
/// Maximum supported document content column width in logical pixels.
pub const MAX_CONTENT_WIDTH: f32 = 1280.0;

/// Default outline sidebar width in logical pixels.
pub const DEFAULT_SIDEBAR_WIDTH: f32 = 230.0;
/// Minimum supported outline sidebar width in logical pixels.
pub const MIN_SIDEBAR_WIDTH: f32 = 160.0;
/// Maximum supported outline sidebar width in logical pixels.
pub const MAX_SIDEBAR_WIDTH: f32 = 420.0;

/// Requested antialiasing for native text. The renderer may fall back to grayscale.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextAntialiasing {
    #[default]
    Auto,
    Grayscale,
    Subpixel,
}

impl TextAntialiasing {
    /// Display label for the selected preference, not the GPU's effective mode.
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Grayscale => "Grayscale",
            Self::Subpixel => "Subpixel",
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Grayscale => "grayscale",
            Self::Subpixel => "subpixel",
        }
    }
}

/// Persistent viewer preferences.
#[derive(Debug, Clone, PartialEq)]
pub struct AppConfig {
    /// Fixed light/dark palette or follow the system appearance.
    pub theme_mode: ThemePreference,
    /// Process-wide text rendering preference; Auto follows the native backend.
    pub text_antialiasing: TextAntialiasing,
    /// User-chosen prose font family; empty means system sans-serif default.
    pub body_font: String,
    /// User-chosen monospace font family; empty means system monospace default.
    pub mono_font: String,
    /// Base prose font size in logical pixels (clamped to `10.0..=28.0`).
    pub font_size: f32,
    /// Whether fenced code blocks soft-wrap (`true`) or scroll horizontally (`false`, default).
    pub code_wrap: bool,
    /// Show the line-number gutter in the Source and Split editors.
    pub source_line_numbers: bool,
    /// Maximum document reading column width in logical pixels (clamped to `640.0..=1280.0`).
    pub content_max_width: f32,
    /// External editor command template; empty string means Auto / System Text Editor.
    pub editor_command: String,
    /// Outline sidebar width in logical pixels (clamped to `160.0..=420.0`).
    pub sidebar_width: f32,
    /// Whether LaTeX math expressions are rendered when Phase 2 support is active.
    pub render_math: bool,
    /// Whether Mermaid diagrams are rendered when Phase 2 support is active.
    pub render_mermaid: bool,
    /// Whether to reopen the previous session at startup.
    pub restore_session: bool,
    /// Whether the Files sidebar shows non-Markdown and hidden (dot-prefixed) entries.
    pub show_all_files: bool,
    /// User-customized keyboard shortcut overrides persisted under `[keybindings]`.
    pub keybindings: Keybindings,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            theme_mode: ThemePreference::Fixed(ThemeMode::Dark),
            text_antialiasing: TextAntialiasing::Auto,
            body_font: String::new(),
            mono_font: String::new(),
            font_size: DEFAULT_FONT_SIZE,
            code_wrap: false,
            source_line_numbers: true,
            content_max_width: DEFAULT_CONTENT_WIDTH,
            editor_command: String::new(),
            sidebar_width: DEFAULT_SIDEBAR_WIDTH,
            render_math: true,
            render_mermaid: true,
            restore_session: true,
            show_all_files: true,
            keybindings: Keybindings::default(),
        }
    }
}

impl AppConfig {
    /// Clamps a font size into `[MIN_FONT_SIZE, MAX_FONT_SIZE]`, falling back to
    /// [`DEFAULT_FONT_SIZE`] if `size` is NaN or infinite.
    #[inline]
    pub fn clamp_font_size(size: f32) -> f32 {
        if size.is_finite() {
            size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE)
        } else {
            DEFAULT_FONT_SIZE
        }
    }

    /// Clamps a content column max width into `[MIN_CONTENT_WIDTH, MAX_CONTENT_WIDTH]`,
    /// falling back to [`DEFAULT_CONTENT_WIDTH`] if `width` is NaN or infinite.
    #[inline]
    pub fn clamp_content_width(width: f32) -> f32 {
        if width.is_finite() {
            width.clamp(MIN_CONTENT_WIDTH, MAX_CONTENT_WIDTH)
        } else {
            DEFAULT_CONTENT_WIDTH
        }
    }

    /// Clamps an outline sidebar width into `[MIN_SIDEBAR_WIDTH, MAX_SIDEBAR_WIDTH]`,
    /// falling back to [`DEFAULT_SIDEBAR_WIDTH`] if `width` is NaN or infinite.
    #[inline]
    pub fn clamp_sidebar_width(width: f32) -> f32 {
        if width.is_finite() {
            width.clamp(MIN_SIDEBAR_WIDTH, MAX_SIDEBAR_WIDTH)
        } else {
            DEFAULT_SIDEBAR_WIDTH
        }
    }

    /// Updates `font_size`, clamping it into the valid range.
    #[inline]
    pub fn set_font_size(&mut self, size: f32) {
        self.font_size = Self::clamp_font_size(size);
    }

    /// Updates `content_max_width`, clamping it into the valid range.
    #[inline]
    pub fn set_content_max_width(&mut self, width: f32) {
        self.content_max_width = Self::clamp_content_width(width);
    }

    /// Updates `sidebar_width`, clamping it into the valid range.
    #[inline]
    pub fn set_sidebar_width(&mut self, width: f32) {
        self.sidebar_width = Self::clamp_sidebar_width(width);
    }

    /// Increases `font_size` by 1px (clamped to [`MAX_FONT_SIZE`]).
    #[inline]
    pub fn zoom_in(&mut self) {
        self.set_font_size(self.font_size + 1.0);
    }

    /// Decreases `font_size` by 1px (clamped to [`MIN_FONT_SIZE`]).
    #[inline]
    pub fn zoom_out(&mut self) {
        self.set_font_size(self.font_size - 1.0);
    }

    /// Resets `font_size` back to [`DEFAULT_FONT_SIZE`].
    #[inline]
    pub fn reset_zoom(&mut self) {
        self.font_size = DEFAULT_FONT_SIZE;
    }

    /// Do not fall back to another edition when this profile is empty.
    pub fn config_dir() -> Option<PathBuf> {
        let root = env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute())
            .or_else(|| {
                #[cfg(windows)]
                let dir = PathBuf::from(env::var_os("APPDATA")?);
                #[cfg(target_os = "macos")]
                let dir = PathBuf::from(env::var_os("HOME")?).join("Library/Application Support");
                #[cfg(not(any(windows, target_os = "macos")))]
                let dir = PathBuf::from(env::var_os("HOME")?).join(".config");
                dir.is_absolute().then_some(dir)
            })?;
        Some(StorageProfile::current().under(&root))
    }

    /// Returns the default path to `config.toml`.
    pub fn config_path() -> Option<PathBuf> {
        Self::config_dir().map(|dir| dir.join("config.toml"))
    }

    /// Loads config from the default path, returning defaults if missing or unreadable.
    pub fn load() -> Self {
        Self::config_path()
            .and_then(|path| Self::load_from(&path).ok())
            .unwrap_or_default()
    }

    /// Loads config from a specific file path.
    pub fn load_from(path: &Path) -> io::Result<Self> {
        let content = fs::read_to_string(path)?;
        Ok(Self::from_toml(&content))
    }

    /// Persists config to the default path, creating parent directories if needed.
    pub fn save(&self) -> io::Result<()> {
        let path = Self::config_path().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "could not determine config directory",
            )
        })?;
        self.save_to(&path)
    }

    /// Persists config to `path` via an atomic write-and-rename in the same directory.
    pub fn save_to(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let body = self.to_toml();
        let tmp_name = format!(
            ".{}.tmp",
            path.file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("config.toml")
        );
        let tmp_path = path.with_file_name(tmp_name);
        fs::write(&tmp_path, body)?;
        fs::rename(&tmp_path, path)?;
        Ok(())
    }

    /// Serializes the config into a minimal human-readable TOML document.
    pub fn to_toml(&self) -> String {
        let size = Self::clamp_font_size(self.font_size);
        let content_width = Self::clamp_content_width(self.content_max_width);
        let sidebar_width = Self::clamp_sidebar_width(self.sidebar_width);
        let mut out = String::with_capacity(384);
        out.push_str("# mdview configuration\n");
        out.push_str("theme_mode = \"");
        out.push_str(self.theme_mode.as_str());
        out.push_str("\"\n");
        out.push_str("text_antialiasing = \"");
        out.push_str(self.text_antialiasing.as_str());
        out.push_str("\"\n");
        out.push_str("body_font = \"");
        push_escaped(&mut out, &self.body_font);
        out.push_str("\"\n");
        out.push_str("mono_font = \"");
        push_escaped(&mut out, &self.mono_font);
        out.push_str("\"\n");
        push_float_key(&mut out, "font_size", size);
        push_bool_key(&mut out, "code_wrap", self.code_wrap);
        push_bool_key(&mut out, "source_line_numbers", self.source_line_numbers);
        push_float_key(&mut out, "content_max_width", content_width);
        out.push_str("editor_command = \"");
        push_escaped(&mut out, &self.editor_command);
        out.push_str("\"\n");
        push_float_key(&mut out, "sidebar_width", sidebar_width);
        push_bool_key(&mut out, "render_math", self.render_math);
        push_bool_key(&mut out, "render_mermaid", self.render_mermaid);
        push_bool_key(&mut out, "restore_session", self.restore_session);
        push_bool_key(&mut out, "sidebar_show_all_files", self.show_all_files);

        if !self.keybindings.overrides().is_empty() {
            out.push_str("\n[keybindings]\n");
            for (&action, keystroke) in self.keybindings.overrides() {
                out.push_str(action.config_key());
                out.push_str(" = \"");
                push_escaped(&mut out, keystroke);
                out.push_str("\"\n");
            }
        }
        out
    }

    /// Parses a minimal `key = value` TOML document (including `[keybindings]`), falling back
    /// to defaults for missing or malformed keys.
    pub fn from_toml(input: &str) -> Self {
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum Section {
            Root,
            Keybindings,
            Other,
        }

        let mut cfg = Self::default();
        let mut section = Section::Root;
        let is_macos = cfg!(target_os = "macos");

        for raw_line in input.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if line.starts_with('[') {
                let header = strip_inline_comment(line).trim();
                if header.eq_ignore_ascii_case("[keybindings]") {
                    section = Section::Keybindings;
                } else {
                    section = Section::Other;
                }
                continue;
            }
            let Some((key, raw_val)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            let val = strip_inline_comment(raw_val).trim();

            match section {
                Section::Root => match key {
                    "theme_mode" => {
                        if let Some(s) = parse_toml_string(val) {
                            if let Some(mode) = ThemePreference::parse(&s) {
                                cfg.theme_mode = mode;
                            }
                        }
                    }
                    "text_antialiasing" => {
                        cfg.text_antialiasing = match parse_toml_string(val).as_deref() {
                            Some("grayscale") => TextAntialiasing::Grayscale,
                            Some("subpixel") => TextAntialiasing::Subpixel,
                            _ => TextAntialiasing::Auto,
                        };
                    }
                    "body_font" => {
                        if let Some(s) = parse_toml_string(val) {
                            cfg.body_font = s;
                        }
                    }
                    "mono_font" => {
                        if let Some(s) = parse_toml_string(val) {
                            cfg.mono_font = s;
                        }
                    }
                    "font_size" => {
                        let numeric = val.trim_matches('"').trim_matches('\'');
                        if let Ok(parsed) = numeric.parse::<f32>() {
                            cfg.font_size = Self::clamp_font_size(parsed);
                        }
                    }
                    "code_wrap" => {
                        if let Some(parsed) = parse_toml_bool(val) {
                            cfg.code_wrap = parsed;
                        }
                    }
                    "source_line_numbers" => {
                        if let Some(parsed) = parse_toml_bool(val) {
                            cfg.source_line_numbers = parsed;
                        }
                    }
                    "content_max_width" => {
                        let numeric = val.trim_matches('"').trim_matches('\'');
                        if let Ok(parsed) = numeric.parse::<f32>() {
                            cfg.content_max_width = Self::clamp_content_width(parsed);
                        }
                    }
                    "editor_command" => {
                        if let Some(s) = parse_toml_string(val) {
                            cfg.editor_command = s;
                        }
                    }
                    "sidebar_width" => {
                        let numeric = val.trim_matches('"').trim_matches('\'');
                        if let Ok(parsed) = numeric.parse::<f32>() {
                            cfg.sidebar_width = Self::clamp_sidebar_width(parsed);
                        }
                    }
                    "render_math" => {
                        if let Some(parsed) = parse_toml_bool(val) {
                            cfg.render_math = parsed;
                        }
                    }
                    "render_mermaid" => {
                        if let Some(parsed) = parse_toml_bool(val) {
                            cfg.render_mermaid = parsed;
                        }
                    }
                    "restore_session" => {
                        if let Some(parsed) = parse_toml_bool(val) {
                            cfg.restore_session = parsed;
                        }
                    }
                    // Older builds wrote show_all_files = false even without a user choice.
                    // Ignore that key; the next normal save records the new preference.
                    "sidebar_show_all_files" => {
                        if let Some(parsed) = parse_toml_bool(val) {
                            cfg.show_all_files = parsed;
                        }
                    }
                    _ => {}
                },
                Section::Keybindings => {
                    if let (Some(action), Some(raw_keystroke)) =
                        (KeyAction::from_config_key(key), parse_toml_string(val))
                    {
                        cfg.keybindings
                            .insert_from_config(action, &raw_keystroke, is_macos);
                    }
                }
                Section::Other => {}
            }
        }
        cfg
    }
}

fn push_float_key(out: &mut String, key: &str, value: f32) {
    if (value.fract()).abs() < 1e-4 {
        out.push_str(&format!("{key} = {value:.1}\n"));
    } else {
        out.push_str(&format!("{key} = {value}\n"));
    }
}

fn push_bool_key(out: &mut String, key: &str, value: bool) {
    out.push_str(key);
    out.push_str(if value { " = true\n" } else { " = false\n" });
}

fn push_escaped(out: &mut String, value: &str) {
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
}

fn strip_inline_comment(value: &str) -> &str {
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;
    for (idx, ch) in value.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_double => escaped = true,
            '"' if !in_single => in_double = !in_double,
            '\'' if !in_double => in_single = !in_single,
            '#' if !in_double && !in_single => return &value[..idx],
            _ => {}
        }
    }
    value
}

fn parse_toml_bool(raw: &str) -> Option<bool> {
    match raw
        .trim_matches('"')
        .trim_matches('\'')
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn parse_toml_string(raw: &str) -> Option<String> {
    if raw.len() >= 2 && raw.starts_with('"') && raw.ends_with('"') {
        let inner = &raw[1..raw.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                match chars.next()? {
                    '\\' => out.push('\\'),
                    '"' => out.push('"'),
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    other => out.push(other),
                }
            } else {
                out.push(ch);
            }
        }
        Some(out)
    } else if raw.len() >= 2 && raw.starts_with('\'') && raw.ends_with('\'') {
        Some(raw[1..raw.len() - 1].to_string())
    } else if !raw.is_empty() {
        Some(raw.to_string())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_use_distinct_sibling_stores_without_migration() {
        let tmp = tempfile::tempdir().unwrap();
        let reader = StorageProfile::Reader.under(tmp.path());
        let workspace = StorageProfile::Workspace.under(tmp.path());
        assert_eq!(reader, tmp.path().join("mdview"));
        assert_eq!(workspace, tmp.path().join("mdview-workspace"));
        fs::create_dir(&reader).unwrap();
        fs::write(reader.join("config.toml"), "reader").unwrap();
        fs::write(reader.join("shelf-v1.json"), "pinned").unwrap();
        fs::create_dir(reader.join("recovery-v1")).unwrap();
        AppConfig::default()
            .save_to(&workspace.join("config.toml"))
            .unwrap();
        assert_eq!(
            fs::read_to_string(reader.join("config.toml")).unwrap(),
            "reader"
        );
        assert!(!workspace.join("shelf-v1.json").exists());
        assert!(!workspace.join("recovery-v1").exists());
    }

    #[test]
    fn toml_roundtrip_preserves_fields() {
        let mut keybindings = Keybindings::default();
        keybindings
            .set(KeyAction::EditFile, "ctrl-shift-e", cfg!(target_os = "macos"))
            .unwrap();
        keybindings
            .set(
                KeyAction::ToggleCodeWrap,
                "ctrl-alt-w",
                cfg!(target_os = "macos"),
            )
            .unwrap();

        let cfg = AppConfig {
            theme_mode: ThemePreference::Fixed(ThemeMode::Light),
            text_antialiasing: TextAntialiasing::Grayscale,
            body_font: "Inter \"Display\"".to_string(),
            mono_font: "JetBrains Mono\\NF".to_string(),
            font_size: 17.5,
            code_wrap: true,
            source_line_numbers: false,
            content_max_width: 1024.0,
            editor_command: r#"code --reuse-window "{file}""#.to_string(),
            sidebar_width: 280.0,
            render_math: false,
            render_mermaid: false,
            restore_session: false,
            show_all_files: true,
            keybindings,
        };
        let serialized = cfg.to_toml();
        assert!(serialized.contains("source_line_numbers = false\n"));
        assert!(serialized.contains("restore_session = false\n"));
        assert!(serialized.contains("[keybindings]"));
        let parsed = AppConfig::from_toml(&serialized);
        assert_eq!(parsed, cfg);
    }

    #[test]
    fn source_line_numbers_default_to_visible_for_missing_or_invalid_keys() {
        for input in [
            "",
            "source_line_numbers = invalid",
            "source_line_numbers = 0",
        ] {
            let cfg = AppConfig::from_toml(&format!("{input}\ncode_wrap = true"));
            assert!(cfg.source_line_numbers);
            assert!(cfg.code_wrap);
            assert!(cfg.to_toml().contains("source_line_numbers = true\n"));
        }
    }

    #[test]
    fn startup_and_file_preferences_default_to_enabled() {
        for input in [
            "",
            "restore_session = invalid\nsidebar_show_all_files = invalid",
            "show_all_files = true",
        ] {
            let cfg = AppConfig::from_toml(input);
            assert!(cfg.restore_session);
            assert!(cfg.show_all_files);
        }
    }

    #[test]
    fn legacy_file_filter_migrates_once_without_resetting_other_preferences() {
        let legacy = r#"
            font_size = 17
            show_all_files = false
            code_wrap = true
            [keybindings]
            edit_file = "alt-e"
        "#;
        let mut cfg = AppConfig::from_toml(legacy);
        assert!(cfg.show_all_files);
        assert_eq!(cfg.font_size, 17.0);
        assert!(cfg.code_wrap);
        assert_eq!(cfg.keybindings.active(KeyAction::EditFile), "alt-e");

        let migrated = cfg.to_toml();
        assert!(migrated.contains("sidebar_show_all_files = true\n"));
        assert!(!migrated.contains("\nshow_all_files ="));
        assert_eq!(AppConfig::from_toml(&migrated), cfg);

        cfg.show_all_files = false;
        let saved = cfg.to_toml();
        assert!(saved.contains("sidebar_show_all_files = false\n"));
        assert_eq!(AppConfig::from_toml(&saved), cfg);
        let mixed = "sidebar_show_all_files = false\nshow_all_files = true";
        assert!(!AppConfig::from_toml(mixed).show_all_files);
    }

    #[test]
    fn text_antialiasing_round_trips_the_preference_not_the_fallback() {
        use TextAntialiasing::*;
        for (name, mode) in [
            ("auto", Auto),
            ("grayscale", Grayscale),
            ("subpixel", Subpixel),
        ] {
            let setting = format!("text_antialiasing = \"{name}\"");
            let cfg = AppConfig::from_toml(&format!("{setting} # requested mode"));
            assert_eq!(cfg.text_antialiasing, mode);
            assert!(cfg.to_toml().contains(&setting));
        }
        for invalid in [
            "",
            "text_antialiasing = true",
            "text_antialiasing = \"invalid\"",
        ] {
            assert_eq!(AppConfig::from_toml(invalid).text_antialiasing, Auto);
        }
    }

    #[test]
    fn theme_preferences_roundtrip_without_saving_resolved_appearance() {
        for (name, preference) in [
            ("light", ThemePreference::Fixed(ThemeMode::Light)),
            ("dark", ThemePreference::Fixed(ThemeMode::Dark)),
            ("system", ThemePreference::System),
        ] {
            let cfg = AppConfig::from_toml(&format!("theme_mode = \"{}\"", name.to_uppercase()));
            assert_eq!(cfg.theme_mode, preference);
            let saved = cfg.to_toml();
            assert!(saved.contains(&format!("theme_mode = \"{name}\"\n")));
            assert_eq!(AppConfig::from_toml(&saved), cfg);
        }
    }

    #[test]
    fn missing_or_invalid_theme_keeps_dark_default() {
        for input in [
            "",
            "font_size = 16",
            "theme_mode = \"sepia\"",
            "theme_mode = ",
        ] {
            assert_eq!(
                AppConfig::from_toml(input).theme_mode,
                ThemePreference::Fixed(ThemeMode::Dark)
            );
        }
    }

    #[test]
    fn from_toml_v01_backwards_compatibility() {
        let v01 = r#"
            # mdview v0.1.0 configuration
            theme_mode = "light"
            body_font = "Inter"
            mono_font = "JetBrains Mono"
            font_size = 16.0
        "#;
        let parsed = AppConfig::from_toml(v01);
        assert_eq!(parsed.theme_mode, ThemePreference::Fixed(ThemeMode::Light));
        assert_eq!(parsed.body_font, "Inter");
        assert_eq!(parsed.mono_font, "JetBrains Mono");
        assert_eq!(parsed.font_size, 16.0);
        assert!(!parsed.code_wrap);
        assert_eq!(parsed.content_max_width, DEFAULT_CONTENT_WIDTH);
        assert_eq!(parsed.editor_command, "");
        assert_eq!(parsed.sidebar_width, DEFAULT_SIDEBAR_WIDTH);
        assert!(parsed.render_math);
        assert!(parsed.render_mermaid);
        assert!(!parsed.keybindings.has_any_overrides());
    }

    #[test]
    fn from_toml_clamps_and_handles_comments_and_unknowns() {
        let raw = r#"
            # User overrides
            theme_mode = "light" # inline comment
            body_font = 'IBM Plex Sans'
            mono_font = ""
            font_size = 99.0
            code_wrap = true # soft wrap enabled
            content_max_width = 9999.0 # clamped to max
            editor_command = "zed {file}" # custom editor
            sidebar_width = 999.0 # clamped to max
            render_math = false
            render_mermaid = true
            unknown_key = "ignored"

            [keybindings]
            edit_file = "alt-e" # override edit
            invalid_action = "ctrl-x"
            open_file = "not-a-valid-keystroke-!!!"

            [future_section]
            theme_mode = "dark"
        "#;
        let parsed = AppConfig::from_toml(raw);
        assert_eq!(parsed.theme_mode, ThemePreference::Fixed(ThemeMode::Light));
        assert_eq!(parsed.body_font, "IBM Plex Sans");
        assert_eq!(parsed.mono_font, "");
        assert_eq!(parsed.font_size, MAX_FONT_SIZE);
        assert!(parsed.code_wrap);
        assert_eq!(parsed.content_max_width, MAX_CONTENT_WIDTH);
        assert_eq!(parsed.editor_command, "zed {file}");
        assert_eq!(parsed.sidebar_width, MAX_SIDEBAR_WIDTH);
        assert!(!parsed.render_math);
        assert!(parsed.render_mermaid);
        assert_eq!(parsed.keybindings.active(KeyAction::EditFile), "alt-e");
        assert!(!parsed.keybindings.is_overridden(KeyAction::OpenFile));

        let too_small = AppConfig::from_toml(
            "font_size = 2.0\ncontent_max_width = 200.0\nsidebar_width = 40.0\n",
        );
        assert_eq!(too_small.font_size, MIN_FONT_SIZE);
        assert_eq!(too_small.content_max_width, MIN_CONTENT_WIDTH);
        assert_eq!(too_small.sidebar_width, MIN_SIDEBAR_WIDTH);

        let malformed_bool = AppConfig::from_toml("code_wrap = maybe\nrender_math = nope\n");
        assert!(!malformed_bool.code_wrap);
        assert!(malformed_bool.render_math);

        assert_eq!(AppConfig::clamp_font_size(f32::NAN), DEFAULT_FONT_SIZE);
        assert_eq!(
            AppConfig::clamp_content_width(f32::NAN),
            DEFAULT_CONTENT_WIDTH
        );
        assert_eq!(
            AppConfig::clamp_content_width(f32::INFINITY),
            DEFAULT_CONTENT_WIDTH
        );
        assert_eq!(
            AppConfig::clamp_sidebar_width(f32::NAN),
            DEFAULT_SIDEBAR_WIDTH
        );
        assert_eq!(
            AppConfig::clamp_sidebar_width(f32::INFINITY),
            DEFAULT_SIDEBAR_WIDTH
        );
    }

    #[test]
    fn save_to_and_load_from_roundtrip() {
        let unique = format!(
            "mdview_config_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        let dir = env::temp_dir().join(unique);
        let path = dir.join("nested").join("config.toml");

        let mut keybindings = Keybindings::default();
        keybindings
            .set(KeyAction::ReloadFile, "f5", cfg!(target_os = "macos"))
            .unwrap();

        let cfg = AppConfig {
            theme_mode: ThemePreference::System,
            text_antialiasing: TextAntialiasing::Subpixel,
            body_font: "SF Pro Text".to_string(),
            mono_font: "Fira Code".to_string(),
            font_size: 16.0,
            code_wrap: true,
            source_line_numbers: false,
            content_max_width: 960.0,
            editor_command: "subl".to_string(),
            sidebar_width: 310.0,
            render_math: true,
            render_mermaid: false,
            restore_session: true,
            show_all_files: false,
            keybindings,
        };
        cfg.save_to(&path).expect("save_to should succeed");
        let loaded = AppConfig::load_from(&path).expect("load_from should succeed");
        assert_eq!(loaded, cfg);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn zoom_and_width_helpers_clamp() {
        let mut cfg = AppConfig::default();
        assert_eq!(cfg.font_size, DEFAULT_FONT_SIZE);
        assert_eq!(cfg.content_max_width, DEFAULT_CONTENT_WIDTH);
        assert_eq!(cfg.sidebar_width, DEFAULT_SIDEBAR_WIDTH);
        assert!(!cfg.code_wrap);

        cfg.zoom_in();
        assert_eq!(cfg.font_size, 16.0);
        cfg.zoom_out();
        assert_eq!(cfg.font_size, 15.0);
        cfg.set_font_size(MAX_FONT_SIZE);
        cfg.zoom_in();
        assert_eq!(cfg.font_size, MAX_FONT_SIZE);
        cfg.reset_zoom();
        assert_eq!(cfg.font_size, DEFAULT_FONT_SIZE);

        cfg.set_content_max_width(400.0);
        assert_eq!(cfg.content_max_width, MIN_CONTENT_WIDTH);
        cfg.set_content_max_width(2000.0);
        assert_eq!(cfg.content_max_width, MAX_CONTENT_WIDTH);
        cfg.set_content_max_width(920.0);
        assert_eq!(cfg.content_max_width, 920.0);

        cfg.set_sidebar_width(50.0);
        assert_eq!(cfg.sidebar_width, MIN_SIDEBAR_WIDTH);
        cfg.set_sidebar_width(800.0);
        assert_eq!(cfg.sidebar_width, MAX_SIDEBAR_WIDTH);
        cfg.set_sidebar_width(275.0);
        assert_eq!(cfg.sidebar_width, 275.0);
    }
}
