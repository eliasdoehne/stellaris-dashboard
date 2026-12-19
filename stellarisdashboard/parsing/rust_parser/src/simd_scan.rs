//! Portable SIMD structural byte scanners for Clausewitz save text.
//!
//! Uses runtime-dispatched AVX2 (32 bytes/iter) on x86_64, SSE2 (16 bytes/iter) fallback on
//! x86_64, NEON (16 bytes/iter) on aarch64, and lookup-table scalar fallback on other targets.
//!
//! Every SIMD function requires the input slice `padded` to contain at least 32 bytes of zeroed
//! padding past `len` (guaranteed by `zip_io::PaddedBytes`), eliminating per-iteration tail checks.

/// Lookup table for valid ASCII unquoted string characters matching `parser.rs::_is_valid_unquoted_str_char`.
/// `true` iff `b < 128` and `b` is NOT whitespace (`\t \n \x0b \x0c \r ' '`) and NOT in `"={}<>[]#$|`.
pub const ASCII_UNQUOTED_OK: [bool; 256] = {
    let mut t = [true; 256];
    t[b' ' as usize] = false;
    t[b'\t' as usize] = false;
    t[b'\n' as usize] = false;
    t[b'\r' as usize] = false;
    t[0x0b] = false;
    t[0x0c] = false;
    t[b'"' as usize] = false;
    t[b'=' as usize] = false;
    t[b'{' as usize] = false;
    t[b'}' as usize] = false;
    t[b'<' as usize] = false;
    t[b'>' as usize] = false;
    t[b'[' as usize] = false;
    t[b']' as usize] = false;
    t[b'#' as usize] = false;
    t[b'$' as usize] = false;
    t[b'|' as usize] = false;
    t
};

/// Fast scalar check for ASCII whitespace (`' '`, `'\t'`, `'\n'`, `'\r'`) matching `nom::multispace0`.
#[inline(always)]
pub fn is_ascii_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r')
}

/// Skip ASCII whitespace (`' '`, `'\t'`, `'\n'`, `'\r'`) starting at `pos` up to `len`.
/// `padded.len()` must be `>= len + 32`.
#[inline(always)]
pub fn skip_ws(padded: &[u8], mut pos: usize, len: usize) -> usize {
    // Fast path: 0 or 1 whitespace bytes is very common (e.g. single space or `\n\t`)
    if pos >= len || !is_ascii_ws(padded[pos]) {
        return pos;
    }
    pos += 1;
    if pos >= len || !is_ascii_ws(padded[pos]) {
        return pos;
    }
    pos += 1;
    // Fast scalar check for 2-4 indentation tabs (very common!)
    if pos < len && is_ascii_ws(padded[pos]) {
        pos += 1;
        if pos < len && is_ascii_ws(padded[pos]) {
            pos += 1;
            if pos < len && is_ascii_ws(padded[pos]) {
                return skip_ws_long(padded, pos, len);
            }
        }
    }
    pos
}

#[inline]
fn skip_ws_long(padded: &[u8], pos: usize, len: usize) -> usize {
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 checked at runtime; `padded` has >= 32 bytes padding past `len`.
            return unsafe { skip_ws_avx2(padded, pos, len) };
        }
        // SAFETY: SSE2 is guaranteed on all x86_64 CPUs; `padded` has >= 32 bytes padding past `len`.
        return unsafe { skip_ws_sse2(padded, pos, len) };
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        skip_ws_scalar(padded, pos, len)
    }
}

