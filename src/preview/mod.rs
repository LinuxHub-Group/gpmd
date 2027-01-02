//! Read-only files use the document canvas, never a note snapshot or editor.
//! Only the active preview retains content. All decoding happens on a worker.
mod raster;
mod svg;

use super::*;
use image::ImageFormat;
use mdview::highlight::Language;
use std::io;

const MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_LINE: usize = 64 * 1024;

pub(super) enum Kind {
    Text(&'static str),
    Image(raster::Raster),
    Unsupported(&'static str),
}

pub(super) struct Opened {
    pub(super) kind: Kind,
    pub(super) parsed: LoadedDocument,
}

pub(super) fn read(path: &Path, font: f32, width: f32) -> io::Result<Opened> {
    let (kind, source) = match vault::read_preview_bytes(path, MAX_BYTES) {
        Ok(bytes) => decode(path, bytes),
        Err(e) if e.kind() == io::ErrorKind::FileTooLarge => {
            Err("This file exceeds the 32 MiB preview limit.")
        }
        Err(e) => return Err(e),
    }
    .unwrap_or_else(|reason| (Kind::Unsupported(reason), String::new()));
    let language = match kind {
        Kind::Text(label) if label != "Text" => Some(label),
        _ => None,
    };
    let (doc, lines) = markdown::literal_text(source, language);
    let estimated_item_height = doc.estimate_mean_block_height(font, width);
    Ok(Opened {
        kind,
        parsed: LoadedDocument {
            doc: Arc::new(doc),
            lines: Arc::new(lines),
            estimated_item_height,
            outline: Arc::default(),
            heading_anchors: Arc::default(),
        },
    })
}

fn decode(path: &Path, bytes: Vec<u8>) -> Result<(Kind, String), &'static str> {
    use ImageFormat::{Bmp, Gif, Jpeg, Png, WebP};
    let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("");
    let image_name = matches!(
        ext.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp"
    );
    // Trust the bytes, not an extension. BMP's two-byte magic alone is also
    // a plausible prefix for source text (e.g. BMP280 register definitions).
    if let Ok(format @ (Png | Jpeg | Gif | WebP | Bmp)) = image::guess_format(&bytes) {
        if format != Bmp || image_name || bytes.contains(&0) {
            return raster::decode(&bytes, format)
                .map(|image| (Kind::Image(image), String::new()))
                .map_err(|_| "Invalid image or above the image preview limits.");
        }
    }
    if image_name {
        return Err("This image could not be decoded.");
    }
    if bytes.starts_with(b"%PDF-") || ext.eq_ignore_ascii_case("pdf") {
        return Err("Open this PDF in your default viewer.");
    }
    let text = decode_text(bytes).ok_or("Binary data or unsupported text encoding.")?;
    let svg_file = ext.eq_ignore_ascii_case("svg");
    if svg_file {
        if let Some(image) = svg::decode(&text) {
            return Ok((Kind::Image(image), String::new()));
        }
    }
    if text.split('\n').any(|line| line.len() > MAX_LINE) {
        return Err("A line exceeds the 64 KiB text preview limit.");
    }
    let label = if svg_file {
        "SVG source"
    } else {
        Language::from_info(ext).display_name()
    };
    Ok((Kind::Text(label), text))
}

fn decode_text(bytes: Vec<u8>) -> Option<String> {
    let mut text = if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        let word = if bytes[0] == 0xff {
            u16::from_le_bytes
        } else {
            u16::from_be_bytes
        };
        let (pairs, rest) = bytes[2..].as_chunks::<2>();
        if !rest.is_empty() {
            return None;
        }
        let mut output = String::new();
        for ch in char::decode_utf16(pairs.iter().copied().map(word)) {
            output.push(ch.ok()?);
            if output.len() > MAX_BYTES {
                return None;
            }
        }
        output
    } else {
        let mut text = String::from_utf8(bytes).ok()?;
        if text.starts_with('\u{feff}') {
            text.drain(..3);
        }
        text
    };
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
    {
        return None;
    }
    if text.contains('\r') {
        text = text.replace("\r\n", "\n").replace('\r', "\n");
    }
    Some(text)
}

