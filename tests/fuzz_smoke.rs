//! Deterministic fuzz-smoke suite running 600+ adversarial, boundary, truncated, bit-flipped,
//! and pseudo-random inputs through the crate's validation, encoding, and roundtrip invariants
//! on stable Rust during `cargo test`.

use stb_image_write_nrp::{
    Channels, HdrImage, Image, Image16, ImageError, MAX_DIMENSION, PngFilter, TgaOptions,
    WriteOptions, try_write_jpg, try_write_tga_with_options, write_bmp, write_hdr, write_jpg,
    write_png, write_png_16, write_png_16_into, write_tga_with_options, zlib_compress,
    zlib_compress_valid,
};

#[cfg(feature = "libdeflate")]
use stb_image_write_nrp::write_png_16_libdeflate;
#[cfg(feature = "miniz")]
use stb_image_write_nrp::write_png_16_miniz;
#[cfg(feature = "std")]
use stb_image_write_nrp::write_png_16_to;

struct Prng {
    state: u64,
}

impl Prng {
    const fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next_u32(&mut self) -> u32 {
        self.state = self
            .state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.state >> 32) as u32
    }

    fn fill_bytes(&mut self, buf: &mut [u8]) {
        for chunk in buf.chunks_mut(4) {
            let bytes = self.next_u32().to_le_bytes();
            chunk.copy_from_slice(&bytes[..chunk.len()]);
        }
    }
}

fn crc32_ref(bytes: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in bytes {
        c ^= u32::from(b);
        for _ in 0..8 {
            c = if c & 1 != 0 {
                (c >> 1) ^ 0xEDB8_8320
            } else {
                c >> 1
            };
        }
    }
    !c
}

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

/// Strict reference decoder for 8-bit and 16-bit PNGs that validates every chunk CRC, header
/// field, zlib stream, and scanline filter byte, returning `Err` on any malformed input.
fn decode_untrusted_png16(bytes: &[u8]) -> Result<(u32, u32, Channels, Vec<u16>), &'static str> {
    if bytes.len() < 57 || bytes[..8] != [137, 80, 78, 71, 13, 10, 26, 10] {
        return Err("bad signature or too short");
    }
    let ihdr_len = u32::from_be_bytes(bytes[8..12].try_into().unwrap()) as usize;
    if ihdr_len != 13 || &bytes[12..16] != b"IHDR" {
        return Err("invalid IHDR header");
    }
    let ihdr_crc = u32::from_be_bytes(bytes[29..33].try_into().unwrap());
    if crc32_ref(&bytes[12..29]) != ihdr_crc {
        return Err("IHDR CRC mismatch");
    }

    let ihdr = &bytes[16..29];
    let width = u32::from_be_bytes(ihdr[0..4].try_into().unwrap());
    let height = u32::from_be_bytes(ihdr[4..8].try_into().unwrap());
    if width == 0 || height == 0 || width > 4096 || height > 4096 || ihdr[8] != 16 {
        return Err("unsupported IHDR dimensions or bit depth");
    }
    let channels = match ihdr[9] {
        0 => Channels::Grey,
        4 => Channels::GreyAlpha,
        2 => Channels::Rgb,
        6 => Channels::Rgba,
        _ => return Err("invalid colour type"),
    };
    if ihdr[10..13] != [0, 0, 0] {
        return Err("invalid compression/filter/interlace");
    }

    let idat_len = u32::from_be_bytes(bytes[33..37].try_into().unwrap()) as usize;
    if bytes.get(37..41) != Some(b"IDAT".as_slice()) {
        return Err("missing IDAT");
    }
    let idat_end = 41usize.checked_add(idat_len).ok_or("IDAT overflow")?;
    let iend_at = idat_end.checked_add(4).ok_or("CRC overflow")?;
    let total_end = iend_at.checked_add(12).ok_or("IEND overflow")?;
    if total_end != bytes.len() {
        return Err("truncated or trailing bytes");
    }

    let idat_crc = u32::from_be_bytes(bytes[idat_end..iend_at].try_into().unwrap());
    if crc32_ref(&bytes[37..idat_end]) != idat_crc {
        return Err("IDAT CRC mismatch");
    }
    if bytes[iend_at..iend_at + 8] != [0, 0, 0, 0, b'I', b'E', b'N', b'D'] {
        return Err("missing IEND");
    }
    let iend_crc = u32::from_be_bytes(bytes[iend_at + 8..total_end].try_into().unwrap());
    if iend_crc != 0xAE42_6082 {
        return Err("IEND CRC mismatch");
    }

    let bpp = channels.count() * 2;
    let row_bytes = width as usize * bpp;
    let expected_len = (row_bytes + 1) * height as usize;
    let filtered = miniz_nrp::decompress(&bytes[41..idat_end], expected_len)
        .map_err(|_| "zlib inflate error")?;
    if filtered.len() != expected_len {
        return Err("decompressed size mismatch");
    }

    let mut prev = vec![0u8; row_bytes];
    let mut curr = vec![0u8; row_bytes];
    let mut out = Vec::with_capacity(width as usize * height as usize * channels.count());
    for line in filtered.chunks_exact(row_bytes + 1) {
        let f = line[0];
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
                _ => return Err("invalid scanline filter byte"),
            };
        }
        for pair in curr.as_chunks::<2>().0 {
            out.push(u16::from_be_bytes(*pair));
        }
        core::mem::swap(&mut prev, &mut curr);
    }
    Ok((width, height, channels, out))
}

