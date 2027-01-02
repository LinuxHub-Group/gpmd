//! Clipboard text is synchronous. Stage, validate and publish attachments on a worker.

#[cfg(any(windows, test))]
mod formats;
#[cfg(any(windows, test))]
mod html;
mod storage;
#[cfg(test)]
mod tests;
#[cfg(windows)]
mod windows;

use image::{AnimationDecoder, DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};
use mdview::vault::{self, MAX_ATTACHMENT_BYTES as MAX_BYTES};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use std::collections::HashMap;
use std::fmt;
use std::hash::{BuildHasher, RandomState};
use std::io::{self, Cursor};
use std::path::Path;
use std::sync::Arc;

const MAX_PIXELS: u64 = 24 * 1024 * 1024;
const MAX_FRAMES: usize = 512;
const MAX_DECODED_BYTES: u64 = 128 * 1024 * 1024;

pub enum Paste {
    Text(String),
    Image(gpui::Image),
}

/// Only call for an explicit paste in a writable input. GPUI's Windows reader
/// discards registered rich formats and eagerly copies every representation.
/// A platform-provided ClipboardItem, in contrast, is already a snapshot;
/// process that through `clipboard` without ever rereading the OS clipboard.
pub fn read_clipboard(cx: &gpui::App, plain: bool) -> Option<Paste> {
    #[cfg(windows)]
    {
        let _ = cx;
        windows::read(plain)
    }
    #[cfg(not(windows))]
    clipboard(cx.read_from_clipboard()?, plain)
}

/// Use only entries GPUI actually delivered. In particular, `item.text()`
/// also synthesizes text from ExternalPaths; never open those paths on paste.
/// Plain paste and single-line fields never stage an image.
pub fn clipboard(item: gpui::ClipboardItem, plain: bool) -> Option<Paste> {
    if !plain {
        // Prefer a usable raster over a path, alternate text, SVG or empty
        // representation. Only inspect magic bytes here; decode on the worker.
        let mut first_image = None;
        for (index, entry) in item.entries().iter().enumerate() {
            let gpui::ClipboardEntry::Image(image) = entry else {
                continue;
            };
            first_image.get_or_insert(index);
            if check_size(image.bytes.len()).is_ok()
                && clipboard_format(image.format)
                    .is_some_and(|format| image::guess_format(&image.bytes).ok() == Some(format))
            {
                return Some(Paste::Image(take_image(item, index)));
            }
        }
        // Send image-only failures through the normal worker error path.
        if let Some(index) = first_image {
            if let Some(text) = item.text().filter(|text| !text.is_empty()) {
                return Some(Paste::Text(text));
            }
            return Some(Paste::Image(take_image(item, index)));
        }
    }
    // Inserting an empty clipboard string would delete the active selection.
    item.text().filter(|text| !text.is_empty()).map(Paste::Text)
}

fn take_image(mut item: gpui::ClipboardItem, index: usize) -> gpui::Image {
    let gpui::ClipboardEntry::Image(image) = item.entries.swap_remove(index) else {
        unreachable!("selected an image entry")
    };
    image
}

const MAX_CELLS: usize = 10_000;
const MAX_TABLE_BYTES: usize = 1024 * 1024;

fn escape_data(ch: char) -> bool {
    "\\|`*_~[]<>&$".contains(ch)
}

fn table_rule(out: &mut String, width: usize) {
    out.push_str("\n|");
    for _ in 0..width {
        out.push_str(" --- |");
    }
}

/// Explicit conversion only. Quoted fields may contain newlines and tabs, so
/// decline those rather than quietly splitting a spreadsheet cell in two.
pub fn table(text: &str) -> Option<String> {
    if text.len() > MAX_TABLE_BYTES || text.contains(['"', '\0']) {
        return None;
    }
    let width = text.lines().next()?.split('\t').count();
    if !(2..=MAX_CELLS / 2).contains(&width) {
        return None;
    }
    let mut out = String::new();
    let mut rows = 0;
    for line in text.lines() {
        rows += 1;
        if rows * width > MAX_CELLS || line.contains('\r') || line.split('\t').count() != width {
            return None;
        }
        // Count the row framing, header rule and data before expanding
        // escapes. A small enough clipboard can still produce oversized GFM.
        let framing = 1 + 3 * width + if rows == 1 { 2 + 6 * width } else { 1 };
        let mut remaining = MAX_TABLE_BYTES.checked_sub(out.len() + framing)?;
        if rows > 1 {
            out.push('\n');
        }
        out.push('|');
        for cell in line.split('\t') {
            remaining = remaining.checked_sub(cell.len())?;
            out.push(' ');
            for ch in cell.chars() {
                // Values are data, not Markdown (including links, math and HTML).
                if escape_data(ch) {
                    remaining = remaining.checked_sub(1)?;
                    out.push('\\');
                }
                out.push(ch);
            }
            out.push_str(" |");
        }
        if rows == 1 {
            table_rule(&mut out, width);
        }
    }
    (rows >= 2).then_some(out)
}

