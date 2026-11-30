# Changelog

## 0.4.0

- **16-bit PNG.** Added `Image16` and `write_png_16`, a standards-compliant 16-bit big-endian
  PNG writer, with the `write_png16` example. Image constructors now check sizes against
  32-bit and 64-bit overflow. Every 8-bit and HDR writer's output is unchanged.

- **`#![no_std]` targets checked in CI, and fuzzing.** CI now builds with default features
  off for `thumbv7em-none-eabihf` and `wasm32-unknown-unknown`. Added `cargo fuzz` targets
  (`fuzz/`) and a `fuzz_smoke` test, and docs.rs now builds with every feature.

- The repository moved to <https://github.com/nrp-foundry/stb_image_write_nrp>.

## 0.3.0

- **TGA and Radiance `.hdr` writers, streaming I/O and faster PNG backends.** Ported
  `stb_image_write.h`'s TGA (`write_tga`, `try_write_tga`, raw and RLE) and Radiance RGBE
  `.hdr` (`HdrImage`, `write_hdr`) writers, added `write_*_into(&mut Vec<u8>)` and (under the
  default `std` feature) `write_*_to(..., impl std::io::Write)` across all five formats, and
  added `write_png_with_zlib` plus optional `miniz` (`miniz_nrp` 0.3) and `libdeflate`
  (`libdeflate_nrp` 0.3) PNG compression features.

- **`#![no_std]` and `Image` helpers.** Disabling default features builds with `#![no_std]`
  and `alloc`. `Image` and `HdrImage` derive `PartialEq` and `Eq` and add `pixels`, `row` and
  `rows` helpers, and `try_write_jpg` / `try_write_tga` validate 16-bit (`65,535`) format
  dimension limits.

- **Faster PNG encoding and overflow fixes.** Replaced `zlib_compress`'s 16,384 `Vec` hash
  buckets with flat arena storage (eliminating ~49,000 heap allocations per PNG), added
  slice-by-8 CRC-32 tables and cached lazy-match hashes, clamped `zlib_compress` quality
  levels safely, fixed PNG adaptive filter ties at `i32::MAX`, and added checked 32-bit buffer
  arithmetic in `Image::new`, `write_bmp` and `write_png`.

- Output for PNG, BMP and JPEG is unchanged, checked against `stb_image_write.h` on 18,000
  images.

## 0.2.1

- **Stricter lints, enforced in CI.** `Cargo.toml` turns on clippy's pedantic group for every
  target, and forbids `unsafe` code in the tests, examples and benchmarks as well as the
  library. `Image::new` and `Image::with_stride` document their errors.

- **No panic paths in the library.** The zlib writer finds its length and distance codes
  with `partition_point` instead of a search that was unwrapped, and the PNG writer no
  longer unwraps a row's first byte.

- **Tidier internals.** The JPEG writer's colour conversion returns its Y, Cb and Cr planes
  as one value instead of filling three buffers passed in, and options small enough to copy
  are passed by value.

- Output is unchanged, checked against `stb_image_write.h` built with gcc and with clang on
  18,000 images (63 million pixels), and so is speed.

## 0.2.0

- **Breaking: an idiomatic API.** The pixels to write are an `Image`, made with
  `Image::new` or `Image::with_stride` from a buffer, a size and a `Channels`, and checked
  once, returning an `ImageError`; the writers then take it and return the file directly:
  `write_png(&image, &options)`, `write_bmp(&image, &options)` and
  `write_jpg(&image, quality, &options)`, in place of positional sizes, a channel count and
  an `Option`. `WriteOptions::png_filter` is an `Option<PngFilter>` in place of
  `force_png_filter`'s numbers, `png_compression_level` and `zlib_compress`'s level are
  unsigned, the JPEG quality is a `u8`, and `flip_vertically_on_write` is
  `flip_vertically`.

- **Faster.** PNG is 101% to 117% faster, BMP 44% to 74%, and JPEG 2% to 8% (see
  [Performance](docs/performance.md)). Output is unchanged, checked against
  `stb_image_write.h` on 18,000 images, built with gcc and with clang.

- **Rewritten as idiomatic Rust.** The code no longer mirrors the original's C line by line.

- **Documentation.** Every public item is documented, the README is a short overview, and
  the detail is in [Guide](docs/guide.md), [Verification](docs/verification.md) and
  [Performance](docs/performance.md).

## 0.1.0

- First release: stb_image_write.h's PNG, BMP and JPEG writers, moved out of
  [rustbcx](https://github.com/nrp-foundry/rustbcx), where it was
  `rustbcx::stb_image_write`.
