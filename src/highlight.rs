//! Compact, zero-dependency syntax highlighter for common GitHub README languages.
//!
//! Designed for microsecond-level, on-demand highlighting of visible code blocks so large
//! Markdown documents pay zero syntax-highlighting cost at parse time.

use std::ops::Range;

/// Semantic token category mapped to colors by [`crate::theme::SyntaxPalette`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TokenKind {
    Keyword,
    String,
    Comment,
    Number,
    Type,
    Function,
    Attribute,
    Operator,
    Punctuation,
    Plain,
}

/// A highlighted byte span `[start..end)` within a code block string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HighlightToken {
    pub start: usize,
    pub end: usize,
    pub kind: TokenKind,
}

impl HighlightToken {
    /// Byte length of this token.
    #[inline]
    pub const fn len(&self) -> usize {
        self.end - self.start
    }

    /// Returns `true` if the token has zero byte length.
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.start == self.end
    }

    /// Returns the byte range `start..end`.
    #[inline]
    pub const fn range(&self) -> Range<usize> {
        self.start..self.end
    }
}

/// Supported syntax-highlighting languages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Language {
    Rust,
    JavaScript,
    TypeScript,
    Python,
    Go,
    C,
    Cpp,
    Java,
    Shell,
    Json,
    Yaml,
    Toml,
    Sql,
    Html,
    Css,
    Diff,
    Plain,
}

impl Language {
    /// Parses a Markdown fenced code block info string (e.g. `"rust,no_run"`, `"tsx"`, `"sh"`).
    pub fn from_info(info: &str) -> Self {
        let token = info
            .trim()
            .split(|c: char| c.is_ascii_whitespace() || c == ',' || c == '{')
            .next()
            .unwrap_or("");
        match token.to_ascii_lowercase().as_str() {
            "rs" | "rust" => Self::Rust,
            "js" | "jsx" | "mjs" | "cjs" | "javascript" => Self::JavaScript,
            "ts" | "tsx" | "mts" | "cts" | "typescript" => Self::TypeScript,
            "py" | "py3" | "python" | "python3" => Self::Python,
            "go" | "golang" => Self::Go,
            "c" | "h" => Self::C,
            "cpp" | "c++" | "cc" | "cxx" | "hpp" | "hh" | "hxx" => Self::Cpp,
            "java" => Self::Java,
            "sh" | "bash" | "zsh" | "shell" | "console" | "fish" => Self::Shell,
            "json" | "jsonc" | "json5" => Self::Json,
            "yaml" | "yml" => Self::Yaml,
            "toml" => Self::Toml,
            "sql" | "pgsql" | "postgres" | "sqlite" | "mysql" => Self::Sql,
            "html" | "htm" | "xml" | "svg" | "xhtml" => Self::Html,
            "css" | "scss" | "less" => Self::Css,
            "diff" | "patch" => Self::Diff,
            _ => Self::Plain,
        }
    }

    /// Canonical short label suitable for a code block header badge.
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Rust => "Rust",
            Self::JavaScript => "JavaScript",
            Self::TypeScript => "TypeScript",
            Self::Python => "Python",
            Self::Go => "Go",
            Self::C => "C",
            Self::Cpp => "C++",
            Self::Java => "Java",
            Self::Shell => "Shell",
            Self::Json => "JSON",
            Self::Yaml => "YAML",
            Self::Toml => "TOML",
            Self::Sql => "SQL",
            Self::Html => "HTML",
            Self::Css => "CSS",
            Self::Diff => "Diff",
            Self::Plain => "Text",
        }
    }
}

/// Upper byte bound for syntax highlighting a single rendered code chunk.
/// Chunks above this limit (or pathological single-line minified blobs) render as plain text
/// so frame rendering stays responsive even on giant embedded payloads.
pub const MAX_HIGHLIGHT_BYTES: usize = 256 * 1024;
const MINIFIED_GUARD_MIN_BYTES: usize = 16 * 1024;
const MINIFIED_MAX_LINE_BYTES: usize = 4 * 1024;

fn looks_like_huge_minified_blob(code: &str) -> bool {
    if code.len() > MAX_HIGHLIGHT_BYTES {
        return true;
    }
    if code.len() < MINIFIED_GUARD_MIN_BYTES {
        return false;
    }
    let newlines = code.bytes().filter(|&b| b == b'\n').count();
    let avg_line_len = code.len() / (newlines + 1);
    avg_line_len > MINIFIED_MAX_LINE_BYTES
}

/// Highlights `code` for the given [`Language`].
///
/// The returned tokens are sorted, non-overlapping, aligned to valid UTF-8 boundaries,
/// coalesced across adjacent identical kinds, and cover `0..code.len()` completely
/// (empty `Vec` for empty input).
pub fn highlight(code: &str, lang: Language) -> Vec<HighlightToken> {
    if code.is_empty() {
        return Vec::new();
    }
    if lang == Language::Plain || looks_like_huge_minified_blob(code) {
        return vec![HighlightToken {
            start: 0,
            end: code.len(),
            kind: TokenKind::Plain,
        }];
    }
    let mut out = TokenEmitter::new(code.len());
    match lang {
        Language::Plain => out.push(0, code.len(), TokenKind::Plain),
        Language::Diff => highlight_diff(code, &mut out),
        Language::Html => highlight_html(code, &mut out),
        Language::Css => highlight_css(code, &mut out),
        Language::Json => highlight_json(code, &mut out),
        Language::Toml => highlight_toml(code, &mut out),
        Language::Yaml => highlight_yaml(code, &mut out),
        Language::Sql => highlight_sql(code, &mut out),
        Language::Shell => highlight_shell(code, &mut out),
        _ => highlight_code(code, lang, &mut out),
    }
    out.finish(code.len())
}

/// Convenience wrapper accepting an optional Markdown code-fence language string.
pub fn highlight_str(code: &str, lang_info: Option<&str>) -> Vec<HighlightToken> {
    let lang = lang_info.map(Language::from_info).unwrap_or(Language::Plain);
    highlight(code, lang)
}

/// Guarantees contiguous, sorted, coalesced token spans covering `0..len`.
struct TokenEmitter {
    tokens: Vec<HighlightToken>,
    cursor: usize,
}

impl TokenEmitter {
    fn new(code_len: usize) -> Self {
        Self {
            tokens: Vec::with_capacity((code_len / 12).clamp(8, 1024)),
            cursor: 0,
        }
    }

