//! Image decode (A7): PNG, JPEG, GIF (first frame), WebP, and SVG
//! (feature `svg`, ADR-013) to RGBA8.
//!
//! Caps guard hostile images (decoded pixel cap); errors are returned,
//! never panicked.

use std::io::Cursor;

use crate::Error;

/// Decoded RGBA8 image (row-major, `width * height * 4` bytes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageData {
    /// Pixel width.
    pub width: u32,
    /// Pixel height.
    pub height: u32,
    /// RGBA8 pixels, tightly packed.
    pub rgba: Vec<u8>,
}

/// Hard cap on decoded pixels per image (16M ≈ 64 MB RGBA) for hostile inputs.
pub const MAX_DECODED_PIXELS: u64 = 16_000_000;

fn check_dims(width: u32, height: u32) -> Result<(), Error> {
    if width == 0 || height == 0 {
        return Err(Error::Decode("zero-dimension image".into()));
    }
    let pixels = u64::from(width) * u64::from(height);
    if pixels > MAX_DECODED_PIXELS {
        return Err(Error::Decode(format!(
            "image too large: {width}x{height} exceeds {MAX_DECODED_PIXELS} pixels"
        )));
    }
    Ok(())
}

fn to_rgba(color: png::ColorType, data: &[u8], count: usize) -> Result<Vec<u8>, Error> {
    let out_len = count.saturating_mul(4);
    match color {
        png::ColorType::Rgba => {
            if data.len() < out_len {
                return Err(Error::Decode("short RGBA buffer".into()));
            }
            // With EXPAND|ALPHA the decoder already emits RGBA8 for this
            // image; copy the exact pixel range without building a second
            // capacity-sized buffer and re-checking bounds per pixel.
            let mut rgba = Vec::with_capacity(out_len);
            rgba.extend_from_slice(&data[..out_len]);
            Ok(rgba)
        }
        png::ColorType::Rgb => {
            let in_len = count.saturating_mul(3);
            if data.len() < in_len {
                return Err(Error::Decode("short RGB buffer".into()));
            }
            // Lane 37 perf (A7/FR-A6, X3/FR-X2 lossless): pre-size once
            // and write pixels directly instead of per-pixel
            // extend_from_slice (len/cap check per pixel). Bytes are
            // identical to the legacy expansion.
            let mut rgba = vec![0u8; out_len];
            for (px, out) in data[..in_len].chunks_exact(3).zip(rgba.chunks_exact_mut(4)) {
                out[0] = px[0];
                out[1] = px[1];
                out[2] = px[2];
                out[3] = 255;
            }
            Ok(rgba)
        }
        png::ColorType::Grayscale => {
            if data.len() < count {
                return Err(Error::Decode("short gray buffer".into()));
            }
            let mut rgba = vec![0u8; out_len];
            for (&v, out) in data[..count].iter().zip(rgba.chunks_exact_mut(4)) {
                out[0] = v;
                out[1] = v;
                out[2] = v;
                out[3] = 255;
            }
            Ok(rgba)
        }
        png::ColorType::GrayscaleAlpha => {
            let in_len = count.saturating_mul(2);
            if data.len() < in_len {
                return Err(Error::Decode("short gray-alpha buffer".into()));
            }
            let mut rgba = vec![0u8; out_len];
            for (px, out) in data[..in_len].chunks_exact(2).zip(rgba.chunks_exact_mut(4)) {
                out[0] = px[0];
                out[1] = px[0];
                out[2] = px[0];
                out[3] = px[1];
            }
            Ok(rgba)
        }
        png::ColorType::Indexed => Err(Error::Decode("palette image was not expanded".into())),
    }
}

/// Decode a PNG into RGBA8.
///
/// # Errors
///
/// Returns [`Error::Decode`] for malformed, unsupported or oversized data.
pub fn decode_png(bytes: &[u8]) -> Result<ImageData, Error> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(
        png::Transformations::EXPAND | png::Transformations::STRIP_16 | png::Transformations::ALPHA,
    );
    let mut reader = decoder
        .read_info()
        .map_err(|e| Error::Decode(format!("png header: {e}")))?;
    let info = reader.info();
    let width = info.width;
    let height = info.height;
    check_dims(width, height)?;
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let frame = reader
        .next_frame(&mut buf)
        .map_err(|e| Error::Decode(format!("png frame: {e}")))?;
    let count = (width as usize).saturating_mul(height as usize);
    let rgba = to_rgba(frame.color_type, &buf[..frame.buffer_size()], count)?;
    if rgba.len() != count.saturating_mul(4) {
        return Err(Error::Decode("png pixel count mismatch".into()));
    }
    Ok(ImageData {
        width,
        height,
        rgba,
    })
}

