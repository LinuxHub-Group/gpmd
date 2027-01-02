//! Pure Windows clipboard negotiation. Registered text flavors carry UTF-8;
//! only CF_UNICODETEXT (or an explicit BOM) denotes UTF-16LE. Never infer a
//! format from a filename, metadata, or tabs/markup in ordinary text.

use super::{html, table, MAX_TABLE_BYTES};
use crate::note_input::MAX_EDITOR_BYTES;

#[cfg(test)]
#[path = "format_tests.rs"]
mod tests;

const MAX_HTML_BYTES: usize = 512 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Format {
    Markdown,
    Html,
    Tsv,
    Unicode,
    Utf8,
}

enum Rich {
    Html(Vec<u8>),
    Tsv(Vec<u8>),
}

pub(super) struct Text {
    rich: Option<Rich>,
    fallback: Option<String>,
}

impl Text {
    /// `None` means unadvertised. An unavailable/oversize advertised flavor
    /// returns empty bytes. In particular, never reinterpret a rejected Excel
    /// table as TSV: that would silently discard merged-cell information.
    pub(super) fn capture(
        plain: bool,
        mut get: impl FnMut(Format, usize) -> Option<Vec<u8>>,
    ) -> Self {
        let mut rich = None;
        if !plain {
            if let Some(markdown) = get(Format::Markdown, MAX_EDITOR_BYTES + 4).and_then(decode) {
                return Self {
                    rich,
                    fallback: Some(markdown),
                };
            }
            rich = get(Format::Html, MAX_HTML_BYTES)
                .map(Rich::Html)
                .or_else(|| get(Format::Tsv, MAX_TABLE_BYTES + 4).map(Rich::Tsv));
        }
        let fallback = get(Format::Unicode, 2 * (MAX_EDITOR_BYTES + 1))
            .and_then(|bytes| unicode(&bytes))
            .or_else(|| get(Format::Utf8, MAX_EDITOR_BYTES + 4).and_then(decode));
        Self { rich, fallback }
    }

    pub(super) fn needs_image(&self) -> bool {
        self.fallback.is_none()
    }

    /// Release the system clipboard before tokenizing or formatting anything.
    pub(super) fn resolve(self) -> Option<String> {
        let converted = match self.rich {
            Some(Rich::Html(bytes)) => fragment(&bytes).and_then(html::markdown),
            Some(Rich::Tsv(bytes)) => decode(bytes).and_then(|text| table(&text)),
            None => None,
        };
        converted.or(self.fallback)
    }
}

fn unicode(bytes: &[u8]) -> Option<String> {
    let (pairs, remainder) = bytes.as_chunks::<2>();
    if !remainder.is_empty() {
        return None;
    }
    let words = pairs.iter().copied().map(u16::from_le_bytes);
    let mut text = String::new();
    for ch in char::decode_utf16(words.take_while(|&w| w != 0)) {
        text.push(ch.ok()?);
        if text.len() > MAX_EDITOR_BYTES {
            return None;
        }
    }
    (!text.is_empty()).then(|| text.replace("\r\n", "\n"))
}

fn decode(mut bytes: Vec<u8>) -> Option<String> {
    if let Some(wide) = bytes.strip_prefix(&[0xff, 0xfe]) {
        return unicode(wide);
    }
    if let Some(end) = bytes.iter().position(|&b| b == 0) {
        // Don't paste a single ASCII character from unmarked UTF-16 data.
        if bytes[end..].iter().any(|&b| b != 0) {
            return None;
        }
        bytes.truncate(end);
    }
    let text = String::from_utf8(bytes).ok()?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    (1..=MAX_EDITOR_BYTES)
        .contains(&text.len())
        .then(|| text.replace("\r\n", "\n"))
}

/// CF_HTML offsets are byte counts from the *beginning of the header*, not
/// UTF-16 positions. Do not normalize CRLF, follow SourceURL, or import the
/// surrounding document. Invalid offsets aren't a license to guess.
fn fragment(bytes: &[u8]) -> Option<&str> {
    const MAX_HEADER: usize = 8192;
    if bytes.len() > MAX_HTML_BYTES {
        return None;
    }
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    let data = std::str::from_utf8(&bytes[..end]).ok()?;
    let mut header = 0;
    let mut fields = [None; 4];
    for line in data.split_inclusive(['\r', '\n']) {
        // Accept CRLF, LF, and CR without normalizing any byte offsets.
        if line == "\n" && header > 0 && bytes[header - 1] == b'\r' && header < MAX_HEADER {
            header += 1;
            continue;
        }
        let Some((key, value)) = line.trim_end().split_once(':') else {
            break;
        };
        let index = match key {
            "Version" if header == 0 => None,
            "StartHTML" => Some(0),
            "EndHTML" => Some(1),
            "StartFragment" => Some(2),
            "EndFragment" => Some(3),
            "StartSelection" | "EndSelection" | "SourceURL" => None,
            _ => break,
        };
        header += line.len();
        if header > MAX_HEADER {
            return None;
        }
        if let Some(index) = index {
            let offset = match value.trim() {
                "-1" => None,
                n if n.bytes().all(|b| b.is_ascii_digit()) => Some(n.parse::<usize>().ok()?),
                _ => return None,
            };
            if fields[index].replace(offset).is_some() {
                return None;
            }
        }
    }
    let [start, end, first, last] = fields;
    let (lo, hi) = match (start?, end?) {
        (Some(lo), Some(hi)) if lo >= header => (lo, hi),
        (None, None) => (header, data.len()),
        _ => return None,
    };
    let context = data.get(lo..hi)?;
    let fragment = match (first, last) {
        (Some(Some(a)), Some(Some(b))) if a >= lo && b <= hi => data.get(a..b)?,
        (None, None) | (Some(None), Some(None)) => {
            let (_, tail) = context.split_once("<!--StartFragment-->")?;
            tail.split_once("<!--EndFragment-->")?.0
        }
        _ => return None,
    };
    (!fragment.is_empty()).then_some(fragment)
}

/// CF_DIB/CF_DIBV5 are packed DIBs without a BMP file header. Supply only
/// that header here; dimensions, codecs and pixels stay on the image worker.
pub(super) fn bmp(dib: &[u8]) -> Option<Vec<u8>> {
    const HEADER: usize = 14;
    if !(40..=super::MAX_BYTES - HEADER).contains(&dib.len()) {
        return None;
    }
    let dword = |at| u32::from_le_bytes([dib[at], dib[at + 1], dib[at + 2], dib[at + 3]]);
    let size = dword(0);
    let bits = u16::from_le_bytes([dib[14], dib[15]]);
    if !matches!(size, 40 | 52 | 56 | 108 | 124) || !matches!(bits, 1 | 4 | 8 | 16 | 24 | 32) {
        return None;
    }
    let masks = match dword(16) {
        0..=2 => 0,
        3 if size == 40 => 12,
        3 => 0,
        _ => return None,
    };
    let colors = match dword(32) {
        0 if bits <= 8 => 1 << bits,
        count => count,
    };
    let offset = (size + masks).checked_add(colors.checked_mul(4)?)?;
    if offset as usize >= dib.len() {
        return None;
    }
    let len = dib.len() + HEADER;
    let mut out = Vec::with_capacity(len);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(len as u32).to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(&(offset + HEADER as u32).to_le_bytes());
    out.extend_from_slice(dib);
    Some(out)
}