/// Immutable across undo, preview, recovery and save workers. Never derive a
/// destination or Markdown syntax from a user-supplied filename.
#[derive(Clone)]
pub struct Attachment {
    url: String,
    bytes: Arc<[u8]>,
}

impl fmt::Debug for Attachment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Attachment")
            .field("url", &self.url)
            .field("len", &self.len())
            .finish()
    }
}

impl Attachment {
    fn new(prefix: &str, ext: &str, bytes: Vec<u8>) -> Self {
        let random = RandomState::new();
        let url = format!(
            "assets/{prefix}-{:016x}{:016x}.{ext}",
            random.hash_one(0),
            random.hash_one(1)
        );
        Self {
            url,
            bytes: bytes.into(),
        }
    }

    pub fn is_pdf(&self) -> bool {
        self.url.ends_with(".pdf")
    }

    pub fn markdown(&self) -> String {
        if self.is_pdf() {
            format!("[PDF]({})", self.url)
        } else {
            format!("![image]({})", self.url)
        }
    }

    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

pub fn from_file(path: &Path) -> io::Result<Attachment> {
    let format = match path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => ImageFormat::Png,
        "jpg" | "jpeg" => ImageFormat::Jpeg,
        "gif" => ImageFormat::Gif,
        "webp" => ImageFormat::WebP,
        _ => return Err(io::Error::other("Drop a PNG, JPEG, GIF or WebP file")),
    };
    stage(storage::read_file(path)?, format)
}

// Reject URLs and network/device namespaces lexically, before any filesystem
// lookup. On Windows even a relative path could inherit a UNC working folder.
fn local_pdf_path(path: &Path) -> bool {
    let Some(raw) = path.to_str() else {
        return false;
    };
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        path.is_absolute()
            && !raw.contains("://")
            && matches!(path.components().next(), Some(Component::Prefix(p))
                if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
    }
    #[cfg(not(windows))]
    {
        !raw.starts_with('\\')
            && !raw.starts_with("//")
            && !raw.starts_with("/\\")
            && !raw.split('/').next().unwrap_or_default().contains(':')
    }
}

/// Explicit file import only; never route PDF data through the image decoder.
pub fn from_pdf_file(path: &Path) -> io::Result<Attachment> {
    if !local_pdf_path(path)
        || !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Drop a local .pdf file",
        ));
    }
    let bytes = vault::read_preview_bytes(path, MAX_BYTES)?;
    vault::validate_pdf(&bytes)?;
    Ok(Attachment::new("pdf", "pdf", bytes))
}

// GPUI 0.3 enables these raster codecs on our existing image dependency.
// ClipboardEntry::Image contains encoded bytes, not a raw pixel or DIB API.
fn clipboard_format(format: gpui::ImageFormat) -> Option<ImageFormat> {
    use gpui::ImageFormat as Native;
    Some(match format {
        Native::Png => ImageFormat::Png,
        Native::Jpeg => ImageFormat::Jpeg,
        Native::Webp => ImageFormat::WebP,
        Native::Gif => ImageFormat::Gif,
        Native::Bmp => ImageFormat::Bmp,
        Native::Tiff => ImageFormat::Tiff,
        Native::Ico => ImageFormat::Ico,
        Native::Pnm => ImageFormat::Pnm,
        Native::Svg => return None,
    })
}

pub fn from_image(image: gpui::Image) -> io::Result<Attachment> {
    let format = clipboard_format(image.format).ok_or_else(|| {
        io::Error::other("Unsupported clipboard image; copy a raster image such as PNG")
    })?;
    stage(image.bytes, format)
}

fn check_size(len: usize) -> io::Result<()> {
    if !(1..=MAX_BYTES).contains(&len) {
        return Err(io::Error::other("Image is empty or exceeds 16 MiB"));
    }
    Ok(())
}

fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(MAX_DECODED_BYTES);
    limits
}

fn pixels(decoder: &impl ImageDecoder) -> io::Result<u64> {
    let (w, h) = decoder.dimensions();
    let count = u64::from(w) * u64::from(h);
    if !(1..=MAX_PIXELS).contains(&count) || decoder.total_bytes() > MAX_DECODED_BYTES {
        return Err(io::Error::other("Invalid or oversized image dimensions"));
    }
    Ok(count)
}

// GPUI retains every GIF and animated WebP frame. Check their combined cost,
// dropping each decoded frame immediately instead of building a second cache.
fn check_frames<'a>(mut decoder: impl AnimationDecoder<'a> + ImageDecoder) -> io::Result<()> {
    decoder.set_limits(limits()).map_err(io::Error::other)?;
    let size = pixels(&decoder)?;
    let mut count = 0;
    for frame in decoder.into_frames() {
        frame.map_err(io::Error::other)?;
        count += 1;
        if count > MAX_FRAMES || count as u64 * size > MAX_PIXELS {
            return Err(io::Error::other("Animated image is too large"));
        }
    }
    if count == 0 {
        return Err(io::Error::other("Image has no frames"));
    }
    Ok(())
}

