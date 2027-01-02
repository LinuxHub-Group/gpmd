//! Core pure-Rust engine for `mdview`: Markdown parsing for virtualized rendering,
//! lightweight syntax highlighting, GitHub/Zed color themes, and config persistence.

pub mod config;
pub mod editor;
pub mod highlight;
pub mod i18n;
pub mod keybindings;
pub mod markdown;
pub mod theme;
pub mod update;

pub use config::{
    AppConfig, DEFAULT_CONTENT_WIDTH, DEFAULT_FONT_SIZE, DEFAULT_SIDEBAR_WIDTH, MAX_CONTENT_WIDTH,
    MAX_FONT_SIZE, MAX_SIDEBAR_WIDTH, MIN_CONTENT_WIDTH, MIN_FONT_SIZE, MIN_SIDEBAR_WIDTH,
};
pub use editor::{
    build_auto_launch_plan, build_custom_launch_plan, detected_editors, open_in_external_editor,
    split_command_args, validate_editor_command, DetectedEditor, LaunchPlan,
};
pub use highlight::{highlight, HighlightToken, Language, TokenKind};
pub use i18n::{LanguagePreference, Locale, Strings};
pub use keybindings::{
    canonical_from_parts, format_keystroke_display, keystroke_display_parts,
    keystroke_has_primary_modifier, normalize_keystroke, parse_keystroke, KeyAction, Keybindings,
    ParsedKeystroke,
};
pub use markdown::{
    flatten_spans, format_inline_math, parse, plain_text, Block, ChunkPosition, CodeBlockData,
    DocStats, Document, ImageBlock, InlineRun, TableAlign, TableBlock, TextSpan,
};
pub use theme::{ChromePalette, MarkdownPalette, Rgb, SyntaxPalette, Theme, ThemeMode};
pub use update::{
    check_for_updates, is_newer_version, parse_github_release_json, ReleaseInfo, SemVer,
    UpdateCheckOutcome, UpdateStatus, GITHUB_LATEST_RELEASE_API, GITHUB_RELEASES_URL,
};
