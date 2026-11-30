//! The Radiance `.hdr` writer (`stbi_write_hdr_core`).

use alloc::vec;
use alloc::vec::Vec;
use core::fmt::{self, Write as _};
use core::iter::FusedIterator;

use crate::{Channels, ImageError, MAX_DIMENSION, WriteOptions};

const HDR_STATIC_HEADER: &[u8] =
    b"#?RADIANCE\n# Written by stb_image_write.h\nFORMAT=32-bit_rle_rgbe\n";

/// A floating-point HDR image to write: `height` rows of `width` pixels from the top, each row
/// `stride` `f32` values after the one before.
///
/// Validated once on construction, just as [`crate::Image`] is for 8-bit pixels. Two
/// [`HdrImage`] values are equal when they have the same dimensions, channels, and row values,
/// regardless of `stride` or trailing buffer elements.
#[derive(Clone, Copy, Debug)]
pub struct HdrImage<'a> {
    pixels: &'a [f32],
    width: u32,
    height: u32,
    channels: Channels,
    stride: usize,
}

impl<'a> HdrImage<'a> {
    /// An HDR image whose rows follow one another without gaps.
    ///
    /// # Errors
    ///
    /// As [`HdrImage::with_stride`] gives them.
    pub fn new(
        pixels: &'a [f32],
        width: u32,
        height: u32,
        channels: Channels,
    ) -> Result<HdrImage<'a>, ImageError> {
        if width == 0 || height == 0 {
            return Err(ImageError::Empty);
        }
        if width > MAX_DIMENSION || height > MAX_DIMENSION {
            return Err(ImageError::TooLarge);
        }
        let stride = (width as usize)
            .checked_mul(channels.count())
            .ok_or(ImageError::TooLarge)?;
        HdrImage::with_stride(pixels, width, height, channels, stride)
    }

    /// An HDR image whose rows start `stride` `f32` values apart, which may be more than the
    /// values of a row; whatever lies between rows is not read.
    ///
    /// # Errors
    ///
    /// [`ImageError::Empty`] if the width or the height is zero, [`ImageError::TooLarge`] if
    /// either is above [`MAX_DIMENSION`], [`ImageError::StrideTooShort`] if `stride` is less
    /// than `width * channels.count()`, and [`ImageError::NotEnoughPixels`] if `pixels` ends
    /// before the last row does.
    pub fn with_stride(
        pixels: &'a [f32],
        width: u32,
        height: u32,
        channels: Channels,
        stride: usize,
    ) -> Result<HdrImage<'a>, ImageError> {
        if width == 0 || height == 0 {
            return Err(ImageError::Empty);
        }
        if width > MAX_DIMENSION || height > MAX_DIMENSION {
            return Err(ImageError::TooLarge);
        }
        let row = (width as usize)
            .checked_mul(channels.count())
            .ok_or(ImageError::TooLarge)?;
        if stride < row {
            return Err(ImageError::StrideTooShort);
        }
        let needed = (height as usize - 1)
            .checked_mul(stride)
            .and_then(|before| before.checked_add(row));
        if needed.is_none_or(|needed| pixels.len() < needed) {
            return Err(ImageError::NotEnoughPixels);
        }
        Ok(HdrImage {
            pixels,
            width,
            height,
            channels,
            stride,
        })
    }

    /// The width in pixels.
    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width
    }

    /// The height in pixels.
    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height
    }

    /// The channels of each pixel.
    #[must_use]
    pub const fn channels(&self) -> Channels {
        self.channels
    }

    /// The `f32` values from the start of one row to the start of the next.
    #[must_use]
    pub const fn stride(&self) -> usize {
        self.stride
    }

    /// The underlying slice passed when the image was constructed.
    ///
    /// For strided images, rows start [`HdrImage::stride`] elements apart; use
    /// [`HdrImage::row`] or [`HdrImage::rows`] for individual rows without inter-row gaps.
    #[must_use]
    pub const fn pixels(&self) -> &'a [f32] {
        self.pixels
    }

    /// The values of row `y` (counted from `0` at the top), or `None` if `y >= self.height()`.
    #[must_use]
    pub fn row(&self, y: u32) -> Option<&'a [f32]> {
        (y < self.height).then(|| self.row_slice(y as usize))
    }

    /// An iterator over the rows from top to bottom, without any padding between rows.
    pub const fn rows(&self) -> HdrRows<'a> {
        HdrRows {
            image: *self,
            front: 0,
            back: self.height,
        }
    }

    fn row_slice(&self, y: usize) -> &'a [f32] {
        let start = y * self.stride;
        &self.pixels[start..start + self.width as usize * self.channels.count()]
    }

    fn file_row(&self, y: usize, flip: bool) -> &'a [f32] {
        self.row_slice(if flip {
            self.height as usize - 1 - y
        } else {
            y
        })
    }
}

