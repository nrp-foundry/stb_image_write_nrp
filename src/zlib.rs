//! The PNG writer's own zlib compressor (`stbi_zlib_compress`).

use alloc::vec;
use alloc::vec::Vec;
use core::mem;

/// The hash table's size: positions are filed under one of this many hashes of their first
/// three bytes.
const HASH_SIZE: usize = 16384;
const WINDOW: i64 = 32768;
const MAX_MATCH: usize = 258;
/// Up to this `quality`, hash buckets live in a single flat allocation instead of 16,384 `Vec`s.
const FLAT_MAX_QUALITY: usize = 64;

/// A valid RFC 1950 / RFC 1951 zlib stream for an empty input: header `78 5E`, a final
/// fixed-Huffman block containing only end-of-block symbol 256 (`03 00`), and Adler-32 `1`.
const EMPTY_VALID_ZLIB: [u8; 8] = [0x78, 0x5E, 0x03, 0x00, 0x00, 0x00, 0x00, 0x01];

/// The first length of each length code, and one past the last.
const LENGTH_BASE: [u16; 30] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258, 259,
];
const LENGTH_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
/// The first distance of each distance code, and one past the last.
const DIST_BASE: [u16; 31] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577, 32768,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];

/// Compresses `data` to a zlib stream, the simple way of the original's PNG writer
/// (`stbi_zlib_compress`): one block in DEFLATE's fixed codes, or the bytes stored as they are
/// when that would be larger.
///
/// `level` is how many earlier positions are kept for each hash of three bytes, between half
/// as many and twice as many: more finds more repeats, more slowly. Below 5 counts as 5, and
/// above 32,768 (the sliding window's size) counts as 32,768.
///
/// Note: for an empty `data` slice (`&[]`), `stb_image_write.h`'s stored-block fallback writes
/// the 6-byte header-and-checksum sequence `[0x78, 0x5E, 0, 0, 0, 1]` with no DEFLATE block.
/// This function preserves that byte-for-byte behavior; use [`zlib_compress_valid`] when empty
/// inputs must produce a standard RFC 1950 / RFC 1951 stream. (PNG scanlines are never empty.)
///
/// ```
/// use stb_image_write_nrp::zlib_compress;
///
/// let stream = zlib_compress(&b"abcabcabcabc".repeat(100), 8);
/// assert_eq!(&stream[..2], &[0x78, 0x5E]);
/// ```
#[must_use]
pub fn zlib_compress(data: &[u8], level: u32) -> Vec<u8> {
    let mut out = Vec::new();
    zlib_compress_into(data, level, &mut out);
    out
}

/// Clears `out` and compresses `data` into it as [`zlib_compress`] does, reusing `out`'s
/// allocation.
pub fn zlib_compress_into(data: &[u8], level: u32, out: &mut Vec<u8>) {
    let mut table = HashTable::for_input(data.len(), level.clamp(5, WINDOW as u32) as usize);
    compress_with_table(data, &mut table, out);
}

/// Compresses `data` to a valid RFC 1950 / RFC 1951 zlib stream.
///
/// For non-empty `data`, this produces the exact same bytes as [`zlib_compress`]. For an empty
/// slice (`&[]`), where `stb_image_write.h` omits the DEFLATE block, this emits an 8-byte
/// stream containing an empty final fixed-Huffman block (`[0x78, 0x5E, 0x03, 0x00, 0, 0, 0, 1]`)
/// that standard zlib decoders accept.
#[must_use]
pub fn zlib_compress_valid(data: &[u8], level: u32) -> Vec<u8> {
    let mut out = Vec::new();
    zlib_compress_valid_into(data, level, &mut out);
    out
}

/// Clears `out` and compresses `data` into it as [`zlib_compress_valid`] does, reusing `out`'s
/// allocation.
pub fn zlib_compress_valid_into(data: &[u8], level: u32, out: &mut Vec<u8>) {
    if data.is_empty() {
        out.clear();
        out.extend_from_slice(&EMPTY_VALID_ZLIB);
    } else {
        zlib_compress_into(data, level, out);
    }
}

