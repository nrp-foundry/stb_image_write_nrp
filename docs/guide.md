# Guide

[Overview](../README.md) · **Guide** · [Verification](verification.md) · [Performance](performance.md)

---

- [Images](#images)
- [Options](#options)
- [PNG](#png)
- [BMP](#bmp)
- [TGA](#tga)
- [HDR](#hdr)
- [JPEG](#jpeg)
- [Buffer reuse, streaming, and `no_std`](#buffer-reuse-streaming-and-no_std)
- [Correspondence with `stb_image_write.h`](#correspondence-with-stb_image_writeh)
- [Differences from `stb_image_write.h`](#differences-from-stb_image_writeh)

## Images

An `Image` borrows 8-bit pixels to write: `height` rows of `width` pixels from the top, with
one to four `Channels`:

| Channels | Bytes a pixel |
|---|---|
| `Channels::Grey` | 1 |
| `Channels::GreyAlpha` | 2: grey, then alpha |
| `Channels::Rgb` | 3 |
| `Channels::Rgba` | 4 |

`Image::new` takes rows that follow one another; `Image::with_stride` takes rows that start
further apart, as in a region of a larger buffer, and does not read the bytes between them.
Both check the image when it is made, and return an `ImageError` if the width or height is
zero or above `MAX_DIMENSION`, if the stride is shorter than a row, or if the pixels end
before the last row:

```rust
use stb_image_write_nrp::{Channels, Image, ImageError};

let buffer = vec![0u8; 100 * 50 * 4];
// The left half of a 100 by 50 RGBA buffer.
let left = Image::with_stride(&buffer, 50, 50, Channels::Rgba, 100 * 4).unwrap();
assert_eq!(left.width(), 50);
assert_eq!(left.rows().len(), 50);

assert_eq!(
    Image::new(&buffer[..10], 100, 50, Channels::Rgba).unwrap_err(),
    ImageError::NotEnoughPixels
);
```

`Image::row` and `Image::rows` return individual rows without inter-row stride padding, and
`Image` implements `Eq` over the visible row pixels regardless of stride. For 16-bit PNGs,
`Image16` provides the same validated borrow over `&[u16]` (with `Image16::with_stride` taking
`stride_in_samples: usize`, reported by `Image16::stride_samples`); for Radiance `.hdr` files,
`HdrImage` borrows `&[f32]`.

## Options

`WriteOptions` holds the settings shared across writers, with `const fn` builder methods as
well as public fields:

| Field | Default | Effect |
|---|---|---|
| `png_compression_level` | 8 | How hard the PNG compressor searches for repeats (clamped to `5..=32,768` by `zlib_compress`) |
| `png_filter` | `None` | The filter for every PNG row, or `None` to choose the best for each row |
| `flip_vertically` | `false` | Write the image upside down, in every format |

For TGA's RLE toggle (`stbi_write_tga_with_rle`), `TgaOptions` holds `tga_with_rle` (`true` by
default) alongside `flip_vertically`.

## PNG

`write_png` filters each row, compresses the rows with `zlib_compress`, and writes the `IHDR`,
`IDAT` and `IEND` chunks. With `png_filter` left at `None`, each row is filtered all five ways
and the one whose bytes, taken as signed values, sum to the least is kept:

```rust
use stb_image_write_nrp::{Channels, Image, PngFilter, WriteOptions, write_png};

let pixels = vec![200u8; 16 * 16];
let image = Image::new(&pixels, 16, 16, Channels::Grey).unwrap();
let options = WriteOptions::new().with_png_filter(Some(PngFilter::Paeth));
let png = write_png(&image, &options);
assert_eq!(&png[1..4], b"PNG");
```

`zlib_compress` is the original's own small compressor, available on its own: one block in
DEFLATE's fixed Huffman codes, with matches found through a hash table that keeps between
`level` and twice `level` positions for each hash; or the data stored as it is, when that is
smaller. Note that for an empty `&[]` slice, `stbi_zlib_compress` emits no DEFLATE block
(`[0x78, 0x5E, 0, 0, 0, 1]`); use `zlib_compress_valid` when standalone buffers may be empty.

To substitute another zlib compressor (the role of `STBIW_ZLIB_COMPRESS`), pass a closure to
`write_png_with_zlib`, or enable the optional `miniz` or `libdeflate` Cargo features for
`write_png_miniz` and `write_png_libdeflate`.

### 16-bit PNG

`write_png_16` writes 16-bit PNGs (`IHDR` bit depth `16`) from an `Image16`. Each `u16` sample
is serialized in big-endian (`u16::to_be_bytes()`) network byte order, and the PNG row filters
(`None`, `Sub`, `Up`, `Average`, `Paeth`, plus adaptive per-row selection) step predictors by
`channels.count() * 2` bytes per pixel:

```rust
use stb_image_write_nrp::{Channels, Image16, WriteOptions, write_png_16};

let samples: Vec<u16> = (0..16 * 16 * 2).map(|i| (i * 127) as u16).collect();
let image = Image16::new(&samples, 16, 16, Channels::GreyAlpha).unwrap();
let png = write_png_16(&image, &WriteOptions::default());
assert_eq!(&png[1..4], b"PNG");
assert_eq!(png[24], 16);
```

All buffer-reusing, streaming, and compressor variants are available for 16-bit PNGs as well:
`write_png_16_into`, `write_png_16_to`, `write_png_16_with_zlib`, and (under the optional
`miniz` and `libdeflate` features) `write_png_16_miniz` and `write_png_16_libdeflate`.

## BMP

`write_bmp` writes rows from the bottom, as BMP stores them, each padded to a multiple of
four bytes. Grey is written as three equal values, and the alpha of `Channels::GreyAlpha` is
dropped. `Channels::Rgba` is written as 32 bits a pixel with an alpha mask in a version 4
header, which most readers honour.

## TGA

`write_tga` writes 8-bit TrueVision TGA files of one to four channels (grey, grey with alpha,
24-bit BGR, or 32-bit BGRA), run-length encoded within each row by default. Use
`write_tga_with_options` and `TgaOptions` to write uncompressed TGA (`with_rle(false)`), and
`try_write_tga` to reject widths or heights above `MAX_TGA_DIMENSION` (`65,535`).

```rust
use stb_image_write_nrp::{Channels, Image, TgaOptions, write_tga_with_options};

let pixels = [10u8, 20, 30, 10, 20, 30, 10, 20, 30];
let image = Image::new(&pixels, 3, 1, Channels::Rgb).unwrap();
let rle = write_tga_with_options(&image, &TgaOptions::new());
let raw = write_tga_with_options(&image, &TgaOptions::new().with_rle(false));
assert!(rle.len() < raw.len());
```

## HDR

`write_hdr` writes linear `f32` pixels from an `HdrImage` in Radiance's 32-bit `RGBE` format,
using per-component scanline RLE for widths in `8..32,768` and flat `RGBE` pixels outside that
range, matching `stbi_write_hdr_core`. Grey values are replicated across red, green, and blue,
and alpha channels are ignored.

## JPEG

`write_jpg` writes a baseline JPEG with the standard quantisation tables scaled by `quality`,
from 1 (smallest) to 100 (best). A quality of 0 means 90, and values above 100 count as 100.
Up to 90, the chroma is stored at half the resolution each way; above 90, at full
resolution. Grey images are written as three components, and alpha is ignored.

Baseline JPEG's `SOF0` header records width and height in 16 bits (`1..=65,535`,
`MAX_JPEG_DIMENSION`). Matching `stb_image_write.h`, `write_jpg` writes the low 16 bits of
larger dimensions; `try_write_jpg` returns `Err(ImageError::TooLarge)` instead.

```rust
use stb_image_write_nrp::{Channels, Image, WriteOptions, try_write_jpg, write_jpg};

let pixels: Vec<u8> = (0..32 * 32 * 3).map(|i| (i % 251) as u8).collect();
let image = Image::new(&pixels, 32, 32, Channels::Rgb).unwrap();
let small = write_jpg(&image, 30, &WriteOptions::default());
let large = try_write_jpg(&image, 95, &WriteOptions::default()).unwrap();
assert!(small.len() < large.len());
```

## Buffer reuse, streaming, and `no_std`

Every writer has:

- `write_*_into(..., out: &mut Vec<u8>)`, which clears `out` and reuses its heap allocation;
- `write_*_to(..., writer: impl std::io::Write)` (with the default `std` feature), which
  streams headers and scanlines directly to a file, socket, or buffer.

With `default-features = false`, the crate compiles with `#![no_std]` and `alloc`.

## Correspondence with `stb_image_write.h`

| `stb_image_write.h` | `stb_image_write_nrp` |
|---|---|
| `stbi_write_png_to_mem(pixels, stride, x, y, n, &len)` | `write_png(&Image::with_stride(pixels, x, y, channels, stride)?, &options)` |
| `STBIW_ZLIB_COMPRESS` | `write_png_with_zlib(&image, &options, compress)` |
| `stbi_write_bmp_to_func(func, ctx, x, y, comp, data)` | `write_bmp(&image, &options)` / `write_bmp_to(&image, &options, writer)` |
| `stbi_write_tga_to_func(func, ctx, x, y, comp, data)` | `write_tga(&image, &options)` / `write_tga_with_options(&image, &tga_options)` |
| `stbi_write_hdr_to_func(func, ctx, x, y, comp, data)` | `write_hdr(&hdr_image, &options)` / `write_hdr_to(&hdr_image, &options, writer)` |
| `stbi_write_jpg_to_func(func, ctx, x, y, comp, data, quality)` | `write_jpg(&image, quality, &options)` / `try_write_jpg(&image, quality, &options)` |
| `stbi_zlib_compress(data, len, &out_len, quality)` | `zlib_compress(data, level)` / `zlib_compress_valid(data, level)` |
| `stbi_write_png_compression_level` | `WriteOptions::png_compression_level` |
| `stbi_write_force_png_filter` | `WriteOptions::png_filter` |
| `stbi_flip_vertically_on_write` | `WriteOptions::flip_vertically` / `TgaOptions::flip_vertically` |
| `stbi_write_tga_with_rle` | `TgaOptions::tga_with_rle` |

## Differences from `stb_image_write.h`

- **Settings are passed to each call**, not kept in globals, so different threads can write
  with different settings.

- **Images are validated up front.** The original writes nothing (or, for BMP, a header with
  no pixels) for an invalid size, and trusts its caller about the buffer's length; here an
  `Image` or `HdrImage` cannot be made for either, and `try_write_jpg` / `try_write_tga`
  additionally check 16-bit format dimension limits.

- **Files are returned as bytes or written to `std::io::Write`**, rather than passed through a
  C function pointer or C file path.