#[allow(dead_code)]
#[inline]
fn skip_ws_scalar(padded: &[u8], mut pos: usize, len: usize) -> usize {
    while pos < len && is_ascii_ws(padded[pos]) {
        pos += 1;
    }
    pos
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn skip_ws_avx2(padded: &[u8], mut pos: usize, len: usize) -> usize {
    use core::arch::x86_64::*;
    let ptr = padded.as_ptr();
    let v_sp = _mm256_set1_epi8(b' ' as i8);
    let v_tab = _mm256_set1_epi8(b'\t' as i8);
    let v_nl = _mm256_set1_epi8(b'\n' as i8);
    let v_cr = _mm256_set1_epi8(b'\r' as i8);

    while pos < len {
        let chunk = _mm256_loadu_si256(ptr.add(pos) as *const __m256i);
        let ws = _mm256_or_si256(
            _mm256_or_si256(_mm256_cmpeq_epi8(chunk, v_sp), _mm256_cmpeq_epi8(chunk, v_tab)),
            _mm256_or_si256(_mm256_cmpeq_epi8(chunk, v_nl), _mm256_cmpeq_epi8(chunk, v_cr)),
        );
        let non_ws_mask = !(_mm256_movemask_epi8(ws) as u32);
        if non_ws_mask != 0 {
            let adv = non_ws_mask.trailing_zeros() as usize;
            return (pos + adv).min(len);
        }
        pos += 32;
    }
    len
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse2")]
unsafe fn skip_ws_sse2(padded: &[u8], mut pos: usize, len: usize) -> usize {
    use core::arch::x86_64::*;
    let ptr = padded.as_ptr();
    let v_sp = _mm_set1_epi8(b' ' as i8);
    let v_tab = _mm_set1_epi8(b'\t' as i8);
    let v_nl = _mm_set1_epi8(b'\n' as i8);
    let v_cr = _mm_set1_epi8(b'\r' as i8);

    while pos < len {
        let chunk = _mm_loadu_si128(ptr.add(pos) as *const __m128i);
        let ws = _mm_or_si128(
            _mm_or_si128(_mm_cmpeq_epi8(chunk, v_sp), _mm_cmpeq_epi8(chunk, v_tab)),
            _mm_or_si128(_mm_cmpeq_epi8(chunk, v_nl), _mm_cmpeq_epi8(chunk, v_cr)),
        );
        let non_ws_mask = (!(_mm_movemask_epi8(ws) as u32)) & 0xFFFF;
        if non_ws_mask != 0 {
            let adv = non_ws_mask.trailing_zeros() as usize;
            return (pos + adv).min(len);
        }
        pos += 16;
    }
    len
}

/// Scan an unquoted token starting at `pos` up to `len`, returning the exclusive end byte offset.
/// Matches `parser.rs::_is_valid_unquoted_str_char` exactly (including any Unicode whitespace).
#[inline(always)]
pub fn scan_unquoted_end(padded: &[u8], pos: usize, len: usize) -> usize {
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 checked at runtime; `padded` has >= 32 bytes padding past `len`.
            return unsafe { scan_unquoted_avx2(padded, pos, len) };
        }
    }
    scan_unquoted_scalar(padded, pos, len)
}

#[inline]
pub fn scan_unquoted_scalar(padded: &[u8], mut pos: usize, len: usize) -> usize {
    while pos < len {
        let b = padded[pos];
        if b < 0x80 {
            if !ASCII_UNQUOTED_OK[b as usize] {
                return pos;
            }
            pos += 1;
        } else {
            // Rare non-ASCII UTF-8 char: check `char::is_whitespace`
            // Decode at most 4 bytes (one UTF-8 codepoint) to avoid O(n^2) scanning on non-ASCII tokens.
            let w = &padded[pos..(pos + 4).min(len)];
            if let Some(c) = w
                .utf8_chunks()
                .next()
                .and_then(|ch| ch.valid().chars().next())
            {
                if c.is_whitespace() {
                    return pos;
                }
                pos += c.len_utf8();
                continue;
            }
            pos += 1;
        }
    }
    len
}

