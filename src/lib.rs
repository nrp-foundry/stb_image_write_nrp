//! PNG, BMP, TGA, HDR and JPEG writers in pure, safe Rust: a native port of all five writers
//! of Sean Barrett's [`stb_image_write.h`](https://github.com/nothings/stb) v1.18. Each writes
//! the same file as the original, byte for byte, with the same settings.
//!
//! An [`Image`] describes 8-bit pixels to write (one to four [`Channels`], rows from the top,
//! optionally further apart than they are wide), and an [`HdrImage`] describes floating-point
//! pixels for Radiance `.hdr` files. Both are checked once when made:
//!
//! - [`write_png`] (plus [`write_png_with_zlib`], and `write_png_miniz` /
//!   `write_png_libdeflate` under the optional `miniz` and `libdeflate` Cargo features): PNG,
//!   with a filter chosen for each row and the original's own small zlib compressor
//!   ([`zlib_compress`], or [`zlib_compress_valid`] for standalone buffers that may be empty).
//!
//! - [`write_bmp`]: BMP, 24 bits a pixel, or 32 with alpha when there are four channels.
//!
//! - [`write_tga`] and [`write_tga_with_options`]: TrueVision TGA, 8 bits a channel, run-length
//!   encoded or uncompressed (`TgaOptions`).
//!
//! - [`write_hdr`]: Radiance `.hdr` (`RGBE`), with adaptive per-component scanline RLE.
//!
//! - [`write_jpg`] and [`try_write_jpg`]: baseline JPEG, after Jon Olick's `jo_jpeg.cpp`.
//!
//! Every writer also has a buffer-reusing `write_*_into(&mut Vec<u8>)` variant and (with the
//! default `std` feature) a streaming `write_*_to(..., impl std::io::Write)` variant. Disable
//! default features for `#![no_std]` environments with `alloc`.
//!
//! ```
//! use stb_image_write_nrp::{Channels, Image, WriteOptions, write_png};
//!
//! let pixels = [255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255];
//! let image = Image::new(&pixels, 2, 2, Channels::Rgb).unwrap();
//! let png = write_png(&image, &WriteOptions::default());
//! assert_eq!(&png[1..4], b"PNG");
//! ```

#![cfg_attr(not(feature = "std"), no_std)]
#![forbid(unsafe_code)]
#![warn(missing_docs)]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod bmp;
mod hdr;
mod jpeg;
mod png;
mod tables;
mod tga;
mod zlib;

#[cfg(feature = "std")]
pub use bmp::write_bmp_to;
pub use bmp::{write_bmp, write_bmp_into};

#[cfg(feature = "std")]
pub use hdr::write_hdr_to;
pub use hdr::{HdrImage, HdrRows, write_hdr, write_hdr_into};

pub use jpeg::{MAX_JPEG_DIMENSION, try_write_jpg, try_write_jpg_into, write_jpg, write_jpg_into};
#[cfg(feature = "std")]
pub use jpeg::{try_write_jpg_to, write_jpg_to};

#[cfg(all(feature = "std", feature = "libdeflate"))]
pub use png::write_png_libdeflate_to;
#[cfg(all(feature = "std", feature = "miniz"))]
pub use png::write_png_miniz_to;
pub use png::{write_png, write_png_into, write_png_with_zlib, write_png_with_zlib_into};
#[cfg(feature = "libdeflate")]
pub use png::{write_png_libdeflate, write_png_libdeflate_into};
#[cfg(feature = "miniz")]
pub use png::{write_png_miniz, write_png_miniz_into};
#[cfg(feature = "std")]
pub use png::{write_png_to, write_png_with_zlib_to};

pub use tga::{
    MAX_TGA_DIMENSION, try_write_tga, try_write_tga_with_options, write_tga, write_tga_into,
    write_tga_with_options, write_tga_with_options_into,
};
#[cfg(feature = "std")]
pub use tga::{write_tga_to, write_tga_with_options_to};

pub use zlib::{zlib_compress, zlib_compress_into, zlib_compress_valid, zlib_compress_valid_into};

use core::fmt;
use core::iter::FusedIterator;

