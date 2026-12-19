//! Exact `nom`-parity lazy scalar classification and fast number decoding.
//!
//! In the zero-copy tape, unquoted scalar values are stored simply as `(offset, len)` byte spans
//! and classified/parsed lazily when accessed. This avoids parsing millions of floats and integers
//! that the consumer never reads.

/// Decoded scalar value matching `parser.rs` (`nom`) semantics.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Scalar<'a> {
    Int(i64),
    Float(f64),
    Str(&'a str),
}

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
/// Matches `nom::number::complete::double` acceptance (rejects dates and signed `inf`/`nan`).
#[inline]
pub fn parse_f64_ascii(bytes: &[u8]) -> Option<f64> {
    if bytes.is_empty() {
        return None;
    }
    // Reject dates like "2200.01.01" quickly before float parsing
    if is_date_bytes(bytes) {
        return None;
    }
    // nom 7.1.3 `double` only accepts *unsigned* inf/nan; signed tokens must start with digit or `.`.
    if matches!(bytes[0], b'-' | b'+')
        && (bytes.len() < 2 || !matches!(bytes[1], b'0'..=b'9' | b'.'))
    {
        return None;
    }
    // Note: nom::double accepts `[+-]?([0-9]+(\.[0-9]*)?|\.[0-9]+)([eE][+-]?[0-9]+)?`
    // and unsigned case-insensitive `inf` / `nan`.
    fast_float2::parse::<f64, _>(bytes).ok()
}

/// Returns true iff `bytes` matches `nom`'s `parse_date_str`:
/// `digits* '.' digits* '.' digits*` covering the entire token.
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