    fn push(&mut self, start: usize, end: usize, kind: TokenKind) {
        if start >= end {
            return;
        }
        if start > self.cursor {
            self.push_raw(self.cursor, start, TokenKind::Plain);
        }
        self.push_raw(start, end, kind);
        self.cursor = end;
    }

    #[inline]
    fn push_raw(&mut self, start: usize, end: usize, kind: TokenKind) {
        if let Some(last) = self.tokens.last_mut() {
            if last.kind == kind && last.end == start {
                last.end = end;
                return;
            }
        }
        self.tokens.push(HighlightToken { start, end, kind });
    }

    fn finish(mut self, total_len: usize) -> Vec<HighlightToken> {
        if self.cursor < total_len {
            self.push_raw(self.cursor, total_len, TokenKind::Plain);
        }
        self.tokens
    }
}

fn highlight_diff(code: &str, out: &mut TokenEmitter) {
    let mut offset = 0;
    for line in code.split_inclusive('\n') {
        let end = offset + line.len();
        let kind = if line.starts_with("+++")
            || line.starts_with("---")
            || line.starts_with("diff ")
            || line.starts_with("index ")
        {
            TokenKind::Comment
        } else if line.starts_with("@@") {
            TokenKind::Attribute
        } else if line.starts_with('+') {
            TokenKind::String
        } else if line.starts_with('-') {
            TokenKind::Keyword
        } else {
            TokenKind::Plain
        };
        out.push(offset, end, kind);
        offset = end;
    }
}

fn highlight_html(code: &str, out: &mut TokenEmitter) {
    let bytes = code.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        if bytes[i..].starts_with(b"<!--") {
            let start = i;
            i = find_subslice(bytes, i + 4, b"-->").map_or(len, |p| p + 3);
            out.push(start, i, TokenKind::Comment);
        } else if bytes[i] == b'<' {
            let tag_open = i;
            i += 1;
            if i < len && (bytes[i] == b'/' || bytes[i] == b'!' || bytes[i] == b'?') {
                i += 1;
            }
            out.push(tag_open, i, TokenKind::Punctuation);

            // Tag name
            let name_start = i;
            while i < len && is_xml_name_byte(bytes[i]) {
                i += 1;
            }
            if i > name_start {
                out.push(name_start, i, TokenKind::Keyword);
            }

            // Attributes until `>`
            while i < len && bytes[i] != b'>' {
                if bytes[i].is_ascii_whitespace() {
                    i += 1;
                } else if bytes[i] == b'"' || bytes[i] == b'\'' {
                    let s = i;
                    i = scan_quoted(bytes, i, bytes[i], false);
                    out.push(s, i, TokenKind::String);
                } else if bytes[i] == b'=' || bytes[i] == b'/' || bytes[i] == b'?' {
                    out.push(i, i + 1, TokenKind::Punctuation);
                    i += 1;
                } else if is_xml_name_byte(bytes[i]) {
                    let s = i;
                    while i < len && is_xml_name_byte(bytes[i]) {
                        i += 1;
                    }
                    out.push(s, i, TokenKind::Attribute);
                } else {
                    i = next_char_boundary(code, i);
                }
            }
            if i < len && bytes[i] == b'>' {
                out.push(i, i + 1, TokenKind::Punctuation);
                i += 1;
            }
        } else if bytes[i] == b'&' {
            let start = i;
            let mut j = i + 1;
            while j < len && j - start <= 12 && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'#') {
                j += 1;
            }
            if j < len && bytes[j] == b';' && j > start + 1 {
                out.push(start, j + 1, TokenKind::Attribute);
                i = j + 1;
            } else {
                i += 1;
            }
        } else {
            i = next_char_boundary(code, i);
        }
    }
}

fn highlight_css(code: &str, out: &mut TokenEmitter) {
    let bytes = code.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut in_block = false;

    while i < len {
        let b = bytes[i];
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let s = i;
            i = find_subslice(bytes, i + 2, b"*/").map_or(len, |p| p + 2);
            out.push(s, i, TokenKind::Comment);
        } else if b == b'"' || b == b'\'' {
            let s = i;
            i = scan_quoted(bytes, i, b, true);
            out.push(s, i, TokenKind::String);
        } else if b == b'@' {
            let s = i;
            i += 1;
            while i < len && is_css_ident_byte(bytes[i]) {
                i += 1;
            }
            out.push(s, i, TokenKind::Keyword);
        } else if b == b'#' {
            let s = i;
            i += 1;
            let hex_start = i;
            while i < len && is_css_ident_byte(bytes[i]) {
                i += 1;
            }
            let hex_len = i - hex_start;
            let is_hex_color = matches!(hex_len, 3 | 4 | 6 | 8)
                && bytes[hex_start..i].iter().all(|c| c.is_ascii_hexdigit());
            let kind = if in_block && is_hex_color {
                TokenKind::Number
            } else {
                TokenKind::Function
            };
            out.push(s, i, kind);
        } else if b == b'.' && !in_block && i + 1 < len && is_css_ident_start(bytes[i + 1]) {
            let s = i;
            i += 1;
            while i < len && is_css_ident_byte(bytes[i]) {
                i += 1;
            }
            out.push(s, i, TokenKind::Function);
        } else if b.is_ascii_digit() {
            let s = i;
            i = scan_number(bytes, i);
            while i < len && (bytes[i].is_ascii_alphabetic() || bytes[i] == b'%') {
                i += 1;
            }
            out.push(s, i, TokenKind::Number);
        } else if is_css_ident_start(b) {
            let s = i;
            while i < len && is_css_ident_byte(bytes[i]) {
                i += 1;
            }
            let next = skip_ws(bytes, i);
            let kind = if next < len && bytes[next] == b':' && in_block {
                TokenKind::Attribute
            } else if next < len && bytes[next] == b'(' {
                TokenKind::Function
            } else if !in_block {
                TokenKind::Keyword
            } else {
                TokenKind::Plain
            };
            out.push(s, i, kind);
        } else if b == b'{' {
            in_block = true;
            out.push(i, i + 1, TokenKind::Punctuation);
            i += 1;
        } else if b == b'}' {
            in_block = false;
            out.push(i, i + 1, TokenKind::Punctuation);
            i += 1;
        } else if matches!(b, b':' | b';' | b',' | b'(' | b')' | b'[' | b']') {
            out.push(i, i + 1, TokenKind::Punctuation);
            i += 1;
        } else {
            i = next_char_boundary(code, i);
        }
    }
}

