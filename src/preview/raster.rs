//! Single-frame raster previews. Call `decode` on the background executor.

use gpui::RenderImage;
use image::{
    metadata::Orientation, DynamicImage, Frame, ImageDecoder, ImageFormat, ImageReader, Limits,
};
use std::io::{self, Cursor};
use std::sync::Arc;

const MAX_EDGE: u32 = 8192;
const MAX_PIXELS: u64 = 16_000_000;
const GPU_EDGE: u32 = 4096;

pub(in crate::app) struct Raster {
    pub(in crate::app) image: Arc<RenderImage>,
    // Oriented source dimensions, before scaling the texture.
    pub(in crate::app) width: u32,
    pub(in crate::app) height: u32,
}

pub(super) fn decode(bytes: &[u8], format: ImageFormat) -> io::Result<Raster> {
    use ImageFormat::{Bmp, Gif, Jpeg, Png, WebP};
    if bytes.len() > 32 * 1024 * 1024
        || !matches!(format, Png | Jpeg | Gif | WebP | Bmp)
        || image::guess_format(bytes).ok() != Some(format)
    {
        return Err(io::Error::other(
            "Unsupported, oversized or mismatched image",
        ));
    }

    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_EDGE);
    limits.max_image_height = Some(MAX_EDGE);
    limits.max_alloc = Some(128 * 1024 * 1024);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits.clone());
    let mut decoder = reader.into_decoder().map_err(io::Error::other)?;
    let (w, h) = decoder.dimensions();
    if !(1..=MAX_PIXELS).contains(&(u64::from(w) * u64::from(h))) {
        return Err(io::Error::other("Invalid image dimensions or over 16 MP"));
    }
    // Unlike ImageReader::decode, into_decoder doesn't budget the output buffer.
    limits
        .reserve(decoder.total_bytes())
        .map_err(io::Error::other)?;
    if format == Gif {
        // A partial first frame may need its own buffer. Never exceed the canvas.
        limits.max_alloc = Some(decoder.total_bytes());
    }
    decoder.set_limits(limits).map_err(io::Error::other)?;
    let orientation = if format == WebP {
        webp_orientation(bytes, (w, h)).ok_or_else(|| io::Error::other("Invalid WebP chunks"))?
    } else {
        decoder.orientation().map_err(io::Error::other)?
    };

    // The static decoder reads only the first GIF/WebP frame or PNG default image.
    let decoded = DynamicImage::from_decoder(decoder).map_err(io::Error::other)?;
    let mut oriented = DynamicImage::ImageRgba8(decoded.into_rgba8());
    oriented.apply_orientation(orientation);
    let (width, height) = (oriented.width(), oriented.height());
    let mut pixels = oriented.into_rgba8();
    if width.max(height) > GPU_EDGE {
        // Filter premultiplied colors so invisible RGB doesn't bleed into edges.
        // thumbnail avoids resize's full-width floating-point intermediate.
        for pixel in pixels.as_chunks_mut::<4>().0 {
            let alpha = u16::from(pixel[3]);
            for c in &mut pixel[..3] {
                *c = ((u16::from(*c) * alpha + 127) / 255) as u8;
            }
        }
        pixels = DynamicImage::ImageRgba8(pixels)
            .thumbnail(GPU_EDGE, GPU_EDGE)
            .into_rgba8();
        for pixel in pixels.as_chunks_mut::<4>().0 {
            gpui::swap_rgba_pa_to_bgra(pixel);
        }
    } else {
        // GPUI's decode_static_image_from_decoder uses straight-alpha BGRA.
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
    }
    Ok(Raster {
        image: Arc::new(RenderImage::new(smallvec::smallvec![Frame::new(pixels)])),
        width,
        height,
    })
}