/// Core compressor parameterized over [`HashTable`] so tests can cross-check flat and dynamic
/// bucket storage at identical `quality` values.
fn compress_with_table(data: &[u8], hash_table: &mut HashTable, out: &mut Vec<u8>) {
    let len = data.len();
    out.clear();
    out.reserve(8usize.saturating_add(len / 2));
    let mut z = BitWriter {
        out: mem::take(out),
        buffer: 0,
        count: 0,
    };

    z.out.extend_from_slice(&[0x78, 0x5E]); // a 32 KiB window; FLEVEL 1
    z.write(1, 1); // the final block,
    z.write(1, 2); // in the fixed codes

    let mut cached_hash: Option<usize> = None;
    let mut i = 0;
    while i + 3 < len {
        let h = cached_hash.take().unwrap_or_else(|| hash(&data[i..]));
        let mut best = 3;
        let mut best_at = None;
        for &place in hash_table.bucket(h) {
            let place = place as usize;
            if place as i64 > i as i64 - WINDOW {
                let d = match_len(&data[place..], &data[i..]);
                if d >= best {
                    best = d;
                    best_at = Some(place);
                }
            }
        }
        hash_table.push(h, i as u32);

        if best_at.is_some() {
            // Lazy matching: if the next position has a longer match, this byte is a literal,
            // and the next iteration reuses `next_h`.
            let next_h = hash(&data[i + 1..]);
            for &place in hash_table.bucket(next_h) {
                let place = place as usize;
                if place as i64 > i as i64 - (WINDOW - 1)
                    && match_len(&data[place..], &data[i + 1..]) > best
                {
                    best_at = None;
                    cached_hash = Some(next_h);
                    break;
                }
            }
        }

        if let Some(place) = best_at {
            let dist = i - place;
            debug_assert!(dist < WINDOW as usize && best <= MAX_MATCH);
            // The code is the last whose base is no more than the length (the tables are
            // sorted, and the length is at most 258).
            let code = LENGTH_BASE[1..].partition_point(|&base| usize::from(base) <= best);
            z.write_fixed(257 + code as u32);
            if LENGTH_EXTRA[code] != 0 {
                z.write(
                    (best - usize::from(LENGTH_BASE[code])) as u32,
                    u32::from(LENGTH_EXTRA[code]),
                );
            }
            let code = DIST_BASE[1..].partition_point(|&base| usize::from(base) <= dist);
            z.write(reverse(code as u32, 5), 5);
            if DIST_EXTRA[code] != 0 {
                z.write(
                    (dist - usize::from(DIST_BASE[code])) as u32,
                    u32::from(DIST_EXTRA[code]),
                );
            }
            i += best;
        } else {
            z.write_literal(data[i]);
            i += 1;
        }
    }
    for &byte in &data[i.min(len)..] {
        z.write_literal(byte);
    }
    z.write_fixed(256); // the end of the block
    if z.count != 0 {
        z.write(0, 8 - z.count);
    }

    let mut result = z.out;
    // Stored, if that is smaller: blocks of up to 32,767 bytes, each with five bytes of header.
    let stored_payload = len
        .div_ceil(32767)
        .saturating_mul(5)
        .saturating_add(len)
        .saturating_add(2);
    if result.len() > stored_payload {
        result.truncate(2);
        let mut blocks = data.chunks(32767).peekable();
        while let Some(block) = blocks.next() {
            let block_len = block.len() as u16;
            result.push(u8::from(blocks.peek().is_none()));
            result.extend_from_slice(&block_len.to_le_bytes());
            result.extend_from_slice(&(!block_len).to_le_bytes());
            result.extend_from_slice(block);
        }
    }
    result.extend_from_slice(&adler32(data).to_be_bytes());
    *out = result;
}

/// For each hash, the latest positions with it, oldest first.
enum HashTable {
    Empty,
    Flat {
        /// Packed `(slot << 16) | count` for each hash (`0` means empty).
        entries: Vec<u32>,
        /// Demand-allocated fixed-capacity slots of `2 * quality` positions each.
        arena: Vec<u32>,
        next_slot: u32,
        quality: usize,
    },
    Dynamic {
        buckets: Vec<Vec<u32>>,
        quality: usize,
    },
}

impl HashTable {
    fn for_input(len: usize, quality: usize) -> Self {
        if len <= 3 {
            HashTable::Empty
        } else if quality <= FLAT_MAX_QUALITY {
            let max_slots = (len - 3).min(HASH_SIZE);
            HashTable::Flat {
                entries: vec![0u32; HASH_SIZE],
                arena: vec![0u32; max_slots * (2 * quality)],
                next_slot: 0,
                quality,
            }
        } else {
            HashTable::Dynamic {
                buckets: vec![Vec::new(); HASH_SIZE],
                quality,
            }
        }
    }

