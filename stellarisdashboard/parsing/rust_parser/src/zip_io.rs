//! High-performance pure-Rust ZIP reading and Deflate inflation for Stellaris `.sav` files.
//!
//! Avoids per-read syscalls and repeated `String` reallocations by:
//! 1. Reading the compressed `.sav` (2–11 MB) in a single I/O call.
//! 2. Parsing the ZIP Central Directory & Local File Header directly from the slice
//!    (falling back to `zip::ZipArchive` for ZIP64 or non-standard archives).
//! 3. Pre-allocating the exact uncompressed size + 64 bytes of zeroed SIMD tail padding.
//! 4. Inflating via pure-Rust `zlib-rs` with SIMD `crc32fast` integrity verification.

use std::io::{Cursor, Read};
use std::path::Path;

use zlib_rs::{Inflate, InflateFlush, Status};

/// Extra zeroed bytes appended after the logical end of every buffer so 32-byte AVX2 / 16-byte
/// SSE2 unaligned loads never read out of bounds when `pos <= len`.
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

    /// Wrap an already-padded `Vec<u8>` (with `buf.len() >= len + SIMD_PADDING`).
    pub(crate) fn from_padded_vec(buf: Vec<u8>, len: usize) -> Self {
        debug_assert!(buf.len() >= len + SIMD_PADDING);
        Self { buf, len }
    }

    /// Mutable pointer to the underlying allocation (for disjoint streaming writes before sharing).
    #[inline]
    pub(crate) fn as_mut_ptr(&mut self) -> *mut u8 {
        self.buf.as_mut_ptr()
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
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ZipEntryInfo<'a> {
    pub(crate) compressed: &'a [u8],
    pub(crate) compression_method: u16,
    pub(crate) uncompressed_size: usize,
    pub(crate) crc32: u32,
}

#[inline]
fn read_u16_le(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([b[off], b[off + 1]])
}

#[inline]
fn read_u32_le(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

pub(crate) fn find_zip_entry<'a>(zip_bytes: &'a [u8], target_name: &str) -> Option<ZipEntryInfo<'a>> {
    if zip_bytes.len() < 22 {
        return None;
    }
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
        return None;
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

        if comp_size == 0xFFFF_FFFF
            || uncomp_size == 0xFFFF_FFFF
            || local_header_off == 0xFFFF_FFFF
        {
            return None;
        }
        let name_start = cd_pos + 46;
        let name_end = name_start + name_len;
        if name_end > zip_bytes.len() {
            return None;
        }
        if &zip_bytes[name_start..name_end] == target_bytes {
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

pub(crate) fn inflate_entry_zlib_rs(zip_bytes: &[u8], entry_name: &str) -> Result<PaddedBytes, String> {
    let Some(info) = find_zip_entry(zip_bytes, entry_name) else {
        return inflate_entry_fallback(zip_bytes, entry_name);
    };

    let len = info.uncompressed_size;
    let mut buf = Vec::<u8>::with_capacity(len + SIMD_PADDING);

    match info.compression_method {
        0 => {
            if info.compressed.len() != len {
                return Err("ZIP stored entry size mismatch".to_string());
            }
            buf.extend_from_slice(info.compressed);
            let actual_crc = crc32fast::hash(&buf[..len]);
            if actual_crc != info.crc32 {
                return Err(format!(
                    "CRC32 mismatch: expected {:#010x}, got {:#010x}",
                    info.crc32, actual_crc
                ));
            }
            buf.resize(len + SIMD_PADDING, 0);
            Ok(PaddedBytes { buf, len })
        }
        8 => {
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
                        return Err(
                            "zlib-rs buffer error (truncated stream or size mismatch)".to_string()
                        );
                    }
                }
            }
            if out_pos != len {
                return Err(format!(
                    "Uncompressed size mismatch: expected {}, got {}",
                    len, out_pos
                ));
            }
            let actual_crc = crc32fast::hash(&buf[..len]);
            if actual_crc != info.crc32 {
                return Err(format!(
                    "CRC32 mismatch: expected {:#010x}, got {:#010x}",
                    info.crc32, actual_crc
                ));
            }
            Ok(PaddedBytes { buf, len })
        }
        _ => inflate_entry_fallback(zip_bytes, entry_name),
    }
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

/// Read a `.sav` file from disk and inflate both `meta` and `gamestate` with CRC32 checks.
pub fn load_save_fast(path: &Path) -> Result<(PaddedBytes, PaddedBytes), String> {
    let zip_bytes = std::fs::read(path).map_err(|e| format!("Failed to read {:?}: {e}", path))?;
    let meta = inflate_entry_zlib_rs(&zip_bytes, "meta")?;
    let gamestate = inflate_entry_zlib_rs(&zip_bytes, "gamestate")?;
    Ok((meta, gamestate))
}

