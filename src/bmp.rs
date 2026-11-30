//! The BMP writer (`stbi_write_bmp_core`).

use alloc::vec::Vec;

use crate::{Channels, Image, WriteOptions};

/// Header and row geometry of a `.bmp` file.
struct BmpLayout {
    rgba: bool,
    pixel_bytes: usize,
    pad: usize,
    header_len: u32,
    row_len: usize,
    file_len: u32,
}

impl BmpLayout {
    fn of(width: u32, height: u32, channels: Channels) -> Option<Self> {
        let rgba = channels == Channels::Rgba;
        // Rows are padded to four bytes; with alpha they already are.
        let (pixel_bytes, pad) = if rgba {
            (4, 0)
        } else {
            (3, (width.wrapping_neg().wrapping_mul(3) & 3) as usize)
        };
        let header_len: u32 = if rgba { 14 + 108 } else { 14 + 40 };
        let row_len = (width as usize)
            .checked_mul(pixel_bytes)
            .and_then(|n| n.checked_add(pad))?;
        let file_len = header_len.wrapping_add((row_len as u32).wrapping_mul(height));
        Some(Self {
            rgba,
            pixel_bytes,
            pad,
            header_len,
            row_len,
            file_len,
        })
    }

    fn total_bytes(&self, height: u32) -> Option<usize> {
        self.row_len
            .checked_mul(height as usize)
            .and_then(|body| body.checked_add(self.header_len as usize))
    }

    fn write_header(&self, width: u32, height: u32, out: &mut [u8]) {
        out[..2].copy_from_slice(b"BM");
        out[2..6].copy_from_slice(&self.file_len.to_le_bytes());
        out[6..10].fill(0);
        out[10..14].copy_from_slice(&self.header_len.to_le_bytes());

        let mut at = 14;
        let mut put = |value: u32| {
            out[at..at + 4].copy_from_slice(&value.to_le_bytes());
            at += 4;
        };
        put(self.header_len - 14);
        put(width);
        put(height);
        put(1 | (self.pixel_bytes as u32 * 8) << 16); // planes, and bits a pixel
        if self.rgba {
            // BI_BITFIELDS with masks for each channel, alpha among them, since most readers
            // ignore the alpha of plain BI_RGB; then the colour space, "sRGB".
            for value in [
                3,
                0,
                0,
                0,
                0,
                0,
                0xFF_0000,
                0xFF00,
                0xFF,
                0xFF00_0000,
                0x7352_4742,
            ] {
                put(value);
            }
            for _ in 0..12 {
                put(0);
            }
        } else {
            for _ in 0..6 {
                put(0);
            }
        }
        debug_assert_eq!(at, self.header_len as usize);
    }
}

/// Converts `src_row` into a pre-sized BMP scanline `dst_row` (including trailing row padding).
fn encode_bmp_row(dst_row: &mut [u8], src_row: &[u8], channels: Channels, pad: usize) {
    let pixel_end = dst_row.len() - pad;
    let dst_pixels = &mut dst_row[..pixel_end];
    match channels {
        Channels::Grey => {
            for (dst, &grey) in dst_pixels.as_chunks_mut::<3>().0.iter_mut().zip(src_row) {
                *dst = [grey; 3];
            }
        }
        Channels::GreyAlpha => {
            for (dst, src) in dst_pixels
                .as_chunks_mut::<3>()
                .0
                .iter_mut()
                .zip(src_row.as_chunks::<2>().0)
            {
                *dst = [src[0]; 3];
            }
        }
        Channels::Rgb => {
            for (dst, src) in dst_pixels
                .as_chunks_mut::<3>()
                .0
                .iter_mut()
                .zip(src_row.as_chunks::<3>().0)
            {
                *dst = [src[2], src[1], src[0]];
            }
        }
        Channels::Rgba => {
            for (dst, src) in dst_pixels
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(src_row.as_chunks::<4>().0)
            {
                *dst = [src[2], src[1], src[0], src[3]];
            }
        }
    }
    dst_row[pixel_end..].fill(0);
}

/// The bytes of a `.bmp` file of `image` (`stbi_write_bmp_to_func`).
///
/// One to three channels are written as 24 bits a pixel (grey as three equal values, with the
/// alpha of [`Channels::GreyAlpha`] dropped), and [`Channels::Rgba`] as 32 bits with alpha,
/// behind a version 4 header.
///
/// # Panics
///
/// Panics if the total `.bmp` byte size exceeds `usize::MAX` (possible only on 32-bit targets
/// for multi-gigabyte images).
#[must_use]
pub fn write_bmp(image: &Image, options: &WriteOptions) -> Vec<u8> {
    let mut out = Vec::new();
    write_bmp_into(image, options, &mut out);
    out
}

