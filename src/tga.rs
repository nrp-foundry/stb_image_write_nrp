//! The TGA writer (`stbi_write_tga_core`).

use alloc::vec::Vec;

use crate::{Channels, Image, ImageError, TgaOptions, WriteOptions};

/// The largest width or height a TGA file header can record (`65,535`, `u16::MAX`).
pub const MAX_TGA_DIMENSION: u32 = u16::MAX as u32;

/// Builds the 18-byte TGA header (`stbiw__writef(s, "111 221 2222 11", ...)`).
fn tga_header(image: &Image, rle: bool) -> [u8; 18] {
    let comp = image.channels.count();
    let has_alpha = image.channels.has_alpha();
    let colorbytes = if has_alpha { comp - 1 } else { comp };
    let base_format: u8 = if colorbytes < 2 { 3 } else { 2 };
    let image_type = if rle { base_format + 8 } else { base_format };

    let mut hdr = [0u8; 18];
    hdr[2] = image_type;
    hdr[12..14].copy_from_slice(&(image.width as u16).to_le_bytes());
    hdr[14..16].copy_from_slice(&(image.height as u16).to_le_bytes());
    hdr[16] = (comp * 8) as u8;
    hdr[17] = if has_alpha { 8 } else { 0 };
    hdr
}

/// Appends one pixel in TGA channel order (grey, grey-alpha, BGR, or BGRA).
#[inline]
fn push_tga_pixel(out: &mut Vec<u8>, pixel: &[u8], channels: Channels) {
    match channels {
        Channels::Grey => out.push(pixel[0]),
        Channels::GreyAlpha => out.extend_from_slice(&[pixel[0], pixel[1]]),
        Channels::Rgb => out.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]),
        Channels::Rgba => out.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]),
    }
}

/// Encodes one uncompressed TGA row into `out`.
fn encode_tga_row_raw(out: &mut Vec<u8>, src_row: &[u8], channels: Channels) {
    match channels {
        Channels::Grey | Channels::GreyAlpha => out.extend_from_slice(src_row),
        Channels::Rgb => {
            for px in src_row.as_chunks::<3>().0 {
                out.extend_from_slice(&[px[2], px[1], px[0]]);
            }
        }
        Channels::Rgba => {
            for px in src_row.as_chunks::<4>().0 {
                out.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
            }
        }
    }
}

/// Encodes one RLE TGA row into `out`, matching `stbi_write_tga_core` byte for byte.
fn encode_tga_row_rle(out: &mut Vec<u8>, src_row: &[u8], width: usize, channels: Channels) {
    let comp = channels.count();
    let pixel_at = |idx: usize| &src_row[idx * comp..(idx + 1) * comp];

    let mut i = 0;
    while i < width {
        let begin = pixel_at(i);
        let mut diff = true;
        let mut len = 1usize;

        if i + 1 < width {
            len = 2;
            diff = begin != pixel_at(i + 1);
            if diff {
                let mut prev = i;
                let mut k = i + 2;
                while k < width && len < 128 {
                    if pixel_at(prev) == pixel_at(k) {
                        len -= 1;
                        break;
                    }
                    prev += 1;
                    len += 1;
                    k += 1;
                }
            } else {
                let mut k = i + 2;
                while k < width && len < 128 {
                    if begin == pixel_at(k) {
                        len += 1;
                    } else {
                        break;
                    }
                    k += 1;
                }
            }
        }

        if diff {
            out.push((len - 1) as u8);
            for k in 0..len {
                push_tga_pixel(out, pixel_at(i + k), channels);
            }
        } else {
            out.push(((len - 1) as u8) | 0x80);
            push_tga_pixel(out, begin, channels);
        }
        i += len;
    }
}

/// The bytes of a `.tga` file of `image`, run-length encoded (`stbi_write_tga_to_func` with
/// the default `stbi_write_tga_with_rle = 1`).
///
/// One channel is written as 8-bit greyscale, two as 16-bit greyscale with alpha, three as
/// 24-bit BGR, and four as 32-bit BGRA, with rows from the bottom unless
/// [`WriteOptions::flip_vertically`] is set. Use [`write_tga_with_options`] to disable RLE, or
/// [`try_write_tga`] to reject dimensions above [`MAX_TGA_DIMENSION`] (`65,535`).
#[must_use]
pub fn write_tga(image: &Image, options: &WriteOptions) -> Vec<u8> {
    write_tga_with_options(image, &TgaOptions::from(options))
}

/// Clears `out` and writes a run-length encoded `.tga` file of `image` into it.
pub fn write_tga_into(image: &Image, options: &WriteOptions, out: &mut Vec<u8>) {
    write_tga_with_options_into(image, &TgaOptions::from(options), out);
}

