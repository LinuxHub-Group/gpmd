//! Pure RGB color palettes for GitHub README Light/Dark themes and Zed-like app chrome.
//!
//! Intentionally free of any UI framework dependency (`gpui`, etc.): [`Rgb::hex`] returns
//! `0xRRGGBB` (directly compatible with `gpui::rgb`), and [`Rgb::with_alpha`] returns
//! `0xRRGGBBAA` (directly compatible with `gpui::rgba`).

use crate::highlight::TokenKind;

/// 24-bit sRGB color stored as packed `0x00RRGGBB`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rgb(pub u32);

impl Rgb {
    /// Creates an [`Rgb`] color from a `0xRRGGBB` hex integer (upper 8 bits are masked off).
    #[inline]
    pub const fn new(hex: u32) -> Self {
        Self(hex & 0x00FF_FFFF)
    }

    /// Creates an [`Rgb`] color from 8-bit red, green, and blue channels.
    #[inline]
    pub const fn from_rgb(r: u8, g: u8, b: u8) -> Self {
        Self(((r as u32) << 16) | ((g as u32) << 8) | (b as u32))
    }

    /// Returns the packed `0xRRGGBB` value.
    #[inline]
    pub const fn hex(self) -> u32 {
        self.0
    }

    /// Returns packed `0xRRGGBBAA` with the given 8-bit alpha channel.
    #[inline]
    pub const fn with_alpha(self, alpha: u8) -> u32 {
        (self.0 << 8) | (alpha as u32)
    }

    /// Red channel (`0..=255`).
    #[inline]
    pub const fn r(self) -> u8 {
        ((self.0 >> 16) & 0xFF) as u8
    }

    /// Green channel (`0..=255`).
    #[inline]
    pub const fn g(self) -> u8 {
        ((self.0 >> 8) & 0xFF) as u8
    }

    /// Blue channel (`0..=255`).
    #[inline]
    pub const fn b(self) -> u8 {
        (self.0 & 0xFF) as u8
    }
}

/// Resolved appearance used by palettes and rendering caches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ThemeMode {
    Light,
    #[default]
    Dark,
}

impl ThemeMode {
    /// Returns the opposite theme mode.
    #[inline]
    pub const fn toggle(self) -> Self {
        match self {
            Self::Light => Self::Dark,
            Self::Dark => Self::Light,
        }
    }

    /// Returns `"light"` or `"dark"`.
    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    /// Parses `"light"` or `"dark"` case-insensitively.
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "light" => Some(Self::Light),
            "dark" => Some(Self::Dark),
            _ => None,
        }
    }
}

/// Saved preference. Only a resolved [`ThemeMode`] reaches the renderer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemePreference {
    Fixed(ThemeMode),
    System,
}

impl ThemePreference {
    pub const fn resolve(self, system: ThemeMode) -> ThemeMode {
        match self {
            Self::Fixed(mode) => mode,
            Self::System => system,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fixed(mode) => mode.as_str(),
            Self::System => "system",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        if value.trim().eq_ignore_ascii_case("system") {
            Some(Self::System)
        } else {
            ThemeMode::parse(value).map(Self::Fixed)
        }
    }
}

/// Zed-inspired minimal application chrome colors (titlebar, toolbars, popovers, borders).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChromePalette {
    pub window_bg: Rgb,
    pub titlebar_bg: Rgb,
    pub panel_bg: Rgb,
    pub menu_bg: Rgb,
    pub border: Rgb,
    pub border_subtle: Rgb,
    pub text: Rgb,
    pub text_muted: Rgb,
    pub accent: Rgb,
    pub hover_bg: Rgb,
    pub active_bg: Rgb,
    pub selection_bg: Rgb,
    pub scrollbar_thumb: Rgb,
    pub scrollbar_thumb_hover: Rgb,
    pub scrollbar_track: Rgb,
    pub close_hover_bg: Rgb,
    pub close_hover_fg: Rgb,
}

/// GitHub README document rendering colors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MarkdownPalette {
    pub canvas_bg: Rgb,
    pub text: Rgb,
    pub text_muted: Rgb,
    pub heading_border: Rgb,
    pub link: Rgb,
    pub inline_code_bg: Rgb,
    pub inline_code_text: Rgb,
    pub code_block_bg: Rgb,
    pub code_block_border: Rgb,
    pub code_lang_text: Rgb,
    pub blockquote_border: Rgb,
    pub blockquote_text: Rgb,
    pub hr_color: Rgb,
    pub table_border: Rgb,
    pub table_header_bg: Rgb,
    pub table_row_alt_bg: Rgb,
    pub checkbox_checked: Rgb,
    pub checkbox_unchecked: Rgb,
    pub image_placeholder_bg: Rgb,
}

/// GitHub prettylights syntax highlighting palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyntaxPalette {
    pub plain: Rgb,
    pub keyword: Rgb,
    pub string: Rgb,
    pub comment: Rgb,
    pub number: Rgb,
    pub r#type: Rgb,
    pub function: Rgb,
    pub attribute: Rgb,
    pub operator: Rgb,
    pub punctuation: Rgb,
}

