//! Access helpers on the parsed tree that reproduce what the Python import code sees.
//!
//! The Python import works on the dict built by rust_parser, where map keys that parse as
//! integers became ints. Its expressions (`.get(k, default)`, `len(x)`, `x in y`, truthiness)
//! are reproduced here so that the native import computes the same values, quirks included.

use std::collections::HashMap;

use crate::parser::Value;

pub type Map<'a> = HashMap<&'a str, Value<'a>>;

pub trait PyLike<'a> {
    fn get(&self, key: &str) -> Option<&Value<'a>>;
    fn map(&self) -> Option<&Map<'a>>;
    fn list(&self) -> Option<&Vec<Value<'a>>>;
    fn str(&self) -> Option<&'a str>;
    fn int(&self) -> Option<i64>;
    fn number(&self) -> Option<f64>;
    fn py_len(&self) -> usize;
    fn py_truthy(&self) -> bool;
    fn py_contains_str(&self, needle: &str) -> bool;
}

impl<'a> PyLike<'a> for Value<'a> {
    fn get(&self, key: &str) -> Option<&Value<'a>> {
        match self {
            Value::Map(m) => m.get(key),
            _ => None,
        }
    }
    fn map(&self) -> Option<&Map<'a>> {
        match self {
            Value::Map(m) => Some(m),
            _ => None,
        }
    }
    fn list(&self) -> Option<&Vec<Value<'a>>> {
        match self {
            Value::List(l) => Some(l),
            _ => None,
        }
    }
    fn str(&self) -> Option<&'a str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }
    fn int(&self) -> Option<i64> {
        match self {
            Value::Int(i) => Some(*i),
            _ => None,
        }
    }
    fn number(&self) -> Option<f64> {
        match self {
            Value::Int(i) => Some(*i as f64),
            Value::Float(f) => Some(*f),
            _ => None,
        }
    }
    /// Python's len(): a string's length in characters, a list's or dict's number of items.
    fn py_len(&self) -> usize {
        match self {
            Value::Str(s) => s.chars().count(),
            Value::List(l) => l.len(),
            Value::Map(m) => m.len(),
            Value::Color(_) => 4,
            _ => 0, // a TypeError in Python
        }
    }
    fn py_truthy(&self) -> bool {
        match self {
            Value::Str(s) => !s.is_empty(),
            Value::Int(i) => *i != 0,
            Value::Float(f) => *f != 0.0,
            Value::List(l) => !l.is_empty(),
            Value::Map(m) => !m.is_empty(),
            Value::Color(_) => true,
        }
    }
    /// Python's `needle in x` for a str needle: dict keys, list items, or a substring.
    fn py_contains_str(&self, needle: &str) -> bool {
        match self {
            Value::Map(m) => m.contains_key(needle) && needle.parse::<i64>().is_err(),
            Value::List(l) => l.iter().any(|v| v.str() == Some(needle)),
            Value::Str(s) => s.contains(needle),
            _ => false,
        }
    }
}

/// The entries of a map as Python saw them: (int key, value) for keys that parse as integers.
pub fn int_entries<'b, 'a>(m: &'b Map<'a>) -> Vec<(i64, &'b Value<'a>)> {
    let mut v: Vec<(i64, &Value)> = m
        .iter()
        .filter_map(|(k, v)| k.parse::<i64>().ok().map(|i| (i, v)))
        .collect();
    v.sort_by_key(|(k, _)| *k);
    v
}

/// Python's dict lookup by an int key, on a map whose keys are the int's text.
pub fn get_int<'b, 'a>(m: &'b Map<'a>, key: i64) -> Option<&'b Value<'a>> {
    // keys such as "007" also became 7 in Python, but the save writes ids without padding
    m.get(key.to_string().as_str())
}

/// `json.dumps(value, sort_keys=True)` of the dict Python saw, as timeline.dump_name does.
pub fn dump_json(v: &Value) -> String {
    let mut out = String::new();
    write_json(v, &mut out);
    out
}

fn write_json(v: &Value, out: &mut String) {
    match v {
        Value::Str(s) => write_json_str(s, out),
        Value::Int(i) => out.push_str(&i.to_string()),
        Value::Float(f) => out.push_str(&py_float_repr(*f)),
        Value::List(l) => {
            out.push('[');
            for (i, item) in l.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_json(item, out);
            }
            out.push(']');
        }
        Value::Color((space, a, b, c)) => {
            out.push('[');
            write_json_str(space, out);
            for x in [a, b, c] {
                out.push_str(", ");
                out.push_str(&py_float_repr(*x));
            }
            out.push(']');
        }
        Value::Map(m) => {
            // keys that parse as ints were ints in Python; sort_keys sorts them numerically
            // (a mix of int and str keys would raise TypeError there)
            let mut keys: Vec<(Option<i64>, &str)> =
                m.keys().map(|k| (k.parse::<i64>().ok(), *k)).collect();
            keys.sort_by(|a, b| match (a.0, b.0) {
                (Some(x), Some(y)) => x.cmp(&y),
                _ => a.1.cmp(b.1),
            });
            out.push('{');
            for (i, (as_int, k)) in keys.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                match as_int {
                    Some(n) => write_json_str(&n.to_string(), out),
                    None => write_json_str(k, out),
                }
                out.push_str(": ");
                write_json(&m[k], out);
            }
            out.push('}');
        }
    }
}

fn write_json_str(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 || (c as u32) > 0x7e => {
                // ensure_ascii=True: UTF-16 escapes
                let mut buf = [0u16; 2];
                for unit in c.encode_utf16(&mut buf) {
                    out.push_str(&format!("\\u{:04x}", unit));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Python's float repr for the common cases (shortest round trip, always with a fraction).
fn py_float_repr(f: f64) -> String {
    if f.is_finite() && f == f.trunc() && f.abs() < 1e16 {
        format!("{:.1}", f)
    } else {
        format!("{}", f)
    }
}