/// The bytes of a `.tga` file of `image` with explicit [`TgaOptions`] (`tga_with_rle` and
/// `flip_vertically`), matching `stbi_write_tga_core`.
///
/// Note: TGA's header stores width and height as 16-bit unsigned integers, up to
/// [`MAX_TGA_DIMENSION`] (`65,535`). Matching `stb_image_write.h`, dimensions above `65,535`
/// are written as their low 16 bits; use [`try_write_tga_with_options`] to reject them with
/// [`ImageError::TooLarge`].
#[must_use]
pub fn write_tga_with_options(image: &Image, options: &TgaOptions) -> Vec<u8> {
    let mut out = Vec::new();
    write_tga_with_options_into(image, options, &mut out);
    out
}

/// Clears `out` and writes a `.tga` file of `image` with [`TgaOptions`] into it, reusing
/// `out`'s allocation.
pub fn write_tga_with_options_into(image: &Image, options: &TgaOptions, out: &mut Vec<u8>) {
    let (width, height) = (image.width as usize, image.height as usize);
    let comp = image.channels.count();
    let raw_body = width.saturating_mul(height).saturating_mul(comp);
    out.clear();
    out.reserve(18usize.saturating_add(if options.tga_with_rle {
        raw_body / 2 + width
    } else {
        raw_body
    }));
    out.extend_from_slice(&tga_header(image, options.tga_with_rle));

    for y in 0..height {
        let src_row = image.file_row(y, !options.flip_vertically);
        if options.tga_with_rle {
            encode_tga_row_rle(out, src_row, width, image.channels);
        } else {
            encode_tga_row_raw(out, src_row, image.channels);
        }
    }
}

/// Writes a `.tga` file of `image`, rejecting dimensions above [`MAX_TGA_DIMENSION`]
/// (`65,535`).
///
/// # Errors
///
/// Returns [`ImageError::TooLarge`] if `image.width()` or `image.height()` exceeds `65,535`.
pub fn try_write_tga(image: &Image, options: &WriteOptions) -> Result<Vec<u8>, ImageError> {
    try_write_tga_with_options(image, &TgaOptions::from(options))
}

/// Writes a `.tga` file of `image` with [`TgaOptions`], rejecting dimensions above
/// [`MAX_TGA_DIMENSION`] (`65,535`).
///
/// # Errors
///
/// Returns [`ImageError::TooLarge`] if `image.width()` or `image.height()` exceeds `65,535`.
pub fn try_write_tga_with_options(
    image: &Image,
    options: &TgaOptions,
) -> Result<Vec<u8>, ImageError> {
    if image.width > MAX_TGA_DIMENSION || image.height > MAX_TGA_DIMENSION {
        return Err(ImageError::TooLarge);
    }
    Ok(write_tga_with_options(image, options))
}

/// Streams a run-length encoded `.tga` file of `image` to `writer` row by row.
///
/// # Errors
///
/// Returns any I/O error reported by `writer`.
#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
pub fn write_tga_to(
    image: &Image,
    options: &WriteOptions,
    writer: impl std::io::Write,
) -> std::io::Result<()> {
    write_tga_with_options_to(image, &TgaOptions::from(options), writer)
}

