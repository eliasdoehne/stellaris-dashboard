//! Number parsing for unquoted save tokens.

/// Fast ASCII integer parser matching `i64::from_str` (supports leading `+`/`-` and leading zeros).
#[inline]
pub fn parse_i64_ascii(bytes: &[u8]) -> Option<i64> {
    if bytes.is_empty() {
        return None;
    }
    let (neg, digits) = match bytes[0] {
        b'-' => (true, &bytes[1..]),
        b'+' => (false, &bytes[1..]),
        _ => (false, bytes),
    };
    if digits.is_empty() {
        return None;
    }
    // Fast path for up to 18 digits (cannot overflow i64)
    if digits.len() <= 18 {
        let mut acc: i64 = 0;
        for &b in digits {
            let d = b.wrapping_sub(b'0');
            if d > 9 {
                return None;
            }
            acc = acc * 10 + d as i64;
        }
        return Some(if neg { -acc } else { acc });
    }
    // Handle leading zeros or 19-digit boundary safely
    let mut acc: i64 = 0;
    if neg {
        for &b in digits {
            let d = b.wrapping_sub(b'0');
            if d > 9 {
                return None;
            }
            acc = acc.checked_mul(10)?.checked_sub(d as i64)?;
        }
    } else {
        for &b in digits {
            let d = b.wrapping_sub(b'0');
            if d > 9 {
                return None;
            }
            acc = acc.checked_mul(10)?.checked_add(d as i64)?;
        }
    }
    Some(acc)
}

/// Fast `f64` parser for unquoted numeric tokens using `fast-float2` (Eisel-Lemire, IEEE-754 exact).
/// Rejects dates and signed `inf`/`nan`.
#[inline]
pub fn parse_f64_ascii(bytes: &[u8]) -> Option<f64> {
    if bytes.is_empty() {
        return None;
    }
    // Reject dates like "2200.01.01" quickly before float parsing
    if is_date_bytes(bytes) {
        return None;
    }
    if matches!(bytes[0], b'-' | b'+')
        && (bytes.len() < 2 || !matches!(bytes[1], b'0'..=b'9' | b'.'))
    {
        return None;
    }
    fast_float2::parse::<f64, _>(bytes).ok()
}

/// Whether the whole token is a date: `digits* '.' digits* '.' digits*`.
#[inline]
pub fn is_date_bytes(bytes: &[u8]) -> bool {
    let mut dots = 0u32;
    for &b in bytes {
        if b == b'.' {
            dots += 1;
            if dots > 2 {
                return false;
            }
        } else if !b.is_ascii_digit() {
            return false;
        }
    }
    dots == 2
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_i64_and_f64_edge_cases() {
        assert_eq!(parse_i64_ascii(b""), None);
        assert_eq!(parse_i64_ascii(b"-"), None);
        assert_eq!(parse_i64_ascii(b"+"), None);
        assert_eq!(parse_i64_ascii(b"00000000000000000000042"), Some(42));
        assert_eq!(parse_i64_ascii(b"9223372036854775808"), None); // i64::MAX + 1
        assert_eq!(parse_i64_ascii(b"-9223372036854775809"), None); // i64::MIN - 1
        assert_eq!(parse_f64_ascii(b"2200.01.01"), None); // dates rejected
        assert_eq!(parse_f64_ascii(b"-0.125"), Some(-0.125));
        assert_eq!(parse_f64_ascii(b"-inf"), None);
        assert_eq!(parse_f64_ascii(b"+NaN"), None);
        // words that start like a number (from bug reports)
        assert_eq!(parse_f64_ascii(b"influence"), None);
        assert_eq!(parse_f64_ascii(b"nano_shipyard"), None);
    }
}
