//! The 8-bit and 16-bit PNG writers (`stbi_write_png_to_mem` and 16-bit big-endian PNG).

use alloc::vec;
use alloc::vec::Vec;

use crate::tables::CRC_TABLES;
use crate::{Channels, Image, Image16, PngFilter, WriteOptions, zlib_compress};

const PNG_SIGNATURE: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];

/// Total byte size of the filtered scanline buffer: `(width * bpp + 1) * height`.
fn png_filtered_len(width: u32, height: u32, bpp: usize) -> Option<usize> {
    (width as usize)
        .checked_mul(bpp)
        .and_then(|row_len| row_len.checked_add(1))
        .and_then(|pitch| pitch.checked_mul(height as usize))
}

/// Builds the 13-byte `IHDR` payload for `width`, `height`, `bit_depth`, and `channels`.
fn ihdr_bytes(width: u32, height: u32, bit_depth: u8, channels: Channels) -> [u8; 13] {
    let mut header = [0u8; 13];
    header[..4].copy_from_slice(&width.to_be_bytes());
    header[4..8].copy_from_slice(&height.to_be_bytes());
    header[8] = bit_depth;
    header[9] = match channels {
        Channels::Grey => 0,
        Channels::GreyAlpha => 4,
        Channels::Rgb => 2,
        Channels::Rgba => 6,
    };
    header
}

/// Sum of absolute signed byte values, wrapping as 32-bit `int` does in `stb_image_write.h`.
#[inline]
fn filter_estimate(bytes: &[u8]) -> i32 {
    bytes.iter().fold(0i32, |sum, &byte| {
        sum.wrapping_add(i32::from(byte as i8).abs())
    })
}

/// Where the best-so-far filtered row currently resides during adaptive filter selection.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BestBuf {
    Row,
    Line,
    Candidate,
}

/// Chooses the filter whose `estimate_of` score is smallest (keeping the first on a tie, even
/// when every filter scores `i32::MAX`) and leaves the winning filtered bytes in `line`.
fn select_best_filter(
    line: &mut [u8],
    candidate: &mut [u8],
    row: &[u8],
    up: Option<&[u8]>,
    n: usize,
    mut estimate_of: impl FnMut(&[u8]) -> i32,
) -> PngFilter {
    // `PngFilter::None` leaves `row` unchanged, so score `row` in place without copying first.
    let mut best: Option<(PngFilter, i32)> = Some((PngFilter::None, estimate_of(row)));
    let mut where_best = BestBuf::Row;

    for filter in [
        PngFilter::Sub,
        PngFilter::Up,
        PngFilter::Average,
        PngFilter::Paeth,
    ] {
        // Filter directly into whichever scratch buffer does not hold the current winner.
        let estimate = if where_best == BestBuf::Line {
            filter_row(candidate, row, up, n, filter);
            estimate_of(candidate)
        } else {
            filter_row(line, row, up, n, filter);
            estimate_of(line)
        };
        if best.is_none_or(|(_, best_est)| estimate < best_est) {
            best = Some((filter, estimate));
            where_best = if where_best == BestBuf::Line {
                BestBuf::Candidate
            } else {
                BestBuf::Line
            };
        }
    }

    match where_best {
        BestBuf::Row => line.copy_from_slice(row),
        BestBuf::Candidate => line.copy_from_slice(candidate),
        BestBuf::Line => {}
    }
    best.map_or(PngFilter::None, |(filter, _)| filter)
}

/// Filters all rows of `image` into `(row_len + 1) * height` bytes ready for zlib compression.
fn filter_image(image: &Image, options: WriteOptions) -> Vec<u8> {
    let n = image.channels.count();
    let row_len = image.width as usize * n;
    let total = png_filtered_len(image.width, image.height, n)
        .expect("PNG filtered buffer size exceeds usize::MAX");

    let mut filtered = vec![0u8; total];
    let mut candidate = if options.png_filter.is_none() {
        vec![0u8; row_len]
    } else {
        Vec::new()
    };

    for (y, out) in filtered.chunks_exact_mut(row_len + 1).enumerate() {
        let row = image.file_row(y, options.flip_vertically);
        let up = (y > 0).then(|| image.file_row(y - 1, options.flip_vertically));
        // (A row is its filter's byte, then the filtered bytes.)
        let (filter_byte, line) = out.split_at_mut(1);
        let filter = if let Some(filter) = options.png_filter {
            filter_row(line, row, up, n, filter);
            filter
        } else {
            select_best_filter(line, &mut candidate, row, up, n, filter_estimate)
        };
        filter_byte[0] = filter as u8;
    }
    filtered
}

/// Encodes each `u16` sample of `samples` into big-endian byte pairs in `out`.
#[inline]
fn samples_to_be_bytes(samples: &[u16], out: &mut [u8]) {
    let (pairs, _) = out.as_chunks_mut::<2>();
    for (dst, &sample) in pairs.iter_mut().zip(samples) {
        *dst = sample.to_be_bytes();
    }
}

/// Filters all rows of 16-bit `image` (big-endian channel samples, stepping predictors by
/// `bpp = channels.count() * 2` bytes) into `(row_len + 1) * height` bytes ready for zlib
/// compression.
fn filter_image_16(image: &Image16<'_>, options: WriteOptions) -> Vec<u8> {
    let bpp = image.channels.count() * 2;
    let row_len = image.width as usize * bpp;
    let total = png_filtered_len(image.width, image.height, bpp)
        .expect("PNG filtered buffer size exceeds usize::MAX");

    let mut filtered = vec![0u8; total];
    let mut row_be = vec![0u8; row_len];
    let mut up_be = if image.height > 1 {
        vec![0u8; row_len]
    } else {
        Vec::new()
    };
    let mut candidate = if options.png_filter.is_none() {
        vec![0u8; row_len]
    } else {
        Vec::new()
    };

    for (y, out) in filtered.chunks_exact_mut(row_len + 1).enumerate() {
        samples_to_be_bytes(image.file_row(y, options.flip_vertically), &mut row_be);
        let up = (y > 0).then_some(up_be.as_slice());
        let (filter_byte, line) = out.split_at_mut(1);
        let filter = if let Some(filter) = options.png_filter {
            filter_row(line, &row_be, up, bpp, filter);
            filter
        } else {
            select_best_filter(line, &mut candidate, &row_be, up, bpp, filter_estimate)
        };
        filter_byte[0] = filter as u8;
        if y + 1 < image.height as usize {
            core::mem::swap(&mut row_be, &mut up_be);
        }
    }
    filtered
}