/// Streams a `.tga` file of `image` with [`TgaOptions`] to `writer` row by row.
///
/// # Errors
///
/// Returns any I/O error reported by `writer`.
#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
pub fn write_tga_with_options_to(
    image: &Image,
    options: &TgaOptions,
    mut writer: impl std::io::Write,
) -> std::io::Result<()> {
    writer.write_all(&tga_header(image, options.tga_with_rle))?;
    let (width, height) = (image.width as usize, image.height as usize);
    let comp = image.channels.count();
    let mut row_buf = Vec::with_capacity(width.saturating_mul(comp + 1));
    for y in 0..height {
        row_buf.clear();
        let src_row = image.file_row(y, !options.flip_vertically);
        if options.tga_with_rle {
            encode_tga_row_rle(&mut row_buf, src_row, width, image.channels);
        } else {
            encode_tga_row_raw(&mut row_buf, src_row, image.channels);
        }
        writer.write_all(&row_buf)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    /// Minimal reference TGA decoder for 1..=4 channels (raw and RLE, bottom-up or top-down)
    /// to verify lossless round-trips and header invariants.
    fn decode_tga(bytes: &[u8]) -> (u16, u16, Channels, Vec<u8>) {
        assert!(bytes.len() >= 18);
        assert_eq!(&bytes[..2], &[0, 0]);
        let image_type = bytes[2];
        let (is_rle, base_type) = if image_type >= 8 {
            (true, image_type - 8)
        } else {
            (false, image_type)
        };
        let w = u16::from_le_bytes([bytes[12], bytes[13]]);
        let h = u16::from_le_bytes([bytes[14], bytes[15]]);
        let bpp = bytes[16];
        let desc = bytes[17];
        let channels = match (base_type, bpp) {
            (3, 8) => Channels::Grey,
            (3, 16) => Channels::GreyAlpha,
            (2, 24) => Channels::Rgb,
            (2, 32) => Channels::Rgba,
            _ => panic!("unexpected TGA type={image_type} bpp={bpp}"),
        };
        assert_eq!(desc & 0x0F, if channels.has_alpha() { 8 } else { 0 });

        let comp = channels.count();
        let total_pixels = usize::from(w) * usize::from(h);
        let mut raw = Vec::with_capacity(total_pixels * comp);
        let mut at = 18;
        if is_rle {
            while raw.len() < total_pixels * comp {
                let cmd = bytes[at];
                at += 1;
                let count = usize::from(cmd & 0x7F) + 1;
                if cmd & 0x80 != 0 {
                    let px = &bytes[at..at + comp];
                    at += comp;
                    for _ in 0..count {
                        raw.extend_from_slice(px);
                    }
                } else {
                    let n = count * comp;
                    raw.extend_from_slice(&bytes[at..at + n]);
                    at += n;
                }
            }
        } else {
            let n = total_pixels * comp;
            raw.extend_from_slice(&bytes[at..at + n]);
            at += n;
        }
        assert_eq!(at, bytes.len());

        if comp >= 3 {
            for px in raw.chunks_exact_mut(comp) {
                px.swap(0, 2);
            }
        }
        if desc & 0x20 == 0 {
            let row_bytes = usize::from(w) * comp;
            let mut flipped = Vec::with_capacity(raw.len());
            for row in raw.chunks_exact(row_bytes).rev() {
                flipped.extend_from_slice(row);
            }
            raw = flipped;
        }
        (w, h, channels, raw)
    }

    #[test]
    fn tga_round_trips_all_channel_counts_raw_and_rle() {
        for count in 1..=4u8 {
            let channels = Channels::from_count(count).unwrap();
            let comp = channels.count();
            // Mix flat runs > 128 pixels, 2-pixel runs, and noisy transitions.
            let (w, h) = (160u32, 5u32);
            let mut pixels = Vec::with_capacity((w * h) as usize * comp);
            for y in 0..h {
                for x in 0..w {
                    for c in 0..comp {
                        let v = if x < 135 {
                            (y * 31 + c as u32 * 50) as u8
                        } else if x < 137 {
                            0xAA
                        } else {
                            ((x * 17 + y * 13 + c as u32 * 7) & 0xFF) as u8
                        };
                        pixels.push(v);
                    }
                }
            }
            let image = Image::new(&pixels, w, h, channels).unwrap();

            for rle in [false, true] {
                for flip in [false, true] {
                    let opts = TgaOptions::new().with_rle(rle).with_flip_vertically(flip);
                    let encoded = write_tga_with_options(&image, &opts);
                    if rle {
                        assert_eq!(
                            encoded,
                            write_tga(&image, &WriteOptions::new().with_flip_vertically(flip))
                        );
                        let raw_size = 18 + pixels.len();
                        assert!(encoded.len() < raw_size);
                    } else {
                        assert_eq!(encoded.len(), 18 + pixels.len());
                    }

                    let (dw, dh, dc, decoded) = decode_tga(&encoded);
                    assert_eq!((u32::from(dw), u32::from(dh), dc), (w, h, channels));
                    if flip {
                        let expected_flipped: Vec<u8> = pixels
                            .chunks_exact(w as usize * comp)
                            .rev()
                            .flatten()
                            .copied()
                            .collect();
                        assert_eq!(decoded, expected_flipped);
                    } else {
                        assert_eq!(decoded, pixels);
                    }

                    let mut reused = Vec::new();
                    write_tga_with_options_into(&image, &opts, &mut reused);
                    let warm_ptr = reused.as_ptr();
                    write_tga_with_options_into(&image, &opts, &mut reused);
                    assert_eq!(reused.as_ptr(), warm_ptr);
                    assert_eq!(reused, encoded);

                    #[cfg(feature = "std")]
                    {
                        let mut streamed = Vec::new();
                        write_tga_with_options_to(&image, &opts, &mut streamed).unwrap();
                        assert_eq!(streamed, encoded);
                    }
                }
            }
        }
    }

    #[test]
    fn tga_rle_matches_exact_stbi_packets_and_checks_dimensions() {
        // 4x1 Grey: three 50s then 60 -> RLE packet [0x82, 50], raw packet [0x00, 60].
        let img = Image::new(&[50, 50, 50, 60], 4, 1, Channels::Grey).unwrap();
        let file = write_tga(&img, &WriteOptions::default());
        assert_eq!(file[2], 11);
        assert_eq!(&file[12..18], &[4, 0, 1, 0, 8, 0]);
        assert_eq!(&file[18..], &[0x82, 50, 0x00, 60]);

        let wide_buf = vec![0u8; 65_536];
        let wide = Image::new(&wide_buf, 65_536, 1, Channels::Grey).unwrap();
        assert_eq!(
            try_write_tga(&wide, &WriteOptions::default()),
            Err(ImageError::TooLarge)
        );
    }
}