/// The channels of each pixel, one byte (or one `f32` in [`HdrImage`]) each.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Channels {
    /// One channel: grey.
    Grey = 1,
    /// Two channels: grey, then alpha.
    GreyAlpha = 2,
    /// Three channels: red, green and blue.
    Rgb = 3,
    /// Four channels: red, green, blue and alpha.
    Rgba = 4,
}

impl Channels {
    /// The channels for a count of 1 to 4.
    #[must_use]
    pub const fn from_count(count: u8) -> Option<Channels> {
        match count {
            1 => Some(Channels::Grey),
            2 => Some(Channels::GreyAlpha),
            3 => Some(Channels::Rgb),
            4 => Some(Channels::Rgba),
            _ => None,
        }
    }

    /// The number of channels, which is also the bytes in an 8-bit pixel.
    #[must_use]
    pub const fn count(self) -> usize {
        self as usize
    }

    /// Whether the last channel is alpha.
    #[must_use]
    pub const fn has_alpha(self) -> bool {
        matches!(self, Channels::GreyAlpha | Channels::Rgba)
    }
}

impl From<Channels> for u8 {
    fn from(channels: Channels) -> Self {
        channels as u8
    }
}

impl TryFrom<u8> for Channels {
    type Error = InvalidChannels;

    fn try_from(count: u8) -> Result<Self, Self::Error> {
        Channels::from_count(count).ok_or(InvalidChannels(count))
    }
}

/// The error returned when converting a channel count outside `1..=4` into [`Channels`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct InvalidChannels(pub u8);

impl fmt::Display for InvalidChannels {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "channel count {} is not supported (use 1 to 4)", self.0)
    }
}

impl core::error::Error for InvalidChannels {}

/// The pixels of an image to write: `height` rows of `width` pixels, from the top, each row
/// `stride` bytes after the one before.
///
/// Two [`Image`] values are equal when they have the same dimensions, channels, and row pixel
/// bytes, regardless of `stride` or trailing buffer bytes.
#[derive(Clone, Copy, Debug)]
pub struct Image<'a> {
    pixels: &'a [u8],
    width: u32,
    height: u32,
    channels: Channels,
    stride: usize,
}

/// The largest width or height the writers accept (`INT_MAX / 4`, as the original has it).
pub const MAX_DIMENSION: u32 = i32::MAX as u32 / 4;

impl<'a> Image<'a> {
    /// An image whose rows follow one another without gaps.
    ///
    /// # Errors
    ///
    /// As [`Image::with_stride`] gives them.
    pub fn new(
        pixels: &'a [u8],
        width: u32,
        height: u32,
        channels: Channels,
    ) -> Result<Image<'a>, ImageError> {
        if width == 0 || height == 0 {
            return Err(ImageError::Empty);
        }
        if width > MAX_DIMENSION || height > MAX_DIMENSION {
            return Err(ImageError::TooLarge);
        }
        let stride = (width as usize)
            .checked_mul(channels.count())
            .ok_or(ImageError::TooLarge)?;
        Image::with_stride(pixels, width, height, channels, stride)
    }

    /// An image whose rows start `stride` bytes apart, which may be more than the bytes of a
    /// row; whatever lies between rows is not read.
    ///
    /// # Errors
    ///
    /// [`ImageError::Empty`] if the width or the height is zero, [`ImageError::TooLarge`] if
    /// either is above [`MAX_DIMENSION`], [`ImageError::StrideTooShort`] if `stride` is less
    /// than the bytes of a row, and [`ImageError::NotEnoughPixels`] if `pixels` ends before
    /// the last row does.
    pub fn with_stride(
        pixels: &'a [u8],
        width: u32,
        height: u32,
        channels: Channels,
        stride: usize,
    ) -> Result<Image<'a>, ImageError> {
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
        Ok(Image {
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

    /// The bytes from the start of one row to the start of the next.
    #[must_use]
    pub const fn stride(&self) -> usize {
        self.stride
    }

    /// The underlying pixel buffer passed when the image was constructed.
    ///
    /// For strided images, rows start [`Image::stride`] bytes apart; use [`Image::row`] or
    /// [`Image::rows`] for each row's pixel bytes without inter-row padding.
    #[must_use]
    pub const fn pixels(&self) -> &'a [u8] {
        self.pixels
    }

    /// The pixel bytes of row `y` (counted from `0` at the top, excluding any stride padding),
    /// or `None` if `y >= self.height()`.
    #[must_use]
    pub fn row(&self, y: u32) -> Option<&'a [u8]> {
        (y < self.height).then(|| self.row_slice(y as usize))
    }

    /// An iterator over the rows from top to bottom, excluding any stride padding between rows.
    pub const fn rows(&self) -> Rows<'a> {
        Rows {
            image: *self,
            front: 0,
            back: self.height,
        }
    }

    /// The bytes of row `y`, counted from the top.
    fn row_slice(&self, y: usize) -> &'a [u8] {
        let start = y * self.stride;
        &self.pixels[start..start + self.width as usize * self.channels.count()]
    }

    /// Row `y` of the file, which is row `y` of the image, or counted from the bottom when
    /// `flip`.
    fn file_row(&self, y: usize, flip: bool) -> &'a [u8] {
        self.row_slice(if flip {
            self.height as usize - 1 - y
        } else {
            y
        })
    }
}

