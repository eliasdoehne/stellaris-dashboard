//! Reads the entries of `.sav` files, which are zip archives.

use std::io::{Cursor, Read};

/// Zeroed bytes after the end of every buffer, so that SIMD loads near the end stay in bounds.
pub const SIMD_PADDING: usize = 64;

/// Bytes followed by `SIMD_PADDING` zeroed bytes.
pub struct PaddedBytes {
    buf: Vec<u8>,
    len: usize,
}

impl PaddedBytes {
    pub fn from_slice(data: &[u8]) -> Self {
        let mut buf = Vec::with_capacity(data.len() + SIMD_PADDING);
        buf.extend_from_slice(data);
        Self::from_vec(buf)
    }

    pub fn from_vec(mut buf: Vec<u8>) -> Self {
        let len = buf.len();
        buf.resize(len + SIMD_PADDING, 0);
        Self { buf, len }
    }

    /// The data without the padding.
    #[inline]
    pub fn as_bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }

    /// The data with the padding.
    #[inline]
    pub fn as_padded(&self) -> &[u8] {
        &self.buf
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.len
    }
}

/// Decompress an entry of a save file and verify its checksum.
pub(crate) fn read_zip_entry(zip_bytes: &[u8], name: &str) -> Result<PaddedBytes, String> {
    let read = || -> zip::result::ZipResult<Vec<u8>> {
        let mut archive = zip::ZipArchive::new(Cursor::new(zip_bytes))?;
        let mut entry = archive.by_name(name)?;
        // the size is only a hint: a broken header must not make us allocate more than a save needs
        let size = (entry.size() as usize).min(1 << 30);
        let mut buf = Vec::with_capacity(size + SIMD_PADDING);
        entry.read_to_end(&mut buf)?;
        Ok(buf)
    };
    read()
        .map(PaddedBytes::from_vec)
        .map_err(|e| format!("cannot read \"{name}\" from the save file: {e}"))
}