/// Assembles the PNG signature and `IHDR`, `IDAT`, and `IEND` chunks into `out`.
fn write_png_chunks_into(
    width: u32,
    height: u32,
    bit_depth: u8,
    channels: Channels,
    zlib: &[u8],
    out: &mut Vec<u8>,
) {
    assert!(
        u32::try_from(zlib.len()).is_ok(),
        "PNG IDAT chunk exceeds u32::MAX bytes"
    );

    out.clear();
    out.reserve(57usize.saturating_add(zlib.len()));
    out.extend_from_slice(&PNG_SIGNATURE);
    let header = ihdr_bytes(width, height, bit_depth, channels);
    write_chunk(out, *b"IHDR", &header);
    write_chunk(out, *b"IDAT", zlib);
    write_chunk(out, *b"IEND", &[]);
}

/// The bytes of a `.png` file of `image`, 8 bits a channel (`stbi_write_png_to_mem`).
///
/// Each row is filtered with [`WriteOptions::png_filter`], or, by default, with whichever of
/// the five filters leaves the smallest bytes, and the rows are compressed with
/// [`zlib_compress`] at [`WriteOptions::png_compression_level`].
///
/// # Panics
///
/// Panics if the filtered scanline buffer exceeds `usize::MAX` (possible only on 32-bit
/// targets for multi-gigabyte images).
#[must_use]
pub fn write_png(image: &Image, options: &WriteOptions) -> Vec<u8> {
    write_png_with_zlib(image, options, zlib_compress)
}

/// Clears `out` and writes a `.png` file of `image` into it, reusing `out`'s allocation.
///
/// # Panics
///
/// Panics if the filtered scanline buffer exceeds `usize::MAX` (possible only on 32-bit
/// targets for multi-gigabyte images).
pub fn write_png_into(image: &Image, options: &WriteOptions, out: &mut Vec<u8>) {
    write_png_with_zlib_into(image, options, zlib_compress, out);
}

/// Writes a `.png` file of `image` using `compress` to compress the filtered scanlines to a
/// zlib stream (`STBIW_ZLIB_COMPRESS`).
///
/// `compress` receives the filtered rows (`(width * channels + 1) * height` bytes) and
/// [`WriteOptions::png_compression_level`], and must return a valid RFC 1950 zlib stream for
/// the `IDAT` chunk.
///
/// # Panics
///
/// Panics if the filtered scanline buffer exceeds `usize::MAX` or if `compress` returns more
/// than `u32::MAX` bytes.
#[must_use]
pub fn write_png_with_zlib<F>(image: &Image, options: &WriteOptions, compress: F) -> Vec<u8>
where
    F: FnOnce(&[u8], u32) -> Vec<u8>,
{
    let mut out = Vec::new();
    write_png_with_zlib_into(image, options, compress, &mut out);
    out
}

/// Clears `out` and writes a `.png` file of `image` into it using `compress` for the `IDAT`
/// zlib stream, reusing `out`'s allocation.
///
/// # Panics
///
/// Panics if the filtered scanline buffer exceeds `usize::MAX` or if `compress` returns more
/// than `u32::MAX` bytes.
pub fn write_png_with_zlib_into<F>(
    image: &Image,
    options: &WriteOptions,
    compress: F,
    out: &mut Vec<u8>,
) where
    F: FnOnce(&[u8], u32) -> Vec<u8>,
{
    let filtered = filter_image(image, *options);
    let zlib = compress(&filtered, options.png_compression_level);
    drop(filtered);
    write_png_chunks_into(image.width, image.height, 8, image.channels, &zlib, out);
}

/// Writes a `.png` file of `image` compressed with `miniz_nrp` instead of [`zlib_compress`].
///
/// [`WriteOptions::png_compression_level`] maps to `miniz_nrp::Level` (`0..=10`; values above
/// `10` clamp to `10`). This produces smaller PNG files than [`write_png`] while remaining a
/// standard PNG readable by any decoder.
///
/// # Panics
///
/// Panics if the filtered scanline buffer exceeds `usize::MAX`.
#[cfg(feature = "miniz")]
#[cfg_attr(docsrs, doc(cfg(feature = "miniz")))]
#[must_use]
pub fn write_png_miniz(image: &Image, options: &WriteOptions) -> Vec<u8> {
    let mut out = Vec::new();
    write_png_miniz_into(image, options, &mut out);
    out
}

/// Clears `out` and writes a `.png` file of `image` compressed with `miniz_nrp` into it.
///
/// # Panics
///
/// Panics if the filtered scanline buffer exceeds `usize::MAX`.
#[cfg(feature = "miniz")]
#[cfg_attr(docsrs, doc(cfg(feature = "miniz")))]
pub fn write_png_miniz_into(image: &Image, options: &WriteOptions, out: &mut Vec<u8>) {
    write_png_with_zlib_into(image, options, compress_miniz, out);
}

#[cfg(feature = "miniz")]
fn compress_miniz(filtered: &[u8], level: u32) -> Vec<u8> {
    let mz_level = miniz_nrp::Level::new(level.min(10) as u8).unwrap_or(miniz_nrp::Level::UBER);
    miniz_nrp::compress(filtered, mz_level)
}

/// Writes a `.png` file of `image` compressed with `libdeflate_nrp` instead of
/// [`zlib_compress`].
///
/// [`WriteOptions::png_compression_level`] maps to `libdeflate_nrp::Level` (`0..=9`; values
/// above `9` clamp to `9`). This produces smaller, faster-compressed PNG files than
/// [`write_png`] while remaining a standard PNG readable by any decoder.
///
/// # Panics
///
/// Panics if the filtered scanline buffer exceeds `usize::MAX`.
#[cfg(feature = "libdeflate")]
#[cfg_attr(docsrs, doc(cfg(feature = "libdeflate")))]
#[must_use]
pub fn write_png_libdeflate(image: &Image, options: &WriteOptions) -> Vec<u8> {
    let mut out = Vec::new();
    write_png_libdeflate_into(image, options, &mut out);
    out
}