fn highlight_json(code: &str, out: &mut TokenEmitter) {
    let bytes = code.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        let b = bytes[i];
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            let s = i;
            i = scan_to_eol(bytes, i + 2);
            out.push(s, i, TokenKind::Comment);
        } else if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let s = i;
            i = find_subslice(bytes, i + 2, b"*/").map_or(len, |p| p + 2);
            out.push(s, i, TokenKind::Comment);
        } else if b == b'"' {
            let s = i;
            i = scan_quoted(bytes, i, b'"', true);
            let next = skip_ws(bytes, i);
            let kind = if next < len && bytes[next] == b':' {
                TokenKind::Attribute
            } else {
                TokenKind::String
            };
            out.push(s, i, kind);
        } else if b == b'-' && i + 1 < len && bytes[i + 1].is_ascii_digit()
            || b.is_ascii_digit()
        {
            let s = i;
            if b == b'-' {
                i += 1;
            }
            i = scan_number(bytes, i);
            out.push(s, i, TokenKind::Number);
        } else if b.is_ascii_alphabetic() {
            let s = i;
            while i < len && bytes[i].is_ascii_alphabetic() {
                i += 1;
            }
            if matches!(&code[s..i], "true" | "false" | "null") {
                out.push(s, i, TokenKind::Keyword);
            }
        } else if matches!(b, b'{' | b'}' | b'[' | b']' | b':' | b',') {
            out.push(i, i + 1, TokenKind::Punctuation);
            i += 1;
        } else {
            i = next_char_boundary(code, i);
        }
    }
}

fn highlight_toml(code: &str, out: &mut TokenEmitter) {
    let bytes = code.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut at_line_start = true;

    while i < len {
        let b = bytes[i];
        if b == b'\n' {
            at_line_start = true;
            i += 1;
            continue;
        }
        if b == b' ' || b == b'\t' || b == b'\r' {
            i += 1;
            continue;
        }
        if b == b'#' {
            let s = i;
            i = scan_to_eol(bytes, i + 1);
            out.push(s, i, TokenKind::Comment);
        } else if at_line_start && b == b'[' {
            let s = i;
            while i < len && bytes[i] != b'\n' {
                i += 1;
                if bytes[i - 1] == b']' && (i >= len || bytes[i] != b']') {
                    break;
                }
            }
            out.push(s, i, TokenKind::Type);
            at_line_start = false;
        } else if b == b'"' || b == b'\'' {
            let s = i;
            i = scan_triple_or_single_string(bytes, i, b);
            out.push(s, i, TokenKind::String);
            at_line_start = false;
        } else if at_line_start && (b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
            let s = i;
            while i < len
                && (bytes[i].is_ascii_alphanumeric()
                    || matches!(bytes[i], b'_' | b'-' | b'.'))
            {
                i += 1;
            }
            let next = skip_inline_ws(bytes, i);
            if next < len && bytes[next] == b'=' {
                out.push(s, i, TokenKind::Attribute);
            }
            at_line_start = false;
        } else if b.is_ascii_digit() {
            let s = i;
            i = scan_number(bytes, i);
            out.push(s, i, TokenKind::Number);
            at_line_start = false;
        } else if b.is_ascii_alphabetic() {
            let s = i;
            while i < len && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            if matches!(&code[s..i], "true" | "false") {
                out.push(s, i, TokenKind::Keyword);
            }
            at_line_start = false;
        } else if matches!(b, b'=' | b',' | b'[' | b']' | b'{' | b'}') {
            out.push(i, i + 1, TokenKind::Punctuation);
            i += 1;
            at_line_start = false;
        } else {
            i = next_char_boundary(code, i);
            at_line_start = false;
        }
    }
}

fn highlight_yaml(code: &str, out: &mut TokenEmitter) {
    let mut offset = 0;
    for line in code.split_inclusive('\n') {
        let trimmed_end = line.trim_end_matches(['\r', '\n']);
        let bytes = trimmed_end.as_bytes();
        let len = bytes.len();
        let mut i = skip_inline_ws(bytes, 0);

        if i < len && bytes[i] == b'#' {
            out.push(offset + i, offset + len, TokenKind::Comment);
            offset += line.len();
            continue;
        }
        if matches!(&trimmed_end[i..], "---" | "...") {
            out.push(offset + i, offset + len, TokenKind::Punctuation);
            offset += line.len();
            continue;
        }
        if i + 1 < len && bytes[i] == b'-' && bytes[i + 1] == b' ' {
            out.push(offset + i, offset + i + 1, TokenKind::Punctuation);
            i = skip_inline_ws(bytes, i + 2);
        }

        // Key before `:` (either `key:` at EOL or `key: ...`).
        if let Some(colon) = find_yaml_colon(bytes, i) {
            let key_end = trimmed_end[..colon].trim_end().len();
            if key_end > i {
                out.push(offset + i, offset + key_end, TokenKind::Attribute);
            }
            out.push(offset + colon, offset + colon + 1, TokenKind::Punctuation);
            i = skip_inline_ws(bytes, colon + 1);
        }

        // Value portion
        while i < len {
            let b = bytes[i];
            if b == b'#' && (i == 0 || bytes[i - 1].is_ascii_whitespace()) {
                out.push(offset + i, offset + len, TokenKind::Comment);
                break;
            } else if b == b'"' || b == b'\'' {
                let s = i;
                i = scan_quoted(bytes, i, b, b == b'"');
                out.push(offset + s, offset + i, TokenKind::String);
            } else if matches!(b, b'&' | b'*' | b'!') {
                let s = i;
                i += 1;
                while i < len && !bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                out.push(offset + s, offset + i, TokenKind::Type);
            } else if b.is_ascii_digit()
                || (b == b'-' && i + 1 < len && bytes[i + 1].is_ascii_digit())
            {
                let s = i;
                if b == b'-' {
                    i += 1;
                }
                i = scan_number(bytes, i);
                out.push(offset + s, offset + i, TokenKind::Number);
            } else if b.is_ascii_alphabetic() || b == b'~' {
                let s = i;
                while i < len && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'-' | b'~')) {
                    i += 1;
                }
                let word = &trimmed_end[s..i];
                if matches!(word, "true" | "false" | "null" | "yes" | "no" | "~") {
                    out.push(offset + s, offset + i, TokenKind::Keyword);
                }
            } else if matches!(b, b'[' | b']' | b'{' | b'}' | b',') {
                out.push(offset + i, offset + i + 1, TokenKind::Punctuation);
                i += 1;
            } else {
                i = next_char_boundary(trimmed_end, i);
            }
        }
        offset += line.len();
    }
}