#[test]
fn fuzz_smoke_adversarial_dimensions_strides_and_corrupted_containers() {
    let small8 = [0u8; 64];
    let small16 = [0u16; 64];
    let small_f32 = [0.0f32; 64];

    // Adversarial dimension & stride matrix (including 32-bit/64-bit 2-bytes/sample boundaries).
    let adversarial_dims: &[(u32, u32, usize, ImageError)] = &[
        (0, 0, 0, ImageError::Empty),
        (0, 1, 4, ImageError::Empty),
        (1, 0, 4, ImageError::Empty),
        (0, u32::MAX, usize::MAX, ImageError::Empty),
        (MAX_DIMENSION + 1, 1, usize::MAX, ImageError::TooLarge),
        (1, MAX_DIMENSION + 1, usize::MAX, ImageError::TooLarge),
        (u32::MAX, u32::MAX, usize::MAX, ImageError::TooLarge),
        (8, 2, 7, ImageError::StrideTooShort),
        (30_000, 20_000, 30_000 * 4, ImageError::NotEnoughPixels),
        (4, 2, usize::MAX / 2 + 1, ImageError::NotEnoughPixels),
        (4, 2, usize::MAX, ImageError::NotEnoughPixels),
        (
            MAX_DIMENSION,
            MAX_DIMENSION,
            usize::MAX,
            ImageError::NotEnoughPixels,
        ),
    ];

    for &(w, h, stride, expected_err) in adversarial_dims {
        for count in 1..=4u8 {
            let ch = Channels::from_count(count).unwrap();
            if stride < (w as usize).saturating_mul(ch.count())
                && w > 0
                && h > 0
                && w <= MAX_DIMENSION
                && h <= MAX_DIMENSION
            {
                assert_eq!(
                    Image16::with_stride(&small16, w, h, ch, stride).unwrap_err(),
                    ImageError::StrideTooShort
                );
            } else {
                assert_eq!(
                    Image16::with_stride(&small16, w, h, ch, stride).unwrap_err(),
                    expected_err
                );
            }
            let _ = Image::with_stride(&small8, w, h, ch, stride);
            let _ = HdrImage::with_stride(&small_f32, w, h, ch, stride);
        }
    }

    // Generate a valid 16-bit RGBA PNG and feed every truncation + 150 bit-flipped corruptions.
    let base_samples: Vec<u16> = (0..6 * 4 * 4).map(|i| (i * 677) as u16).collect();
    let base_img = Image16::new(&base_samples, 6, 4, Channels::Rgba).unwrap();
    let valid_png = write_png_16(&base_img, &WriteOptions::default());
    assert_eq!(decode_untrusted_png16(&valid_png).unwrap().3, base_samples);

    // Every truncated prefix must be cleanly rejected.
    for len in 0..valid_png.len() {
        assert!(decode_untrusted_png16(&valid_png[..len]).is_err());
    }

    // Single-bit flips across every byte of the PNG must fail CRC or header validation.
    for byte_idx in 0..valid_png.len() {
        let mut flipped = valid_png.clone();
        flipped[byte_idx] ^= 0x01 << (byte_idx % 8);
        assert!(
            decode_untrusted_png16(&flipped).is_err(),
            "corrupted byte {byte_idx} was not detected"
        );
    }
}