    #[inline]
    fn bucket(&self, h: usize) -> &[u32] {
        match self {
            HashTable::Empty => &[],
            HashTable::Flat {
                entries,
                arena,
                quality,
                ..
            } => {
                let entry = entries[h];
                let count = (entry & 0xFFFF) as usize;
                if count == 0 {
                    &[]
                } else {
                    let start = (entry >> 16) as usize * (2 * quality);
                    &arena[start..start + count]
                }
            }
            HashTable::Dynamic { buckets, .. } => &buckets[h],
        }
    }

    #[inline]
    fn push(&mut self, h: usize, pos: u32) {
        match self {
            HashTable::Empty => {}
            HashTable::Flat {
                entries,
                arena,
                next_slot,
                quality,
            } => {
                let q = *quality;
                let cap = 2 * q;
                let entry = entries[h];
                let count = (entry & 0xFFFF) as usize;
                if count == 0 {
                    let slot = *next_slot;
                    *next_slot = slot + 1;
                    arena[slot as usize * cap] = pos;
                    entries[h] = (slot << 16) | 1;
                } else if count == cap {
                    // A full list loses its older half.
                    let slot = entry >> 16;
                    let start = slot as usize * cap;
                    arena.copy_within(start + q..start + cap, start);
                    arena[start + q] = pos;
                    entries[h] = (slot << 16) | ((q + 1) as u32);
                } else {
                    let start = (entry >> 16) as usize * cap;
                    arena[start + count] = pos;
                    entries[h] = entry + 1;
                }
            }
            HashTable::Dynamic { buckets, quality } => {
                let q = *quality;
                let list = &mut buckets[h];
                if list.len() == 2 * q {
                    list.drain(..q);
                }
                list.push(pos);
            }
        }
    }
}

/// The hash of the three bytes at the start of `data` (`stbiw__zhash`).
#[inline]
fn hash(data: &[u8]) -> usize {
    let mut hash = u32::from(data[0]) | u32::from(data[1]) << 8 | u32::from(data[2]) << 16;
    hash ^= hash << 3;
    hash = hash.wrapping_add(hash >> 5);
    hash ^= hash << 4;
    hash = hash.wrapping_add(hash >> 17);
    hash ^= hash << 25;
    hash = hash.wrapping_add(hash >> 6);
    hash as usize & (HASH_SIZE - 1)
}

/// How many bytes, up to the longest match, `earlier` and `here` have in common at their start
/// (`stbiw__zlib_countm`). `here` ends with the data; `earlier` is a longer slice of it.
#[inline]
fn match_len(earlier: &[u8], here: &[u8]) -> usize {
    let limit = here.len().min(MAX_MATCH);
    let (a, b) = (&earlier[..limit], &here[..limit]);
    let mut len = 0;
    for (x, y) in a.as_chunks::<8>().0.iter().zip(b.as_chunks::<8>().0) {
        let (x, y) = (u64::from_le_bytes(*x), u64::from_le_bytes(*y));
        if x != y {
            return len + (x ^ y).trailing_zeros() as usize / 8;
        }
        len += 8;
    }
    len + a[len..]
        .iter()
        .zip(&b[len..])
        .take_while(|(x, y)| x == y)
        .count()
}

/// The low `bits` bits of `code`, in reverse order.
#[inline]
fn reverse(code: u32, bits: u32) -> u32 {
    code.reverse_bits() >> (32 - bits)
}

/// The Adler-32 checksum of `data`.
fn adler32(data: &[u8]) -> u32 {
    let (mut s1, mut s2) = (1u32, 0u32);
    let first = data.len() % 5552;
    let (head, rest) = data.split_at(first);
    for chunk in core::iter::once(head).chain(rest.chunks(5552)) {
        for &byte in chunk {
            s1 += u32::from(byte);
            s2 += s1;
        }
        s1 %= 65521;
        s2 %= 65521;
    }
    s2 << 16 | s1
}

/// The stream, written a bit at a time, least significant first.
struct BitWriter {
    out: Vec<u8>,
    buffer: u32,
    count: u32,
}