fn find_yaml_colon(bytes: &[u8], start: usize) -> Option<usize> {
    if start >= bytes.len() || matches!(bytes[start], b'"' | b'\'' | b'[' | b'{') {
        return None;
    }
    let mut i = start;
    while i < bytes.len() {
        if bytes[i] == b':' && (i + 1 == bytes.len() || bytes[i + 1].is_ascii_whitespace()) {
            return Some(i);
        }
        if bytes[i] == b'#' && i > start && bytes[i - 1].is_ascii_whitespace() {
            return None;
        }
        i += 1;
    }
    None
}

fn highlight_sql(code: &str, out: &mut TokenEmitter) {
    let bytes = code.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        let b = bytes[i];
        if b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
            let s = i;
            i = scan_to_eol(bytes, i + 2);
            out.push(s, i, TokenKind::Comment);
        } else if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let s = i;
            i = find_subslice(bytes, i + 2, b"*/").map_or(len, |p| p + 2);
            out.push(s, i, TokenKind::Comment);
        } else if b == b'\'' || b == b'"' {
            let s = i;
            i = scan_quoted(bytes, i, b, true);
            out.push(s, i, TokenKind::String);
        } else if b.is_ascii_digit() {
            let s = i;
            i = scan_number(bytes, i);
            out.push(s, i, TokenKind::Number);
        } else if is_ident_start(b) {
            let s = i;
            while i < len && is_ident_byte(bytes[i]) {
                i += 1;
            }
            let word = &code[s..i];
            let kind = if SQL_KEYWORDS.iter().any(|kw| kw.eq_ignore_ascii_case(word)) {
                TokenKind::Keyword
            } else if SQL_TYPES.iter().any(|ty| ty.eq_ignore_ascii_case(word)) {
                TokenKind::Type
            } else if skip_inline_ws(bytes, i) < len && bytes[skip_inline_ws(bytes, i)] == b'(' {
                TokenKind::Function
            } else {
                TokenKind::Plain
            };
            out.push(s, i, kind);
        } else if is_operator_byte(b) {
            out.push(i, i + 1, TokenKind::Operator);
            i += 1;
        } else if is_punct_byte(b) {
            out.push(i, i + 1, TokenKind::Punctuation);
            i += 1;
        } else {
            i = next_char_boundary(code, i);
        }
    }
}

fn highlight_shell(code: &str, out: &mut TokenEmitter) {
    let bytes = code.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        let b = bytes[i];
        if b == b'#' && (i == 0 || bytes[i - 1].is_ascii_whitespace() || bytes[i - 1] == b';') {
            let s = i;
            i = scan_to_eol(bytes, i + 1);
            out.push(s, i, TokenKind::Comment);
        } else if b == b'"' || b == b'\'' || b == b'`' {
            let s = i;
            i = scan_quoted(bytes, i, b, b != b'\'');
            out.push(s, i, TokenKind::String);
        } else if b == b'$' {
            let s = i;
            i += 1;
            if i < len && bytes[i] == b'{' {
                i += 1;
                while i < len && bytes[i] != b'}' && bytes[i] != b'\n' {
                    i += 1;
                }
                if i < len && bytes[i] == b'}' {
                    i += 1;
                }
            } else if i < len && matches!(bytes[i], b'?' | b'#' | b'$' | b'!' | b'@' | b'*') {
                i += 1;
            } else {
                while i < len && is_ident_byte(bytes[i]) {
                    i += 1;
                }
            }
            out.push(s, i, TokenKind::Attribute);
        } else if b == b'-'
            && (i == 0 || bytes[i - 1].is_ascii_whitespace())
            && i + 1 < len
            && (bytes[i + 1].is_ascii_alphanumeric() || bytes[i + 1] == b'-')
        {
            let s = i;
            i += 1;
            while i < len && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'-' | b'_')) {
                i += 1;
            }
            out.push(s, i, TokenKind::Attribute);
        } else if b.is_ascii_digit() && (i == 0 || !is_ident_byte(bytes[i - 1])) {
            let s = i;
            i = scan_number(bytes, i);
            out.push(s, i, TokenKind::Number);
        } else if is_ident_start(b) {
            let s = i;
            while i < len && (is_ident_byte(bytes[i]) || bytes[i] == b'-') {
                i += 1;
            }
            let word = &code[s..i];
            if SHELL_KEYWORDS.contains(&word) {
                out.push(s, i, TokenKind::Keyword);
            } else if SHELL_BUILTINS.contains(&word) {
                out.push(s, i, TokenKind::Function);
            }
        } else if matches!(b, b'|' | b'&' | b'>' | b'<' | b'=') {
            out.push(i, i + 1, TokenKind::Operator);
            i += 1;
        } else if matches!(b, b';' | b'(' | b')' | b'[' | b']' | b'{' | b'}') {
            out.push(i, i + 1, TokenKind::Punctuation);
            i += 1;
        } else {
            i = next_char_boundary(code, i);
        }
    }
}

