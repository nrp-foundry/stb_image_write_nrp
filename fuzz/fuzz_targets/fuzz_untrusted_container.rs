#![no_main]
#![forbid(unsafe_code)]

use libfuzzer_sys::fuzz_target;
use stb_image_write_nrp::{Channels, HdrImage, Image, Image16, PngFilter};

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

/// Strictly validates an untrusted PNG container stream (`IHDR`, `IDAT`, `IEND` CRCs and header
/// invariants) without panicking on truncated, malformed, or adversarial byte sequences.
fn parse_untrusted_png_container(bytes: &[u8]) -> Result<(u32, u32, u8, Channels), &'static str> {
    if bytes.len() < 8 || bytes[..8] != [137, 80, 78, 71, 13, 10, 26, 10] {
        return Err("bad signature");
    }
    let mut pos = 8usize;
    let mut ihdr_info = None;
    let mut saw_idat = false;

    while pos < bytes.len() {
        let len_bytes: [u8; 4] = bytes
            .get(pos..pos + 4)
            .ok_or("truncated length")?
            .try_into()
            .unwrap();
        let len = u32::from_be_bytes(len_bytes) as usize;
        let chunk_end = pos
            .checked_add(8)
            .and_then(|p| p.checked_add(len))
            .ok_or("chunk length overflow")?;
        let crc_end = chunk_end.checked_add(4).ok_or("crc offset overflow")?;
        if crc_end > bytes.len() {
            return Err("truncated chunk");
        }
        let name: [u8; 4] = bytes[pos + 4..pos + 8].try_into().unwrap();
        let body = &bytes[pos + 8..chunk_end];
        let expected_crc = u32::from_be_bytes(bytes[chunk_end..crc_end].try_into().unwrap());
        if crc32_ref(&bytes[pos + 4..chunk_end]) != expected_crc {
            return Err("crc mismatch");
        }

        match &name {
            b"IHDR" => {
                if ihdr_info.is_some() || len != 13 {
                    return Err("invalid IHDR");
                }
                let w = u32::from_be_bytes(body[0..4].try_into().unwrap());
                let h = u32::from_be_bytes(body[4..8].try_into().unwrap());
                let depth = body[8];
                if w == 0 || h == 0 || (depth != 8 && depth != 16) {
                    return Err("unsupported dimensions or bit depth");
                }
                let ch = match body[9] {
                    0 => Channels::Grey,
                    4 => Channels::GreyAlpha,
                    2 => Channels::Rgb,
                    6 => Channels::Rgba,
                    _ => return Err("invalid colour type"),
                };
                if body[10..13] != [0, 0, 0] {
                    return Err("invalid compression/filter/interlace");
                }
                ihdr_info = Some((w, h, depth, ch));
            }
            b"IDAT" => {
                if ihdr_info.is_none() {
                    return Err("IDAT before IHDR");
                }
                saw_idat = true;
            }
            b"IEND" => {
                if !body.is_empty() || crc_end != bytes.len() || !saw_idat {
                    return Err("invalid IEND");
                }
                return ihdr_info.ok_or("missing IHDR");
            }
            _ => {}
        }
        pos = crc_end;
    }
    Err("missing IEND")
}

fuzz_target!(|data: &[u8]| {
    // 1. Exercise untrusted container parsing.
    let _ = parse_untrusted_png_container(data);

    // 2. Exercise untrusted / adversarial dimension & stride validation across `Image`,
    // `Image16`, `HdrImage`, `Channels`, and `PngFilter`.
    if data.len() >= 18 {
        let w = u32::from_le_bytes(data[0..4].try_into().unwrap());
        let h = u32::from_le_bytes(data[4..8].try_into().unwrap());
        let stride = u64::from_le_bytes(data[8..16].try_into().unwrap());
        let stride = usize::try_from(stride).unwrap_or(usize::MAX);
        let ch_raw = data[16];
        let filter_raw = data[17];
        let tail = &data[18..];

        let _ = PngFilter::try_from(filter_raw);
        let ch = Channels::try_from(ch_raw).unwrap_or(Channels::Rgba);

        let _ = Image::new(tail, w, h, ch);
        let _ = Image::with_stride(tail, w, h, ch, stride);

        let samples16: Vec<u16> = tail
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        let _ = Image16::new(&samples16, w, h, ch);
        let _ = Image16::with_stride(&samples16, w, h, ch, stride);

        let samples_f32: Vec<f32> = tail
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();
        let _ = HdrImage::new(&samples_f32, w, h, ch);
        let _ = HdrImage::with_stride(&samples_f32, w, h, ch, stride);
    }
});