/// AVX2 nibble-LUT scanner: classifies 32 bytes in parallel with ZERO false positives for all 128
/// ASCII bytes, and falls back to scalar UTF-8 check only on non-ASCII bytes (`>= 0x80`).
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
pub unsafe fn scan_unquoted_avx2(padded: &[u8], mut pos: usize, len: usize) -> usize {
    use core::arch::x86_64::*;

    // Forbidden ASCII characters by high nibble:
    // hi=0 (0x01): 0x09..=0x0D
    // hi=2 (0x02): 0x20, 0x22, 0x23, 0x24
    // hi=3 (0x04): 0x3C, 0x3D, 0x3E
    // hi=5 (0x08): 0x5B, 0x5D
    // hi=7 (0x10): 0x7B, 0x7C, 0x7D
    let lo_lut = _mm256_setr_epi8(
        0x02, 0x00, 0x02, 0x02, 0x02, 0x00, 0x00, 0x00, 0x00, 0x01, 0x01, 0x19, 0x15, 0x1D, 0x04,
        0x00, // repeated for upper 128-bit lane
        0x02, 0x00, 0x02, 0x02, 0x02, 0x00, 0x00, 0x00, 0x00, 0x01, 0x01, 0x19, 0x15, 0x1D, 0x04,
        0x00,
    );
    let hi_lut = _mm256_setr_epi8(
        0x01, 0x00, 0x02, 0x04, 0x00, 0x08, 0x00, 0x10, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, // repeated for upper 128-bit lane
        0x01, 0x00, 0x02, 0x04, 0x00, 0x08, 0x00, 0x10, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00,
    );
    let nibble_mask = _mm256_set1_epi8(0x0F);
    let zero = _mm256_setzero_si256();
    let ptr = padded.as_ptr();

    while pos < len {
        let chunk = _mm256_loadu_si256(ptr.add(pos) as *const __m256i);
        let non_ascii = _mm256_movemask_epi8(chunk) as u32;
        let lo = _mm256_and_si256(chunk, nibble_mask);
        let hi = _mm256_and_si256(_mm256_srli_epi16(chunk, 4), nibble_mask);
        let hit = _mm256_and_si256(
            _mm256_shuffle_epi8(lo_lut, lo),
            _mm256_shuffle_epi8(hi_lut, hi),
        );
        let delim = !(_mm256_movemask_epi8(_mm256_cmpeq_epi8(hit, zero)) as u32);
        let stop = delim | non_ascii;
        if stop != 0 {
            let adv = stop.trailing_zeros() as usize;
            let stop_pos = (pos + adv).min(len);
            if stop_pos < len && padded[stop_pos] >= 0x80 {
                // Rare non-ASCII byte: let scalar UTF-8 check decide whether it's Unicode whitespace
                return scan_unquoted_scalar(padded, stop_pos, len);
            }
            return stop_pos;
        }
        pos += 32;
    }
    len
}

/// Scan a quoted string body starting right AFTER the opening `"` at `pos`, returning the byte
/// index of the closing `"` (or `None` if unterminated).
/// Handles `\"` and `\\` escapes matching `parser.rs::parse_str`.
#[inline(always)]
pub fn scan_quoted_end(padded: &[u8], pos: usize, len: usize) -> Option<usize> {
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 checked at runtime; `padded` has >= 32 bytes padding past `len`.
            return unsafe { scan_quoted_avx2(padded, pos, len) };
        }
        // SAFETY: SSE2 guaranteed on x86_64.
        return unsafe { scan_quoted_sse2(padded, pos, len) };
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        scan_quoted_scalar(padded, pos, len)
    }
}