/// Clears `out` and writes a `.png` file of `image` compressed with `libdeflate_nrp` into it.
///
/// # Panics
///
/// Panics if the filtered scanline buffer exceeds `usize::MAX`.
#[cfg(feature = "libdeflate")]
#[cfg_attr(docsrs, doc(cfg(feature = "libdeflate")))]
pub fn write_png_libdeflate_into(image: &Image, options: &WriteOptions, out: &mut Vec<u8>) {
    write_png_with_zlib_into(image, options, compress_libdeflate, out);
}

#[cfg(feature = "libdeflate")]
fn compress_libdeflate(filtered: &[u8], level: u32) -> Vec<u8> {
    let ld_level =
        libdeflate_nrp::Level::new(level.min(9) as u8).unwrap_or(libdeflate_nrp::Level::BEST);
    libdeflate_nrp::zlib_compress(filtered, ld_level)
}

/// Streams a `.png` file of `image` to `writer` (`stbi_write_png_to_func`).
///
/// # Errors
///
/// Returns any I/O error reported by `writer`, or [`std::io::ErrorKind::InvalidInput`] if the
/// filtered buffer or `IDAT` chunk exceeds format limits.
#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
pub fn write_png_to(
    image: &Image,
    options: &WriteOptions,
    writer: impl std::io::Write,
) -> std::io::Result<()> {
    write_png_with_zlib_to(image, options, zlib_compress, writer)
}

/// Streams a `.png` file of `image` to `writer`, compressing the filtered scanlines with
/// `compress`.
///
/// # Errors
///
/// Returns any I/O error reported by `writer`, or [`std::io::ErrorKind::InvalidInput`] if the
/// filtered buffer exceeds `usize::MAX` or `compress` returns more than `u32::MAX` bytes.
#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
pub fn write_png_with_zlib_to<F, W>(
    image: &Image,
    options: &WriteOptions,
    compress: F,
    mut writer: W,
) -> std::io::Result<()>
where
    F: FnOnce(&[u8], u32) -> Vec<u8>,
    W: std::io::Write,
{
    if png_filtered_len(image.width, image.height, image.channels.count()).is_none() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "PNG filtered buffer size overflow",
        ));
    }
    let filtered = filter_image(image, *options);
    let zlib = compress(&filtered, options.png_compression_level);
    drop(filtered);
    write_png_chunks_to(
        &mut writer,
        image.width,
        image.height,
        8,
        image.channels,
        &zlib,
    )
}

/// Streams a `.png` file of `image` compressed with `miniz_nrp` to `writer`.
///
/// # Errors
///
/// Returns any I/O error reported by `writer`, or [`std::io::ErrorKind::InvalidInput`] if the
/// filtered buffer exceeds `usize::MAX`.
#[cfg(all(feature = "std", feature = "miniz"))]
#[cfg_attr(docsrs, doc(cfg(all(feature = "std", feature = "miniz"))))]
pub fn write_png_miniz_to(
    image: &Image,
    options: &WriteOptions,
    writer: impl std::io::Write,
) -> std::io::Result<()> {
    write_png_with_zlib_to(image, options, compress_miniz, writer)
}

/// Streams a `.png` file of `image` compressed with `libdeflate_nrp` to `writer`.
///
/// # Errors
///
/// Returns any I/O error reported by `writer`, or [`std::io::ErrorKind::InvalidInput`] if the
/// filtered buffer exceeds `usize::MAX`.
#[cfg(all(feature = "std", feature = "libdeflate"))]
#[cfg_attr(docsrs, doc(cfg(all(feature = "std", feature = "libdeflate"))))]
pub fn write_png_libdeflate_to(
    image: &Image,
    options: &WriteOptions,
    writer: impl std::io::Write,
) -> std::io::Result<()> {
    write_png_with_zlib_to(image, options, compress_libdeflate, writer)
}

/// The bytes of a 16-bit `.png` file of `image`, with big-endian (`u16::to_be_bytes()`) network
/// byte order per channel sample and `IHDR` bit depth `16`.
///
/// Each row is filtered with [`WriteOptions::png_filter`], or, by default, with whichever of
/// the five PNG filters (`None`, `Sub`, `Up`, `Average`, `Paeth`, stepping predictors by
/// `channels.count() * 2` bytes) leaves the smallest signed-byte sum, and compressed with
/// [`zlib_compress`] at [`WriteOptions::png_compression_level`].
///
/// # Panics
///
/// Panics if the filtered scanline buffer exceeds `usize::MAX` (possible only on 32-bit
/// targets for multi-gigabyte images).
#[must_use]
pub fn write_png_16(image: &Image16<'_>, options: &WriteOptions) -> Vec<u8> {
    write_png_16_with_zlib(image, options, zlib_compress)
}

/// Clears `out` and writes a 16-bit `.png` file of `image` into it, reusing `out`'s allocation.
///
/// # Panics
///
/// Panics if the filtered scanline buffer exceeds `usize::MAX` (possible only on 32-bit
/// targets for multi-gigabyte images).
pub fn write_png_16_into(image: &Image16<'_>, options: &WriteOptions, out: &mut Vec<u8>) {
    write_png_16_with_zlib_into(image, options, zlib_compress, out);
}

/// Writes a 16-bit `.png` file of `image` using `compress_fn` to compress the filtered
/// big-endian scanlines to a zlib stream.
///
/// `compress_fn` receives the filtered rows (`(width * channels * 2 + 1) * height` bytes) and
/// [`WriteOptions::png_compression_level`], and must return a valid RFC 1950 zlib stream for
/// the `IDAT` chunk.
///
/// # Panics
///
/// Panics if the filtered scanline buffer exceeds `usize::MAX` or if `compress_fn` returns more
/// than `u32::MAX` bytes.
#[must_use]
pub fn write_png_16_with_zlib<F>(
    image: &Image16<'_>,
    options: &WriteOptions,
    compress_fn: F,
) -> Vec<u8>
where
    F: FnOnce(&[u8], u32) -> Vec<u8>,
{
    let mut out = Vec::new();
    write_png_16_with_zlib_into(image, options, compress_fn, &mut out);
    out
}