#[cfg(test)]
mod tests {
    use super::*;
    use zlib_rs::{Deflate, DeflateFlush};

    /// Build a minimal valid ZIP archive in memory supporting Stored (0) and Deflate (8),
    /// optional local extra field, and optional archive comment.
    fn build_test_zip(entries: &[(&str, &[u8], u16)], comment: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut cd = Vec::new();

        for &(name, data, method) in entries {
            let local_off = out.len() as u32;
            let crc = crc32fast::hash(data);
            let compressed: Vec<u8> = match method {
                0 => data.to_vec(),
                8 => {
                    let mut def = Deflate::new(6, false, 15);
                    let mut cbuf = vec![0u8; data.len() + 128];
                    def.compress(data, &mut cbuf, DeflateFlush::Finish)
                        .expect("deflate");
                    cbuf.truncate(def.total_out() as usize);
                    cbuf
                }
                _ => panic!("unsupported test method"),
            };
            let extra = b"EX"; // exercise non-zero local extra field skipping

            // Local File Header
            out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes()); // version
            out.extend_from_slice(&0u16.to_le_bytes()); // flags
            out.extend_from_slice(&method.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes()); // mod time/date
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&(extra.len() as u16).to_le_bytes());
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(extra);
            out.extend_from_slice(&compressed);

            // Central Directory Header
            cd.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes()); // version made by
            cd.extend_from_slice(&20u16.to_le_bytes()); // version needed
            cd.extend_from_slice(&0u16.to_le_bytes()); // flags
            cd.extend_from_slice(&method.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes()); // mod time/date
            cd.extend_from_slice(&crc.to_le_bytes());
            cd.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
            cd.extend_from_slice(&(data.len() as u32).to_le_bytes());
            cd.extend_from_slice(&(name.len() as u16).to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes()); // extra len
            cd.extend_from_slice(&0u16.to_le_bytes()); // comment len
            cd.extend_from_slice(&0u16.to_le_bytes()); // disk start
            cd.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
            cd.extend_from_slice(&0u32.to_le_bytes()); // external attrs
            cd.extend_from_slice(&local_off.to_le_bytes());
            cd.extend_from_slice(name.as_bytes());
        }

        let cd_off = out.len() as u32;
        let cd_size = cd.len() as u32;
        out.extend_from_slice(&cd);

        // End of Central Directory
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // disk
        out.extend_from_slice(&0u16.to_le_bytes()); // cd disk
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_off.to_le_bytes());
        out.extend_from_slice(&(comment.len() as u16).to_le_bytes());
        out.extend_from_slice(comment);
        out
    }

    #[test]
    fn test_zip_stored_and_deflate_roundtrip_and_padding() {
        let meta = b"version=\"4.6.2\"\ndate=\"2250.01.01\"\n";
        let gamestate = "country={ 0={ name=\"UNE\" } }\n".repeat(200);
        let zip = build_test_zip(
            &[("meta", meta, 0), ("gamestate", gamestate.as_bytes(), 8)],
            b"stellaris archive comment",
        );

        let m = inflate_entry_zlib_rs(&zip, "meta").expect("stored meta");
        assert_eq!(m.as_bytes(), meta);
        assert_eq!(m.as_padded().len(), m.len() + SIMD_PADDING);
        assert!(m.as_padded()[m.len()..].iter().all(|&b| b == 0));

        let g = inflate_entry_zlib_rs(&zip, "gamestate").expect("deflate gamestate");
        assert_eq!(g.as_bytes(), gamestate.as_bytes());
        assert_eq!(g.as_padded().len(), g.len() + SIMD_PADDING);
        assert!(g.as_padded()[g.len()..].iter().all(|&b| b == 0));
    }

    #[test]
    fn test_zip_crc_mismatch_and_missing_entry() {
        let payload = b"key=value\n";
        let mut zip = build_test_zip(&[("gamestate", payload, 0)], b"");
        // Missing entry
        assert!(inflate_entry_zlib_rs(&zip, "meta").is_err());

        // Corrupt a byte inside the stored payload to trigger CRC32 failure
        let pos = zip
            .windows(payload.len())
            .position(|w| w == payload)
            .expect("payload in zip");
        zip[pos] ^= 0xFF;
        let err = inflate_entry_zlib_rs(&zip, "gamestate")
            .err()
            .expect("expected CRC error");
        assert!(err.contains("CRC32"), "unexpected error: {err}");
    }
}