/// Clears `out` and writes a `.bmp` file of `image` into it, reusing `out`'s allocation.
///
/// # Panics
///
/// Panics if the total `.bmp` byte size exceeds `usize::MAX` (possible only on 32-bit targets
/// for multi-gigabyte images).
pub fn write_bmp_into(image: &Image, options: &WriteOptions, out: &mut Vec<u8>) {
    let layout = BmpLayout::of(image.width, image.height, image.channels)
        .expect("BMP row size exceeds usize::MAX");
    let total = layout
        .total_bytes(image.height)
        .expect("BMP output size exceeds usize::MAX");

    out.clear();
    out.resize(total, 0);
    let header_end = layout.header_len as usize;
    layout.write_header(image.width, image.height, &mut out[..header_end]);

    // The rows from the bottom, each pixel blue, green, red (and alpha).
    for (y, dst_row) in out[header_end..]
        .chunks_exact_mut(layout.row_len)
        .enumerate()
    {
        let src_row = image.file_row(y, !options.flip_vertically);
        encode_bmp_row(dst_row, src_row, image.channels, layout.pad);
    }
}

/// Streams a `.bmp` file of `image` to `writer` row by row (`stbi_write_bmp_to_func`).
///
/// # Errors
///
/// Returns any I/O error reported by `writer`, or [`std::io::ErrorKind::InvalidInput`] if a row
/// exceeds `usize::MAX`.
#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
pub fn write_bmp_to(
    image: &Image,
    options: &WriteOptions,
    mut writer: impl std::io::Write,
) -> std::io::Result<()> {
    let layout = BmpLayout::of(image.width, image.height, image.channels).ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "BMP row size overflow")
    })?;
    let mut header = [0u8; 14 + 108];
    let header_slice = &mut header[..layout.header_len as usize];
    layout.write_header(image.width, image.height, header_slice);
    writer.write_all(header_slice)?;

    let mut row_buf = alloc::vec![0u8; layout.row_len];
    for y in 0..image.height as usize {
        let src_row = image.file_row(y, !options.flip_vertically);
        encode_bmp_row(&mut row_buf, src_row, image.channels, layout.pad);
        writer.write_all(&row_buf)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bmp_is_laid_out_bottom_up() {
        let options = WriteOptions::default();
        let pixels: Vec<u8> = (0..30).map(|i| i * 7).collect();
        let img = Image::new(&pixels, 5, 2, Channels::Rgb).unwrap();
        let file = write_bmp(&img, &options);
        // Rows of 15 bytes padded to 16, behind 54 bytes of headers.
        assert_eq!(file.len(), 54 + 2 * 16);
        assert_eq!(&file[..2], b"BM");
        assert_eq!(u32::from_le_bytes(file[2..6].try_into().unwrap()), 86);
        assert_eq!(u16::from_le_bytes(file[28..30].try_into().unwrap()), 24);
        // The last row first, blue before red.
        assert_eq!(&file[54..57], &[pixels[17], pixels[16], pixels[15]]);
        assert_eq!(file[54 + 15], 0);
        // Grey is three equal values; GreyAlpha drops alpha; four channels keep their alpha.
        let grey = write_bmp(
            &Image::new(&[7, 9], 2, 1, Channels::Grey).unwrap(),
            &options,
        );
        assert_eq!(&grey[54..], &[7, 7, 7, 9, 9, 9, 0, 0]);
        let grey_alpha = write_bmp(
            &Image::new(&[7, 200, 9, 50], 2, 1, Channels::GreyAlpha).unwrap(),
            &options,
        );
        assert_eq!(grey_alpha, grey);
        let rgba = write_bmp(
            &Image::new(&[1, 2, 3, 4], 1, 1, Channels::Rgba).unwrap(),
            &options,
        );
        assert_eq!((rgba.len(), &rgba[122..]), (126, &[3u8, 2, 1, 4][..]));

        let mut reused = Vec::with_capacity(256);
        let ptr = reused.as_ptr();
        write_bmp_into(&img, &options, &mut reused);
        assert_eq!(reused.as_ptr(), ptr);
        assert_eq!(reused, file);

        #[cfg(feature = "std")]
        {
            let mut streamed = Vec::new();
            write_bmp_to(&img, &options, &mut streamed).unwrap();
            assert_eq!(streamed, file);
        }
    }

    #[test]
    fn bmp_layout_detects_overflow() {
        let layout = BmpLayout::of(crate::MAX_DIMENSION, u32::MAX, Channels::Rgba).unwrap();
        if usize::BITS == 32 {
            assert!(layout.total_bytes(u32::MAX).is_none());
        } else {
            assert!(layout.total_bytes(u32::MAX).is_some());
        }
    }
}