/// Clears `out` and writes a 16-bit `.png` file of `image` into it using `compress_fn` for the
/// `IDAT` zlib stream, reusing `out`'s allocation.
///
/// # Panics
///
/// Panics if the filtered scanline buffer exceeds `usize::MAX` or if `compress_fn` returns more
/// than `u32::MAX` bytes.
pub fn write_png_16_with_zlib_into<F>(
    image: &Image16<'_>,
    options: &WriteOptions,
    compress_fn: F,
    out: &mut Vec<u8>,
) where
    F: FnOnce(&[u8], u32) -> Vec<u8>,
{
    let filtered = filter_image_16(image, *options);
    let zlib = compress_fn(&filtered, options.png_compression_level);
    drop(filtered);
    write_png_chunks_into(image.width, image.height, 16, image.channels, &zlib, out);
}

/// Writes a 16-bit `.png` file of `image` compressed with `miniz_nrp` instead of
/// [`zlib_compress`].
///
/// [`WriteOptions::png_compression_level`] maps to `miniz_nrp::Level` (`0..=10`; values above
/// `10` clamp to `10`).
///
/// # Panics
///
/// Panics if the filtered scanline buffer exceeds `usize::MAX`.
#[cfg(feature = "miniz")]
#[cfg_attr(docsrs, doc(cfg(feature = "miniz")))]
#[must_use]
pub fn write_png_16_miniz(image: &Image16<'_>, options: &WriteOptions) -> Vec<u8> {
    let mut out = Vec::new();
    write_png_16_miniz_into(image, options, &mut out);
    out
}

/// Clears `out` and writes a 16-bit `.png` file of `image` compressed with `miniz_nrp` into it.
///
/// # Panics
///
/// Panics if the filtered scanline buffer exceeds `usize::MAX`.
#[cfg(feature = "miniz")]
#[cfg_attr(docsrs, doc(cfg(feature = "miniz")))]
pub fn write_png_16_miniz_into(image: &Image16<'_>, options: &WriteOptions, out: &mut Vec<u8>) {
    write_png_16_with_zlib_into(image, options, compress_miniz, out);
}

/// Writes a 16-bit `.png` file of `image` compressed with `libdeflate_nrp` instead of
/// [`zlib_compress`].
///
/// [`WriteOptions::png_compression_level`] maps to `libdeflate_nrp::Level` (`0..=9`; values
/// above `9` clamp to `9`).
///
/// # Panics
///
/// Panics if the filtered scanline buffer exceeds `usize::MAX`.
#[cfg(feature = "libdeflate")]
#[cfg_attr(docsrs, doc(cfg(feature = "libdeflate")))]
#[must_use]
pub fn write_png_16_libdeflate(image: &Image16<'_>, options: &WriteOptions) -> Vec<u8> {
    let mut out = Vec::new();
    write_png_16_libdeflate_into(image, options, &mut out);
    out
}

/// Clears `out` and writes a 16-bit `.png` file of `image` compressed with `libdeflate_nrp`
/// into it.
///
/// # Panics
///
/// Panics if the filtered scanline buffer exceeds `usize::MAX`.
#[cfg(feature = "libdeflate")]
#[cfg_attr(docsrs, doc(cfg(feature = "libdeflate")))]
pub fn write_png_16_libdeflate_into(
    image: &Image16<'_>,
    options: &WriteOptions,
    out: &mut Vec<u8>,
) {
    write_png_16_with_zlib_into(image, options, compress_libdeflate, out);
}

/// Streams a 16-bit `.png` file of `image` to `writer`.
///
/// # Errors
///
/// Returns any I/O error reported by `writer`, or [`std::io::ErrorKind::InvalidInput`] if the
/// filtered buffer or `IDAT` chunk exceeds format limits.
#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
pub fn write_png_16_to<W: std::io::Write>(
    image: &Image16<'_>,
    options: &WriteOptions,
    writer: W,
) -> std::io::Result<()> {
    write_png_16_with_zlib_to(image, options, zlib_compress, writer)
}

/// Streams a 16-bit `.png` file of `image` to `writer`, compressing the filtered big-endian
/// scanlines with `compress_fn`.
///
/// # Errors
///
/// Returns any I/O error reported by `writer`, or [`std::io::ErrorKind::InvalidInput`] if the
/// filtered buffer exceeds `usize::MAX` or `compress_fn` returns more than `u32::MAX` bytes.
#[cfg(feature = "std")]
#[cfg_attr(docsrs, doc(cfg(feature = "std")))]
pub fn write_png_16_with_zlib_to<F, W>(
    image: &Image16<'_>,
    options: &WriteOptions,
    compress_fn: F,
    mut writer: W,
) -> std::io::Result<()>
where
    F: FnOnce(&[u8], u32) -> Vec<u8>,
    W: std::io::Write,
{
    let bpp = image.channels.count() * 2;
    if png_filtered_len(image.width, image.height, bpp).is_none() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "PNG filtered buffer size overflow",
        ));
    }
    let filtered = filter_image_16(image, *options);
    let zlib = compress_fn(&filtered, options.png_compression_level);
    drop(filtered);
    write_png_chunks_to(
        &mut writer,
        image.width,
        image.height,
        16,
        image.channels,
        &zlib,
    )
}

/// Streams a 16-bit `.png` file of `image` compressed with `miniz_nrp` to `writer`.
///
/// # Errors
///
/// Returns any I/O error reported by `writer`, or [`std::io::ErrorKind::InvalidInput`] if the
/// filtered buffer exceeds `usize::MAX`.
#[cfg(all(feature = "std", feature = "miniz"))]
#[cfg_attr(docsrs, doc(cfg(all(feature = "std", feature = "miniz"))))]
pub fn write_png_16_miniz_to<W: std::io::Write>(
    image: &Image16<'_>,
    options: &WriteOptions,
    writer: W,
) -> std::io::Result<()> {
    write_png_16_with_zlib_to(image, options, compress_miniz, writer)
}

