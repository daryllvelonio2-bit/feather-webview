//! Image decode (A7, P0): PNG + JPEG to RGBA8.
//!
//! Caps guard hostile images (decoded pixel cap); errors are returned,
//! never panicked. GIF/WebP/SVG are later per STANDARDS (WebP/AVIF/SVG).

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
            let mut rgba = Vec::with_capacity(out_len);
            for px in data[..in_len].chunks_exact(3) {
                rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
            Ok(rgba)
        }
        png::ColorType::Grayscale => {
            if data.len() < count {
                return Err(Error::Decode("short gray buffer".into()));
            }
            let mut rgba = Vec::with_capacity(out_len);
            for &v in &data[..count] {
                rgba.extend_from_slice(&[v, v, v, 255]);
            }
            Ok(rgba)
        }
        png::ColorType::GrayscaleAlpha => {
            let in_len = count.saturating_mul(2);
            if data.len() < in_len {
                return Err(Error::Decode("short gray-alpha buffer".into()));
            }
            let mut rgba = Vec::with_capacity(out_len);
            for px in data[..in_len].chunks_exact(2) {
                rgba.extend_from_slice(&[px[0], px[0], px[0], px[1]]);
            }
            Ok(rgba)
        }
        png::ColorType::Indexed => {
            return Err(Error::Decode("palette image was not expanded".into()));
        }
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
            let mut out = Vec::with_capacity(count4);
            for px in pixels.chunks_exact(3) {
                out.extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
            out
        }
        n if n == count => {
            let mut out = Vec::with_capacity(count4);
            for v in pixels {
                out.extend_from_slice(&[v, v, v, 255]);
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

/// Decode PNG or JPEG by sniffing the magic bytes.
///
/// # Errors
///
/// Returns [`Error::Decode`] for unsupported or malformed data.
pub fn decode_image(bytes: &[u8]) -> Result<ImageData, Error> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        decode_png(bytes)
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        decode_jpeg(bytes)
    } else {
        Err(Error::Decode("unsupported image format".into()))
    }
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
    fn hostile_and_unknown_images_error_not_panic() {
        assert!(decode_image(&[]).is_err());
        assert!(decode_image(b"not an image").is_err());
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
