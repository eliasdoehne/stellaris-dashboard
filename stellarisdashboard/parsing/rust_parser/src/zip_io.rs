//! High-performance ZIP reading and Deflate inflation for Stellaris `.sav` files.
//!
//! Avoids per-read syscalls and repeated `String` reallocations by:
//! 1. Reading the compressed `.sav` (2–11 MB) in a single I/O call.
//! 2. Parsing the ZIP Central Directory & Local File Header directly from the slice.
//! 3. Pre-allocating the exact uncompressed size + 64 bytes of zeroed SIMD tail padding.
//! 4. Inflating via pure-Rust `zlib-rs` (or optional `libdeflate` behind `--features libdeflate`),
//!    with SIMD `crc32fast` integrity verification.

use std::io::{Cursor, Read};
use std::path::Path;

use zlib_rs::{Inflate, InflateFlush, Status};

/// Extra zeroed bytes appended after the logical end of every buffer so 32-byte AVX2 / 16-byte
/// SSE2 / NEON unaligned loads never read out of bounds when `pos <= len`.
pub const SIMD_PADDING: usize = 64;

/// A contiguous byte buffer with `SIMD_PADDING` zeroed bytes past its logical length.
pub struct PaddedBytes {
    buf: Vec<u8>,
    len: usize,
}

impl PaddedBytes {
    /// Wrap an existing byte slice with SIMD tail padding.
    pub fn from_slice(data: &[u8]) -> Self {
        let len = data.len();
        let mut buf = Vec::with_capacity(len + SIMD_PADDING);
        buf.extend_from_slice(data);
        buf.resize(len + SIMD_PADDING, 0);
        Self { buf, len }
    }

    /// Wrap an existing `Vec<u8>`, appending `SIMD_PADDING` zero bytes.
    pub fn from_vec(mut buf: Vec<u8>) -> Self {
        let len = buf.len();
        buf.resize(len + SIMD_PADDING, 0);
        Self { buf, len }
    }

    /// Wrap an already-padded `Vec<u8>` (length >= `len + SIMD_PADDING`) without reallocating.
    pub fn from_padded_vec(buf: Vec<u8>, len: usize) -> Self {
        debug_assert!(buf.len() >= len + SIMD_PADDING);
        Self { buf, len }
    }

    /// Logical data bytes (excluding SIMD tail padding).
    #[inline]
    pub fn as_bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }

    /// Full backing slice including `SIMD_PADDING` zeroed bytes at the end.
    #[inline]
    pub fn as_padded(&self) -> &[u8] {
        &self.buf
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.len
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

/// Metadata for a single entry located inside an in-memory ZIP archive.
#[derive(Debug, Clone, Copy)]
pub struct ZipEntryInfo<'a> {
    pub compressed: &'a [u8],
    pub compression_method: u16,
    pub uncompressed_size: usize,
    pub crc32: u32,
}

#[inline]
fn read_u16_le(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([b[off], b[off + 1]])
}