fn highlight_code(code: &str, lang: Language, out: &mut TokenEmitter) {
    let bytes = code.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        let b = bytes[i];

        // Comments
        if lang == Language::Python && b == b'#' {
            let s = i;
            i = scan_to_eol(bytes, i + 1);
            out.push(s, i, TokenKind::Comment);
            continue;
        }
        if lang != Language::Python && b == b'/' && i + 1 < len {
            if bytes[i + 1] == b'/' {
                let s = i;
                i = scan_to_eol(bytes, i + 2);
                out.push(s, i, TokenKind::Comment);
                continue;
            }
            if bytes[i + 1] == b'*' {
                let s = i;
                i = scan_block_comment(bytes, i, lang == Language::Rust);
                out.push(s, i, TokenKind::Comment);
                continue;
            }
        }

        // Rust attributes `#[...]` / `#![...]`
        if lang == Language::Rust
            && b == b'#'
            && (bytes[i..].starts_with(b"#[") || bytes[i..].starts_with(b"#!["))
        {
            let s = i;
            let mut depth = 0usize;
            while i < len {
                match bytes[i] {
                    b'[' => depth += 1,
                    b']' => {
                        depth = depth.saturating_sub(1);
                        i += 1;
                        if depth == 0 {
                            break;
                        }
                        continue;
                    }
                    b'"' => {
                        i = scan_quoted(bytes, i, b'"', true);
                        continue;
                    }
                    _ => {}
                }
                i = next_char_boundary(code, i);
            }
            out.push(s, i, TokenKind::Attribute);
            continue;
        }

        // C/C++ preprocessor directives `#include`, `#define`, etc.
        if matches!(lang, Language::C | Language::Cpp) && b == b'#' {
            let s = i;
            i += 1;
            while i < len && bytes[i].is_ascii_alphabetic() {
                i += 1;
            }
            out.push(s, i, TokenKind::Attribute);
            continue;
        }

        // Decorators / annotations `@ident`
        if matches!(lang, Language::Python | Language::TypeScript | Language::Java)
            && b == b'@'
            && i + 1 < len
            && is_ident_start(bytes[i + 1])
        {
            let s = i;
            i += 1;
            while i < len && (is_ident_byte(bytes[i]) || bytes[i] == b'.') {
                i += 1;
            }
            out.push(s, i, TokenKind::Attribute);
            continue;
        }

        // Rust raw strings `r#"..."#` / `br#"..."#`
        if lang == Language::Rust {
            if let Some(end) = try_scan_rust_raw_string(bytes, i) {
                out.push(i, end, TokenKind::String);
                i = end;
                continue;
            }
        }

        // Strings and chars
        if b == b'"' {
            let s = i;
            i = if lang == Language::Python {
                scan_triple_or_single_string(bytes, i, b'"')
            } else {
                scan_quoted(bytes, i, b'"', true)
            };
            out.push(s, i, TokenKind::String);
            continue;
        }
        if b == b'\'' {
            let s = i;
            if lang == Language::Rust {
                if let Some(end) = try_scan_char_literal(bytes, i) {
                    out.push(s, end, TokenKind::String);
                    i = end;
                } else if i + 1 < len && is_ident_start(bytes[i + 1]) {
                    // Rust lifetime `'a` / `'static`
                    i += 1;
                    while i < len && is_ident_byte(bytes[i]) {
                        i += 1;
                    }
                    out.push(s, i, TokenKind::Attribute);
                } else {
                    i += 1;
                }
            } else if lang == Language::Python {
                i = scan_triple_or_single_string(bytes, i, b'\'');
                out.push(s, i, TokenKind::String);
            } else {
                i = scan_quoted(bytes, i, b'\'', true);
                out.push(s, i, TokenKind::String);
            }
            continue;
        }
        if b == b'`' && matches!(lang, Language::JavaScript | Language::TypeScript | Language::Go) {
            let s = i;
            i = scan_quoted(bytes, i, b'`', lang != Language::Go);
            out.push(s, i, TokenKind::String);
            continue;
        }

        // Numbers
        if b.is_ascii_digit() {
            let s = i;
            i = scan_number(bytes, i);
            while i < len && is_ident_byte(bytes[i]) {
                i += 1;
            }
            out.push(s, i, TokenKind::Number);
            continue;
        }

        // Identifiers, keywords, types, functions
        if is_ident_start(b) {
            let s = i;
            while i < len && is_ident_byte(bytes[i]) {
                i += 1;
            }
            let word = &code[s..i];

            // Python string prefixes like `f"..."`, `r'...'`, `b"..."`
            if lang == Language::Python
                && i < len
                && matches!(bytes[i], b'"' | b'\'')
                && word.len() <= 2
                && word
                    .bytes()
                    .all(|c| matches!(c.to_ascii_lowercase(), b'r' | b'b' | b'f' | b'u'))
            {
                let quote = bytes[i];
                i = scan_triple_or_single_string(bytes, i, quote);
                out.push(s, i, TokenKind::String);
                continue;
            }

            // Rust macro invocation `println!`
            if lang == Language::Rust && i < len && bytes[i] == b'!' {
                let next = skip_inline_ws(bytes, i + 1);
                if next < len && matches!(bytes[next], b'(' | b'[' | b'{') {
                    i += 1;
                    out.push(s, i, TokenKind::Function);
                    continue;
                }
            }

            let kind = classify_identifier(word, lang, bytes, i);
            out.push(s, i, kind);
            continue;
        }

        if is_operator_byte(b) {
            out.push(i, i + 1, TokenKind::Operator);
            i += 1;
        } else if is_punct_byte(b) {
            out.push(i, i + 1, TokenKind::Punctuation);
            i += 1;
        } else {
            i = next_char_boundary(code, i);
        }
    }
}

fn classify_identifier(word: &str, lang: Language, bytes: &[u8], end: usize) -> TokenKind {
    if is_keyword(lang, word) {
        return TokenKind::Keyword;
    }
    if is_builtin_type(lang, word) {
        return TokenKind::Type;
    }
    let next = skip_inline_ws(bytes, end);
    if next < bytes.len() && bytes[next] == b'(' {
        return TokenKind::Function;
    }
    if word.as_bytes()[0].is_ascii_uppercase() && word.bytes().any(|c| c.is_ascii_lowercase()) {
        return TokenKind::Type;
    }
    TokenKind::Plain
}

fn scan_block_comment(bytes: &[u8], start: usize, nested: bool) -> usize {
    let mut i = start + 2;
    let mut depth = 1usize;
    while i + 1 < bytes.len() {
        if nested && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            depth += 1;
            i += 2;
        } else if bytes[i] == b'*' && bytes[i + 1] == b'/' {
            depth -= 1;
            i += 2;
            if depth == 0 {
                return i;
            }
        } else {
            i += 1;
        }
    }
    bytes.len()
}

fn try_scan_rust_raw_string(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start;
    if i < bytes.len() && bytes[i] == b'b' {
        i += 1;
    }
    if i >= bytes.len() || bytes[i] != b'r' {
        return None;
    }
    i += 1;
    let mut hashes = 0usize;
    while i < bytes.len() && bytes[i] == b'#' {
        hashes += 1;
        i += 1;
    }
    if i >= bytes.len() || bytes[i] != b'"' {
        return None;
    }
    i += 1;
    while i < bytes.len() {
        if bytes[i] == b'"' {
            let mut matched = 0;
            while matched < hashes && i + 1 + matched < bytes.len() && bytes[i + 1 + matched] == b'#'
            {
                matched += 1;
            }
            if matched == hashes {
                return Some(i + 1 + hashes);
            }
        }
        i += 1;
    }
    Some(bytes.len())
}

fn try_scan_char_literal(bytes: &[u8], start: usize) -> Option<usize> {
    let len = bytes.len();
    let mut i = start + 1;
    if i >= len || bytes[i] == b'\n' {
        return None;
    }
    if bytes[i] == b'\\' {
        i += 2;
        // Handle `\xNN`, `\u{...}` escapes up to closing `'`
        while i < len && bytes[i] != b'\'' && bytes[i] != b'\n' && i - start <= 12 {
            i += 1;
        }
        if i < len && bytes[i] == b'\'' {
            return Some(i + 1);
        }
        return None;
    }
    // Single UTF-8 scalar value followed by closing `'`
    let first = bytes[i];
    let char_len = if first < 0x80 {
        1
    } else if first & 0xE0 == 0xC0 {
        2
    } else if first & 0xF0 == 0xE0 {
        3
    } else {
        4
    };
    if i + char_len < len && bytes[i + char_len] == b'\'' {
        Some(i + char_len + 1)
    } else {
        None
    }
}