impl BitWriter {
    #[inline]
    fn write(&mut self, bits: u32, len: u32) {
        self.buffer |= bits << self.count;
        self.count += len;
        while self.count >= 8 {
            self.out.push(self.buffer as u8);
            self.buffer >>= 8;
            self.count -= 8;
        }
    }

    /// Writes `sym` in DEFLATE's fixed literal and length code (`stbiw__zlib_huff`).
    #[inline]
    fn write_fixed(&mut self, sym: u32) {
        let (code, len) = match sym {
            0..=143 => (0x30 + sym, 8),
            144..=255 => (0x190 + sym - 144, 9),
            256..=279 => (sym - 256, 7),
            _ => (0xC0 + sym - 280, 8),
        };
        self.write(reverse(code, len), len);
    }

    #[inline]
    fn write_literal(&mut self, byte: u8) {
        self.write_fixed(u32::from(byte));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use libdeflate_nrp as libdeflate;
    use miniz_nrp as miniz;

    #[test]
    fn the_small_zlib_makes_streams_that_decompress() {
        let noise: Vec<u8> = (0..5000u32)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
            .collect();
        let runs: Vec<u8> = (0..70000u32).map(|i| (i / 300) as u8).collect();
        for data in [&[][..], b"a", b"abc", b"abcabcabcabcabcabc", &noise, &runs] {
            for level in [0, 5, 8, 30, 100] {
                let packed = zlib_compress(data, level);
                if data.is_empty() {
                    // (The original writes no block at all for no bytes.)
                    assert_eq!(packed, [0x78, 0x5e, 0, 0, 0, 1]);
                } else {
                    assert_eq!(miniz::decompress(&packed, data.len()).as_deref(), Ok(data));
                }
                let valid = zlib_compress_valid(data, level);
                assert_eq!(miniz::decompress(&valid, data.len()).as_deref(), Ok(data));
                let mut ld_out = vec![0u8; data.len()];
                let ld_res = libdeflate::zlib_decompress(&valid, &mut ld_out).unwrap();
                assert_eq!(ld_res.bytes_written, data.len());
                assert_eq!(&ld_out, data);
            }
        }
        // What does not compress is stored, in blocks of no more than 32,767 bytes.
        let mut state = 7u64;
        let big_noise: Vec<u8> = (0..40000)
            .map(|_| {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                (state >> 40) as u8
            })
            .collect();
        assert_eq!(zlib_compress(&big_noise, 8).len(), 2 + 2 * 5 + 40000 + 4);
        assert!(zlib_compress(&runs, 8).len() < 2000);
    }

    #[test]
    fn extreme_levels_are_clamped_without_overflow_or_dos() {
        let repeated = vec![0xAAu8; 4096];
        let at_window = zlib_compress(&repeated, WINDOW as u32);
        let at_max = zlib_compress(&repeated, u32::MAX);
        assert_eq!(at_max, at_window);
        assert_eq!(
            miniz::decompress(&at_max, repeated.len()).as_deref(),
            Ok(repeated.as_slice())
        );
    }

    #[test]
    fn flat_buckets_match_dynamic_buckets_and_reuse_buffers() {
        let mut data = Vec::with_capacity(12000);
        for i in 0..12000u32 {
            data.push(if i % 5 < 3 {
                (i / 17) as u8
            } else {
                (i.wrapping_mul(2_654_435_761) >> 24) as u8
            });
        }
        for quality in [5, 8, 32, FLAT_MAX_QUALITY] {
            let mut flat = HashTable::for_input(data.len(), quality);
            let mut dynamic = HashTable::Dynamic {
                buckets: vec![Vec::new(); HASH_SIZE],
                quality,
            };
            let (mut out_flat, mut out_dyn) = (Vec::new(), Vec::new());
            compress_with_table(&data, &mut flat, &mut out_flat);
            compress_with_table(&data, &mut dynamic, &mut out_dyn);
            assert_eq!(out_flat, out_dyn, "quality {quality}");
        }

        let mut reuse = Vec::with_capacity(16384);
        let ptr = reuse.as_ptr();
        zlib_compress_into(&data, 8, &mut reuse);
        assert_eq!(reuse.as_ptr(), ptr);
        assert_eq!(reuse, zlib_compress(&data, 8));

        zlib_compress_valid_into(&[], 8, &mut reuse);
        assert_eq!(reuse.as_ptr(), ptr);
        assert_eq!(reuse, EMPTY_VALID_ZLIB);
    }
}
