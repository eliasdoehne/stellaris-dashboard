//! Simplified port of game_info.NameRenderer (spike): key lookup, literals, nested "value",
//! variable substitution (<k> [k] $k$ %k%, first occurrence), %ADJECTIVE% via the mapping,
//! removal of unresolved numeric placeholders and the ", " / ". " normalisation.
//! Not ported: tag variants (|||), scripted loc ([...]), $ORD$/$R$, adjective suffix templates,
//! second-pass lookups of leftover $vars$. The Python spike (spike_py.py) implements exactly the same subset.
use rustc_hash::FxHashMap;
use serde_json::Value;

pub const DEFAULT_NAME: &str = "Unknown name";

pub struct Renderer {
    pub mapping: FxHashMap<String, String>,
    cache: FxHashMap<String, String>,
}

impl Renderer {
    pub fn new(mapping: FxHashMap<String, String>) -> Self {
        Renderer { mapping, cache: FxHashMap::default() }
    }

    pub fn from_json_file(path: &str) -> Self {
        let mut mapping: FxHashMap<String, String> = match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
            Err(_) => FxHashMap::default(),
        };
        mapping.entry("%ADJECTIVE%".into()).or_insert_with(|| "%adjective% $1$".into());
        mapping.entry("%LEADER_1%".into()).or_insert_with(|| "$1$ $2$".into());
        mapping.entry("%LEADER_2%".into()).or_insert_with(|| "$1$ $2$".into());
        Renderer::new(mapping)
    }

    pub fn clear_cache(&mut self) {
        self.cache.clear();
    }

    /// Render a stored name (JSON template); non-JSON strings are returned as they are. Cached.
    pub fn render(&mut self, name_json: &str) -> String {
        if let Some(s) = self.cache.get(name_json) {
            return s.clone();
        }
        let out = match serde_json::from_str::<Value>(name_json) {
            Ok(v @ Value::Object(_)) => self.render_value(&v),
            Ok(Value::String(s)) => s,
            _ => name_json.to_string(),
        };
        self.cache.insert(name_json.to_string(), out.clone());
        out
    }

    pub fn lookup(&self, key: &str) -> String {
        let t = self.mapping.get(key).map(|s| s.as_str()).unwrap_or(key);
        finish(t.to_string())
    }

    fn render_value(&self, v: &Value) -> String {
        let obj = match v.as_object() {
            Some(o) => o,
            None => return v.to_string(),
        };
        let key = obj.get("key").and_then(|k| k.as_str()).unwrap_or(DEFAULT_NAME);
        if obj.get("literal").and_then(|l| l.as_str()) == Some("yes") {
            return key.to_string();
        }
        if let Some(inner) = obj.get("value") {
            return self.render_value(inner);
        }
        let mut template = self.mapping.get(key).map(|s| s.as_str()).unwrap_or(key).to_string();
        if let Some(Value::Array(vars)) = obj.get("variables") {
            for var in vars {
                let (Some(k), Some(val)) = (var.get("key").and_then(|k| k.as_str()), var.get("value")) else {
                    continue;
                };
                let rendered = self.render_value(val);
                for (l, r) in [("<", ">"), ("[", "]"), ("$", "$"), ("%", "%")] {
                    let pat = format!("{l}{k}{r}");
                    if let Some(pos) = template.find(&pat) {
                        template.replace_range(pos..pos + pat.len(), &rendered);
                    }
                }
            }
        }
        finish(template)
    }
}

/// Drop unresolved numeric placeholders like $1$ <2> [3] %4%, then normalise ", " and ". ".
fn finish(t: String) -> String {
    let b = t.as_bytes();
    let mut out = String::with_capacity(t.len());
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let close = match c {
            b'$' => Some(b'$'),
            b'%' => Some(b'%'),
            b'<' => Some(b'>'),
            b'[' => Some(b']'),
            _ => None,
        };
        if let Some(close) = close {
            let mut j = i + 1;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            if j < b.len() && b[j] == close {
                i = j + 1;
                continue;
            }
        }
        // push the whole UTF-8 char
        let ch_len = utf8_len(c);
        out.push_str(&t[i..i + ch_len]);
        i += ch_len;
    }
    let out = if out.contains(',') { out.split(',').map(|s| s.trim()).collect::<Vec<_>>().join(", ") } else { out };
    let out = if out.contains('.') { out.split('.').map(|s| s.trim()).collect::<Vec<_>>().join(". ") } else { out };
    out.trim().to_string()
}

fn utf8_len(first: u8) -> usize {
    if first < 0x80 {
        1
    } else if first >> 5 == 0b110 {
        2
    } else if first >> 4 == 0b1110 {
        3
    } else {
        4
    }
}
