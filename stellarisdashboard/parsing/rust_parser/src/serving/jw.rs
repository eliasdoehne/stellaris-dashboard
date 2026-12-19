//! Minimal append-only JSON writer helpers matching `graph_data.py` formatting rules.

/// Write an `i64` as a JSON integer.
#[inline]
pub fn int(out: &mut String, v: i64) {
    let mut b = itoa::Buffer::new();
    out.push_str(b.format(v));
}

/// Format a plot value for compact JSON:
/// - `NaN` / `±inf` -> `null`
/// - `|v| >= 1.0` -> scales by `100.0`, then `round_ties_even()` / `100.0` (matches Python within
///   <= 0.01 at binary decimal midpoints such as `2.675`)
/// - `|v| < 1.0` -> scales by `10_000.0`, then `round_ties_even()` / `10_000.0`
/// - whole-valued floats (e.g. `20.0`) emitted as integers (`20`)
/// - `-0.0` normalized to `0`
#[inline]
pub fn plot_num(out: &mut String, v: f64) {
    if !v.is_finite() {
        out.push_str("null");
        return;
    }
    let factor = if v >= 1.0 || v <= -1.0 { 100.0 } else { 10_000.0 };
    let r = (v * factor).round_ties_even() / factor;
    if r == 0.0 {
        out.push('0');
    } else if r.fract() == 0.0 && r.abs() < 9_007_199_254_740_992.0 {
        int(out, r as i64);
    } else {
        let mut b = ryu::Buffer::new();
        out.push_str(b.format_finite(r));
    }
}

/// Write a properly escaped JSON string (with surrounding double quotes).
pub fn string(out: &mut String, s: &str) {
    out.push('"');
    let mut last = 0;
    for (i, c) in s.char_indices() {
        let esc = match c {
            '"' => "\\\"",
            '\\' => "\\\\",
            '\n' => "\\n",
            '\r' => "\\r",
            '\t' => "\\t",
            '\u{08}' => "\\b",
            '\u{0c}' => "\\f",
            c if (c as u32) < 0x20 => {
                out.push_str(&s[last..i]);
                let code = c as u32;
                let hex = b"0123456789abcdef";
                out.push_str("\\u00");
                out.push(hex[((code >> 4) & 0xf) as usize] as char);
                out.push(hex[(code & 0xf) as usize] as char);
                last = i + c.len_utf8();
                continue;
            }
            _ => continue,
        };
        out.push_str(&s[last..i]);
        out.push_str(esc);
        last = i + c.len_utf8();
    }
    out.push_str(&s[last..]);
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt_plot(v: f64) -> String {
        let mut s = String::new();
        plot_num(&mut s, v);
        s
    }

    fn fmt_str(v: &str) -> String {
        let mut s = String::new();
        string(&mut s, v);
        s
    }

    #[test]
    fn plot_num_matches_python_rules() {
        assert_eq!(fmt_plot(f64::NAN), "null");
        assert_eq!(fmt_plot(f64::INFINITY), "null");
        assert_eq!(fmt_plot(f64::NEG_INFINITY), "null");
        assert_eq!(fmt_plot(-0.0), "0");
        assert_eq!(fmt_plot(0.0), "0");
        assert_eq!(fmt_plot(20.0), "20");
        assert_eq!(fmt_plot(-20.0), "-20");
        assert_eq!(fmt_plot(1.236), "1.24");
        assert_eq!(fmt_plot(-1.236), "-1.24");
        assert_eq!(fmt_plot(0.12346), "0.1235");
        assert_eq!(fmt_plot(-0.001), "-0.001");
        assert_eq!(fmt_plot(0.00001), "0");
        assert_eq!(fmt_plot(1.225), "1.23");
        assert_eq!(fmt_plot(2.50), "2.5");
        assert_eq!(fmt_plot(1000000.0), "1000000");
        assert_eq!(fmt_plot(1e16), "1e16");
    }

    #[test]
    fn json_string_escapes_control_quotes_and_utf8() {
        assert_eq!(fmt_str("plain"), "\"plain\"");
        assert_eq!(fmt_str("a\"b\\c\nd\re\tf"), "\"a\\\"b\\\\c\\nd\\re\\tf\"");
        assert_eq!(fmt_str("\u{0001}\u{0008}\u{000c}\u{001f}"), "\"\\u0001\\b\\f\\u001f\"");
        assert_eq!(fmt_str("Zürich 星系"), "\"Zürich 星系\"");
    }
}
