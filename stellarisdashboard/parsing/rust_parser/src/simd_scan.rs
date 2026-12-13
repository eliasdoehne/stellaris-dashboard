//! Character classification tables and portable scalar scanners used as fallback
//! (non-AVX2 targets and rare non-ASCII UTF-8 boundaries).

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
#[cfg_attr(target_arch = "x86_64", allow(dead_code))]
#[inline(always)]
pub fn skip_ws(padded: &[u8], mut pos: usize, len: usize) -> usize {
    while pos < len && is_ascii_ws(padded[pos]) {
        pos += 1;
    }
    pos
}

/// Scalar unquoted-token scanner matching `parser.rs::_is_valid_unquoted_str_char` (including
/// Unicode whitespace checks on rare non-ASCII bytes).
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
            // Decode at most 4 bytes (one UTF-8 codepoint) to avoid O(n^2) scanning of the
            // remainder of the buffer on inputs with many non-ASCII unquoted tokens.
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

/// Scalar quoted-string scanner handling `\"` and `\\` escapes.
#[cfg_attr(target_arch = "x86_64", allow(dead_code))]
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