fn scan_triple_or_single_string(bytes: &[u8], start: usize, quote: u8) -> usize {
    if start + 2 < bytes.len() && bytes[start + 1] == quote && bytes[start + 2] == quote {
        let delim = [quote, quote, quote];
        let mut i = start + 3;
        while i < bytes.len() {
            if bytes[i] == b'\\' && quote == b'"' {
                i = (i + 2).min(bytes.len());
                continue;
            }
            if bytes[i..].starts_with(&delim) {
                return i + 3;
            }
            i += 1;
        }
        return bytes.len();
    }
    scan_quoted(bytes, start, quote, quote == b'"')
}

fn scan_quoted(bytes: &[u8], start: usize, quote: u8, escape: bool) -> usize {
    let mut i = start + 1;
    while i < bytes.len() {
        let b = bytes[i];
        if escape && b == b'\\' {
            i = (i + 2).min(bytes.len());
            continue;
        }
        if b == quote {
            return i + 1;
        }
        if b == b'\n' && quote != b'`' {
            return i;
        }
        i += 1;
    }
    bytes.len()
}

fn scan_number(bytes: &[u8], start: usize) -> usize {
    let len = bytes.len();
    let mut i = start;
    if i + 1 < len && bytes[i] == b'0' && matches!(bytes[i + 1], b'x' | b'X' | b'b' | b'B' | b'o' | b'O')
    {
        i += 2;
        while i < len && (bytes[i].is_ascii_hexdigit() || bytes[i] == b'_') {
            i += 1;
        }
        return i;
    }
    while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
        i += 1;
    }
    if i + 1 < len && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
        i += 1;
        while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
            i += 1;
        }
    }
    if i < len && matches!(bytes[i], b'e' | b'E') {
        let exp = i;
        i += 1;
        if i < len && matches!(bytes[i], b'+' | b'-') {
            i += 1;
        }
        if i < len && bytes[i].is_ascii_digit() {
            while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                i += 1;
            }
        } else {
            i = exp;
        }
    }
    i
}

#[inline]
fn scan_to_eol(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && bytes[i] != b'\n' {
        i += 1;
    }
    i
}

#[inline]
fn skip_ws(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

#[inline]
fn skip_inline_ws(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && matches!(bytes[i], b' ' | b'\t') {
        i += 1;
    }
    i
}

fn find_subslice(haystack: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    haystack
        .get(from..)?
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|p| from + p)
}

#[inline]
fn next_char_boundary(s: &str, i: usize) -> usize {
    let mut next = i + 1;
    while next < s.len() && !s.is_char_boundary(next) {
        next += 1;
    }
    next
}

#[inline]
fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

#[inline]
fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

#[inline]
fn is_xml_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':' | b'.')
}

#[inline]
fn is_css_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b == b'-'
}

#[inline]
fn is_css_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

#[inline]
fn is_operator_byte(b: u8) -> bool {
    matches!(
        b,
        b'=' | b'+' | b'-' | b'*' | b'/' | b'%' | b'&' | b'|' | b'^' | b'!' | b'<' | b'>' | b'~' | b'?'
    )
}

#[inline]
fn is_punct_byte(b: u8) -> bool {
    matches!(b, b'(' | b')' | b'[' | b']' | b'{' | b'}' | b',' | b';' | b':' | b'.')
}

fn is_keyword(lang: Language, word: &str) -> bool {
    match lang {
        Language::Rust => matches!(
            word,
            "as" | "async" | "await" | "break" | "const" | "continue" | "crate" | "dyn"
                | "else" | "enum" | "extern" | "false" | "fn" | "for" | "if" | "impl" | "in"
                | "let" | "loop" | "match" | "mod" | "move" | "mut" | "pub" | "ref" | "return"
                | "self" | "Self" | "static" | "struct" | "super" | "trait" | "true" | "type"
                | "unsafe" | "use" | "where" | "while"
        ),
        Language::JavaScript | Language::TypeScript => matches!(
            word,
            "as" | "async" | "await" | "break" | "case" | "catch" | "class" | "const"
                | "continue" | "debugger" | "declare" | "default" | "delete" | "do" | "else"
                | "enum" | "export" | "extends" | "false" | "finally" | "for" | "from"
                | "function" | "if" | "implements" | "import" | "in" | "instanceof"
                | "interface" | "keyof" | "let" | "namespace" | "new" | "null" | "of"
                | "private" | "protected" | "public" | "readonly" | "return" | "satisfies"
                | "static" | "super" | "switch" | "this" | "throw" | "true" | "try" | "type"
                | "typeof" | "undefined" | "var" | "void" | "while" | "yield"
        ),
        Language::Python => matches!(
            word,
            "and" | "as" | "assert" | "async" | "await" | "break" | "class" | "continue"
                | "def" | "del" | "elif" | "else" | "except" | "False" | "finally" | "for"
                | "from" | "global" | "if" | "import" | "in" | "is" | "lambda" | "match"
                | "None" | "nonlocal" | "not" | "or" | "pass" | "raise" | "return" | "True"
                | "try" | "while" | "with" | "yield" | "case"
        ),
        Language::Go => matches!(
            word,
            "break" | "case" | "chan" | "const" | "continue" | "default" | "defer" | "else"
                | "fallthrough" | "false" | "for" | "func" | "go" | "goto" | "if" | "import"
                | "interface" | "iota" | "map" | "nil" | "package" | "range" | "return"
                | "select" | "struct" | "switch" | "true" | "type" | "var"
        ),
        Language::C | Language::Cpp => matches!(
            word,
            "auto" | "break" | "case" | "catch" | "class" | "const" | "constexpr" | "continue"
                | "default" | "delete" | "do" | "else" | "enum" | "explicit" | "extern"
                | "false" | "for" | "friend" | "goto" | "if" | "inline" | "mutable"
                | "namespace" | "new" | "noexcept" | "nullptr" | "NULL" | "operator"
                | "override" | "private" | "protected" | "public" | "register" | "return"
                | "sizeof" | "static" | "struct" | "switch" | "template" | "this" | "throw"
                | "true" | "try" | "typedef" | "typename" | "union" | "using" | "virtual"
                | "volatile" | "while"
        ),
        Language::Java => matches!(
            word,
            "abstract" | "assert" | "break" | "case" | "catch" | "class" | "const" | "continue"
                | "default" | "do" | "else" | "enum" | "extends" | "false" | "final"
                | "finally" | "for" | "if" | "implements" | "import" | "instanceof"
                | "interface" | "native" | "new" | "null" | "package" | "private" | "protected"
                | "public" | "record" | "return" | "sealed" | "static" | "super" | "switch"
                | "synchronized" | "this" | "throw" | "throws" | "transient" | "true" | "try"
                | "var" | "void" | "volatile" | "while"
        ),
        _ => false,
    }
}