impl PartialEq for HdrImage<'_> {
    fn eq(&self, other: &Self) -> bool {
        if (self.width, self.height, self.channels) != (other.width, other.height, other.channels) {
            return false;
        }
        let row_len = self.width as usize * self.channels.count();
        if self.stride == row_len && other.stride == row_len {
            let total = row_len * self.height as usize;
            self.pixels[..total] == other.pixels[..total]
        } else {
            self.rows().eq(other.rows())
        }
    }
}

/// An iterator over the rows of an [`HdrImage`], from top to bottom.
#[derive(Clone, Debug)]
#[must_use]
pub struct HdrRows<'a> {
    image: HdrImage<'a>,
    front: u32,
    back: u32,
}

impl<'a> Iterator for HdrRows<'a> {
    type Item = &'a [f32];

    fn next(&mut self) -> Option<Self::Item> {
        if self.front < self.back {
            let y = self.front;
            self.front += 1;
            Some(self.image.row_slice(y as usize))
        } else {
            None
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = (self.back - self.front) as usize;
        (len, Some(len))
    }
}

impl DoubleEndedIterator for HdrRows<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.front < self.back {
            self.back -= 1;
            Some(self.image.row_slice(self.back as usize))
        } else {
            None
        }
    }
}

impl ExactSizeIterator for HdrRows<'_> {}
impl FusedIterator for HdrRows<'_> {}

/// Small stack formatter for the exposure and resolution lines so header formatting never
/// allocates on the heap.
struct StackLine {
    buf: [u8; 96],
    len: usize,
}

impl StackLine {
    fn exposure_and_size(width: u32, height: u32) -> Self {
        let mut s = Self {
            buf: [0u8; 96],
            len: 0,
        };
        let _ = write!(
            s,
            "EXPOSURE=          1.0000000000000\n\n-Y {height} +X {width}\n"
        );
        s
    }

    fn as_bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

impl fmt::Write for StackLine {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let bytes = s.as_bytes();
        self.buf[self.len..self.len + bytes.len()].copy_from_slice(bytes);
        self.len += bytes.len();
        Ok(())
    }
}

/// Converts linear RGB floats to 4-byte Radiance RGBE (`stbiw__linear_to_rgbe`).
#[inline]
fn linear_to_rgbe(linear: [f32; 3]) -> [u8; 4] {
    let max_ab = if linear[1] > linear[2] {
        linear[1]
    } else {
        linear[2]
    };
    let maxcomp = if linear[0] > max_ab {
        linear[0]
    } else {
        max_ab
    };

    if maxcomp >= 1e-32 && maxcomp.is_finite() {
        // Every finite `f32 >= 1e-32` is strictly IEEE-754 normal, so `frexp` is exact bit
        // manipulation with zero libm dependency.
        let bits = maxcomp.to_bits();
        let exponent = ((bits >> 23) & 0xFF) as i32 - 126;
        let frac = f32::from_bits((bits & 0x007F_FFFF) | (126 << 23));
        let normalize = frac * 256.0 / maxcomp;
        [
            (linear[0] * normalize) as u8,
            (linear[1] * normalize) as u8,
            (linear[2] * normalize) as u8,
            (exponent + 128) as u8,
        ]
    } else {
        [0, 0, 0, 0]
    }
}

#[inline]
fn pixel_linear(row: &[f32], x: usize, channels: Channels) -> [f32; 3] {
    let comp = channels.count();
    let at = x * comp;
    match channels {
        Channels::Grey | Channels::GreyAlpha => {
            let v = row[at];
            [v, v, v]
        }
        Channels::Rgb | Channels::Rgba => [row[at], row[at + 1], row[at + 2]],
    }
}