#[inline]
fn read_u32_le(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

/// Locate a named entry in a standard ZIP archive without syscalls or heap allocations.
/// Returns `None` for ZIP64 or non-standard archives (caller can fall back to `zip::ZipArchive`).
pub fn find_zip_entry<'a>(zip_bytes: &'a [u8], target_name: &str) -> Option<ZipEntryInfo<'a>> {
    if zip_bytes.len() < 22 {
        return None;
    }
    // Search backwards for End of Central Directory signature: 0x06054b50
    let max_back = zip_bytes.len().min(65_557);
    let search_start = zip_bytes.len() - max_back;
    let mut eocd = None;
    let mut pos = zip_bytes.len() - 22;
    loop {
        if zip_bytes[pos] == 0x50
            && zip_bytes[pos + 1] == 0x4b
            && zip_bytes[pos + 2] == 0x05
            && zip_bytes[pos + 3] == 0x06
        {
            let comment_len = read_u16_le(zip_bytes, pos + 20) as usize;
            if pos + 22 + comment_len == zip_bytes.len() {
                eocd = Some(pos);
                break;
            }
        }
        if pos == search_start {
            break;
        }
        pos -= 1;
    }
    let eocd = eocd?;

    let entry_count = read_u16_le(zip_bytes, eocd + 10) as usize;
    let cd_size = read_u32_le(zip_bytes, eocd + 12) as usize;
    let cd_offset = read_u32_le(zip_bytes, eocd + 16) as usize;
    if entry_count == 0xFFFF || cd_size == 0xFFFF_FFFF || cd_offset == 0xFFFF_FFFF {
        return None; // ZIP64 -> fallback
    }
    if cd_offset.checked_add(cd_size)? > zip_bytes.len() {
        return None;
    }

    let target_bytes = target_name.as_bytes();
    let mut cd_pos = cd_offset;
    for _ in 0..entry_count {
        if cd_pos + 46 > zip_bytes.len() {
            return None;
        }
        if read_u32_le(zip_bytes, cd_pos) != 0x0201_4b50 {
            return None;
        }
        let compression_method = read_u16_le(zip_bytes, cd_pos + 10);
        let crc32 = read_u32_le(zip_bytes, cd_pos + 16);
        let comp_size = read_u32_le(zip_bytes, cd_pos + 20) as usize;
        let uncomp_size = read_u32_le(zip_bytes, cd_pos + 24) as usize;
        let name_len = read_u16_le(zip_bytes, cd_pos + 28) as usize;
        let extra_len = read_u16_le(zip_bytes, cd_pos + 30) as usize;
        let comment_len = read_u16_le(zip_bytes, cd_pos + 32) as usize;
        let local_header_off = read_u32_le(zip_bytes, cd_pos + 42) as usize;

        if comp_size == 0xFFFF_FFFF || uncomp_size == 0xFFFF_FFFF || local_header_off == 0xFFFF_FFFF
        {
            return None; // ZIP64 -> fallback
        }
        let name_start = cd_pos + 46;
        let name_end = name_start + name_len;
        if name_end > zip_bytes.len() {
            return None;
        }
        if &zip_bytes[name_start..name_end] == target_bytes {
            // Read Local File Header to get exact data offset
            if local_header_off + 30 > zip_bytes.len() {
                return None;
            }
            if read_u32_le(zip_bytes, local_header_off) != 0x0403_4b50 {
                return None;
            }
            let lfh_name_len = read_u16_le(zip_bytes, local_header_off + 26) as usize;
            let lfh_extra_len = read_u16_le(zip_bytes, local_header_off + 28) as usize;
            let data_start = local_header_off + 30 + lfh_name_len + lfh_extra_len;
            let data_end = data_start.checked_add(comp_size)?;
            if data_end > zip_bytes.len() {
                return None;
            }
            return Some(ZipEntryInfo {
                compressed: &zip_bytes[data_start..data_end],
                compression_method,
                uncompressed_size: uncomp_size,
                crc32,
            });
        }
        cd_pos = name_end + extra_len + comment_len;
    }
    None
}