// image-webp 0.2.5 allocates EXIF from the declared chunk length and decodes
// lossy VP8 planes before comparing their size to the extended canvas/frame.
// Borrow metadata instead and verify those dimensions before pixel decoding.
fn webp_orientation(bytes: &[u8], canvas: (u32, u32)) -> Option<Orientation> {
    fn chunk<'a>(input: &mut &'a [u8]) -> Option<(&'a [u8], &'a [u8])> {
        let (header, rest) = input.split_first_chunk::<8>()?;
        let len = u32::from_le_bytes(header[4..].try_into().ok()?) as usize;
        let (data, rest) = rest.split_at_checked(len)?;
        *input = rest.get(len % 2..)?;
        Some((&header[..4], data))
    }

    let mut chunks = bytes.get(12..)?;
    let mut orientation = Orientation::NoTransforms;
    let mut first_frame = true;
    while !chunks.is_empty() {
        let (mut tag, mut data) = chunk(&mut chunks)?;
        let mut expected = canvas;
        if tag == b"EXIF" {
            let exif = data.strip_prefix(b"Exif\0\0").unwrap_or(data);
            orientation = Orientation::from_exif_chunk(exif).unwrap_or(Orientation::NoTransforms);
        } else if tag == b"ANMF" && first_frame {
            first_frame = false;
            let (header, mut frame) = data.split_first_chunk::<16>()?;
            let edge =
                |i: usize| 1 + u32::from_le_bytes([header[i], header[i + 1], header[i + 2], 0]);
            expected = (edge(6), edge(9));
            if expected.0 > canvas.0 || expected.1 > canvas.1 {
                return None;
            }
            (tag, data) = chunk(&mut frame)?;
            if tag == b"ALPH" {
                (tag, data) = chunk(&mut frame)?;
                if tag != b"VP8 " {
                    return None;
                }
            }
        }
        if tag == b"VP8 " {
            let &[a, b, c, d] = data.get(6..)?.first_chunk::<4>()?;
            let edge = |lo, hi| u32::from(u16::from_le_bytes([lo, hi]) & 0x3fff);
            if (edge(a, b), edge(c, d)) != expected {
                return None;
            }
        }
    }
    Some(orientation)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageEncoder, ImageFormat::*, Rgba, RgbaImage};

    fn encode(image: RgbaImage, format: ImageFormat) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(image)
            .write_to(&mut out, format)
            .unwrap();
        out.into_inner()
    }

    #[test]
    fn supported_formats_and_straight_bgra() {
        for format in [Png, Jpeg, Gif, WebP, Bmp] {
            let bytes = encode(RgbaImage::from_pixel(3, 2, Rgba([220, 42, 9, 255])), format);
            let raster = decode(&bytes, format).unwrap();
            assert_eq!((raster.width, raster.height), (3, 2));
            assert_eq!(raster.image.frame_count(), 1);
            let pixel = &raster.image.as_bytes(0).unwrap()[..4];
            assert!(pixel[0] < 20 && pixel[2] > 200 && pixel[3] == 255);
        }
        let bytes = encode(RgbaImage::from_pixel(1, 1, Rgba([240, 80, 20, 64])), Png);
        let raster = decode(&bytes, Png).unwrap();
        assert_eq!(raster.image.as_bytes(0).unwrap(), &[20, 80, 240, 64]);
    }

    #[test]
    fn only_the_first_animation_frame_is_displayed() {
        let frames =
            [[255, 0, 0, 255], [0, 0, 255, 255]].map(|p| RgbaImage::from_pixel(1, 1, Rgba(p)));
        let mut gif = Vec::new();
        image::codecs::gif::GifEncoder::new(&mut gif)
            .encode_frames(frames.clone().map(Frame::new))
            .unwrap();

        // Wrap two lossless bitstreams in a 1x1 animated WebP container.
        let mut webp = b"RIFF....WEBPVP8X\x0a\0\0\0\x12".to_vec();
        webp.extend([0; 9]);
        webp.extend(b"ANIM\x06\0\0\0\0\0\0\0\0\0");
        for frame in frames {
            let encoded = encode(frame, WebP);
            let chunk = &encoded[12..];
            webp.extend(b"ANMF");
            webp.extend((16 + chunk.len() as u32).to_le_bytes());
            webp.extend([0; 16]);
            webp.extend(chunk);
        }
        let size = webp.len() as u32 - 8;
        webp[4..8].copy_from_slice(&size.to_le_bytes());
        for (bytes, format) in [(gif, Gif), (webp, WebP)] {
            let raster = decode(&bytes, format).unwrap();
            assert_eq!(raster.image.frame_count(), 1);
            assert_eq!(raster.image.as_bytes(0).unwrap(), &[0, 0, 255, 255]);
        }
    }

    #[test]
    fn orientation_and_downsampling_preserve_source_size_and_alpha_edges() {
        let mut bytes = Vec::new();
        let mut encoder = image::codecs::png::PngEncoder::new(&mut bytes);
        // Little-endian TIFF with a single orientation entry: 90 degrees CW.
        encoder
            .set_exif_metadata(
                b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0".to_vec(),
            )
            .unwrap();
        let pixels = [255, 0, 0, 255, 0, 0, 255, 0].repeat(4096);
        encoder
            .write_image(&pixels, 8192, 1, image::ExtendedColorType::Rgba8)
            .unwrap();
        let raster = decode(&bytes, Png).unwrap();
        assert_eq!((raster.width, raster.height), (1, 8192));
        assert_eq!(raster.image.size(0).height.0, 4096);
        let pixel = &raster.image.as_bytes(0).unwrap()[..4];
        assert!(matches!(pixel, [0, 0, 254..=255, 128]));
    }

    #[test]
    fn rejects_invalid_mismatched_and_oversized_images() {
        assert!(decode(b"<svg/>", Png).is_err());
        assert!(decode(b"\x89PNG\r\n\x1a\n", Png).is_err());
        assert!(decode(b"P6\n1 1\n255\nabc", Pnm).is_err());
        let mut gif = encode(RgbaImage::new(1, 1), Gif);
        assert!(decode(&gif, Jpeg).is_err());
        // Change only the logical canvas; the compressed first frame stays tiny.
        for (w, h) in [(0u16, 1u16), (8193, 1), (1, 8193), (4001, 4000)] {
            gif[6..8].copy_from_slice(&w.to_le_bytes());
            gif[8..10].copy_from_slice(&h.to_le_bytes());
            assert!(decode(&gif, Gif).is_err());
        }
    }

    #[test]
    fn rejects_unbounded_webp_chunks_and_conflicting_vp8_dimensions() {
        let truncated = b"RIFF....WEBPEXIF\xff\xff\xff\xff";
        assert!(webp_orientation(truncated, (1, 1)).is_none());
        let vp8 = b"RIFF....WEBPVP8 \x0a\0\0\0\0\0\0\x9d\x01\x2a\x01\0\x02\0";
        assert!(webp_orientation(vp8, (1, 2)).is_some());
        assert!(webp_orientation(vp8, (1, 1)).is_none());
    }
}