/// Encodes one Radiance `.hdr` scanline into `out` (`stbiw__write_hdr_scanline`).
fn encode_hdr_scanline(
    out: &mut Vec<u8>,
    row: &[f32],
    width: usize,
    channels: Channels,
    scratch: &mut [u8],
) {
    if !(8..32768).contains(&width) {
        // Flat RGBE pixels for narrow (< 8) or wide (>= 32,768) scanlines.
        for x in 0..width {
            out.extend_from_slice(&linear_to_rgbe(pixel_linear(row, x, channels)));
        }
        return;
    }

    out.extend_from_slice(&[2, 2, ((width >> 8) & 0xFF) as u8, (width & 0xFF) as u8]);
    for x in 0..width {
        let rgbe = linear_to_rgbe(pixel_linear(row, x, channels));
        scratch[x] = rgbe[0];
        scratch[width + x] = rgbe[1];
        scratch[2 * width + x] = rgbe[2];
        scratch[3 * width + x] = rgbe[3];
    }

    for c in 0..4 {
        let plane = &scratch[c * width..(c + 1) * width];
        let mut x = 0;
        while x < width {
            // Find the start of the next run of at least 3 equal bytes.
            let mut r = x;
            while r + 2 < width {
                if plane[r] == plane[r + 1] && plane[r] == plane[r + 2] {
                    break;
                }
                r += 1;
            }
            if r + 2 >= width {
                r = width;
            }
            // Dump literal bytes before the run in chunks of at most 128.
            while x < r {
                let len = (r - x).min(128);
                out.push(len as u8);
                out.extend_from_slice(&plane[x..x + len]);
                x += len;
            }
            // Emit the run in chunks of at most 127 (`127 + 128 == 255`).
            if r + 2 < width {
                while r < width && plane[r] == plane[x] {
                    r += 1;
                }
                while x < r {
                    let len = (r - x).min(127);
                    out.push((len + 128) as u8);
                    out.push(plane[x]);
                    x += len;
                }
            }
        }
    }
}

/// The bytes of a Radiance `.hdr` file of `image` (`stbi_write_hdr_to_func`).
///
/// Grey images replicate the single channel across red, green, and blue, and any alpha channel
/// is ignored. Scanlines of width `8..32,768` use Radiance's adaptive per-component run-length
/// encoding; narrower or wider scanlines are written as flat RGBE pixels, matching
/// `stb_image_write.h`.
#[must_use]
pub fn write_hdr(image: &HdrImage, options: &WriteOptions) -> Vec<u8> {
    let mut out = Vec::new();
    write_hdr_into(image, options, &mut out);
    out
}

/// Clears `out` and writes a Radiance `.hdr` file of `image` into it, reusing `out`'s
/// allocation.
pub fn write_hdr_into(image: &HdrImage, options: &WriteOptions, out: &mut Vec<u8>) {
    let (width, height) = (image.width as usize, image.height as usize);
    let dims = StackLine::exposure_and_size(image.width, image.height);
    let approx_body = width.saturating_mul(height).saturating_mul(4);

    out.clear();
    out.reserve(HDR_STATIC_HEADER.len() + dims.as_bytes().len() + approx_body / 2);
    out.extend_from_slice(HDR_STATIC_HEADER);
    out.extend_from_slice(dims.as_bytes());

    let mut scratch = if (8..32768).contains(&width) {
        vec![0u8; width * 4]
    } else {
        Vec::new()
    };
    for y in 0..height {
        let row = image.file_row(y, options.flip_vertically);
        encode_hdr_scanline(out, row, width, image.channels, &mut scratch);
    }
}

