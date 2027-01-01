//! A single, bounded, read-only snapshot per keyboard paste. Never request
//! file lists, shell objects, clipboard metadata or embedded OLE objects.

use super::formats::{bmp, Format, Text};
use super::{clipboard_format, Paste, MAX_BYTES};
use gpui::{Image, ImageFormat};
use windows_sys::core::w;
use windows_sys::Win32::System::{
    DataExchange::{
        CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
        RegisterClipboardFormatW,
    },
    Memory::{GlobalLock, GlobalSize, GlobalUnlock},
    Ole::{CF_DIB, CF_DIBV5, CF_UNICODETEXT},
};

pub(super) fn read(plain: bool) -> Option<Paste> {
    let clip = Clipboard::open()?;
    let text = Text::capture(plain, |format, limit| clip.text(format, limit));
    let image = if !plain && text.needs_image() {
        clip.image()
    } else {
        None
    };
    drop(clip);
    text.resolve()
        .map(Paste::Text)
        .or_else(|| image.map(Paste::Image))
}

struct Clipboard;

impl Clipboard {
    fn open() -> Option<Self> {
        // SAFETY: null is valid for a read-only clipboard client. No retries,
        // timers or sleeps when another application has the clipboard open.
        (unsafe { OpenClipboard(std::ptr::null_mut()) } != 0).then(|| Self)
    }

    fn text(&self, format: Format, limit: usize) -> Option<Vec<u8>> {
        let names: &[_] = match format {
            Format::Markdown => &[
                w!("text/markdown"),
                w!("text/markdown;charset=utf-8"),
                w!("text/x-markdown"),
                w!("Markdown"),
            ],
            Format::Html => &[w!("HTML Format")],
            Format::Tsv => &[w!("text/tab-separated-values"), w!("text/tsv")],
            Format::Unicode => return self.bytes(CF_UNICODETEXT.into(), limit),
            Format::Utf8 => &[w!("text/plain;charset=utf-8"), w!("text/plain")],
        };
        names.iter().find_map(|&name| {
            // SAFETY: w! provides a static NUL-terminated UTF-16 string.
            self.bytes(unsafe { RegisterClipboardFormatW(name) }, limit)
        })
    }

    fn image(&self) -> Option<Image> {
        // Prefer the original compressed image to a synthesized bitmap.
        let mut advertised = false;
        for (name, format) in [
            (w!("PNG"), ImageFormat::Png),
            (w!("image/png"), ImageFormat::Png),
            (w!("GIF"), ImageFormat::Gif),
            (w!("JFIF"), ImageFormat::Jpeg),
            (w!("image/jpeg"), ImageFormat::Jpeg),
            (w!("image/webp"), ImageFormat::Webp),
        ] {
            // SAFETY: all names above are NUL-terminated static strings.
            let id = unsafe { RegisterClipboardFormatW(name) };
            if let Some(bytes) = self.bytes(id, MAX_BYTES) {
                advertised = true;
                if image::guess_format(&bytes).ok() == clipboard_format(format) {
                    return Some(Image::from_bytes(format, bytes));
                }
            }
        }
        for id in [CF_DIBV5, CF_DIB] {
            if let Some(dib) = self.bytes(id.into(), MAX_BYTES) {
                advertised = true;
                if let Some(bytes) = bmp(&dib) {
                    return Some(Image::from_bytes(ImageFormat::Bmp, bytes));
                }
            }
        }
        // Report rejected image-only pastes through the existing worker path
        // without ever allocating an oversized image just to show an error.
        advertised.then(Image::empty)
    }

    /// Only called for HGLOBAL-based formats. Preserve the distinction between
    /// absent and advertised but unreadable (e.g. a huge HTML table).
    fn bytes(&self, format: u32, limit: usize) -> Option<Vec<u8>> {
        // SAFETY: Clipboard stays open on this thread. The OS owns the handle;
        // never free it. GlobalSize bounds the copy, GlobalLock keeps the
        // allocation fixed and no borrowed memory escapes the lock.
        unsafe {
            if format == 0 || IsClipboardFormatAvailable(format) == 0 {
                return None;
            }
            let handle = GetClipboardData(format);
            if handle.is_null() {
                return Some(Vec::new());
            }
            let len = GlobalSize(handle);
            if !(1..=limit).contains(&len) {
                return Some(Vec::new());
            }
            let ptr = GlobalLock(handle);
            if ptr.is_null() {
                return Some(Vec::new());
            }
            let bytes = std::slice::from_raw_parts(ptr.cast::<u8>(), len).to_vec();
            GlobalUnlock(handle);
            Some(bytes)
        }
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        // SAFETY: paired with the successful OpenClipboard in open().
        unsafe { CloseClipboard() };
    }
}