/// Streams a 16-bit `.png` file of `image` compressed with `libdeflate_nrp` to `writer`.
///
/// # Errors
///
/// Returns any I/O error reported by `writer`, or [`std::io::ErrorKind::InvalidInput`] if the
/// filtered buffer exceeds `usize::MAX`.
#[cfg(all(feature = "std", feature = "libdeflate"))]
#[cfg_attr(docsrs, doc(cfg(all(feature = "std", feature = "libdeflate"))))]
pub fn write_png_16_libdeflate_to<W: std::io::Write>(
    image: &Image16<'_>,
    options: &WriteOptions,
    writer: W,
) -> std::io::Result<()> {
    write_png_16_with_zlib_to(image, options, compress_libdeflate, writer)
}

#[cfg(feature = "std")]
fn write_png_chunks_to(
    writer: &mut impl std::io::Write,
    width: u32,
    height: u32,
    bit_depth: u8,
    channels: Channels,
    zlib: &[u8],
) -> std::io::Result<()> {
    if u32::try_from(zlib.len()).is_err() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "PNG IDAT chunk exceeds u32::MAX bytes",
        ));
    }

    writer.write_all(&PNG_SIGNATURE)?;
    let header = ihdr_bytes(width, height, bit_depth, channels);
    write_chunk_to(writer, *b"IHDR", &header)?;
    write_chunk_to(writer, *b"IDAT", zlib)?;
    write_chunk_to(writer, *b"IEND", &[])
}

