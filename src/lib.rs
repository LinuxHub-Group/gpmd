//! Core pure-Rust engine for `mdview`: Markdown parsing for virtualized rendering,
//! lightweight syntax highlighting, GitHub/Zed color themes, and config persistence.

pub mod config;
pub mod highlight;
pub mod markdown;
pub mod theme;

pub use config::{AppConfig, DEFAULT_FONT_SIZE, MAX_FONT_SIZE, MIN_FONT_SIZE};
pub use highlight::{highlight, HighlightToken, Language, TokenKind};
pub use markdown::{
    flatten_spans, parse, plain_text, Block, ChunkPosition, CodeBlockData, DocStats, Document,
    ImageBlock, InlineRun, TableAlign, TableBlock, TextSpan,
};
pub use theme::{ChromePalette, MarkdownPalette, Rgb, SyntaxPalette, Theme, ThemeMode};
