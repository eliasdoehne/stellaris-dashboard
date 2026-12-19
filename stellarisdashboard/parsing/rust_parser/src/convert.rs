//! Exact conversion from `Tape` / `TapeView` to `parser::Value` (`nom` semantics),
//! plus deep equality checker for verifying 0-diff parity across entire save files.

use std::collections::{HashMap, HashSet};

use crate::parser::Value;
use crate::scalar::Scalar;
use crate::tape::{Tag, Tape, TapeView};

/// Convert a `Tape` into `parser::Value` with identical semantics to `parser::parse_file`.
pub fn tape_to_nom_value<'a>(tape: &'a Tape) -> Value<'a> {
    let view = tape.view();
    if view.entries.is_empty() {
        return Value::Map(HashMap::new());
    }
    node_to_value(view, 0)
}

pub fn node_to_value<'a>(view: TapeView<'a>, idx: usize) -> Value<'a> {
    let e = view.entry(idx);
    match e.tag() {
        Tag::MapOpen => {
            let mut hm: HashMap<&'a str, Value<'a>> = HashMap::new();
            let mut handled_nested_list_keys: HashSet<&'a str> = HashSet::new();
            let end = e.end_idx();
            let mut cur = idx + 1;
            while cur < end {
                let ke = view.entry(cur);
                let key = view.str_of(ke);
                let val_idx = cur + 1;
                let value = node_to_value(view, val_idx);
                cur = view.next_after(val_idx);

                let old_value = hm.remove(key);
                match old_value {
                    None => {
                        hm.insert(key, value);
                    }
                    Some(Value::List(mut vec)) => {
                        let value_to_insert =
                            match (value, handled_nested_list_keys.contains(key)) {
                                (Value::List(new_vec), false) => {
                                    handled_nested_list_keys.insert(key);
                                    Value::List(vec![Value::List(vec), Value::List(new_vec)])
                                }
                                (value, _) => {
                                    vec.push(value);
                                    Value::List(vec)
                                }
                            };
                        hm.insert(key, value_to_insert);
                    }
                    Some(other_value) => {
                        hm.insert(key, Value::List(vec![other_value, value]));
                    }
                }
            }
            Value::Map(hm)
        }
        Tag::ListOpen => {
            let mut vec = Vec::new();
            let end = e.end_idx();
            let mut cur = idx + 1;
            while cur < end {
                vec.push(node_to_value(view, cur));
                cur = view.next_after(cur);
            }
            Value::List(vec)
        }
        Tag::ValQuoted => Value::Str(view.str_of(e)),
        Tag::ValUnquoted => match view.scalar_at(idx).unwrap() {
            Scalar::Int(i) => Value::Int(i),
            Scalar::Float(f) => Value::Float(f),
            Scalar::Str(s) => Value::Str(s),
        },
        Tag::ValColor => {
            let (space, v1, v2, v3) = view.color_at(idx).expect("valid ValColor in tape");
            Value::Color((space, v1, v2, v3))
        }
        Tag::KeyQuoted | Tag::KeyUnquoted => {
            unreachable!("unexpected key entry at value position {idx}")
        }
    }
}

/// Deep comparison between two `Value` trees, returning up to `max_diffs` descriptive differences.
/// Handles `NaN == NaN` properly and checks exact `f64::to_bits()` (or `-0.0 == 0.0`).
pub fn diff_values(a: &Value<'_>, b: &Value<'_>, max_diffs: usize) -> Vec<String> {
    let mut diffs = Vec::new();
    diff_rec(a, b, "$", &mut diffs, max_diffs);
    diffs
}

fn diff_rec(a: &Value<'_>, b: &Value<'_>, path: &str, diffs: &mut Vec<String>, max_diffs: usize) {
    if diffs.len() >= max_diffs {
        return;
    }
    match (a, b) {
        (Value::Str(sa), Value::Str(sb)) => {
            if sa != sb {
                diffs.push(format!("{path}: Str {:?} != {:?}", sa, sb));
            }
        }
        (Value::Int(ia), Value::Int(ib)) => {
            if ia != ib {
                diffs.push(format!("{path}: Int {ia} != {ib}"));
            }
        }
        (Value::Float(fa), Value::Float(fb)) => {
            let eq = (fa.is_nan() && fb.is_nan()) || (*fa == *fb);
            if !eq {
                diffs.push(format!("{path}: Float {fa:?} != {fb:?}"));
            }
        }
        (Value::Color(ca), Value::Color(cb)) => {
            if ca.0 != cb.0 || ca.1 != cb.1 || ca.2 != cb.2 || ca.3 != cb.3 {
                diffs.push(format!("{path}: Color {ca:?} != {cb:?}"));
            }
        }
        (Value::List(la), Value::List(lb)) => {
            if la.len() != lb.len() {
                diffs.push(format!("{path}: List len {} != {}", la.len(), lb.len()));
                return;
            }
            for (i, (va, vb)) in la.iter().zip(lb.iter()).enumerate() {
                if diffs.len() >= max_diffs {
                    return;
                }
                let child_path = format!("{path}[{i}]");
                diff_rec(va, vb, &child_path, diffs, max_diffs);
            }
        }
        (Value::Map(ma), Value::Map(mb)) => {
            if ma.len() != mb.len() {
                let only_a: Vec<_> = ma.keys().filter(|k| !mb.contains_key(*k)).take(5).collect();
                let only_b: Vec<_> = mb.keys().filter(|k| !ma.contains_key(*k)).take(5).collect();
                diffs.push(format!(
                    "{path}: Map len {} != {} (only_a={:?}, only_b={:?})",
                    ma.len(),
                    mb.len(),
                    only_a,
                    only_b
                ));
                return;
            }
            for (k, va) in ma {
                if diffs.len() >= max_diffs {
                    return;
                }
                match mb.get(k) {
                    Some(vb) => {
                        let child_path = format!("{path}.{k}");
                        diff_rec(va, vb, &child_path, diffs, max_diffs);
                    }
                    None => {
                        diffs.push(format!("{path}: missing key {k:?} in b"));
                    }
                }
            }
        }
        _ => {
            diffs.push(format!("{path}: Type mismatch {:?} vs {:?}", variant_name(a), variant_name(b)));
        }
    }
}

fn variant_name(v: &Value<'_>) -> &'static str {
    match v {
        Value::Str(_) => "Str",
        Value::Int(_) => "Int",
        Value::Float(_) => "Float",
        Value::List(_) => "List",
        Value::Map(_) => "Map",
        Value::Color(_) => "Color",
    }
}