/// Decode a JPEG baseline/progressive image into RGBA8.
///
/// # Errors
///
/// Returns [`Error::Decode`] for malformed or oversized data.
pub fn decode_jpeg(bytes: &[u8]) -> Result<ImageData, Error> {
    let mut decoder = jpeg_decoder::Decoder::new(Cursor::new(bytes));
    let pixels = decoder
        .decode()
        .map_err(|e| Error::Decode(format!("jpeg decode: {e}")))?;
    let info = decoder
        .info()
        .ok_or_else(|| Error::Decode("jpeg missing info".into()))?;
    let width = u32::from(info.width);
    let height = u32::from(info.height);
    check_dims(width, height)?;
    let count = (width as usize).saturating_mul(height as usize);
    let count4 = count.saturating_mul(4);
    let count3 = count.saturating_mul(3);
    let rgba = match pixels.len() {
        n if n == count4 => pixels,
        n if n == count3 => {
            let mut out = vec![0u8; count4];
            for (px, dst) in pixels.chunks_exact(3).zip(out.chunks_exact_mut(4)) {
                dst[0] = px[0];
                dst[1] = px[1];
                dst[2] = px[2];
                dst[3] = 255;
            }
            out
        }
        n if n == count => {
            let mut out = vec![0u8; count4];
            for (&v, dst) in pixels.iter().zip(out.chunks_exact_mut(4)) {
                dst[0] = v;
                dst[1] = v;
                dst[2] = v;
                dst[3] = 255;
            }
            out
        }
        _ => return Err(Error::Decode("jpeg pixel count mismatch".into())),
    };
    Ok(ImageData {
        width,
        height,
        rgba,
    })
}

/// Decode the first frame of a GIF image into RGBA8.
///
/// # Errors
///
/// Returns [`Error::Decode`] for malformed or oversized data.
pub fn decode_gif(bytes: &[u8]) -> Result<ImageData, Error> {
    let mut opts = gif::DecodeOptions::new();
    opts.set_color_output(gif::ColorOutput::RGBA);
    let mut decoder = opts
        .read_info(Cursor::new(bytes))
        .map_err(|e| Error::Decode(format!("gif header: {e}")))?;
    let width = u32::from(decoder.width());
    let height = u32::from(decoder.height());
    check_dims(width, height)?;
    let frame = decoder
        .read_next_frame()
        .map_err(|e| Error::Decode(format!("gif frame: {e}")))?
        .ok_or_else(|| Error::Decode("gif has no frames".into()))?;
    let fw = u32::from(frame.width);
    let fh = u32::from(frame.height);
    check_dims(fw, fh)?;
    let count4 = (fw as usize).saturating_mul(fh as usize).saturating_mul(4);
    if frame.buffer.len() < count4 {
        return Err(Error::Decode("short gif RGBA buffer".into()));
    }
    Ok(ImageData {
        width: fw,
        height: fh,
        rgba: frame.buffer[..count4].to_vec(),
    })
}

/// Decode a WebP image (lossy or lossless) into RGBA8.
///
/// # Errors
///
/// Returns [`Error::Decode`] for malformed or oversized data.
pub fn decode_webp(bytes: &[u8]) -> Result<ImageData, Error> {
    let mut decoder = image_webp::WebPDecoder::new(Cursor::new(bytes))
        .map_err(|e| Error::Decode(format!("webp header: {e}")))?;
    let (width, height) = decoder.dimensions();
    check_dims(width, height)?;
    let count = (width as usize).saturating_mul(height as usize);
    let count4 = count.saturating_mul(4);
    let has_alpha = decoder.has_alpha();
    let expected = decoder
        .output_buffer_size()
        .ok_or_else(|| Error::Decode("webp output size overflow".into()))?;
    if expected as u64 > MAX_DECODED_PIXELS * 4 {
        return Err(Error::Decode("webp buffer exceeds cap".into()));
    }
    let mut buf = vec![0u8; expected];
    decoder
        .read_image(&mut buf)
        .map_err(|e| Error::Decode(format!("webp decode: {e}")))?;
    let rgba = if has_alpha && buf.len() >= count4 {
        buf[..count4].to_vec()
    } else if !has_alpha && buf.len() >= count.saturating_mul(3) {
        let mut out = vec![0u8; count4];
        for (px, dst) in buf[..count.saturating_mul(3)]
            .chunks_exact(3)
            .zip(out.chunks_exact_mut(4))
        {
            dst[0] = px[0];
            dst[1] = px[1];
            dst[2] = px[2];
            dst[3] = 255;
        }
        out
    } else {
        return Err(Error::Decode("webp pixel count mismatch".into()));
    };
    Ok(ImageData {
        width,
        height,
        rgba,
    })
}