/// Classify an unquoted token `&str` with 100% parity to `parser.rs::parse_value`.
///
/// Order in `parser.rs`:
/// 1. `parse_date_str` -> `Str`
/// 2. `parse_int` (`number_token` + `i64::from_str`) -> `Int`
/// 3. `parse_float` (`number_token` + `f64::from_str`) -> `Float`
/// 4. `parse_unquoted_str` -> `Str`
#[inline]
pub fn classify_unquoted(s: &str) -> Scalar<'_> {
    let bytes = s.as_bytes();
    if bytes.is_empty() {
        return Scalar::Str(s);
    }

    let b0 = bytes[0];
    // Fast rejection: ~70% of unquoted tokens start with a letter or underscore (e.g. "yes", "no",
    // "default", "corvette"). Only `inf`, `infinity`, `nan` (case-insensitive) can be floats.
    if !matches!(b0, b'0'..=b'9' | b'-' | b'+' | b'.') {
        if bytes.len() == 3
            && (bytes.eq_ignore_ascii_case(b"inf") || bytes.eq_ignore_ascii_case(b"nan"))
        {
            if let Ok(f) = fast_float2::parse::<f64, _>(bytes) {
                return Scalar::Float(f);
            }
        }
        return Scalar::Str(s);
    }

    // Single pass to classify digits / dots / exponent / non-numeric characters.
    let start = if b0 == b'-' || b0 == b'+' { 1 } else { 0 };
    if start == bytes.len() {
        return Scalar::Str(s);
    }

    // Once a sign is seen, anything other than a digit or `.` stays a string:
    // nom 7.1.3 `double` only accepts *unsigned* 3-letter `inf`/`nan`, not `-inf`/`+nan`.
    let rest = &bytes[start..];
    if !matches!(rest[0], b'0'..=b'9' | b'.') {
        return Scalar::Str(s);
    }

    let mut dots = 0u32;
    let mut has_exp = false;
    let mut all_digits_or_dot = true;
    for &b in rest {
        if b.is_ascii_digit() {
            continue;
        } else if b == b'.' {
            dots += 1;
        } else if b == b'e' || b == b'E' {
            has_exp = true;
            all_digits_or_dot = false;
            break;
        } else {
            all_digits_or_dot = false;
            break;
        }
    }

    if all_digits_or_dot {
        if dots == 0 {
            // Pure integer: try i64 first, fall back to f64 on overflow (matching nom)
            if let Some(i) = parse_i64_ascii(bytes) {
                return Scalar::Int(i);
            }
            if let Ok(f) = fast_float2::parse::<f64, _>(bytes) {
                return Scalar::Float(f);
            }
            return Scalar::Str(s);
        }
        if dots == 2 && start == 0 {
            // Date like "2200.01.01" -> Str
            return Scalar::Str(s);
        }
        if dots == 1 {
            // Must have at least one digit (reject lone "." or "-.")
            if rest.len() > 1 {
                if let Ok(f) = fast_float2::parse::<f64, _>(bytes) {
                    return Scalar::Float(f);
                }
            }
            return Scalar::Str(s);
        }
        return Scalar::Str(s);
    }

    if has_exp && dots <= 1 {
        // Scientific notation like `1.5e-3` or `1e5`. Validate exact nom::double acceptance.
        if let Ok(f) = fast_float2::parse::<f64, _>(bytes) {
            return Scalar::Float(f);
        }
    }

    Scalar::Str(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_classify_parity() {
        assert_eq!(classify_unquoted("0"), Scalar::Int(0));
        assert_eq!(classify_unquoted("007"), Scalar::Int(7));
        assert_eq!(classify_unquoted("+42"), Scalar::Int(42));
        assert_eq!(classify_unquoted("-42"), Scalar::Int(-42));
        assert_eq!(classify_unquoted("3991148998"), Scalar::Int(3991148998));
        assert_eq!(classify_unquoted("9223372036854775807"), Scalar::Int(i64::MAX));
        assert_eq!(classify_unquoted("-9223372036854775808"), Scalar::Int(i64::MIN));
        assert_eq!(classify_unquoted("1.0"), Scalar::Float(1.0));
        assert_eq!(classify_unquoted("-73.25"), Scalar::Float(-73.25));
        assert_eq!(classify_unquoted(".5"), Scalar::Float(0.5));
        assert_eq!(classify_unquoted("1."), Scalar::Float(1.0));
        assert_eq!(classify_unquoted("1e-5"), Scalar::Float(1e-5));
        assert_eq!(classify_unquoted("2.5E+3"), Scalar::Float(2500.0));
        assert_eq!(classify_unquoted("2200.01.01"), Scalar::Str("2200.01.01"));
        assert_eq!(classify_unquoted("1.1.1"), Scalar::Str("1.1.1"));
        assert_eq!(classify_unquoted(".."), Scalar::Str(".."));
        assert_eq!(classify_unquoted("1.2.3.4"), Scalar::Str("1.2.3.4"));
        assert_eq!(classify_unquoted("yes"), Scalar::Str("yes"));
        assert_eq!(classify_unquoted("influence"), Scalar::Str("influence"));
        assert_eq!(classify_unquoted("infinity"), Scalar::Str("infinity"));
        assert_eq!(classify_unquoted("-infinity"), Scalar::Str("-infinity"));
        assert_eq!(classify_unquoted("infinity_machine"), Scalar::Str("infinity_machine"));
        assert_eq!(classify_unquoted("nano_shipyard"), Scalar::Str("nano_shipyard"));
        assert_eq!(classify_unquoted("."), Scalar::Str("."));
        assert_eq!(classify_unquoted("-"), Scalar::Str("-"));
        assert_eq!(classify_unquoted("1e"), Scalar::Str("1e"));
        assert_eq!(
            classify_unquoted("99999999999999999999"),
            Scalar::Float(99999999999999999999.0)
        );
        // nom 7.1.3 `double` accepts *unsigned* 3-letter inf/nan (case-insensitive) as floats,
        // while signed `-inf`, `+inf`, `-nan`, `+NaN` fall back to unquoted strings.
        assert_eq!(classify_unquoted("inf"), Scalar::Float(f64::INFINITY));
        assert_eq!(classify_unquoted("INF"), Scalar::Float(f64::INFINITY));
        assert_eq!(classify_unquoted("-inf"), Scalar::Str("-inf"));
        assert_eq!(classify_unquoted("+inf"), Scalar::Str("+inf"));
        assert_eq!(classify_unquoted("-INF"), Scalar::Str("-INF"));
        match classify_unquoted("nan") {
            Scalar::Float(f) => assert!(f.is_nan()),
            other => panic!("expected Float(NaN), got {other:?}"),
        }
        match classify_unquoted("NaN") {
            Scalar::Float(f) => assert!(f.is_nan()),
            other => panic!("expected Float(NaN), got {other:?}"),
        }
        assert_eq!(classify_unquoted("-nan"), Scalar::Str("-nan"));
        assert_eq!(classify_unquoted("+NaN"), Scalar::Str("+NaN"));
    }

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
    }
}