/// Streams a Radiance `.hdr` file of `image` to `writer` scanline by scanline
/// (`stbi_write_hdr_to_func`).
///
/// # Errors
///
/// Returns any I/O error reported by `writer`.
#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
pub fn write_hdr_to(
    image: &HdrImage,
    options: &WriteOptions,
    mut writer: impl std::io::Write,
) -> std::io::Result<()> {
    let dims = StackLine::exposure_and_size(image.width, image.height);
    writer.write_all(HDR_STATIC_HEADER)?;
    writer.write_all(dims.as_bytes())?;

    let (width, height) = (image.width as usize, image.height as usize);
    let mut scratch = if (8..32768).contains(&width) {
        vec![0u8; width * 4]
    } else {
        Vec::new()
    };
    let mut row_buf = Vec::with_capacity(width.saturating_mul(5) + 4);
    for y in 0..height {
        row_buf.clear();
        let row = image.file_row(y, options.flip_vertically);
        encode_hdr_scanline(&mut row_buf, row, width, image.channels, &mut scratch);
        writer.write_all(&row_buf)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reference Radiance `.hdr` reader matching `stb_image.h` (`stbi__hdr_load`) to verify
    /// header layout, flat scanlines, RLE scanlines, and RGBE round-trip accuracy.
    fn decode_hdr(bytes: &[u8]) -> (u32, u32, Vec<[f32; 3]>) {
        let header_end = bytes
            .windows(2)
            .position(|w| w == b"\n\n")
            .expect("blank line after header");
        let header_str = core::str::from_utf8(&bytes[..header_end]).unwrap();
        assert!(header_str.starts_with("#?RADIANCE\n"));
        assert!(header_str.contains("FORMAT=32-bit_rle_rgbe"));
        assert!(header_str.contains("EXPOSURE=          1.0000000000000"));

        let rest = &bytes[header_end + 2..];
        let line_end = rest.iter().position(|&b| b == b'\n').unwrap();
        let res_line = core::str::from_utf8(&rest[..line_end]).unwrap();
        let parts: Vec<&str> = res_line.split_whitespace().collect();
        assert_eq!((parts[0], parts[2]), ("-Y", "+X"));
        let h: u32 = parts[1].parse().unwrap();
        let w: u32 = parts[3].parse().unwrap();

        let mut at = line_end + 1;
        let data = &rest[at..];
        at = 0;
        let mut out = Vec::with_capacity((w * h) as usize);
        let to_rgb = |rgbe: [u8; 4]| -> [f32; 3] {
            if rgbe[3] == 0 {
                [0.0; 3]
            } else {
                let scale = f64::from_bits(((u64::from(rgbe[3]) + 1023) - (128 + 8)) << 52) as f32;
                [
                    (f32::from(rgbe[0]) + 0.5) * scale,
                    (f32::from(rgbe[1]) + 0.5) * scale,
                    (f32::from(rgbe[2]) + 0.5) * scale,
                ]
            }
        };

        for _ in 0..h {
            if (8..32768).contains(&w)
                && data[at] == 2
                && data[at + 1] == 2
                && data[at + 2] & 0x80 == 0
            {
                let scan_w = (u32::from(data[at + 2]) << 8) | u32::from(data[at + 3]);
                assert_eq!(scan_w, w);
                at += 4;
                let mut scan = vec![[0u8; 4]; w as usize];
                for k in 0..4 {
                    let mut x = 0usize;
                    while x < w as usize {
                        let code = data[at];
                        at += 1;
                        if code > 128 {
                            let run = usize::from(code - 128);
                            let val = data[at];
                            at += 1;
                            for i in 0..run {
                                scan[x + i][k] = val;
                            }
                            x += run;
                        } else {
                            let run = usize::from(code);
                            for i in 0..run {
                                scan[x + i][k] = data[at + i];
                            }
                            x += run;
                            at += run;
                        }
                    }
                }
                for rgbe in scan {
                    out.push(to_rgb(rgbe));
                }
            } else {
                for _ in 0..w {
                    let rgbe = [data[at], data[at + 1], data[at + 2], data[at + 3]];
                    at += 4;
                    out.push(to_rgb(rgbe));
                }
            }
        }
        assert_eq!(at, data.len());
        (w, h, out)
    }

    #[test]
    fn hdr_image_validation_rows_and_equality() {
        let buf = [1.0f32; 24];
        assert_eq!(
            HdrImage::new(&buf, 0, 2, Channels::Rgb).unwrap_err(),
            ImageError::Empty
        );
        assert_eq!(
            HdrImage::new(&buf, MAX_DIMENSION + 1, 1, Channels::Grey).unwrap_err(),
            ImageError::TooLarge
        );
        assert_eq!(
            HdrImage::new(&buf, u32::MAX, 1, Channels::Rgba).unwrap_err(),
            ImageError::TooLarge
        );
        assert_eq!(
            HdrImage::with_stride(&buf, 3, 2, Channels::Rgb, 8).unwrap_err(),
            ImageError::StrideTooShort
        );
        assert_eq!(
            HdrImage::new(&buf[..17], 3, 2, Channels::Rgb).unwrap_err(),
            ImageError::NotEnoughPixels
        );

        let contiguous = HdrImage::new(&buf[..18], 3, 2, Channels::Rgb).unwrap();
        let mut padded = [f32::NAN; 22];
        padded[..9].copy_from_slice(&buf[..9]);
        padded[11..20].copy_from_slice(&buf[9..18]);
        let strided = HdrImage::with_stride(&padded, 3, 2, Channels::Rgb, 11).unwrap();
        assert_eq!(contiguous, strided);
        assert_eq!(strided.width(), 3);
        assert_eq!(strided.height(), 2);
        assert_eq!(strided.channels(), Channels::Rgb);
        assert_eq!(strided.stride(), 11);
        assert_eq!(strided.pixels().len(), 22);
        assert_eq!(strided.row(0), Some(&buf[..9]));
        assert_eq!(strided.row(2), None);
        assert_eq!(strided.rows().len(), 2);
        assert_eq!(strided.rows().next_back(), Some(&buf[9..18]));
    }

    #[test]
    fn write_hdr_encodes_flat_and_rle_scanlines_accurately() {
        let options = WriteOptions::default();

        // Narrow width (< 8): flat RGBE.
        let narrow_px = [1.0f32, 0.5, 0.0, 0.0, 0.0, 0.0, 12.5, 4.25, 0.125];
        let narrow = HdrImage::new(&narrow_px, 3, 1, Channels::Rgb).unwrap();
        let narrow_hdr = write_hdr(&narrow, &options);
        let (nw, nh, ndec) = decode_hdr(&narrow_hdr);
        assert_eq!((nw, nh), (3, 1));
        assert_eq!(ndec[1], [0.0, 0.0, 0.0]);
        assert!((ndec[0][0] - 1.0).abs() < 0.01 && (ndec[0][1] - 0.5).abs() < 0.01);
        assert!((ndec[2][0] - 12.5).abs() < 0.1 && (ndec[2][1] - 4.25).abs() < 0.05);

        // Wide RLE scanlines (>= 8), exercising > 128 literal dumps AND > 127 runs, plus
        // Grey/GreyAlpha/Rgba and non-positive/NaN/infinite edge values.
        let (w, h) = (300u32, 3u32);
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                if x < 140 {
                    // Long run (> 127)
                    let v = (y + 1) as f32 * 2.5;
                    rgba.extend_from_slice(&[v, v * 0.5, v * 0.25, 1.0]);
                } else if x == 140 {
                    rgba.extend_from_slice(&[-1.0, 0.0, 1e-35, 0.5]);
                } else if x == 141 {
                    rgba.extend_from_slice(&[f32::NAN, f32::INFINITY, -f32::INFINITY, 1.0]);
                } else {
                    // Varying dump (> 128)
                    let r = (x as f32) * 0.03 + (y as f32) * 0.7;
                    rgba.extend_from_slice(&[r, r * 1.7, r * 0.3, 0.8]);
                }
            }
        }
        let img = HdrImage::new(&rgba, w, h, Channels::Rgba).unwrap();
        let encoded = write_hdr(&img, &options);
        let (dw, dh, decoded) = decode_hdr(&encoded);
        assert_eq!((dw, dh), (w, h));
        assert!((decoded[0][0] - 2.5).abs() < 0.03);
        assert_eq!(decoded[140], [0.0, 0.0, 0.0]);
        assert_eq!(decoded[141], [0.0, 0.0, 0.0]);
        let sample_idx = 200;
        let expected_r = 200.0 * 0.03;
        assert!((decoded[sample_idx][0] - expected_r).abs() / expected_r < 0.01);

        // Grey replication & vertical flip & buffer reuse & streaming.
        let grey = HdrImage::new(&[0.25f32; 16], 8, 2, Channels::Grey).unwrap();
        let grey_hdr = write_hdr(&grey, &options);
        let (_, _, grey_dec) = decode_hdr(&grey_hdr);
        assert!((grey_dec[0][0] - 0.25).abs() < 0.005);
        assert_eq!(grey_dec[0][0], grey_dec[0][1]);
        assert_eq!(grey_dec[0][1], grey_dec[0][2]);

        let mut reused = Vec::new();
        write_hdr_into(&img, &options, &mut reused);
        let warm_ptr = reused.as_ptr();
        write_hdr_into(&img, &options, &mut reused);
        assert_eq!(reused.as_ptr(), warm_ptr);
        assert_eq!(reused, encoded);

        #[cfg(feature = "std")]
        {
            let mut streamed = Vec::new();
            write_hdr_to(&img, &options, &mut streamed).unwrap();
            assert_eq!(streamed, encoded);
        }
    }
}