/// Inflate a named entry from raw `.sav` bytes using `zlib-rs` in one shot into a pre-sized
/// `PaddedBytes` buffer, verifying CRC32.
pub fn inflate_entry_zlib_rs(
    zip_bytes: &[u8],
    entry_name: &str,
    verify_crc: bool,
) -> Result<PaddedBytes, String> {
    let Some(info) = find_zip_entry(zip_bytes, entry_name) else {
        return inflate_entry_fallback(zip_bytes, entry_name);
    };

    let len = info.uncompressed_size;
    let mut buf = Vec::<u8>::with_capacity(len + SIMD_PADDING);

    match info.compression_method {
        0 => {
            // Stored (uncompressed)
            if info.compressed.len() != len {
                return Err("ZIP stored entry size mismatch".to_string());
            }
            buf.extend_from_slice(info.compressed);
        }
        8 => {
            // Deflate via zlib-rs directly into uninitialized spare capacity.
            // SAFETY: We allocate `len + SIMD_PADDING`, pass `&mut [MaybeUninit<u8>]` of length
            // `len` to `zlib_rs::Inflate`? Note: `zlib_rs::Inflate::decompress` takes `&mut [u8]`,
            // while `zlib_rs::decompress_slice` also takes `&mut [u8]`. To avoid UB from creating
            // `&mut [u8]` over uninitialized memory, we initialize or use `zlib_rs` safely.
            // Actually, zero-initializing via `vec![0u8; len + SIMD_PADDING]` uses OS demand-zero
            // pages (`VirtualAlloc` / `mmap`) for large allocations (>= 128 KiB), so physical pages
            // are only faulted once as inflate writes them!
            buf.resize(len + SIMD_PADDING, 0);
            let mut inflater = Inflate::new(false, 15);
            let mut in_pos = 0usize;
            let mut out_pos = 0usize;
            loop {
                let before_in = inflater.total_in() as usize;
                let before_out = inflater.total_out() as usize;
                let status = inflater
                    .decompress(
                        &info.compressed[in_pos..],
                        &mut buf[out_pos..len],
                        InflateFlush::Finish,
                    )
                    .map_err(|e| format!("zlib-rs inflate error: {}", e.as_str()))?;
                let consumed = inflater.total_in() as usize - before_in;
                let produced = inflater.total_out() as usize - before_out;
                in_pos += consumed;
                out_pos += produced;
                match status {
                    Status::StreamEnd => break,
                    Status::Ok => {
                        if consumed == 0 && produced == 0 {
                            return Err("zlib-rs stalled during inflate".to_string());
                        }
                    }
                    Status::BufError => {
                        if out_pos == len {
                            break;
                        }
                        return Err("zlib-rs buffer error (truncated stream or size mismatch)".to_string());
                    }
                }
            }
            if out_pos != len {
                return Err(format!(
                    "Uncompressed size mismatch: expected {}, got {}",
                    len, out_pos
                ));
            }
            if verify_crc {
                let actual_crc = crc32fast::hash(&buf[..len]);
                if actual_crc != info.crc32 {
                    return Err(format!(
                        "CRC32 mismatch: expected {:#010x}, got {:#010x}",
                        info.crc32, actual_crc
                    ));
                }
            }
            return Ok(PaddedBytes { buf, len });
        }
        _ => return inflate_entry_fallback(zip_bytes, entry_name),
    }

    if verify_crc {
        let actual_crc = crc32fast::hash(&buf[..len]);
        if actual_crc != info.crc32 {
            return Err(format!(
                "CRC32 mismatch: expected {:#010x}, got {:#010x}",
                info.crc32, actual_crc
            ));
        }
    }
    buf.resize(len + SIMD_PADDING, 0);
    Ok(PaddedBytes { buf, len })
}

/// Optional C `libdeflate` one-shot inflate (behind `--features libdeflate`).
#[cfg(feature = "libdeflate")]
pub fn inflate_entry_libdeflate(
    zip_bytes: &[u8],
    entry_name: &str,
    verify_crc: bool,
) -> Result<PaddedBytes, String> {
    let Some(info) = find_zip_entry(zip_bytes, entry_name) else {
        return inflate_entry_fallback(zip_bytes, entry_name);
    };
    let len = info.uncompressed_size;
    if info.compression_method == 0 {
        return inflate_entry_zlib_rs(zip_bytes, entry_name, verify_crc);
    }
    if info.compression_method != 8 {
        return inflate_entry_fallback(zip_bytes, entry_name);
    }
    let mut buf = vec![0u8; len + SIMD_PADDING];
    let mut decomp = libdeflater::Decompressor::new();
    let written = decomp
        .deflate_decompress(info.compressed, &mut buf[..len])
        .map_err(|e| format!("libdeflate error: {:?}", e))?;
    if written != len {
        return Err(format!(
            "Uncompressed size mismatch: expected {}, got {}",
            len, written
        ));
    }
    if verify_crc {
        let actual_crc = crc32fast::hash(&buf[..len]);
        if actual_crc != info.crc32 {
            return Err(format!(
                "CRC32 mismatch: expected {:#010x}, got {:#010x}",
                info.crc32, actual_crc
            ));
        }
    }
    Ok(PaddedBytes { buf, len })
}