#[allow(dead_code)]
#[inline]
pub fn scan_quoted_scalar(padded: &[u8], mut pos: usize, len: usize) -> Option<usize> {
    while pos < len {
        let b = padded[pos];
        if b == b'"' {
            return Some(pos);
        }
        if b == b'\\' {
            pos += 2;
            continue;
        }
        pos += 1;
    }
    None
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
pub unsafe fn scan_quoted_avx2(padded: &[u8], mut pos: usize, len: usize) -> Option<usize> {
    use core::arch::x86_64::*;
    let ptr = padded.as_ptr();
    let v_quote = _mm256_set1_epi8(b'"' as i8);
    let v_bs = _mm256_set1_epi8(b'\\' as i8);

    while pos < len {
        let chunk = _mm256_loadu_si256(ptr.add(pos) as *const __m256i);
        let hits = _mm256_or_si256(
            _mm256_cmpeq_epi8(chunk, v_quote),
            _mm256_cmpeq_epi8(chunk, v_bs),
        );
        let mask = _mm256_movemask_epi8(hits) as u32;
        if mask != 0 {
            let hit_pos = pos + mask.trailing_zeros() as usize;
            if hit_pos >= len {
                return None;
            }
            if *ptr.add(hit_pos) == b'"' {
                return Some(hit_pos);
            }
            // Escape sequence (`\"` or `\\`)
            pos = hit_pos + 2;
            continue;
        }
        pos += 32;
    }
    None
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse2")]
unsafe fn scan_quoted_sse2(padded: &[u8], mut pos: usize, len: usize) -> Option<usize> {
    use core::arch::x86_64::*;
    let ptr = padded.as_ptr();
    let v_quote = _mm_set1_epi8(b'"' as i8);
    let v_bs = _mm_set1_epi8(b'\\' as i8);

    while pos < len {
        let chunk = _mm_loadu_si128(ptr.add(pos) as *const __m128i);
        let hits = _mm_or_si128(_mm_cmpeq_epi8(chunk, v_quote), _mm_cmpeq_epi8(chunk, v_bs));
        let mask = (_mm_movemask_epi8(hits) as u32) & 0xFFFF;
        if mask != 0 {
            let hit_pos = pos + mask.trailing_zeros() as usize;
            if hit_pos >= len {
                return None;
            }
            if *ptr.add(hit_pos) == b'"' {
                return Some(hit_pos);
            }
            pos = hit_pos + 2;
            continue;
        }
        pos += 16;
    }
    None
}

/// Skip a balanced `{ ... }` block starting right AFTER the opening `{` at `pos`.
/// Returns the byte index immediately AFTER the matching closing `}`, or `None` if unbalanced.
/// Ignores braces inside quoted strings (`"..."` with `\"` / `\\` escapes).
#[inline]
pub fn skip_balanced_braces(padded: &[u8], pos: usize, len: usize) -> Option<usize> {
    #[cfg(target_arch = "x86_64")]
    {
        if is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 checked at runtime; `padded` has >= 32 bytes padding past `len`.
            return unsafe { skip_balanced_braces_avx2(padded, pos, len) };
        }
    }
    skip_balanced_braces_scalar(padded, pos, len)
}

#[inline]
pub fn skip_balanced_braces_scalar(padded: &[u8], mut pos: usize, len: usize) -> Option<usize> {
    let mut depth: u32 = 1;
    let mut in_str = false;
    while pos < len {
        let b = padded[pos];
        if in_str {
            if b == b'\\' {
                pos += 2;
                continue;
            } else if b == b'"' {
                in_str = false;
            }
        } else {
            match b {
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(pos + 1);
                    }
                }
                b'"' => in_str = true,
                _ => {}
            }
        }
        pos += 1;
    }
    None
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
pub unsafe fn skip_balanced_braces_avx2(padded: &[u8], mut pos: usize, len: usize) -> Option<usize> {
    use core::arch::x86_64::*;
    let ptr = padded.as_ptr();
    let v_lb = _mm256_set1_epi8(b'{' as i8);
    let v_rb = _mm256_set1_epi8(b'}' as i8);
    let v_qt = _mm256_set1_epi8(b'"' as i8);
    let v_bs = _mm256_set1_epi8(b'\\' as i8);

    let mut depth: u32 = 1;
    let mut in_str = false;

    while pos < len {
        let chunk = _mm256_loadu_si256(ptr.add(pos) as *const __m256i);
        let m_struct = _mm256_or_si256(
            _mm256_or_si256(_mm256_cmpeq_epi8(chunk, v_lb), _mm256_cmpeq_epi8(chunk, v_rb)),
            _mm256_or_si256(_mm256_cmpeq_epi8(chunk, v_qt), _mm256_cmpeq_epi8(chunk, v_bs)),
        );
        let mut mask = _mm256_movemask_epi8(m_struct) as u32;
        if mask == 0 {
            pos += 32;
            continue;
        }
        // Mask out bits past `len` on the final chunk
        let rem = len - pos;
        if rem < 32 {
            mask &= (1u32 << rem) - 1;
        }
        let mut step = 32usize;
        while mask != 0 {
            let bit = mask.trailing_zeros() as usize;
            let p = pos + bit;
            let b = *ptr.add(p);
            if in_str {
                if b == b'\\' {
                    // Skip next character (which might also have a bit set in `mask`)
                    let next_bit = bit + 1;
                    if next_bit < 32 {
                        mask &= !(1u32 << next_bit);
                        mask &= mask - 1;
                        continue;
                    } else {
                        // Escaped char is the first byte of the next 32-byte chunk
                        step = 33;
                        break;
                    }
                } else if b == b'"' {
                    in_str = false;
                }
            } else {
                match b {
                    b'{' => depth += 1,
                    b'}' => {
                        depth -= 1;
                        if depth == 0 {
                            return Some(p + 1);
                        }
                    }
                    b'"' => in_str = true,
                    _ => {}
                }
            }
            mask &= mask - 1;
        }
        pos += step;
    }
    None
}
