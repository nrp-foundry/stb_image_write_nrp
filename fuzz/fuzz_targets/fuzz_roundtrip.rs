#![no_main]
#![forbid(unsafe_code)]

use libfuzzer_sys::fuzz_target;
use stb_image_write_nrp::{
    Channels, HdrImage, Image, Image16, PngFilter, TgaOptions, WriteOptions, try_write_jpg,
    try_write_tga_with_options, write_bmp, write_hdr, write_jpg, write_png, write_png_16,
    write_png_16_into, write_png_16_to, write_png_16_with_zlib, write_tga_with_options,
    zlib_compress, zlib_compress_valid,
};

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

fn verify_png16_unfiltered(
    png: &[u8],
    expected_w: u32,
    expected_h: u32,
    expected_ch: Channels,
    expected_rows: &[u16],
) {
    assert_eq!(&png[..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
    assert_eq!(&png[8..16], &[0, 0, 0, 13, b'I', b'H', b'D', b'R']);
    let ihdr = &png[16..29];
    assert_eq!(
        u32::from_be_bytes(ihdr[0..4].try_into().unwrap()),
        expected_w
    );
    assert_eq!(
        u32::from_be_bytes(ihdr[4..8].try_into().unwrap()),
        expected_h
    );
    assert_eq!(ihdr[8], 16);

    let idat_len = u32::from_be_bytes(png[33..37].try_into().unwrap()) as usize;
    assert_eq!(&png[37..41], b"IDAT");
    let filtered = &png[41..41 + idat_len];
    let iend_at = 41 + idat_len + 4;
    assert_eq!(
        &png[iend_at..],
        &[0, 0, 0, 0, b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82]
    );

    let bpp = expected_ch.count() * 2;
    let row_bytes = expected_w as usize * bpp;
    assert_eq!(filtered.len(), (row_bytes + 1) * expected_h as usize);

    let mut prev = vec![0u8; row_bytes];
    let mut curr = vec![0u8; row_bytes];
    let mut decoded = Vec::with_capacity(expected_rows.len());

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
                other => panic!("invalid filter byte {other}"),
            };
        }
        for pair in curr.as_chunks::<2>().0 {
            decoded.push(u16::from_be_bytes(*pair));
        }
        core::mem::swap(&mut prev, &mut curr);
    }
    assert_eq!(decoded, expected_rows);
}

fuzz_target!(|data: &[u8]| {
    if data.len() < 12 {
        let _ = zlib_compress(data, 8);
        let _ = zlib_compress_valid(data, 8);
        return;
    }

    let width = u32::from(data[0] % 32) + 1;
    let height = u32::from(data[1] % 32) + 1;
    let channels = Channels::from_count((data[2] % 4) + 1).unwrap();
    let pad = usize::from(data[3] % 5);
    let filter = PngFilter::from_code(data[4] % 6);
    let level = u32::from(data[5] % 20);
    let flip = (data[6] & 1) != 0;
    let rle = (data[6] & 2) != 0;
    let quality = data[7];
    let payload = &data[12..];

    let options = WriteOptions {
        png_compression_level: level,
        png_filter: filter,
        flip_vertically: flip,
    };

    // 1. 16-bit PNG roundtrip invariants.
    let stride_samples = width as usize * channels.count() + pad;
    let needed_samples = (height as usize - 1) * stride_samples + width as usize * channels.count();
    let mut samples16 = vec![0u16; needed_samples];
    for (idx, dst) in samples16.iter_mut().enumerate() {
        let lo = payload.get(idx * 2).copied().unwrap_or(idx as u8);
        let hi = payload
            .get(idx * 2 + 1)
            .copied()
            .unwrap_or((idx >> 3) as u8);
        *dst = u16::from_be_bytes([hi, lo]);
    }
    let img16 = Image16::with_stride(&samples16, width, height, channels, stride_samples).unwrap();
    let png16 = write_png_16(&img16, &options);
    let mut reused16 = Vec::new();
    write_png_16_into(&img16, &options, &mut reused16);
    assert_eq!(png16, reused16);
    let mut streamed16 = Vec::new();
    write_png_16_to(&img16, &options, &mut streamed16).unwrap();
    assert_eq!(png16, streamed16);

    // Verify exact row unfiltering and big-endian sample reconstruction.
    let mut expected_rows = Vec::with_capacity(width as usize * height as usize * channels.count());
    if flip {
        for row in img16.rows().rev() {
            expected_rows.extend_from_slice(row);
        }
    } else {
        for row in img16.rows() {
            expected_rows.extend_from_slice(row);
        }
    }
    let raw_framed = write_png_16_with_zlib(&img16, &options, |filtered, _| filtered.to_vec());
    verify_png16_unfiltered(&raw_framed, width, height, channels, &expected_rows);

    // 2. 8-bit writers (PNG, BMP, TGA, JPEG) & standalone zlib.
    let stride8 = width as usize * channels.count() + pad;
    let needed8 = (height as usize - 1) * stride8 + width as usize * channels.count();
    let mut pixels8 = vec![0u8; needed8];
    for (idx, dst) in pixels8.iter_mut().enumerate() {
        *dst = payload.get(idx).copied().unwrap_or((idx * 31) as u8);
    }
    let img8 = Image::with_stride(&pixels8, width, height, channels, stride8).unwrap();
    let png8 = write_png(&img8, &options);
    assert_eq!(&png8[..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
    let bmp = write_bmp(&img8, &options);
    assert_eq!(&bmp[..2], b"BM");
    let tga_opts = TgaOptions::from(options).with_rle(rle);
    let tga = write_tga_with_options(&img8, &tga_opts);
    assert_eq!(try_write_tga_with_options(&img8, &tga_opts).unwrap(), tga);
    let jpg = write_jpg(&img8, quality, &options);
    assert_eq!(try_write_jpg(&img8, quality, &options).unwrap(), jpg);

    // 3. HDR writer.
    let mut hdr_buf = vec![0.0f32; needed8];
    for (idx, dst) in hdr_buf.iter_mut().enumerate() {
        let b0 = payload.get(idx * 4).copied().unwrap_or(0);
        let b1 = payload.get(idx * 4 + 1).copied().unwrap_or(0);
        let b2 = payload.get(idx * 4 + 2).copied().unwrap_or(0);
        let b3 = payload.get(idx * 4 + 3).copied().unwrap_or(0x3F);
        *dst = f32::from_le_bytes([b0, b1, b2, b3]);
    }
    let hdr_img = HdrImage::with_stride(&hdr_buf, width, height, channels, stride8).unwrap();
    let hdr = write_hdr(&hdr_img, &options);
    assert!(hdr.starts_with(b"#?RADIANCE\n"));
});