impl PartialEq for Image<'_> {
    fn eq(&self, other: &Self) -> bool {
        if (self.width, self.height, self.channels) != (other.width, other.height, other.channels) {
            return false;
        }
        let row_bytes = self.width as usize * self.channels.count();
        if self.stride == row_bytes && other.stride == row_bytes {
            let total = row_bytes * self.height as usize;
            self.pixels[..total] == other.pixels[..total]
        } else {
            self.rows().eq(other.rows())
        }
    }
}

impl Eq for Image<'_> {}

/// An iterator over the rows of an [`Image`], from top to bottom, without any padding between
/// rows.
#[derive(Clone, Debug)]
#[must_use]
pub struct Rows<'a> {
    image: Image<'a>,
    front: u32,
    back: u32,
}

impl<'a> Iterator for Rows<'a> {
    type Item = &'a [u8];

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

impl DoubleEndedIterator for Rows<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.front < self.back {
            self.back -= 1;
            Some(self.image.row_slice(self.back as usize))
        } else {
            None
        }
    }
}

impl ExactSizeIterator for Rows<'_> {}
impl FusedIterator for Rows<'_> {}

/// Why an [`Image`] or [`HdrImage`] could not be made, or why a format-checked writer refused
/// an oversized image.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ImageError {
    /// The width or the height is zero.
    Empty,
    /// The width or the height is above [`MAX_DIMENSION`] (or above `65,535` for
    /// [`try_write_jpg`] and [`try_write_tga`]).
    TooLarge,
    /// The stride is less than the bytes (or `f32` values) of a row.
    StrideTooShort,
    /// The pixels end before the last row does.
    NotEnoughPixels,
}

impl fmt::Display for ImageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            ImageError::Empty => "the image has no pixels",
            ImageError::TooLarge => "the image is wider or taller than the writers accept",
            ImageError::StrideTooShort => "the stride is shorter than a row",
            ImageError::NotEnoughPixels => "the pixels end before the last row",
        })
    }
}

impl core::error::Error for ImageError {}

/// A PNG row filter: what each byte is stored as the difference from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PngFilter {
    /// Nothing: the bytes as they are.
    None = 0,
    /// The byte one pixel to the left.
    Sub = 1,
    /// The byte one row up.
    Up = 2,
    /// The average of those two.
    Average = 3,
    /// Whichever of left, up and up-left is nearest the Paeth predictor.
    Paeth = 4,
}

impl PngFilter {
    /// The PNG filter for a filter type byte of `0..=4`.
    #[must_use]
    pub const fn from_code(code: u8) -> Option<PngFilter> {
        match code {
            0 => Some(PngFilter::None),
            1 => Some(PngFilter::Sub),
            2 => Some(PngFilter::Up),
            3 => Some(PngFilter::Average),
            4 => Some(PngFilter::Paeth),
            _ => None,
        }
    }

    /// The PNG filter type byte (`0..=4`).
    #[must_use]
    pub const fn code(self) -> u8 {
        self as u8
    }
}