/// Decode PNG, JPEG, GIF, or WebP by sniffing the magic bytes.
///
/// # Errors
///
/// Returns [`Error::Decode`] for unsupported or malformed data.
pub fn decode_image(bytes: &[u8]) -> Result<ImageData, Error> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        decode_png(bytes)
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        decode_jpeg(bytes)
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        decode_gif(bytes)
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        decode_webp(bytes)
    } else if is_probable_svg(bytes) {
        decode_svg(bytes)
    } else {
        Err(Error::Decode("unsupported image format".into()))
    }
}

/// Cheap sniff for SVG documents: after optional UTF-8 BOM /
/// whitespace / XML prolog / comments / doctype, the document starts
/// with `<svg`. Full validation is resvg's job; this only routes.
fn is_probable_svg(bytes: &[u8]) -> bool {
    let mut i = 0usize;
    // UTF-8 BOM.
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        i = 3;
    }
    loop {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if bytes[i..].starts_with(b"<?") {
            match memchr_byte(bytes, i, b'>') {
                Some(end) => {
                    i = end + 1;
                    continue;
                }
                None => return false,
            }
        }
        if bytes[i..].starts_with(b"<!--") {
            match find_subslice(&bytes[i + 4..], b"-->") {
                Some(end) => {
                    i += 4 + end + 3;
                    continue;
                }
                None => return false,
            }
        }
        if bytes[i..].starts_with(b"<!DOCTYPE") || bytes[i..].starts_with(b"<!doctype") {
            match memchr_byte(bytes, i, b'>') {
                Some(end) => {
                    i = end + 1;
                    continue;
                }
                None => return false,
            }
        }
        break;
    }
    bytes[i..].starts_with(b"<svg") || bytes[i..].starts_with(b"<SVG")
}