/// Fit the decoded frame to the actual viewport. An `img` element's intrinsic
/// aspect ratio can otherwise make portrait photos taller than the canvas.
pub(super) fn image_view(image: Arc<gpui::RenderImage>) -> AnyElement {
    div()
        .size_full()
        .p(px(12.))
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, (), window, _| {
                    if bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
                        return;
                    }
                    let fit = gpui::ObjectFit::ScaleDown.get_bounds(bounds, image.size(0));
                    if let Err(e) =
                        window.paint_image(bounds, fit, Corners::default(), image, 0, false)
                    {
                        eprintln!("Could not paint image preview: {e}");
                    }
                },
            )
            .size_full(),
        )
        .into_any_element()
}

impl MdViewApp {
    pub(super) fn has_text_canvas(&self) -> bool {
        matches!(self.preview, None | Some(Kind::Text(_)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_source_is_chunked_searchable_and_never_interpreted_as_markdown() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().canonicalize().unwrap().join("驱动.H");
        let raw = "\u{feff}# 标题\r\n```mermaid\r\n![img](file.png)\r\n```\r\n".to_string()
            + &"\tint motor;\r\n".repeat(260);
        std::fs::write(&path, &raw).unwrap();
        let opened = read(&path, 14., 800.).unwrap();
        assert!(matches!(opened.kind, Kind::Text("C")));
        assert!(opened.parsed.outline.is_empty());
        assert_eq!(opened.parsed.lines.as_slice(), [1, 129, 257]);
        let blocks = &opened.parsed.doc.blocks;
        assert!(blocks.iter().all(|b| matches!(b, Block::CodeBlock(_))));
        let Block::CodeBlock(first) = &blocks[0] else {
            unreachable!()
        };
        assert_eq!(first.copy_text().as_ref(), raw[3..].replace("\r\n", "\n"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), raw);
    }

    #[test]
    fn guarded_preview_routes_images_and_fallbacks_without_parsing_text() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().canonicalize().unwrap();
        let path = dir.join("scope.dat");
        std::fs::write(&path, include_bytes!("../../assets/icon.png")).unwrap();
        let file = read(&path, 14., 800.).unwrap();
        assert!(matches!(file.kind, Kind::Image(_)));
        assert!(file.parsed.doc.blocks.is_empty());
        std::fs::write(&path, b"\0\x01\x02").unwrap();
        assert!(matches!(
            read(&path, 14., 800.).unwrap().kind,
            Kind::Unsupported(_)
        ));
        std::fs::File::create(&path)
            .unwrap()
            .set_len(MAX_BYTES as u64 + 1)
            .unwrap();
        assert!(matches!(
            read(&path, 14., 800.).unwrap().kind,
            Kind::Unsupported(_)
        ));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    }

    #[test]
    fn detect_text_by_content_and_reject_unsafe_or_unbounded_input() {
        for name in ["notes.TXT", "Makefile", ".env", "part.xyz"] {
            let (kind, text) = decode(Path::new(name), b"BMP280\rtest".to_vec()).unwrap();
            assert!(matches!(kind, Kind::Text("Text")));
            assert_eq!(text, "BMP280\ntest");
        }
        assert_eq!(decode_text(vec![255, 254, 0x2d, 0x4e]).unwrap(), "中");
        assert_eq!(decode_text(vec![254, 255, 0x4e, 0x2d]).unwrap(), "中");
        for bytes in [
            b"abc\0def".to_vec(),
            vec![255],
            vec![255, 254, 0],
            vec![254, 255, 216, 0],
            b"%PDF-1.7".to_vec(),
            vec![b'a'; MAX_LINE + 1],
        ] {
            assert!(decode(Path::new("test.txt"), bytes).is_err());
        }
        assert!(decode(Path::new("bad.png"), b"invalid".to_vec()).is_err());
        assert!(decode(Path::new("empty.txt"), Vec::new())
            .unwrap()
            .1
            .is_empty());
    }
}