fn is_builtin_type(lang: Language, word: &str) -> bool {
    match lang {
        Language::Rust => matches!(
            word,
            "bool" | "char" | "str" | "u8" | "u16" | "u32" | "u64" | "u128" | "usize"
                | "i8" | "i16" | "i32" | "i64" | "i128" | "isize" | "f32" | "f64"
                | "String" | "Vec" | "Option" | "Result" | "Box" | "Arc" | "Rc"
        ),
        Language::TypeScript => matches!(
            word,
            "any" | "bigint" | "boolean" | "never" | "number" | "object" | "string" | "symbol"
                | "unknown"
        ),
        Language::Python => matches!(
            word,
            "bool" | "bytes" | "dict" | "float" | "int" | "list" | "object" | "set" | "str"
                | "tuple"
        ),
        Language::Go => matches!(
            word,
            "any" | "bool" | "byte" | "error" | "float32" | "float64" | "int" | "int8"
                | "int16" | "int32" | "int64" | "rune" | "string" | "uint" | "uint8"
                | "uint16" | "uint32" | "uint64" | "uintptr"
        ),
        Language::C | Language::Cpp => matches!(
            word,
            "bool" | "char" | "double" | "float" | "int" | "long" | "short" | "signed"
                | "size_t" | "ssize_t" | "uint8_t" | "uint16_t" | "uint32_t" | "uint64_t"
                | "int8_t" | "int16_t" | "int32_t" | "int64_t" | "unsigned" | "void"
        ),
        Language::Java => matches!(
            word,
            "boolean" | "byte" | "char" | "double" | "float" | "int" | "long" | "short"
                | "String" | "Object"
        ),
        _ => false,
    }
}

const SQL_KEYWORDS: &[&str] = &[
    "SELECT", "FROM", "WHERE", "JOIN", "INNER", "LEFT", "RIGHT", "OUTER", "FULL", "ON", "AS",
    "INSERT", "INTO", "VALUES", "UPDATE", "SET", "DELETE", "CREATE", "ALTER", "DROP", "TABLE",
    "INDEX", "VIEW", "PRIMARY", "FOREIGN", "KEY", "REFERENCES", "UNIQUE", "NOT", "NULL",
    "DEFAULT", "AND", "OR", "IN", "IS", "LIKE", "BETWEEN", "EXISTS", "GROUP", "BY", "ORDER",
    "ASC", "DESC", "HAVING", "LIMIT", "OFFSET", "DISTINCT", "UNION", "ALL", "CASE", "WHEN",
    "THEN", "ELSE", "END", "WITH", "BEGIN", "COMMIT", "ROLLBACK", "RETURNING",
];

const SQL_TYPES: &[&str] = &[
    "INT", "INTEGER", "BIGINT", "SMALLINT", "TEXT", "VARCHAR", "CHAR", "BOOLEAN", "BOOL",
    "FLOAT", "DOUBLE", "REAL", "DECIMAL", "NUMERIC", "DATE", "TIME", "TIMESTAMP", "JSON",
    "JSONB", "UUID", "BLOB", "BYTEA",
];

const SHELL_KEYWORDS: &[&str] = &[
    "if", "then", "else", "elif", "fi", "for", "in", "do", "done", "while", "until", "case",
    "esac", "function", "return", "export", "local", "readonly", "unset", "shift", "exit",
    "break", "continue", "set", "source", "true", "false",
];