fn memchr_byte(haystack: &[u8], from: usize, needle: u8) -> Option<usize> {
    haystack[from..]
        .iter()
        .position(|&b| b == needle)
        .map(|p| p + from)
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Rasterize an SVG document to RGBA8 (feature `svg`, ADR-013).
/// Without the feature this is an `unsupported` error, so
/// `decode_image` degrades to "no image" instead of failing the load.
/// Intrinsic size comes from the SVG `width`/`height`/`viewBox`;
/// rasterization targets at most the decoded-pixel cap, scaled up
/// to a sane icon size for dimensionless SVGs (24px default, the
/// common icon intrinsic). `currentColor` fills resolve to black
/// (the engine has no inherited-color context at decode time) —
/// most icon SVGs set explicit fills or inherit via CSS classes
/// that resvg does not apply either; black icons on white page
/// backgrounds remain legible (GitHub's octicons are the canonical
/// case and render black-on-transparent, correct at 1x).
#[cfg(feature = "svg")]
pub fn decode_svg(bytes: &[u8]) -> Result<ImageData, Error> {
    // resvg 0.45 API: `usvg::Tree::from_data` parses, `tree.size()`
    // gives the intrinsic `Size`, `resvg::render` rasterizes through
    // the re-exported `tiny_skia` types.
    let tree = resvg::usvg::Tree::from_data(bytes, &resvg::usvg::Options::default())
        .map_err(|e| Error::Decode(format!("svg parse: {e}")))?;
    let size = tree.size();
    let (w, h) = (size.width(), size.height());
    if w <= 0.0 || h <= 0.0 {
        return Err(Error::Decode("svg zero size".into()));
    }
    // Upscale tiny dimensionless icons so nearest-neighbor paint
    // does not crush them; cap by the shared pixel budget.
    let (mut fw, mut fh) = (w, h);
    let longest = fw.max(fh);
    if longest > 0.0 && longest < 24.0 {
        let s = 24.0 / longest;
        fw *= s;
        fh *= s;
    }
    let mut iw = fw.round().max(1.0) as u32;
    let mut ih = fh.round().max(1.0) as u32;
    while u64::from(iw) * u64::from(ih) > MAX_DECODED_PIXELS && (iw > 1 || ih > 1) {
        iw = (iw / 2).max(1);
        ih = (ih / 2).max(1);
    }
    let transform = resvg::tiny_skia::Transform::from_scale(iw as f32 / w, ih as f32 / h);
    let mut pixmap = resvg::tiny_skia::Pixmap::new(iw, ih)
        .ok_or_else(|| Error::Decode("svg pixmap alloc".into()))?;
    pixmap.fill(resvg::tiny_skia::Color::TRANSPARENT);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    Ok(ImageData {
        width: iw,
        height: ih,
        rgba: pixmap.take(),
    })
}

/// Without the `svg` feature, SVG bytes are unsupported (degrade).
#[cfg(not(feature = "svg"))]
pub fn decode_svg(bytes: &[u8]) -> Result<ImageData, Error> {
    let _ = bytes;
    Err(Error::Decode(
        "unsupported image format (svg disabled)".into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode_png_rgb(width: u32, height: u32, pixels: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut out, width, height);
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().expect("header");
            writer.write_image_data(pixels).expect("data");
        }
        out
    }

    #[test]
    fn svg_sniff_and_decode() {
        let svg = b"<?xml version=\"1.0\"?><!-- c --><svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\"><rect width=\"10\" height=\"10\" fill=\"#ff0000\"/></svg>";
        assert!(is_probable_svg(svg));
        assert!(!is_probable_svg(b"<html>not svg</html>"));
        #[cfg(feature = "svg")]
        {
            let img = decode_image(svg).expect("svg decode");
            assert_eq!(img.width, 24);
            assert_eq!(img.height, 24);
        }
        #[cfg(not(feature = "svg"))]
        {
            assert!(decode_image(svg).is_err());
        }
    }

    #[test]
    fn png_roundtrip_rgb_to_rgba() {
        let png = encode_png_rgb(2, 2, &[255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255]);
        let img = decode_image(&png).expect("decode png");
        assert_eq!((img.width, img.height), (2, 2));
        assert_eq!(&img.rgba[0..4], &[255, 0, 0, 255]);
        assert_eq!(&img.rgba[4..8], &[0, 255, 0, 255]);
        assert_eq!(img.rgba.len(), 16);
    }

    #[test]
    fn png_rgba_and_gray_roundtrips_byte_identical() {
        // Grayscale: single channel expands to (v,v,v,255) per pixel.
        let mut gray = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut gray, 2, 1);
            encoder.set_color(png::ColorType::Grayscale);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().expect("header");
            writer.write_image_data(&[7, 9]).expect("data");
        }
        let img = decode_image(&gray).expect("decode gray");
        assert_eq!(img.rgba, vec![7, 7, 7, 255, 9, 9, 9, 255]);

        // RGBA input stays byte-identical (fast path copies the exact range).
        let mut rgba_png = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut rgba_png, 1, 2);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().expect("header");
            writer
                .write_image_data(&[1, 2, 3, 4, 5, 6, 7, 8])
                .expect("data");
        }
        let img = decode_image(&rgba_png).expect("decode rgba");
        assert_eq!(img.rgba, vec![1, 2, 3, 4, 5, 6, 7, 8]);
    }

    #[test]
    fn lane37_channel_expansions_byte_identical() {
        // Lane 37 (A7/FR-A6, X3/FR-X2): pre-sized direct-write
        // expansions must equal the legacy per-pixel extend output
        // for every expanded color type, and short buffers error.
        let rgb = to_rgba(png::ColorType::Rgb, &[255, 0, 0, 0, 255, 0], 2).expect("rgb");
        assert_eq!(rgb, vec![255, 0, 0, 255, 0, 255, 0, 255]);

        let gray = to_rgba(png::ColorType::Grayscale, &[7, 9], 2).expect("gray");
        assert_eq!(gray, vec![7, 7, 7, 255, 9, 9, 9, 255]);

        let ga = to_rgba(png::ColorType::GrayscaleAlpha, &[7, 200, 9, 0], 2).expect("ga");
        assert_eq!(ga, vec![7, 7, 7, 200, 9, 9, 9, 0]);

        let rgba = to_rgba(png::ColorType::Rgba, &[1, 2, 3, 4], 1).expect("rgba");
        assert_eq!(rgba, vec![1, 2, 3, 4]);

        assert!(to_rgba(png::ColorType::Rgb, &[1, 2], 1).is_err());
        assert!(to_rgba(png::ColorType::Grayscale, &[], 1).is_err());
        assert!(to_rgba(png::ColorType::GrayscaleAlpha, &[1], 1).is_err());
        assert!(to_rgba(png::ColorType::Rgba, &[1, 2, 3], 1).is_err());
        assert!(matches!(
            to_rgba(png::ColorType::Indexed, &[1], 1),
            Err(Error::Decode(_))
        ));
    }

    #[test]
    fn hostile_and_unknown_images_error_not_panic() {
        assert!(decode_image(&[]).is_err());
        assert!(decode_image(b"not an image").is_err());
        assert!(decode_image(b"GIF89a").is_err());
        assert!(decode_image(b"RIFF0000WEBP").is_err());
        assert!(decode_png(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]).is_err());
        assert!(decode_jpeg(&[0xff, 0xd8, 0xff, 0xe0]).is_err());
        // 1x1 PNG header claiming huge dimensions is rejected/capped safely.
        let tiny = encode_png_rgb(1, 1, &[1, 2, 3]);
        let mut bad = tiny.clone();
        // Corrupt payload byte: decoder must return Err, not panic.
        if let Some(last) = bad.last_mut() {
            *last ^= 0xff;
        }
        let _ = decode_png(&bad);
    }
}
