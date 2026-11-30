# stb_image_write_nrp

**PNG, BMP, TGA, HDR and JPEG writers in pure, safe `#![no_std]` Rust, bit-identical to `stb_image_write.h`.**

**Overview** · [Guide](docs/guide.md) · [Verification](docs/verification.md) · [Performance](docs/performance.md)

---

`stb_image_write_nrp` is a native Rust port of all five writers of Sean Barrett's
[`stb_image_write.h`](https://github.com/nothings/stb) v1.18 — PNG, BMP, TGA, Radiance HDR and
JPEG — plus a standards-compliant 16-bit big-endian PNG writer (`Image16`, `write_png_16`).
Every 8-bit and HDR writer produces the same file as the original, byte for byte, for the same
image and settings.

## Highlights

- **Bit-identical files, plus 16-bit PNG.** The 8-bit PNG writer with its per-row filter choice
  and its own small zlib compressor, a 16-bit big-endian PNG writer (`Image16`, `write_png_16`),
  the BMP writer, the uncompressed and RLE TGA writer, the Radiance `.hdr` (`RGBE`) writer with
  scanline RLE, and the baseline JPEG writer after Jon Olick's `jo_jpeg.cpp`, with its
  floating-point arithmetic kept in the original's order.

- **Checked once, written cleanly.** `Image`, `Image16` and `HdrImage` validate their size,
  channels, stride and pixel buffer when made (with full 32-bit/64-bit overflow checks), and
  `try_write_jpg` / `try_write_tga` additionally enforce 16-bit header dimension limits
  (`65,535`).

- **Buffer reuse, streaming I/O, and `#![no_std]`.** Every writer offers `write_*` (`Vec<u8>`),
  `write_*_into(&mut Vec<u8>)` to reuse allocations, and (under the default `std` feature)
  `write_*_to(..., impl std::io::Write)`. Optional `miniz` and `libdeflate` features provide
  smaller PNG compression via `miniz_nrp` and `libdeflate_nrp`.

- **No `unsafe` code.** Enforced by `#![forbid(unsafe_code)]`.

## Installation

```toml
[dependencies]
stb_image_write_nrp = "0.4"
```

For `#![no_std]` environments with `alloc`, disable default features (`default-features = false`).

## Quick start

```rust
use stb_image_write_nrp::{
    Channels, HdrImage, Image, Image16, WriteOptions, write_bmp, write_hdr, write_jpg, write_png,
    write_png_16, write_tga,
};

// A gradient, 64 by 32 pixels of RGB.
let (width, height) = (64, 32);
let pixels: Vec<u8> = (0..width * height)
    .flat_map(|i| [(i % width * 4) as u8, (i / width * 8) as u8, 128])
    .collect();
let image = Image::new(&pixels, width, height, Channels::Rgb).unwrap();
let options = WriteOptions::default();

let png = write_png(&image, &options);
assert_eq!(&png[1..4], b"PNG");
let bmp = write_bmp(&image, &options);
assert_eq!(&bmp[..2], b"BM");
let tga = write_tga(&image, &options);
assert_eq!(tga[2], 10);
let jpg = write_jpg(&image, 90, &options);
assert_eq!(&jpg[..2], &[0xFF, 0xD8]);

let pixels_16 = [0u16, 32_768, 65_535, 65_535, 16_384, 0];
let image_16 = Image16::new(&pixels_16, 2, 1, Channels::Rgb).unwrap();
let png_16 = write_png_16(&image_16, &options);
assert_eq!(png_16[24], 16); // IHDR bit_depth = 16

let hdr_pixels = [1.0f32, 0.5, 0.25, 2.0, 1.0, 0.5];
let hdr_image = HdrImage::new(&hdr_pixels, 2, 1, Channels::Rgb).unwrap();
let hdr = write_hdr(&hdr_image, &options);
assert!(hdr.starts_with(b"#?RADIANCE\n"));
```

## Scope

PNG (8 or 16 bits a channel, with `zlib_compress` or custom/feature-gated zlib compressors),
BMP (24 bits a pixel, or 32 with alpha), TGA (8 bits a channel, 1 to 4 channels, uncompressed
or RLE), Radiance `.hdr` (`f32` linear RGB/grey to `RGBE`), and baseline JPEG, to `Vec<u8>` or
any `std::io::Write`.

## Licence

As stb is: in the public domain (the Unlicense) or MIT, whichever you prefer; see
[`LICENSE`](LICENSE), which keeps stb's licence.

Bug reports and contributions are welcome, above all any image that `stb_image_write_nrp`
writes differently from `stb_image_write.h`.