// A compressed TIFF may grow substantially as PNG. Stop writing at the
// staging limit rather than allocating the entire output before checking it.
struct PngOutput<'a> {
    bytes: &'a mut Vec<u8>,
    overflow: bool,
}

impl io::Write for PngOutput<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.bytes.len().saturating_add(buf.len()) > MAX_BYTES {
            self.overflow = true;
            return Err(io::Error::other("Converted clipboard image exceeds 16 MiB"));
        }
        self.bytes.extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn stage(mut bytes: Vec<u8>, format: ImageFormat) -> io::Result<Attachment> {
    check_size(bytes.len())?;
    if image::guess_format(&bytes).ok() != Some(format) {
        return Err(io::Error::other("Image does not match its declared format"));
    }
    let input = Cursor::new(bytes.as_slice());
    let ext = match format {
        ImageFormat::Gif => {
            check_frames(image::codecs::gif::GifDecoder::new(input).map_err(io::Error::other)?)?;
            "gif"
        }
        ImageFormat::WebP => {
            let mut decoder =
                image::codecs::webp::WebPDecoder::new(input).map_err(io::Error::other)?;
            if decoder.has_animation() {
                check_frames(decoder)?;
            } else {
                decoder.set_limits(limits()).map_err(io::Error::other)?;
                pixels(&decoder)?;
                DynamicImage::from_decoder(decoder).map_err(io::Error::other)?;
            }
            "webp"
        }
        _ => {
            let mut reader = ImageReader::with_format(input, format);
            reader.limits(limits());
            let mut decoder = reader.into_decoder().map_err(io::Error::other)?;
            pixels(&decoder)?;
            let orientation = decoder.orientation().map_err(io::Error::other)?;
            let mut decoded = DynamicImage::from_decoder(decoder).map_err(io::Error::other)?;
            match format {
                ImageFormat::Jpeg => "jpg",
                ImageFormat::Png => "png",
                // Other raster clipboard formats (e.g. BMP or TIFF) become PNG.
                _ => {
                    // Conversion drops orientation metadata. Bake it into
                    // the pixels, matching GPUI's static image decoder.
                    decoded.apply_orientation(orientation);
                    bytes.clear();
                    let mut output = PngOutput {
                        bytes: &mut bytes,
                        overflow: false,
                    };
                    let encoder = image::codecs::png::PngEncoder::new(&mut output);
                    decoded
                        .write_with_encoder(encoder)
                        .map_err(io::Error::other)?;
                    // png can write its final IEND chunk in Drop, where the
                    // encoder cannot propagate a size-limit error.
                    if output.overflow {
                        return Err(io::Error::other("Converted clipboard image exceeds 16 MiB"));
                    }
                    check_size(bytes.len())?;
                    "png"
                }
            }
        }
    };
    Ok(Attachment::new("image", ext, bytes))
}

/// Match actual Markdown destinations, including reference links and edited
/// captions. A stale URL in prose, a code example or a remote URL isn't a link
/// to the staged file. Never use a parsed destination as a filesystem path.
pub fn referenced<'a>(text: &str, pending: &'a [Attachment]) -> Vec<&'a Attachment> {
    if pending.is_empty() {
        return Vec::new();
    }
    let mut remaining: HashMap<_, _> = pending.iter().map(|a| (a.url(), a)).collect();
    let mut result = Vec::new();
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_MATH;
    let mut images = 0usize;
    for event in Parser::new_ext(mdview::markdown::strip_frontmatter(text), options) {
        let dest_url = match event {
            Event::Start(Tag::Image { dest_url, .. }) => {
                images += 1;
                dest_url
            }
            Event::End(TagEnd::Image) => {
                images -= 1;
                continue;
            }
            Event::Start(Tag::Link { dest_url, .. }) => dest_url,
            _ => continue,
        };
        let path = dest_url.split(['?', '#']).next().unwrap_or_default();
        let Ok(url) = percent_encoding::percent_decode_str(path).decode_utf8() else {
            continue;
        };
        let url = url.strip_prefix("./").unwrap_or(&url);
        // An image destination or even a link inside its alt text is not a
        // usable PDF link. Leave it pending for a later ordinary link.
        if images != 0 && remaining.get(url).is_some_and(|a| a.is_pdf()) {
            continue;
        }
        if let Some(asset) = remaining.remove(url) {
            result.push(asset);
            if remaining.is_empty() {
                break;
            }
        }
    }
    result
}

pub fn materialize(note: &Path, text: &str, pending: &[Attachment]) -> io::Result<()> {
    if !note
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
    {
        return Err(io::Error::other("Only .md notes can have attachments"));
    }
    let assets = referenced(text, pending);
    if assets.is_empty() {
        return Ok(());
    }
    if assets.len() > vault::MAX_ATTACHMENTS
        || assets.iter().map(|a| a.len()).sum::<usize>() > MAX_BYTES
    {
        return Err(io::Error::other("Attachments exceed 32 items or 16 MiB"));
    }
    storage::publish(note, &assets)
}