impl From<PngFilter> for u8 {
    fn from(filter: PngFilter) -> Self {
        filter as u8
    }
}

impl TryFrom<u8> for PngFilter {
    type Error = InvalidPngFilter;

    fn try_from(code: u8) -> Result<Self, Self::Error> {
        PngFilter::from_code(code).ok_or(InvalidPngFilter(code))
    }
}

/// The error returned when converting a filter byte outside `0..=4` into [`PngFilter`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct InvalidPngFilter(pub u8);

impl fmt::Display for InvalidPngFilter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "PNG filter code {} is not supported (use 0 to 4)",
            self.0
        )
    }
}

impl core::error::Error for InvalidPngFilter {}

/// The settings the original keeps in globals.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WriteOptions {
    /// How hard the PNG writer's compressor searches for repeats
    /// (`stbi_write_png_compression_level`): see [`zlib_compress`]. 8 by default; below 5
    /// counts as 5, and above 32,768 counts as 32,768.
    pub png_compression_level: u32,
    /// The filter for every row of a PNG, or `None` to try all five on each row and keep the
    /// one whose bytes are smallest (`stbi_write_force_png_filter`). `None` by default.
    pub png_filter: Option<PngFilter>,
    /// Write the image upside down: the last row first (`stbi_flip_vertically_on_write`).
    pub flip_vertically: bool,
}

impl WriteOptions {
    /// Default options (`png_compression_level: 8`, `png_filter: None`,
    /// `flip_vertically: false`).
    #[must_use]
    pub const fn new() -> WriteOptions {
        WriteOptions {
            png_compression_level: 8,
            png_filter: None,
            flip_vertically: false,
        }
    }

    /// Sets [`WriteOptions::png_compression_level`].
    #[must_use]
    pub const fn with_png_compression_level(mut self, level: u32) -> WriteOptions {
        self.png_compression_level = level;
        self
    }

    /// Sets [`WriteOptions::png_filter`].
    #[must_use]
    pub const fn with_png_filter(mut self, filter: Option<PngFilter>) -> WriteOptions {
        self.png_filter = filter;
        self
    }

    /// Sets [`WriteOptions::flip_vertically`].
    #[must_use]
    pub const fn with_flip_vertically(mut self, flip: bool) -> WriteOptions {
        self.flip_vertically = flip;
        self
    }
}

impl Default for WriteOptions {
    fn default() -> WriteOptions {
        WriteOptions::new()
    }
}

/// Settings for [`write_tga_with_options`], including TGA run-length encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TgaOptions {
    /// Compress runs of identical pixels within each row (`stbi_write_tga_with_rle`). `true`
    /// by default.
    pub tga_with_rle: bool,
    /// Write the image upside down: the last row first (`stbi_flip_vertically_on_write`).
    pub flip_vertically: bool,
}

impl TgaOptions {
    /// Default TGA options (`tga_with_rle: true`, `flip_vertically: false`).
    #[must_use]
    pub const fn new() -> TgaOptions {
        TgaOptions {
            tga_with_rle: true,
            flip_vertically: false,
        }
    }

    /// Sets [`TgaOptions::tga_with_rle`].
    #[must_use]
    pub const fn with_rle(mut self, rle: bool) -> TgaOptions {
        self.tga_with_rle = rle;
        self
    }

    /// Sets [`TgaOptions::flip_vertically`].
    #[must_use]
    pub const fn with_flip_vertically(mut self, flip: bool) -> TgaOptions {
        self.flip_vertically = flip;
        self
    }
}

impl Default for TgaOptions {
    fn default() -> TgaOptions {
        TgaOptions::new()
    }
}

impl From<&WriteOptions> for TgaOptions {
    fn from(options: &WriteOptions) -> TgaOptions {
        TgaOptions {
            tga_with_rle: true,
            flip_vertically: options.flip_vertically,
        }
    }
}