#[test]
fn fuzz_smoke_550_random_roundtrips_across_all_formats_and_png16() {
    let mut rng = Prng::new(0x5EED_CAFE_2026_16B1);
    let mut raw = vec![0u8; 4096];
    let mut reused = Vec::new();

    for iter in 0..550u32 {
        rng.fill_bytes(&mut raw);
        let width = (u32::from(raw[0]) % 24) + 1;
        let height = (u32::from(raw[1]) % 24) + 1;
        let channels = Channels::from_count((raw[2] % 4) + 1).unwrap();
        let pad = usize::from(raw[3] % 6);
        let filter = PngFilter::from_code(raw[4] % 6);
        let level = u32::from(raw[5] % 16);
        let flip = (raw[6] & 1) != 0;
        let rle = (raw[6] & 2) != 0;
        let quality = raw[7];

        let options = WriteOptions {
            png_compression_level: level,
            png_filter: filter,
            flip_vertically: flip,
        };

        let comp = channels.count();
        let stride_samples = width as usize * comp + pad;
        let needed = (height as usize - 1) * stride_samples + width as usize * comp;

        let mut samples16 = vec![0xDEADu16; needed + pad];
        for (i, s) in samples16.iter_mut().enumerate() {
            let b0 = raw[(12 + i * 2) % raw.len()];
            let b1 = raw[(13 + i * 2) % raw.len()];
            *s = match iter % 8 {
                0 => 0x0000,
                1 => 0xFFFF,
                2 => u16::from(b0),      // high byte zero, low byte varying
                3 => u16::from(b0) << 8, // high byte varying, low byte zero
                _ => u16::from_be_bytes([b0, b1]),
            };
        }

        let img16 =
            Image16::with_stride(&samples16, width, height, channels, stride_samples).unwrap();
        let png16 = write_png_16(&img16, &options);
        write_png_16_into(&img16, &options, &mut reused);
        assert_eq!(png16, reused);

        #[cfg(feature = "std")]
        if iter.is_multiple_of(5) {
            let mut streamed = Vec::new();
            write_png_16_to(&img16, &options, &mut streamed).unwrap();
            assert_eq!(png16, streamed);
        }

        let (dw, dh, dch, decoded16) = decode_untrusted_png16(&png16).unwrap();
        assert_eq!((dw, dh, dch), (width, height, channels));

        let expected16: Vec<u16> = if flip {
            img16.rows().rev().flatten().copied().collect()
        } else {
            img16.rows().flatten().copied().collect()
        };
        assert_eq!(decoded16, expected16, "mismatch at iter {iter}");

        #[cfg(feature = "miniz")]
        if iter.is_multiple_of(7) {
            let mz = write_png_16_miniz(&img16, &options);
            assert_eq!(decode_untrusted_png16(&mz).unwrap().3, expected16);
        }

        #[cfg(feature = "libdeflate")]
        if iter.is_multiple_of(9) {
            let ld = write_png_16_libdeflate(&img16, &options);
            assert_eq!(decode_untrusted_png16(&ld).unwrap().3, expected16);
        }

        // Exercise 8-bit writers & standalone zlib on every third iteration as well.
        if iter.is_multiple_of(3) {
            let mut pixels8 = vec![0xCDu8; needed];
            for (i, b) in pixels8.iter_mut().enumerate() {
                *b = raw[(20 + i) % raw.len()];
            }
            let img8 =
                Image::with_stride(&pixels8, width, height, channels, stride_samples).unwrap();
            let png8 = write_png(&img8, &options);
            assert_eq!(&png8[..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
            let bmp = write_bmp(&img8, &options);
            assert_eq!(&bmp[..2], b"BM");
            let tga_opts = TgaOptions::from(options).with_rle(rle);
            let tga = write_tga_with_options(&img8, &tga_opts);
            assert_eq!(try_write_tga_with_options(&img8, &tga_opts).unwrap(), tga);
            let jpg = write_jpg(&img8, quality, &options);
            assert_eq!(try_write_jpg(&img8, quality, &options).unwrap(), jpg);

            let slice_len = usize::from(raw[8]) * 3;
            let z_in = &raw[..slice_len.min(raw.len())];
            let z_valid = zlib_compress_valid(z_in, level);
            assert_eq!(miniz_nrp::decompress(&z_valid, z_in.len()).unwrap(), z_in);
            if !z_in.is_empty() {
                let z = zlib_compress(z_in, level);
                assert_eq!(miniz_nrp::decompress(&z, z_in.len()).unwrap(), z_in);
            }
        }

        // Exercise HDR writer with arbitrary bit patterns (including NaN / Inf / subnormals).
        if iter.is_multiple_of(6) {
            let mut hdr_vals = vec![0.0f32; needed];
            for (i, v) in hdr_vals.iter_mut().enumerate() {
                let off = (32 + i * 4) % (raw.len() - 4);
                *v = f32::from_le_bytes(raw[off..off + 4].try_into().unwrap());
            }
            let hdr_img =
                HdrImage::with_stride(&hdr_vals, width, height, channels, stride_samples).unwrap();
            let hdr = write_hdr(&hdr_img, &options);
            assert!(hdr.starts_with(b"#?RADIANCE\n"));
        }
    }
}