impl SyntaxPalette {
    /// Maps a semantic [`TokenKind`] to its palette color.
    #[inline]
    pub const fn color_for(&self, kind: TokenKind) -> Rgb {
        match kind {
            TokenKind::Plain => self.plain,
            TokenKind::Keyword => self.keyword,
            TokenKind::String => self.string,
            TokenKind::Comment => self.comment,
            TokenKind::Number => self.number,
            TokenKind::Type => self.r#type,
            TokenKind::Function => self.function,
            TokenKind::Attribute => self.attribute,
            TokenKind::Operator => self.operator,
            TokenKind::Punctuation => self.punctuation,
        }
    }
}

/// Complete theme bundle combining app chrome, Markdown styles, and syntax colors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    pub mode: ThemeMode,
    pub chrome: ChromePalette,
    pub markdown: MarkdownPalette,
    pub syntax: SyntaxPalette,
}

impl Theme {
    /// Returns the static theme corresponding to `mode`.
    #[inline]
    pub const fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Light => Self::light(),
            ThemeMode::Dark => Self::dark(),
        }
    }

    /// GitHub README Light + crisp Zed-like light chrome.
    #[inline]
    pub const fn light() -> Self {
        Self {
            mode: ThemeMode::Light,
            chrome: ChromePalette {
                window_bg: Rgb::new(0xFFFFFF),
                titlebar_bg: Rgb::new(0xF6F8FA),
                panel_bg: Rgb::new(0xFFFFFF),
                menu_bg: Rgb::new(0xFFFFFF),
                border: Rgb::new(0xD0D7DE),
                border_subtle: Rgb::new(0xD8DEE4),
                text: Rgb::new(0x1F2328),
                text_muted: Rgb::new(0x656D76),
                accent: Rgb::new(0x0969DA),
                hover_bg: Rgb::new(0xEAEEF2),
                active_bg: Rgb::new(0xDDE4EC),
                selection_bg: Rgb::new(0xB6E3FF),
                scrollbar_thumb: Rgb::new(0xCFD7DF),
                scrollbar_thumb_hover: Rgb::new(0x8C959F),
                scrollbar_track: Rgb::new(0xF6F8FA),
                close_hover_bg: Rgb::new(0xC42B1C),
                close_hover_fg: Rgb::new(0xFFFFFF),
            },
            markdown: MarkdownPalette {
                canvas_bg: Rgb::new(0xFFFFFF),
                text: Rgb::new(0x1F2328),
                text_muted: Rgb::new(0x656D76),
                heading_border: Rgb::new(0xD8DEE4),
                link: Rgb::new(0x0969DA),
                inline_code_bg: Rgb::new(0xEFF1F3),
                inline_code_text: Rgb::new(0x1F2328),
                code_block_bg: Rgb::new(0xF6F8FA),
                code_block_border: Rgb::new(0xD0D7DE),
                code_lang_text: Rgb::new(0x656D76),
                blockquote_border: Rgb::new(0xD0D7DE),
                blockquote_text: Rgb::new(0x656D76),
                hr_color: Rgb::new(0xD8DEE4),
                table_border: Rgb::new(0xD0D7DE),
                table_header_bg: Rgb::new(0xF6F8FA),
                table_row_alt_bg: Rgb::new(0xF6F8FA),
                checkbox_checked: Rgb::new(0x0969DA),
                checkbox_unchecked: Rgb::new(0x8C959F),
                image_placeholder_bg: Rgb::new(0xF6F8FA),
            },
            syntax: SyntaxPalette {
                plain: Rgb::new(0x1F2328),
                keyword: Rgb::new(0xCF222E),
                string: Rgb::new(0x0A3069),
                comment: Rgb::new(0x6E7781),
                number: Rgb::new(0x0550AE),
                r#type: Rgb::new(0x953800),
                function: Rgb::new(0x8250DF),
                attribute: Rgb::new(0x0550AE),
                operator: Rgb::new(0xCF222E),
                punctuation: Rgb::new(0x57606A),
            },
        }
    }

    /// GitHub README Dark + crisp Zed-like dark chrome.
    #[inline]
    pub const fn dark() -> Self {
        Self {
            mode: ThemeMode::Dark,
            chrome: ChromePalette {
                window_bg: Rgb::new(0x0D1117),
                titlebar_bg: Rgb::new(0x161B22),
                panel_bg: Rgb::new(0x161B22),
                menu_bg: Rgb::new(0x1C2128),
                border: Rgb::new(0x30363D),
                border_subtle: Rgb::new(0x21262D),
                text: Rgb::new(0xE6EDF3),
                text_muted: Rgb::new(0x8B949E),
                accent: Rgb::new(0x2F81F7),
                hover_bg: Rgb::new(0x21262D),
                active_bg: Rgb::new(0x30363D),
                selection_bg: Rgb::new(0x264F78),
                scrollbar_thumb: Rgb::new(0x30363D),
                scrollbar_thumb_hover: Rgb::new(0x484F58),
                scrollbar_track: Rgb::new(0x0D1117),
                close_hover_bg: Rgb::new(0xC42B1C),
                close_hover_fg: Rgb::new(0xFFFFFF),
            },
            markdown: MarkdownPalette {
                canvas_bg: Rgb::new(0x0D1117),
                text: Rgb::new(0xE6EDF3),
                text_muted: Rgb::new(0x8B949E),
                heading_border: Rgb::new(0x21262D),
                link: Rgb::new(0x58A6FF),
                inline_code_bg: Rgb::new(0x1F242C),
                inline_code_text: Rgb::new(0xE6EDF3),
                code_block_bg: Rgb::new(0x161B22),
                code_block_border: Rgb::new(0x30363D),
                code_lang_text: Rgb::new(0x8B949E),
                blockquote_border: Rgb::new(0x3B434B),
                blockquote_text: Rgb::new(0x8B949E),
                hr_color: Rgb::new(0x30363D),
                table_border: Rgb::new(0x30363D),
                table_header_bg: Rgb::new(0x161B22),
                table_row_alt_bg: Rgb::new(0x161B22),
                checkbox_checked: Rgb::new(0x2F81F7),
                checkbox_unchecked: Rgb::new(0x6E7681),
                image_placeholder_bg: Rgb::new(0x161B22),
            },
            syntax: SyntaxPalette {
                plain: Rgb::new(0xE6EDF3),
                keyword: Rgb::new(0xFF7B72),
                string: Rgb::new(0xA5D6FF),
                comment: Rgb::new(0x8B949E),
                number: Rgb::new(0x79C0FF),
                r#type: Rgb::new(0xFFA657),
                function: Rgb::new(0xD2A8FF),
                attribute: Rgb::new(0x79C0FF),
                operator: Rgb::new(0xFF7B72),
                punctuation: Rgb::new(0x8B949E),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb_channels_and_alpha() {
        let c = Rgb::from_rgb(0x0D, 0x11, 0x17);
        assert_eq!(c.hex(), 0x0D1117);
        assert_eq!((c.r(), c.g(), c.b()), (0x0D, 0x11, 0x17));
        assert_eq!(c.with_alpha(0x80), 0x0D111780);
        assert_eq!(Rgb::new(0xFF123456).hex(), 0x123456);
    }

    #[test]
    fn theme_mode_roundtrip_and_toggle() {
        assert_eq!(ThemeMode::Light.toggle(), ThemeMode::Dark);
        assert_eq!(ThemeMode::Dark.toggle(), ThemeMode::Light);
        assert_eq!(ThemeMode::parse("LIGHT"), Some(ThemeMode::Light));
        assert_eq!(ThemeMode::parse(" dark "), Some(ThemeMode::Dark));
        assert_eq!(ThemeMode::parse("sepia"), None);
    }

    #[test]
    fn only_system_preference_tracks_appearance_changes() {
        for system in [ThemeMode::Light, ThemeMode::Dark] {
            assert_eq!(ThemePreference::System.resolve(system), system);
            for mode in [ThemeMode::Light, ThemeMode::Dark] {
                assert_eq!(ThemePreference::Fixed(mode).resolve(system), mode);
            }
        }
    }

    #[test]
    fn palettes_cover_all_token_kinds_and_chrome_tokens() {
        let light = Theme::for_mode(ThemeMode::Light);
        let dark = Theme::for_mode(ThemeMode::Dark);
        assert_ne!(light.markdown.canvas_bg, dark.markdown.canvas_bg);
        assert_ne!(light.chrome.titlebar_bg, dark.chrome.titlebar_bg);
        assert_ne!(light.chrome.selection_bg, dark.chrome.selection_bg);
        assert_ne!(light.chrome.menu_bg, dark.chrome.menu_bg);
        assert_ne!(
            light.chrome.scrollbar_thumb,
            light.chrome.scrollbar_thumb_hover
        );
        assert_ne!(
            dark.chrome.scrollbar_thumb,
            dark.chrome.scrollbar_thumb_hover
        );
        assert_eq!(light.chrome.close_hover_bg, Rgb::new(0xC42B1C));
        assert_eq!(dark.chrome.close_hover_bg, Rgb::new(0xC42B1C));
        assert_eq!(light.chrome.close_hover_fg, Rgb::new(0xFFFFFF));
        assert_eq!(dark.chrome.close_hover_fg, Rgb::new(0xFFFFFF));

        let kinds = [
            TokenKind::Plain,
            TokenKind::Keyword,
            TokenKind::String,
            TokenKind::Comment,
            TokenKind::Number,
            TokenKind::Type,
            TokenKind::Function,
            TokenKind::Attribute,
            TokenKind::Operator,
            TokenKind::Punctuation,
        ];
        for kind in kinds {
            assert_ne!(
                light.syntax.color_for(kind),
                dark.syntax.color_for(kind),
                "expected distinct light/dark syntax color for {kind:?}"
            );
        }
    }
}