/// A chunk: its length, its name and its bytes, and the checksum of the last two.
fn write_chunk(out: &mut Vec<u8>, name: [u8; 4], bytes: &[u8]) {
    out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    let from = out.len();
    out.extend_from_slice(&name);
    out.extend_from_slice(bytes);
    let crc = crc32(&out[from..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

#[cfg(feature = "std")]
fn write_chunk_to(
    writer: &mut impl std::io::Write,
    name: [u8; 4],
    bytes: &[u8],
) -> std::io::Result<()> {
    writer.write_all(&(bytes.len() as u32).to_be_bytes())?;
    writer.write_all(&name)?;
    writer.write_all(bytes)?;
    let crc = crc32_update(crc32(&name), bytes);
    writer.write_all(&crc.to_be_bytes())
}

/// Continues the CRC-32 checksum `crc` over `bytes` using slice-by-8 lookup tables.
fn crc32_update(crc: u32, bytes: &[u8]) -> u32 {
    let mut c = !crc;
    let (chunks, rest) = bytes.as_chunks::<8>();
    for chunk in chunks {
        let lo = c ^ u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        let hi = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
        c = CRC_TABLES[7][(lo & 0xFF) as usize]
            ^ CRC_TABLES[6][((lo >> 8) & 0xFF) as usize]
            ^ CRC_TABLES[5][((lo >> 16) & 0xFF) as usize]
            ^ CRC_TABLES[4][(lo >> 24) as usize]
            ^ CRC_TABLES[3][(hi & 0xFF) as usize]
            ^ CRC_TABLES[2][((hi >> 8) & 0xFF) as usize]
            ^ CRC_TABLES[1][((hi >> 16) & 0xFF) as usize]
            ^ CRC_TABLES[0][(hi >> 24) as usize];
    }
    for &byte in rest {
        c = (c >> 8) ^ CRC_TABLES[0][usize::from(byte ^ c as u8)];
    }
    !c
}

/// The CRC-32 of `bytes`, as a PNG's chunks have it (`stbiw__crc32`).
fn crc32(bytes: &[u8]) -> u32 {
    crc32_update(0, bytes)
}

/// Filters `row`, of pixels of `n` bytes, into `out` (`stbiw__encode_png_line`). `up` is the
/// row above in the file; on the first row, which has none, it counts as zeros.
fn filter_row(out: &mut [u8], row: &[u8], up: Option<&[u8]>, n: usize, filter: PngFilter) {
    let Some(up) = up else {
        // (The original's first-row variants: Up is None, and Average and Paeth see only the
        // left neighbour.)
        match filter {
            PngFilter::None | PngFilter::Up => out.copy_from_slice(row),
            PngFilter::Sub | PngFilter::Paeth => {
                out[..n].copy_from_slice(&row[..n]);
                for i in n..row.len() {
                    out[i] = row[i].wrapping_sub(row[i - n]);
                }
            }
            PngFilter::Average => {
                out[..n].copy_from_slice(&row[..n]);
                for i in n..row.len() {
                    out[i] = row[i].wrapping_sub(row[i - n] >> 1);
                }
            }
        }
        return;
    };
    match filter {
        PngFilter::None => out.copy_from_slice(row),
        PngFilter::Sub => {
            out[..n].copy_from_slice(&row[..n]);
            for i in n..row.len() {
                out[i] = row[i].wrapping_sub(row[i - n]);
            }
        }
        PngFilter::Up => {
            for ((out, &byte), &above) in out.iter_mut().zip(row).zip(up) {
                *out = byte.wrapping_sub(above);
            }
        }
        PngFilter::Average => {
            for i in 0..n {
                out[i] = row[i].wrapping_sub(up[i] >> 1);
            }
            for i in n..row.len() {
                out[i] = row[i].wrapping_sub(row[i - n].midpoint(up[i]));
            }
        }
        PngFilter::Paeth => {
            for i in 0..n {
                out[i] = row[i].wrapping_sub(up[i]);
            }
            for i in n..row.len() {
                out[i] = row[i].wrapping_sub(paeth(row[i - n], up[i], up[i - n]));
            }
        }
    }
}

/// Whichever of `a` (left), `b` (up) and `c` (up-left) is nearest `a + b - c`, preferring
/// them in that order (`stbiw__paeth`).
fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let (a16, b16, c16) = (i16::from(a), i16::from(b), i16::from(c));
    let p = a16 + b16 - c16;
    let (pa, pb, pc) = ((p - a16).abs(), (p - b16).abs(), (p - c16).abs());
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use miniz_nrp as miniz;

    fn image(x: usize, y: usize, comp: usize) -> Vec<u8> {
        (0..x * y * comp)
            .map(|i| ((i / comp % x) * 9 + (i / comp / x) * 5 + i % comp * 60) as u8)
            .collect()
    }

    #[test]
    fn a_png_has_its_three_chunks() {
        let options = WriteOptions::default();
        for count in 1..=4u8 {
            let channels = Channels::from_count(count).unwrap();
            let comp = usize::from(count);
            let pixels = image(13, 7, comp);
            let img = Image::new(&pixels, 13, 7, channels).unwrap();
            let file = write_png(&img, &options);
            assert_eq!(&file[..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
            assert_eq!(&file[8..16], &[0, 0, 0, 13, b'I', b'H', b'D', b'R']);
            assert_eq!(
                &file[16..29],
                &[0, 0, 0, 13, 0, 0, 0, 7, 8, [0, 4, 2, 6][comp - 1], 0, 0, 0]
            );
            assert_eq!(
                &file[file.len() - 12..],
                &[0, 0, 0, 0, b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82]
            );
            // The rows come back out of the compressed chunk, each behind its filter.
            let length = u32::from_be_bytes(file[33..37].try_into().unwrap()) as usize;
            assert_eq!(&file[37..41], b"IDAT");
            let rows = miniz::decompress(&file[41..41 + length], 7 * (13 * comp + 1)).unwrap();
            assert_eq!(rows.len(), 7 * (13 * comp + 1));
            // Unfiltered, they are the pixels.
            let plain = write_png(
                &img,
                &WriteOptions {
                    png_filter: Some(PngFilter::None),
                    ..options
                },
            );
            let length = u32::from_be_bytes(plain[33..37].try_into().unwrap()) as usize;
            let rows = miniz::decompress(&plain[41..41 + length], 7 * (13 * comp + 1)).unwrap();
            for (row, line) in rows.chunks(13 * comp + 1).enumerate() {
                assert_eq!(
                    (line[0], &line[1..]),
                    (0, &pixels[row * 13 * comp..(row + 1) * 13 * comp])
                );
            }

            let mut reused = Vec::with_capacity(file.len() + 64);
            let ptr = reused.as_ptr();
            write_png_into(&img, &options, &mut reused);
            assert_eq!(reused.as_ptr(), ptr);
            assert_eq!(reused, file);

            #[cfg(feature = "std")]
            {
                let mut streamed = Vec::new();
                write_png_to(&img, &options, &mut streamed).unwrap();
                assert_eq!(streamed, file);
            }
        }
        // A stride, and upside down.
        let pixels = image(5, 3, 3);
        let mut wide = vec![0xEEu8; 3 * 20];
        for row in 0..3 {
            wide[row * 20..row * 20 + 15].copy_from_slice(&pixels[row * 15..row * 15 + 15]);
        }
        let plain = Image::new(&pixels, 5, 3, Channels::Rgb).unwrap();
        assert_eq!(
            write_png(
                &Image::with_stride(&wide, 5, 3, Channels::Rgb, 20).unwrap(),
                &options
            ),
            write_png(&plain, &options)
        );
        let upside_down: Vec<u8> = pixels.chunks(15).rev().flatten().copied().collect();
        let flipped = WriteOptions {
            flip_vertically: true,
            ..options
        };
        assert_eq!(
            write_png(
                &Image::new(&upside_down, 5, 3, Channels::Rgb).unwrap(),
                &flipped
            ),
            write_png(&plain, &options)
        );
    }

    #[test]
    fn adaptive_filter_keeps_first_row_even_when_all_estimates_are_i32_max() {
        let row = [12u8, 34, 56, 78, 90, 210];
        let mut line = [0u8; 6];
        let mut candidate = [0u8; 6];
        let chosen = select_best_filter(&mut line, &mut candidate, &row, None, 3, |_| i32::MAX);
        assert_eq!(chosen, PngFilter::None);
        assert_eq!(line, row);
    }

    #[test]
    fn custom_zlib_and_feature_compressors_produce_valid_pngs() {
        let pixels = image(32, 24, 4);
        let img = Image::new(&pixels, 32, 24, Channels::Rgba).unwrap();
        let options = WriteOptions::default();
        let expected_filtered = filter_image(&img, options);

        let custom = write_png_with_zlib(&img, &options, |data, level| {
            let lv = miniz::Level::new(level.min(10) as u8).unwrap();
            miniz::compress(data, lv)
        });
        let idat_len = u32::from_be_bytes(custom[33..37].try_into().unwrap()) as usize;
        assert_eq!(
            miniz::decompress(&custom[41..41 + idat_len], expected_filtered.len()).unwrap(),
            expected_filtered
        );

        #[cfg(feature = "miniz")]
        {
            let mz_png = write_png_miniz(&img, &options);
            assert_eq!(mz_png, custom);
            #[cfg(feature = "std")]
            {
                let mut streamed = Vec::new();
                write_png_miniz_to(&img, &options, &mut streamed).unwrap();
                assert_eq!(streamed, mz_png);
            }
        }

        #[cfg(feature = "libdeflate")]
        {
            let ld_png = write_png_libdeflate(&img, &options);
            let len = u32::from_be_bytes(ld_png[33..37].try_into().unwrap()) as usize;
            assert_eq!(
                miniz::decompress(&ld_png[41..41 + len], expected_filtered.len()).unwrap(),
                expected_filtered
            );
            assert!(ld_png.len() < write_png(&img, &options).len());
            #[cfg(feature = "std")]
            {
                let mut streamed = Vec::new();
                write_png_libdeflate_to(&img, &options, &mut streamed).unwrap();
                assert_eq!(streamed, ld_png);
            }
        }
    }

    #[test]
    fn crc32_slice_by_8_matches_known_vectors_and_splits() {
        assert_eq!(crc32(b""), 0);
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b"IEND"), 0xAE42_6082);
        let payload: Vec<u8> = (0..257u32).map(|i| (i * 37) as u8).collect();
        for split in [0, 1, 4, 7, 8, 9, 63, 64, 256] {
            let (a, b) = payload.split_at(split);
            assert_eq!(crc32_update(crc32(a), b), crc32(&payload));
        }
    }

    #[test]
    fn paeth_prefers_left_then_up() {
        assert_eq!(paeth(10, 20, 10), 20);
        assert_eq!(paeth(10, 10, 10), 10);
        assert_eq!(paeth(200, 50, 255), 50);
        assert_eq!(paeth(5, 9, 0), 9);
    }

    /// Reference 16-bit PNG decoder that strictly validates signature, `IHDR`, `IDAT`, and `IEND`
    /// chunk CRCs, decompresses `IDAT`, unfilters rows stepping by `bpp = channels * 2` bytes,
    /// and decodes big-endian `u16` samples.
    fn decode_png_16(bytes: &[u8]) -> (u32, u32, Channels, Vec<u8>, Vec<u16>) {
        assert!(bytes.len() >= 8 + 25 + 12 + 12);
        assert_eq!(&bytes[..8], &PNG_SIGNATURE);

        // IHDR
        let ihdr_len = u32::from_be_bytes(bytes[8..12].try_into().unwrap()) as usize;
        assert_eq!(ihdr_len, 13);
        assert_eq!(&bytes[12..16], b"IHDR");
        let ihdr = &bytes[16..29];
        let ihdr_crc = u32::from_be_bytes(bytes[29..33].try_into().unwrap());
        assert_eq!(ihdr_crc, crc32(&bytes[12..29]), "IHDR CRC mismatch");

        let width = u32::from_be_bytes(ihdr[0..4].try_into().unwrap());
        let height = u32::from_be_bytes(ihdr[4..8].try_into().unwrap());
        assert_eq!(ihdr[8], 16, "expected bit_depth = 16");
        let channels = match ihdr[9] {
            0 => Channels::Grey,
            4 => Channels::GreyAlpha,
            2 => Channels::Rgb,
            6 => Channels::Rgba,
            other => panic!("unexpected PNG colour type {other}"),
        };
        assert_eq!(&ihdr[10..13], &[0, 0, 0]);

        // IDAT
        let idat_len = u32::from_be_bytes(bytes[33..37].try_into().unwrap()) as usize;
        assert_eq!(&bytes[37..41], b"IDAT");
        let idat_end = 41 + idat_len;
        let idat_crc = u32::from_be_bytes(bytes[idat_end..idat_end + 4].try_into().unwrap());
        assert_eq!(idat_crc, crc32(&bytes[37..idat_end]), "IDAT CRC mismatch");

        // IEND
        let iend_at = idat_end + 4;
        assert_eq!(bytes.len(), iend_at + 12);
        assert_eq!(
            &bytes[iend_at..iend_at + 8],
            &[0, 0, 0, 0, b'I', b'E', b'N', b'D']
        );
        let iend_crc = u32::from_be_bytes(bytes[iend_at + 8..iend_at + 12].try_into().unwrap());
        assert_eq!(iend_crc, crc32(b"IEND"), "IEND CRC mismatch");
        assert_eq!(iend_crc, 0xAE42_6082);

        let bpp = channels.count() * 2;
        let row_bytes = width as usize * bpp;
        let expected_filtered = (row_bytes + 1) * height as usize;
        let filtered = miniz::decompress(&bytes[41..idat_end], expected_filtered).unwrap();
        assert_eq!(filtered.len(), expected_filtered);

        let mut filters = Vec::with_capacity(height as usize);
        let mut prev = vec![0u8; row_bytes];
        let mut curr = vec![0u8; row_bytes];
        let mut samples = Vec::with_capacity(width as usize * height as usize * channels.count());

        for line in filtered.chunks_exact(row_bytes + 1) {
            let f = line[0];
            filters.push(f);
            let data = &line[1..];
            for i in 0..row_bytes {
                let a = if i >= bpp { curr[i - bpp] } else { 0 };
                let b = prev[i];
                let c = if i >= bpp { prev[i - bpp] } else { 0 };
                curr[i] = match f {
                    0 => data[i],
                    1 => data[i].wrapping_add(a),
                    2 => data[i].wrapping_add(b),
                    3 => data[i].wrapping_add(a.midpoint(b)),
                    4 => data[i].wrapping_add(paeth(a, b, c)),
                    other => panic!("invalid PNG filter byte {other}"),
                };
            }
            for pair in curr.as_chunks::<2>().0 {
                samples.push(u16::from_be_bytes(*pair));
            }
            core::mem::swap(&mut prev, &mut curr);
        }

        (width, height, channels, filters, samples)
    }

    fn image_16(x: usize, y: usize, comp: usize) -> Vec<u16> {
        (0..x * y * comp)
            .map(|i| {
                let px = i / comp % x;
                let py = i / comp / x;
                let ch = i % comp;
                // Distinct high and low bytes across x, y, and channel so endianness and `bpp`
                // stepping are both exercised thoroughly.
                (((px * 1_973 + py * 4_099 + ch * 16_381) & 0xFFFF) as u16) ^ 0x0102
            })
            .collect()
    }

    #[test]
    fn png16_roundtrips_all_channels_and_filters() {
        for count in 1..=4u8 {
            let channels = Channels::from_count(count).unwrap();
            let comp = usize::from(count);
            let (w, h) = (17u32, 11u32);
            let mut pixels = image_16(w as usize, h as usize, comp);
            // Pin exact boundary values into the first few samples.
            pixels[0] = 0x0000;
            if pixels.len() > 1 {
                pixels[1] = 0xFFFF;
            }
            if pixels.len() > 2 {
                pixels[2] = 0x0102;
            }
            if pixels.len() > 3 {
                pixels[3] = 0x8000;
            }
            let img = Image16::new(&pixels, w, h, channels).unwrap();

            // Test adaptive filter (None) + all 5 explicit PNG filters.
            for filter_opt in [
                None,
                Some(PngFilter::None),
                Some(PngFilter::Sub),
                Some(PngFilter::Up),
                Some(PngFilter::Average),
                Some(PngFilter::Paeth),
            ] {
                let opts = WriteOptions::new().with_png_filter(filter_opt);
                let encoded = write_png_16(&img, &opts);
                let (dw, dh, dch, filters, decoded) = decode_png_16(&encoded);
                assert_eq!((dw, dh, dch), (w, h, channels));
                assert_eq!(decoded, pixels);
                if let Some(f) = filter_opt {
                    assert!(filters.iter().all(|&code| code == f.code()));
                }

                // Verify `PngFilter::None` emits exact big-endian `u16::to_be_bytes()` network
                // order in the decompressed scanlines, and `PngFilter::Sub` steps by `bpp = 2*comp`.
                if filter_opt == Some(PngFilter::None) {
                    let idat_len = u32::from_be_bytes(encoded[33..37].try_into().unwrap()) as usize;
                    let raw = miniz::decompress(
                        &encoded[41..41 + idat_len],
                        (w as usize * comp * 2 + 1) * h as usize,
                    )
                    .unwrap();
                    assert_eq!(&raw[1..3], &0x0000u16.to_be_bytes());
                    if pixels.len() > 1 {
                        assert_eq!(&raw[3..5], &0xFFFFu16.to_be_bytes());
                    }
                    if pixels.len() > 2 {
                        assert_eq!(&raw[5..7], &[0x01, 0x02]);
                    }
                }
                if filter_opt == Some(PngFilter::Sub) {
                    let bpp = comp * 2;
                    let idat_len = u32::from_be_bytes(encoded[33..37].try_into().unwrap()) as usize;
                    let raw = miniz::decompress(
                        &encoded[41..41 + idat_len],
                        (w as usize * bpp + 1) * h as usize,
                    )
                    .unwrap();
                    let row0_be: Vec<u8> = pixels[..w as usize * comp]
                        .iter()
                        .flat_map(|s| s.to_be_bytes())
                        .collect();
                    assert_eq!(&raw[1..=bpp], &row0_be[..bpp]);
                    assert_eq!(raw[1 + bpp], row0_be[bpp].wrapping_sub(row0_be[0]));
                    assert_eq!(raw[2 + bpp], row0_be[bpp + 1].wrapping_sub(row0_be[1]));
                }
            }
        }
    }

    #[test]
    fn png16_strides_flips_streaming_and_backends() {
        let default_opts = WriteOptions::default();
        for count in 1..=4u8 {
            let channels = Channels::from_count(count).unwrap();
            let comp = usize::from(count);
            let pixels = image_16(13, 9, comp);
            let img = Image16::new(&pixels, 13, 9, channels).unwrap();

            let baseline = write_png_16(&img, &default_opts);
            let mut reused = Vec::with_capacity(baseline.len() + 64);
            let ptr = reused.as_ptr();
            write_png_16_into(&img, &default_opts, &mut reused);
            assert_eq!(reused.as_ptr(), ptr);
            assert_eq!(reused, baseline);

            let custom = write_png_16_with_zlib(&img, &default_opts, |data, level| {
                let lv = miniz::Level::new(level.min(10) as u8).unwrap();
                miniz::compress(data, lv)
            });
            let (_, _, _, _, custom_px) = decode_png_16(&custom);
            assert_eq!(custom_px, pixels);

            #[cfg(feature = "std")]
            {
                let mut streamed = Vec::new();
                write_png_16_to(&img, &default_opts, &mut streamed).unwrap();
                assert_eq!(streamed, baseline);

                let mut streamed_custom = Vec::new();
                write_png_16_with_zlib_to(
                    &img,
                    &default_opts,
                    |data, level| {
                        let lv = miniz::Level::new(level.min(10) as u8).unwrap();
                        miniz::compress(data, lv)
                    },
                    &mut streamed_custom,
                )
                .unwrap();
                assert_eq!(streamed_custom, custom);
            }

            #[cfg(feature = "miniz")]
            {
                let mz = write_png_16_miniz(&img, &default_opts);
                assert_eq!(mz, custom);
                let mut mz_into = Vec::new();
                write_png_16_miniz_into(&img, &default_opts, &mut mz_into);
                assert_eq!(mz_into, mz);
                #[cfg(feature = "std")]
                {
                    let mut mz_stream = Vec::new();
                    write_png_16_miniz_to(&img, &default_opts, &mut mz_stream).unwrap();
                    assert_eq!(mz_stream, mz);
                }
            }

            #[cfg(feature = "libdeflate")]
            {
                let ld = write_png_16_libdeflate(&img, &default_opts);
                let (_, _, _, _, ld_px) = decode_png_16(&ld);
                assert_eq!(ld_px, pixels);
                let mut ld_into = Vec::new();
                write_png_16_libdeflate_into(&img, &default_opts, &mut ld_into);
                assert_eq!(ld_into, ld);
                #[cfg(feature = "std")]
                {
                    let mut ld_stream = Vec::new();
                    write_png_16_libdeflate_to(&img, &default_opts, &mut ld_stream).unwrap();
                    assert_eq!(ld_stream, ld);
                }
            }
        }

        // Strided Image16 and vertical flip.
        let (w, h, comp) = (7usize, 5usize, 3usize);
        let pixels = image_16(w, h, comp);
        let stride_samples = w * comp + 5;
        let mut padded = vec![0xBEEFu16; stride_samples * h];
        for y in 0..h {
            padded[y * stride_samples..y * stride_samples + w * comp]
                .copy_from_slice(&pixels[y * w * comp..(y + 1) * w * comp]);
        }
        let plain = Image16::new(&pixels, w as u32, h as u32, Channels::Rgb).unwrap();
        let strided =
            Image16::with_stride(&padded, w as u32, h as u32, Channels::Rgb, stride_samples)
                .unwrap();
        let opts = WriteOptions::default();
        assert_eq!(write_png_16(&strided, &opts), write_png_16(&plain, &opts));

        let upside_down: Vec<u16> = pixels
            .chunks_exact(w * comp)
            .rev()
            .flatten()
            .copied()
            .collect();
        let flipped_img = Image16::new(&upside_down, w as u32, h as u32, Channels::Rgb).unwrap();
        assert_eq!(
            write_png_16(&flipped_img, &opts.with_flip_vertically(true)),
            write_png_16(&plain, &opts)
        );

        // Single-row Image16 (exercises height == 1 path where no `up` buffer is needed).
        let single_row = Image16::new(&pixels[..w * comp], w as u32, 1, Channels::Rgb).unwrap();
        let (_, dh, _, _, single_dec) = decode_png_16(&write_png_16(&single_row, &opts));
        assert_eq!(dh, 1);
        assert_eq!(single_dec, &pixels[..w * comp]);
    }
}
