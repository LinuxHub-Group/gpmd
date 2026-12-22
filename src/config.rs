//! Lightweight, zero-dependency configuration and TOML-style persistence.
//!
//! Stores user preferences at `~/.config/mdview/config.toml` (honoring `XDG_CONFIG_HOME`,
//! macOS `~/Library/Application Support/mdview/config.toml`, and Windows `%APPDATA%\mdview\config.toml`).

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::theme::ThemeMode;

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

/// Persistent viewer preferences.
#[derive(Debug, Clone, PartialEq)]
pub struct AppConfig {
    /// Active light or dark theme.
    pub theme_mode: ThemeMode,
    /// User-chosen prose font family; empty means system sans-serif default.
    pub body_font: String,
    /// User-chosen monospace font family; empty means system monospace default.
    pub mono_font: String,
    /// Base prose font size in logical pixels (clamped to `10.0..=28.0`).
    pub font_size: f32,
    /// Whether fenced code blocks soft-wrap (`true`) or scroll horizontally (`false`, default).
    pub code_wrap: bool,
    /// Maximum document reading column width in logical pixels (clamped to `640.0..=1280.0`).
    pub content_max_width: f32,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            theme_mode: ThemeMode::Dark,
            body_font: String::new(),
            mono_font: String::new(),
            font_size: DEFAULT_FONT_SIZE,
            code_wrap: false,
            content_max_width: DEFAULT_CONTENT_WIDTH,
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

    /// Returns the platform-appropriate configuration directory for `mdview`.
    pub fn config_dir() -> Option<PathBuf> {
        if let Ok(xdg) = env::var("XDG_CONFIG_HOME") {
            let trimmed = xdg.trim();
            if !trimmed.is_empty() {
                return Some(PathBuf::from(trimmed).join("mdview"));
            }
        }

        #[cfg(target_os = "windows")]
        {
            if let Ok(appdata) = env::var("APPDATA") {
                let trimmed = appdata.trim();
                if !trimmed.is_empty() {
                    return Some(PathBuf::from(trimmed).join("mdview"));
                }
            }
            return None;
        }

        #[cfg(target_os = "macos")]
        {
            return env::var_os("HOME")
                .filter(|h| !h.is_empty())
                .map(|home| PathBuf::from(home).join("Library/Application Support/mdview"));
        }

        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            env::var_os("HOME")
                .filter(|h| !h.is_empty())
                .map(|home| PathBuf::from(home).join(".config/mdview"))
        }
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
        let mut out = String::with_capacity(224);
        out.push_str("# mdview configuration\n");
        out.push_str("theme_mode = \"");
        out.push_str(self.theme_mode.as_str());
        out.push_str("\"\n");
        out.push_str("body_font = \"");
        push_escaped(&mut out, &self.body_font);
        out.push_str("\"\n");
        out.push_str("mono_font = \"");
        push_escaped(&mut out, &self.mono_font);
        out.push_str("\"\n");
        // Emit clean integer-like or one-decimal float representation.
        if (size.fract()).abs() < 1e-4 {
            out.push_str(&format!("font_size = {:.1}\n", size));
        } else {
            out.push_str(&format!("font_size = {size}\n"));
        }
        out.push_str(if self.code_wrap {
            "code_wrap = true\n"
        } else {
            "code_wrap = false\n"
        });
        if (content_width.fract()).abs() < 1e-4 {
            out.push_str(&format!("content_max_width = {:.1}\n", content_width));
        } else {
            out.push_str(&format!("content_max_width = {content_width}\n"));
        }
        out
    }

    /// Parses a minimal `key = value` TOML document, falling back to defaults for missing or
    /// malformed keys.
    pub fn from_toml(input: &str) -> Self {
        let mut cfg = Self::default();
        for raw_line in input.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with('[') {
                continue;
            }
            let Some((key, raw_val)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            let val = strip_inline_comment(raw_val).trim();
            match key {
                "theme_mode" => {
                    if let Some(s) = parse_toml_string(val) {
                        if let Some(mode) = ThemeMode::parse(&s) {
                            cfg.theme_mode = mode;
                        }
                    }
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
                "content_max_width" => {
                    let numeric = val.trim_matches('"').trim_matches('\'');
                    if let Ok(parsed) = numeric.parse::<f32>() {
                        cfg.content_max_width = Self::clamp_content_width(parsed);
                    }
                }
                _ => {}
            }
        }
        cfg
    }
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
    fn toml_roundtrip_preserves_fields() {
        let cfg = AppConfig {
            theme_mode: ThemeMode::Light,
            body_font: "Inter \"Display\"".to_string(),
            mono_font: "JetBrains Mono\\NF".to_string(),
            font_size: 17.5,
            code_wrap: true,
            content_max_width: 1024.0,
        };
        let serialized = cfg.to_toml();
        let parsed = AppConfig::from_toml(&serialized);
        assert_eq!(parsed, cfg);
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
        assert_eq!(parsed.theme_mode, ThemeMode::Light);
        assert_eq!(parsed.body_font, "Inter");
        assert_eq!(parsed.mono_font, "JetBrains Mono");
        assert_eq!(parsed.font_size, 16.0);
        assert!(!parsed.code_wrap);
        assert_eq!(parsed.content_max_width, DEFAULT_CONTENT_WIDTH);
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
            unknown_key = "ignored"
        "#;
        let parsed = AppConfig::from_toml(raw);
        assert_eq!(parsed.theme_mode, ThemeMode::Light);
        assert_eq!(parsed.body_font, "IBM Plex Sans");
        assert_eq!(parsed.mono_font, "");
        assert_eq!(parsed.font_size, MAX_FONT_SIZE);
        assert!(parsed.code_wrap);
        assert_eq!(parsed.content_max_width, MAX_CONTENT_WIDTH);

        let too_small = AppConfig::from_toml("font_size = 2.0\ncontent_max_width = 200.0\n");
        assert_eq!(too_small.font_size, MIN_FONT_SIZE);
        assert_eq!(too_small.content_max_width, MIN_CONTENT_WIDTH);

        let malformed_bool = AppConfig::from_toml("code_wrap = maybe\n");
        assert!(!malformed_bool.code_wrap);

        assert_eq!(AppConfig::clamp_font_size(f32::NAN), DEFAULT_FONT_SIZE);
        assert_eq!(
            AppConfig::clamp_content_width(f32::NAN),
            DEFAULT_CONTENT_WIDTH
        );
        assert_eq!(
            AppConfig::clamp_content_width(f32::INFINITY),
            DEFAULT_CONTENT_WIDTH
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

        let cfg = AppConfig {
            theme_mode: ThemeMode::Light,
            body_font: "SF Pro Text".to_string(),
            mono_font: "Fira Code".to_string(),
            font_size: 16.0,
            code_wrap: true,
            content_max_width: 960.0,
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
    }
}