/// Stream-inflate an entry directly into a pre-allocated contiguous `PaddedBytes` buffer in chunks,
/// invoking `on_chunk(buf_ptr, start, end, is_final)` as each chunk finishes inflating.
///
/// This enables zero-copy overlap between deflation and downstream parsing/scanning:
/// any bytes in `[0..end)` are completely written and immutable once `on_chunk` is called.
pub fn inflate_entry_streaming<F>(
    zip_bytes: &[u8],
    entry_name: &str,
    chunk_size: usize,
    verify_crc: bool,
    mut on_chunk: F,
) -> Result<PaddedBytes, String>
where
    F: FnMut(*const u8, usize, usize, bool),
{
    let Some(info) = find_zip_entry(zip_bytes, entry_name) else {
        let padded = inflate_entry_fallback(zip_bytes, entry_name)?;
        on_chunk(padded.as_padded().as_ptr(), 0, padded.len(), true);
        return Ok(padded);
    };

    let len = info.uncompressed_size;
    if info.compression_method == 0 {
        let padded = inflate_entry_zlib_rs(zip_bytes, entry_name, verify_crc)?;
        on_chunk(padded.as_padded().as_ptr(), 0, padded.len(), true);
        return Ok(padded);
    }
    if info.compression_method != 8 {
        let padded = inflate_entry_fallback(zip_bytes, entry_name)?;
        on_chunk(padded.as_padded().as_ptr(), 0, padded.len(), true);
        return Ok(padded);
    }

    let mut buf = vec![0u8; len + SIMD_PADDING];
    let base_ptr = buf.as_ptr();
    let mut inflater = Inflate::new(false, 15);
    let mut crc = crc32fast::Hasher::new();
    let mut in_pos = 0usize;
    let mut out_pos = 0usize;
    let step = chunk_size.max(64 * 1024);

    loop {
        let chunk_start = out_pos;
        let chunk_target = (out_pos + step).min(len);
        let mut finished = false;

        while out_pos < chunk_target {
            let before_in = inflater.total_in() as usize;
            let before_out = inflater.total_out() as usize;
            let status = inflater
                .decompress(
                    &info.compressed[in_pos..],
                    &mut buf[out_pos..chunk_target],
                    InflateFlush::NoFlush,
                )
                .map_err(|e| format!("zlib-rs streaming inflate error: {}", e.as_str()))?;
            let consumed = inflater.total_in() as usize - before_in;
            let produced = inflater.total_out() as usize - before_out;
            in_pos += consumed;
            out_pos += produced;

            match status {
                Status::StreamEnd => {
                    finished = true;
                    break;
                }
                Status::Ok => {
                    if consumed == 0 && produced == 0 {
                        return Err("zlib-rs streaming inflate stalled".to_string());
                    }
                }
                Status::BufError => {
                    if out_pos == chunk_target {
                        break;
                    }
                    return Err("zlib-rs streaming buffer error".to_string());
                }
            }
        }

        if out_pos == len {
            finished = true;
        }
        if verify_crc && out_pos > chunk_start {
            crc.update(&buf[chunk_start..out_pos]);
        }
        if out_pos > chunk_start || finished {
            on_chunk(base_ptr, chunk_start, out_pos, finished);
        }
        if finished {
            break;
        }
    }

    if out_pos != len {
        return Err(format!(
            "Streaming uncompressed size mismatch: expected {}, got {}",
            len, out_pos
        ));
    }
    if verify_crc {
        let actual_crc = crc.finalize();
        if actual_crc != info.crc32 {
            return Err(format!(
                "CRC32 mismatch: expected {:#010x}, got {:#010x}",
                info.crc32, actual_crc
            ));
        }
    }
    Ok(PaddedBytes { buf, len })
}

fn inflate_entry_fallback(zip_bytes: &[u8], entry_name: &str) -> Result<PaddedBytes, String> {
    let cursor = Cursor::new(zip_bytes);
    let mut archive =
        zip::ZipArchive::new(cursor).map_err(|e| format!("zip fallback open error: {e}"))?;
    let mut file = archive
        .by_name(entry_name)
        .map_err(|e| format!("zip fallback missing {entry_name}: {e}"))?;
    let expected = file.size() as usize;
    let mut buf = Vec::with_capacity(expected + SIMD_PADDING);
    file.read_to_end(&mut buf)
        .map_err(|e| format!("zip fallback read error: {e}"))?;
    Ok(PaddedBytes::from_vec(buf))
}

/// Convenience: read `.sav` file from disk and inflate `gamestate` using `zlib-rs`.
pub fn load_gamestate_fast(path: &Path) -> Result<PaddedBytes, String> {
    let zip_bytes = std::fs::read(path).map_err(|e| format!("Failed to read {:?}: {e}", path))?;
    inflate_entry_zlib_rs(&zip_bytes, "gamestate", true)
}

/// Convenience: read `.sav` file from disk and inflate both `meta` and `gamestate`.
pub fn load_save_fast(path: &Path) -> Result<(PaddedBytes, PaddedBytes), String> {
    let zip_bytes = std::fs::read(path).map_err(|e| format!("Failed to read {:?}: {e}", path))?;
    let meta = inflate_entry_zlib_rs(&zip_bytes, "meta", true)?;
    let gamestate = inflate_entry_zlib_rs(&zip_bytes, "gamestate", true)?;
    Ok((meta, gamestate))
}