const SHELL_BUILTINS: &[&str] = &[
    "echo", "cd", "ls", "cat", "grep", "sed", "awk", "curl", "git", "cargo", "npm", "pnpm",
    "docker", "sudo", "mkdir", "rm", "cp", "mv", "chmod", "find", "xargs", "printf", "test",
];

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_valid_coverage(code: &str, tokens: &[HighlightToken]) {
        if code.is_empty() {
            assert!(tokens.is_empty());
            return;
        }
        let mut expected = 0usize;
        for tok in tokens {
            assert!(tok.start < tok.end, "empty token: {tok:?}");
            assert_eq!(tok.start, expected, "gap or overlap before {tok:?}");
            assert!(code.is_char_boundary(tok.start));
            assert!(code.is_char_boundary(tok.end));
            expected = tok.end;
        }
        assert_eq!(expected, code.len());
    }

    fn has_token(code: &str, tokens: &[HighlightToken], text: &str, kind: TokenKind) -> bool {
        tokens
            .iter()
            .any(|t| t.kind == kind && &code[t.range()] == text)
    }

    #[test]
    fn language_info_aliases() {
        assert_eq!(Language::from_info("rust,no_run"), Language::Rust);
        assert_eq!(Language::from_info("TSX"), Language::TypeScript);
        assert_eq!(Language::from_info("py"), Language::Python);
        assert_eq!(Language::from_info("c++"), Language::Cpp);
        assert_eq!(Language::from_info("bash"), Language::Shell);
        assert_eq!(Language::from_info("yml"), Language::Yaml);
        assert_eq!(Language::from_info("unknown"), Language::Plain);
    }

    #[test]
    fn highlights_rust_including_lifetimes_and_raw_strings() {
        let code = r##"#[derive(Debug)]
fn greet<'a>(name: &'a str) -> usize {
    // comment
    let raw = r#"hello"#;
    println!("{raw} {name}");
    42_usize
}"##;
        let tokens = highlight(code, Language::Rust);
        assert_valid_coverage(code, &tokens);
        assert!(has_token(code, &tokens, "#[derive(Debug)]", TokenKind::Attribute));
        assert!(has_token(code, &tokens, "fn", TokenKind::Keyword));
        assert!(has_token(code, &tokens, "'a", TokenKind::Attribute));
        assert!(has_token(code, &tokens, "str", TokenKind::Type));
        assert!(has_token(code, &tokens, "usize", TokenKind::Type));
        assert!(has_token(code, &tokens, "// comment", TokenKind::Comment));
        assert!(has_token(code, &tokens, r##"r#"hello"#"##, TokenKind::String));
        assert!(has_token(code, &tokens, "println!", TokenKind::Function));
        assert!(has_token(code, &tokens, "42_usize", TokenKind::Number));
    }

    #[test]
    fn highlights_python_js_go_cpp_java() {
        let py = "@cache\ndef fib(n: int) -> int:\n    # doc\n    return f\"{n}\"\n";
        let py_toks = highlight(py, Language::Python);
        assert_valid_coverage(py, &py_toks);
        assert!(has_token(py, &py_toks, "@cache", TokenKind::Attribute));
        assert!(has_token(py, &py_toks, "def", TokenKind::Keyword));
        assert!(has_token(py, &py_toks, "fib", TokenKind::Function));
        assert!(has_token(py, &py_toks, "int", TokenKind::Type));

        let ts = "const sum = (a: number): number => `v=${a}`;";
        let ts_toks = highlight(ts, Language::TypeScript);
        assert_valid_coverage(ts, &ts_toks);
        assert!(has_token(ts, &ts_toks, "const", TokenKind::Keyword));
        assert!(has_token(ts, &ts_toks, "number", TokenKind::Type));
        assert!(has_token(ts, &ts_toks, "`v=${a}`", TokenKind::String));

        let go = "package main\nfunc main() { var x int = 7 }\n";
        let go_toks = highlight(go, Language::Go);
        assert_valid_coverage(go, &go_toks);
        assert!(has_token(go, &go_toks, "package", TokenKind::Keyword));
        assert!(has_token(go, &go_toks, "int", TokenKind::Type));

        let cpp = "#include <vector>\nint main() { return 0; }\n";
        let cpp_toks = highlight(cpp, Language::Cpp);
        assert_valid_coverage(cpp, &cpp_toks);
        assert!(has_token(cpp, &cpp_toks, "#include", TokenKind::Attribute));
        assert!(has_token(cpp, &cpp_toks, "int", TokenKind::Type));

        let java = "@Override public String run() { return \"ok\"; }";
        let java_toks = highlight(java, Language::Java);
        assert_valid_coverage(java, &java_toks);
        assert!(has_token(java, &java_toks, "@Override", TokenKind::Attribute));
        assert!(has_token(java, &java_toks, "public", TokenKind::Keyword));
    }

    #[test]
    fn highlights_config_shell_sql_web_and_diff() {
        let sh = "# build\ncargo test --lib $HOME | grep ok\n";
        let sh_toks = highlight(sh, Language::Shell);
        assert_valid_coverage(sh, &sh_toks);
        assert!(has_token(sh, &sh_toks, "cargo", TokenKind::Function));
        assert!(has_token(sh, &sh_toks, "--lib", TokenKind::Attribute));
        assert!(has_token(sh, &sh_toks, "$HOME", TokenKind::Attribute));

        let json = r#"{"name": "mdview", "count": 3, "ok": true}"#;
        let json_toks = highlight(json, Language::Json);
        assert_valid_coverage(json, &json_toks);
        assert!(has_token(json, &json_toks, "\"name\"", TokenKind::Attribute));
        assert!(has_token(json, &json_toks, "\"mdview\"", TokenKind::String));
        assert!(has_token(json, &json_toks, "true", TokenKind::Keyword));

        let toml = "[package]\nname = \"mdview\"\nedition = 2021 # year\n";
        let toml_toks = highlight(toml, Language::Toml);
        assert_valid_coverage(toml, &toml_toks);
        assert!(has_token(toml, &toml_toks, "[package]", TokenKind::Type));
        assert!(has_token(toml, &toml_toks, "name", TokenKind::Attribute));

        let yaml = "---\nname: \"mdview\"\nenabled: true\n";
        let yaml_toks = highlight(yaml, Language::Yaml);
        assert_valid_coverage(yaml, &yaml_toks);
        assert!(has_token(yaml, &yaml_toks, "name", TokenKind::Attribute));
        assert!(has_token(yaml, &yaml_toks, "true", TokenKind::Keyword));

        let sql = "SELECT id, name FROM users WHERE active = 1; -- filter";
        let sql_toks = highlight(sql, Language::Sql);
        assert_valid_coverage(sql, &sql_toks);
        assert!(has_token(sql, &sql_toks, "SELECT", TokenKind::Keyword));
        assert!(has_token(sql, &sql_toks, "-- filter", TokenKind::Comment));

        let html = "<!-- hi --><div class=\"card\">Hello &amp; Bye</div>";
        let html_toks = highlight(html, Language::Html);
        assert_valid_coverage(html, &html_toks);
        assert!(has_token(html, &html_toks, "<!-- hi -->", TokenKind::Comment));
        assert!(has_token(html, &html_toks, "div", TokenKind::Keyword));
        assert!(has_token(html, &html_toks, "class", TokenKind::Attribute));

        let css = ".card { color: #0969da; margin: 12px; }";
        let css_toks = highlight(css, Language::Css);
        assert_valid_coverage(css, &css_toks);
        assert!(has_token(css, &css_toks, ".card", TokenKind::Function));
        assert!(has_token(css, &css_toks, "color", TokenKind::Attribute));
        assert!(has_token(css, &css_toks, "#0969da", TokenKind::Number));

        let diff = "--- a/foo.rs\n+++ b/foo.rs\n@@ -1,2 +1,2 @@\n-old\n+new\n ctx\n";
        let diff_toks = highlight(diff, Language::Diff);
        assert_valid_coverage(diff, &diff_toks);
        assert!(has_token(diff, &diff_toks, "@@ -1,2 +1,2 @@\n", TokenKind::Attribute));
        assert!(has_token(diff, &diff_toks, "-old\n", TokenKind::Keyword));
        assert!(has_token(diff, &diff_toks, "+new\n", TokenKind::String));
    }

    #[test]
    fn handles_unicode_and_unterminated_delimiters_safely() {
        let tricky = "let 🚀 = \"unterminated 🎉\n/* unclosed comment 🦀";
        let toks = highlight(tricky, Language::Rust);
        assert_valid_coverage(tricky, &toks);
    }

    #[test]
    fn minified_blob_falls_back_to_plain_text_without_stalling() {
        let minified = "const a=1;".repeat(2500); // 25 KB single line
        let toks = highlight(&minified, Language::JavaScript);
        assert_eq!(toks.len(), 1);
        assert_eq!(toks[0].kind, TokenKind::Plain);
        assert_eq!(toks[0].range(), 0..minified.len());
    }
}