impl From<WriteOptions> for TgaOptions {
    fn from(options: WriteOptions) -> TgaOptions {
        TgaOptions::from(&options)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;
    use alloc::vec::Vec;

    #[test]
    fn images_are_checked_when_made_including_32_bit_overflow_inputs() {
        let pixels = [0u8; 45];
        assert!(Image::new(&pixels, 5, 3, Channels::Rgb).is_ok());
        assert_eq!(
            Image::new(&pixels, 0, 3, Channels::Rgb).unwrap_err(),
            ImageError::Empty
        );
        assert_eq!(
            Image::new(&pixels, 0, u32::MAX, Channels::Rgba).unwrap_err(),
            ImageError::Empty
        );
        // Previously `width as usize * channels.count()` overflowed on 32-bit before checking
        // `MAX_DIMENSION`.
        assert_eq!(
            Image::new(&pixels, u32::MAX, 1, Channels::Rgba).unwrap_err(),
            ImageError::TooLarge
        );
        assert_eq!(
            Image::new(&pixels, 1, u32::MAX, Channels::Rgba).unwrap_err(),
            ImageError::TooLarge
        );
        assert_eq!(
            Image::new(&pixels[..44], 5, 3, Channels::Rgb).unwrap_err(),
            ImageError::NotEnoughPixels
        );
        assert_eq!(
            Image::with_stride(&pixels, 5, 3, Channels::Rgb, 14).unwrap_err(),
            ImageError::StrideTooShort
        );
        // The last row need not be followed by a whole stride.
        assert!(Image::with_stride(&pixels, 5, 2, Channels::Rgb, 30).is_ok());
        assert_eq!(
            Image::new(&pixels, MAX_DIMENSION + 1, 1, Channels::Grey).unwrap_err(),
            ImageError::TooLarge
        );
    }

    #[test]
    fn image_accessors_rows_equality_conversions_and_builders() {
        let raw: Vec<u8> = (0..12).collect();
        let mut padded = [0xCDu8; 20];
        padded[..6].copy_from_slice(&raw[..6]);
        padded[10..16].copy_from_slice(&raw[6..12]);

        let a = Image::new(&raw, 2, 2, Channels::Rgb).unwrap();
        let b = Image::with_stride(&padded, 2, 2, Channels::Rgb, 10).unwrap();
        assert_eq!(a, b);
        assert_eq!(b.pixels().len(), 20);
        assert_eq!(b.row(0), Some(&raw[..6]));
        assert_eq!(b.row(1), Some(&raw[6..12]));
        assert_eq!(b.row(2), None);

        let mut rows = b.rows();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows.next(), Some(&raw[..6]));
        assert_eq!(rows.next_back(), Some(&raw[6..12]));
        assert_eq!(rows.next(), None);
        assert_eq!(rows.next_back(), None);

        for n in 1..=4u8 {
            let ch = Channels::try_from(n).unwrap();
            assert_eq!(u8::from(ch), n);
            assert_eq!(Channels::from_count(n), Some(ch));
        }
        assert_eq!(Channels::try_from(0), Err(InvalidChannels(0)));
        assert_eq!(Channels::try_from(5), Err(InvalidChannels(5)));
        assert!(InvalidChannels(5).to_string().contains('5'));

        for code in 0..=4u8 {
            let f = PngFilter::try_from(code).unwrap();
            assert_eq!(f.code(), code);
            assert_eq!(u8::from(f), code);
            assert_eq!(PngFilter::from_code(code), Some(f));
        }
        assert_eq!(PngFilter::from_code(5), None);
        assert_eq!(PngFilter::try_from(9), Err(InvalidPngFilter(9)));
        assert!(InvalidPngFilter(9).to_string().contains('9'));

        let opts = WriteOptions::new()
            .with_png_compression_level(12)
            .with_png_filter(Some(PngFilter::Sub))
            .with_flip_vertically(true);
        assert_eq!(
            opts,
            WriteOptions {
                png_compression_level: 12,
                png_filter: Some(PngFilter::Sub),
                flip_vertically: true,
            }
        );

        let tga_opts = TgaOptions::from(opts).with_rle(false);
        assert_eq!(
            tga_opts,
            TgaOptions {
                tga_with_rle: false,
                flip_vertically: true,
            }
        );
    }
}

/// The README's examples, compiled and run as doctests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;

/// The Guide's examples, compiled and run as doctests.
#[cfg(doctest)]
#[doc = include_str!("../docs/guide.md")]
struct GuideDoctests;
