use regex::Regex;
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::Value;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock, RwLock};

#[derive(Debug, Clone)]
pub struct SituationDef {
    pub title: Option<String>,
    pub stages: Vec<String>,
    pub show_in_outliner: bool,
    pub negative: bool,
}

pub struct Localizer {
    name_mapping: FxHashMap<String, String>,
    adjective_templates: Vec<(String, String)>, // sorted longest suffix first
    governments_ruler_title: FxHashMap<String, String>,
    situations: FxHashMap<String, SituationDef>,
    render_cache: RwLock<FxHashMap<String, Arc<str>>>,
    prettify_cache: RwLock<FxHashMap<String, Arc<str>>>,
}

fn loc_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"^\s*(\S+?):\d*\s*"(.*)"\s*(?:#.*)?$"#).unwrap())
}

fn var_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\$([A-Za-z0-9_]+(?:\.[A-Za-z0-9_]+)*)\$").unwrap())
}

fn bracket_num_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\[[0-9]*\]|\$[0-9]*\$|%[0-9]*%|<[0-9]*>").unwrap())
}

fn icon_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"£(\w+)(?:\|[^£]*)?£").unwrap())
}

fn color_code_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"§.").unwrap())
}

fn scripted_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\[([A-Za-z_][\w.]*)\]").unwrap())
}

fn concept_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\['(\w+)'(?:,\s*([^\]]*))?\]").unwrap())
}

fn key_like_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Za-z0-9_.]+$").unwrap())
}

impl Localizer {
    pub fn empty() -> Self {
        let mut name_mapping = FxHashMap::default();
        name_mapping.insert("global_event_country".into(), "Global event country".into());
        name_mapping.insert("%ADJECTIVE%".into(), "%adjective% $1$".into());
        name_mapping.insert("%LEADER_1%".into(), "$1$ $2$".into());
        name_mapping.insert("%LEADER_2%".into(), "$1$ $2$".into());
        Self {
            name_mapping,
            adjective_templates: Vec::new(),
            governments_ruler_title: FxHashMap::default(),
            situations: FxHashMap::default(),
            render_cache: RwLock::new(FxHashMap::default()),
            prettify_cache: RwLock::new(FxHashMap::default()),
        }
    }

    pub fn load(loc_files: &[PathBuf], game_data_dirs: &[PathBuf]) -> Self {
        let mut name_mapping = FxHashMap::default();
        name_mapping.insert("global_event_country".into(), "Global event country".into());
        let mut adj_map: FxHashMap<String, String> = FxHashMap::default();

        let re = loc_re();
        for p in loc_files {
            let Ok(file) = std::fs::File::open(p) else {
                continue;
            };
            let reader = BufReader::new(file);
            for line in reader.lines().map_while(Result::ok) {
                let trimmed = line.trim_start();
                if trimmed.is_empty() || trimmed.starts_with('#') {
                    continue;
                }
                if let Some(caps) = re.captures(trimmed) {
                    let key = &caps[1];
                    let value = &caps[2];
                    if let Some(rest) = key.strip_prefix("adj_NN") {
                        let suffix = rest.trim_start_matches('*').to_string();
                        let val = value.split('|').next().unwrap_or(value).to_string();
                        adj_map.insert(suffix, val);
                    } else {
                        name_mapping.insert(key.to_string(), value.to_string());
                    }
                }
            }
        }

        if !name_mapping.contains_key("%ADJECTIVE%") {
            let adj_format = name_mapping
                .get("adj_format")
                .cloned()
                .unwrap_or_else(|| "adj $1$".into());
            name_mapping.insert("%ADJECTIVE%".into(), adj_format.replace("adj", "%adjective%"));
        }
        name_mapping
            .entry("%LEADER_1%".into())
            .or_insert_with(|| "$1$ $2$".into());
        name_mapping
            .entry("%LEADER_2%".into())
            .or_insert_with(|| "$1$ $2$".into());

        let mut adjective_templates: Vec<(String, String)> = adj_map.into_iter().collect();
        adjective_templates.sort_by(|a, b| b.0.len().cmp(&a.0.len()));

        let governments_ruler_title = load_common_top_level_field(game_data_dirs, "governments", "ruler_title");
        let situations = load_situations(game_data_dirs);

        Self {
            name_mapping,
            adjective_templates,
            governments_ruler_title,
            situations,
            render_cache: RwLock::new(FxHashMap::default()),
            prettify_cache: RwLock::new(FxHashMap::default()),
        }
    }

    pub fn loaded_keys_count(&self) -> usize {
        self.name_mapping.len()
    }

    pub fn render_name(&self, json_str: &str) -> String {
        if let Some(cached) = self.render_cache.read().unwrap().get(json_str) {
            return cached.to_string();
        }
        let rendered = self.render_name_uncached(json_str);
        if json_str.len() <= 512 {
            let mut w = self.render_cache.write().unwrap();
            if w.len() < 32_768 {
                w.insert(json_str.to_string(), Arc::from(rendered.as_str()));
            }
        }
        rendered
    }

    fn render_name_uncached(&self, json_str: &str) -> String {
        if !json_str.trim_start().starts_with('{') {
            return json_str.to_string();
        }
        let Ok(mut val) = serde_json::from_str::<Value>(json_str) else {
            return json_str.to_string();
        };
        let mut tags = FxHashSet::default();
        self.render_value(&mut val, &mut tags)
    }

    pub fn render_name_or_prettify(&self, name_json: &str) -> String {
        if let Some(cached) = self.prettify_cache.read().unwrap().get(name_json) {
            return cached.to_string();
        }
        let rendered = self.render_name_or_prettify_uncached(name_json);
        if name_json.len() <= 512 {
            let mut w = self.prettify_cache.write().unwrap();
            if w.len() < 16_384 {
                w.insert(name_json.to_string(), Arc::from(rendered.as_str()));
            }
        }
        rendered
    }

    fn render_name_or_prettify_uncached(&self, name_json: &str) -> String {
        let parsed = serde_json::from_str::<Value>(name_json);
        let Ok(val) = parsed else {
            // Bare non-JSON string
            if name_json.contains('_') && key_like_re().is_match(name_json) && !self.name_mapping.contains_key(name_json) {
                return convert_id_to_name(&name_json.replace('.', "_"), "NAME");
            }
            return self.lookup_key(name_json);
        };
        if let Some(bare) = val.as_str() {
            if bare.contains('_') && key_like_re().is_match(bare) && !self.name_mapping.contains_key(bare) {
                return convert_id_to_name(&bare.replace('.', "_"), "NAME");
            }
            let mut obj = serde_json::json!({ "key": bare });
            let mut tags = FxHashSet::default();
            return self.render_value(&mut obj, &mut tags);
        }
        if let Some(obj) = val.as_object() {
            let is_literal = obj.get("literal").and_then(|v| v.as_str()) == Some("yes");
            let has_value = obj.contains_key("value");
            let has_vars = obj
                .get("variables")
                .and_then(|v| v.as_array())
                .map(|a| !a.is_empty())
                .unwrap_or(false);
            if let Some(key) = obj.get("key").and_then(|v| v.as_str()) {
                if !is_literal
                    && !has_value
                    && !has_vars
                    && !self.name_mapping.contains_key(key)
                    && key.contains('_')
                    && key_like_re().is_match(key)
                {
                    return convert_id_to_name(&key.replace('.', "_"), "NAME");
                }
            }
        }
        self.render_name(name_json)
    }

    pub fn lookup_key(&self, key: &str) -> String {
        if key.starts_with('{') {
            return self.render_name(key);
        }
        let mut obj = serde_json::json!({ "key": key });
        let mut tags = FxHashSet::default();
        self.render_value(&mut obj, &mut tags)
    }

    pub fn lookup_key_if_known(&self, key: &str) -> Option<String> {
        if !self.name_mapping.contains_key(key) {
            return None;
        }
        let res = self.lookup_key(key);
        if res.is_empty() { None } else { Some(res) }
    }

    pub fn loc_template(&self, key: &str) -> Option<&str> {
        self.name_mapping.get(key).map(String::as_str)
    }

    pub fn lookup_id_name(&self, object_id: &str, remove_prefix: &str, loc_prefix: &str) -> String {
        let k1 = format!("{}{}", loc_prefix, object_id);
        if self.name_mapping.contains_key(&k1) {
            let v = self.lookup_key(&k1);
            if !v.is_empty() {
                return v;
            }
        }
        let k2 = format!("{}{}_name", loc_prefix, object_id);
        if self.name_mapping.contains_key(&k2) {
            let v = self.lookup_key(&k2);
            if !v.is_empty() {
                return v;
            }
        }
        convert_id_to_name(object_id, remove_prefix)
    }

    pub fn lookup_anomaly_category(&self, category: &str) -> String {
        for key in [category.to_string(), format!("{}_CAT", category)] {
            if self.name_mapping.contains_key(&key) {
                let v = self.lookup_key(&key);
                if !v.is_empty() {
                    return v;
                }
            }
        }
        convert_id_to_name(category, "category")
    }

    pub fn lookup_faction_type(&self, faction_type: &str) -> String {
        let key = format!("pft_{}", faction_type);
        let chosen = if !self.name_mapping.contains_key(&key) {
            if let Some((base, ethic)) = key.rsplit_once('_') {
                if self.name_mapping.contains_key(base)
                    && self.name_mapping.contains_key(&format!("ethic_{}", ethic))
                {
                    base.to_string()
                } else {
                    key
                }
            } else {
                key
            }
        } else {
            key
        };
        if self.name_mapping.contains_key(&chosen) {
            self.lookup_key(&chosen)
        } else {
            convert_id_to_name(faction_type, "")
        }
    }

    pub fn situation_type(&self, key: &str) -> Option<&SituationDef> {
        self.situations.get(key)
    }

    pub fn situation_name(&self, key: &str) -> String {
        let title = self.situations.get(key).and_then(|s| s.title.as_deref());
        let type_key = format!("{}_type", key);
        for candidate in [title, Some(key), Some(type_key.as_str())].into_iter().flatten() {
            if let Some(tpl) = self.loc_template(candidate) {
                if !tpl.contains('[') {
                    return self.lookup_key(candidate);
                }
            }
        }
        convert_id_to_name(key, "situation")
    }

    pub fn situation_stage_name(&self, key: &str, stage: usize) -> Option<String> {
        let def = self.situations.get(key)?;
        let stage_key = def.stages.get(stage)?;
        if stage_key == "high_level"
            || (stage_key.starts_with("stage_")
                && stage_key["stage_".len()..]
                    .strip_suffix("_alt")
                    .unwrap_or(&stage_key["stage_".len()..])
                    .chars()
                    .all(|c| c.is_ascii_digit()))
        {
            return None;
        }
        self.lookup_key_if_known(stage_key)
    }

    pub fn ruler_title(&self, gov_type: &str) -> Option<String> {
        self.governments_ruler_title
            .get(gov_type)
            .map(|t| self.lookup_key(t))
    }

    fn render_value(&self, val: &mut Value, tags: &mut FxHashSet<String>) -> String {
        let Some(obj) = val.as_object_mut() else {
            return match val {
                Value::String(s) => s.clone(),
                Value::Null => "Unknown name".into(),
                other => other.to_string(),
            };
        };

        let key = obj
            .get("key")
            .and_then(|v| v.as_str())
            .unwrap_or("Unknown name")
            .to_string();

        if obj.get("literal").and_then(|v| v.as_str()) == Some("yes") {
            return key;
        }

        let mut tpl = self
            .name_mapping
            .get(&key)
            .cloned()
            .unwrap_or_else(|| key.clone());

        // Special %ADJ% / %SEQ% preprocessing
        if tpl == "%ADJ%" {
            tpl = "$1$".into();
            if let Some(vars) = obj.get_mut("variables").and_then(|v| v.as_array_mut()) {
                if let Some(first) = vars.first_mut().and_then(|v| v.as_object_mut()) {
                    if let Some(inner_val) = first.get_mut("value").and_then(|v| v.as_object_mut()) {
                        if let Some(inner_key) = inner_val.get("key").and_then(|v| v.as_str()) {
                            let mut expanded = self
                                .name_mapping
                                .get(inner_key)
                                .cloned()
                                .unwrap_or_else(|| inner_key.to_string());
                            expanded.push_str(" $1$");
                            inner_val.insert("key".into(), Value::String(expanded));
                        }
                    }
                }
            }
        } else if tpl == "%SEQ%" {
            tpl = "$fmt$".into();
        }

        let (selected, added_tags) = process_tags_and_variants(&tpl, tags);
        for t in added_tags {
            tags.insert(t);
        }
        tpl = selected;

        if let Some(mut inner) = obj.remove("value") {
            return self.render_value(&mut inner, tags);
        }

        let mut subs = Vec::new();
        if let Some(vars) = obj.get_mut("variables").and_then(|v| v.as_array_mut()) {
            for var in vars.iter_mut() {
                let Some(vobj) = var.as_object_mut() else {
                    continue;
                };
                let Some(vk) = vobj.get("key").and_then(|v| v.as_str()).map(String::from) else {
                    continue;
                };
                if let Some(mut vv) = vobj.remove("value") {
                    let rendered = self.render_value(&mut vv, tags);
                    subs.push((vk, rendered));
                }
            }
        }

        let known_keys: FxHashSet<&str> = subs.iter().map(|(k, _)| k.as_str()).collect();
        tpl = self.resolve_scripted_loc(&tpl, &known_keys);
        tpl = self.substitute_variables(tpl, &subs);
        tpl = self.handle_unresolved_variables(tpl);
        strip_markup(&tpl)
    }

    fn resolve_scripted_loc(&self, template: &str, known: &FxHashSet<&str>) -> String {
        if !template.contains('[') {
            return template.to_string();
        }
        let step1 = concept_re().replace_all(template, |caps: &regex::Captures| {
            if let Some(m2) = caps.get(2) {
                m2.as_str().to_string()
            } else {
                self.lookup_key(&caps[1])
            }
        });
        let step2 = scripted_re().replace_all(&step1, |caps: &regex::Captures| {
            let expr = &caps[1];
            if known.contains(expr) {
                caps[0].to_string()
            } else {
                String::new()
            }
        });
        if step2.as_ref() != template {
            collapse_spaces(&step2).trim_matches(|c| c == ' ' || c == '-').to_string()
        } else {
            template.to_string()
        }
    }

    fn substitute_variables(&self, mut tpl: String, subs: &[(String, String)]) -> String {
        if tpl == "%ACRONYM%" {
            for (k, v) in subs {
                if k == "base" && !v.is_empty() {
                    let mut acr: String = v
                        .split_whitespace()
                        .filter_map(|w| w.chars().next().map(|c| c.to_ascii_uppercase()))
                        .collect();
                    if let Some(last) = v.chars().last() {
                        acr.push(last.to_ascii_uppercase());
                    }
                    tpl = acr;
                }
            }
        }
        for (sk, sv_raw) in subs {
            let mut sv = sv_raw.clone();
            if sk == "num" {
                if let Ok(n) = sv_raw.trim().parse::<i64>() {
                    tpl = tpl.replace("$ORD$", &fmt_ord(n));
                    tpl = tpl.replace("$R$", &fmt_roman(n));
                }
            }
            if sk == "adjective" {
                sv = self.fmt_adjective(&sv_raw);
            }
            for (l, r) in [('<', '>'), ('[', ']'), ('$', '$'), ('%', '%')] {
                let pat = format!("{}{}{}", l, sk, r);
                if let Some(pos) = tpl.find(&pat) {
                    tpl.replace_range(pos..pos + pat.len(), &sv);
                }
            }
        }
        tpl
    }

    fn handle_unresolved_variables(&self, mut tpl: String) -> String {
        tpl = bracket_num_re().replace_all(&tpl, "").to_string();
        let trimmed = tpl.trim();
        if trimmed.starts_with('$') && trimmed.ends_with('$') && trimmed.len() > 2 {
            let inner = &trimmed[1..trimmed.len() - 1];
            if inner.contains('.') && inner.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.') {
                return self.lookup_key(inner);
            }
        }
        tpl = tpl
            .split(',')
            .map(str::trim)
            .collect::<Vec<_>>()
            .join(", ");
        tpl = tpl
            .split('.')
            .map(str::trim)
            .collect::<Vec<_>>()
            .join(". ");

        // Resolve remaining $key$ references (up to 2 passes)
        for _ in 0..2 {
            if !tpl.contains('$') {
                break;
            }
            let replaced = var_re().replace_all(&tpl, |caps: &regex::Captures| {
                let key = &caps[1];
                if key == "ORD" || key == "R" {
                    return caps[0].to_string();
                }
                self.lookup_key(key)
            });
            if replaced.as_ref() == tpl.as_str() {
                break;
            }
            tpl = replaced.into_owned();
        }
        tpl.trim().to_string()
    }

    fn fmt_adjective(&self, noun: &str) -> String {
        for (suffix, template) in &self.adjective_templates {
            if let Some(stem) = noun.strip_suffix(suffix.as_str()) {
                return template.replace('*', stem);
            }
        }
        noun.to_string()
    }
}

fn process_tags_and_variants(tpl: &str, tags: &FxHashSet<String>) -> (String, Vec<String>) {
    let variants: Vec<&str> = tpl.split("|||").collect();
    let len = variants.len();
    for (idx, raw) in variants.iter().rev().enumerate() {
        let is_first = idx == len - 1;
        let (body, added) = if let Some(pos) = raw.find("&!") {
            let a = raw[pos + 2..]
                .split(',')
                .filter(|s| !s.is_empty())
                .map(String::from)
                .collect();
            (&raw[..pos], a)
        } else {
            (*raw, Vec::new())
        };
        let (required, text): (Vec<&str>, &str) = if !is_first {
            if let Some(colon) = body.find(':') {
                (body[..colon].split(',').collect(), &body[colon + 1..])
            } else {
                (Vec::new(), body)
            }
        } else {
            (Vec::new(), body)
        };
        if required.iter().all(|r| tags.contains(*r)) {
            return (text.to_string(), added);
        }
    }
    (tpl.to_string(), Vec::new())
}

fn fmt_ord(num: i64) -> String {
    match (num % 100, num % 10) {
        (11..=13, _) => format!("{}th", num),
        (_, 1) => format!("{}st", num),
        (_, 2) => format!("{}nd", num),
        (_, 3) => format!("{}rd", num),
        _ => format!("{}th", num),
    }
}

fn fmt_roman(mut num: i64) -> String {
    if num <= 0 {
        return num.to_string();
    }
    const ONES: [&str; 10] = ["", "I", "II", "III", "IV", "V", "VI", "VII", "VIII", "IX"];
    const TENS: [&str; 10] = ["", "X", "XX", "XXX", "XL", "L", "LX", "LXX", "LXXX", "XC"];
    const HUNDREDS: [&str; 10] = ["", "C", "CC", "CCC", "CD", "D", "DC", "DCC", "DCCC", "CM"];
    let thousands = (num / 1000) as usize;
    num %= 1000;
    let hundreds = (num / 100) as usize;
    num %= 100;
    let tens = (num / 10) as usize;
    let ones = (num % 10) as usize;
    format!(
        "{}{}{}{}",
        "M".repeat(thousands.min(10)),
        HUNDREDS[hundreds],
        TENS[tens],
        ONES[ones]
    )
}

fn collapse_spaces(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_space = false;
    for ch in s.chars() {
        if ch == ' ' {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    out
}

pub fn strip_markup(text: &str) -> String {
    if !text.contains('§') && !text.contains('£') {
        return text.to_string();
    }
    let no_color = color_code_re().replace_all(text, "");
    icon_re()
        .replace_all(&no_color, |caps: &regex::Captures| {
            convert_id_to_name(&caps[1], "sr")
        })
        .to_string()
}

pub fn convert_id_to_name(object_id: &str, remove_prefix: &str) -> String {
    if object_id.is_empty() {
        return String::new();
    }
    let mut s = object_id;
    if !remove_prefix.is_empty() {
        let p = format!("{}_", remove_prefix);
        if let Some(rest) = s.strip_prefix(&p) {
            s = rest;
        } else if let Some(rest) = s.strip_prefix(remove_prefix) {
            s = rest.trim_start_matches('_');
        }
    }
    s.split('_')
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            match c.next() {
                None => String::new(),
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn load_common_top_level_field(
    game_data_dirs: &[PathBuf],
    subdir: &str,
    field: &str,
) -> FxHashMap<String, String> {
    let mut out = FxHashMap::default();
    let block_re = Regex::new(r"^([A-Za-z0-9_]+)\s*=\s*\{").unwrap();
    let field_re = Regex::new(r#"^([A-Za-z0-9_]+)\s*=\s*"?([A-Za-z0-9_.]+)"?"#).unwrap();

    for dir in game_data_dirs {
        let sub = dir.join("common").join(subdir);
        let Ok(entries) = std::fs::read_dir(&sub) else {
            continue;
        };
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("txt"))
            .collect();
        files.sort();
        for f in files {
            let Ok(text) = std::fs::read_to_string(&f) else {
                continue;
            };
            let mut block: Option<String> = None;
            let mut depth: i32 = 0;
            for raw in text.lines() {
                let line = raw.split('#').next().unwrap_or("");
                if depth == 0 {
                    block = block_re.captures(line).map(|c| c[1].to_string());
                } else if depth == 1 {
                    if let Some(ref b) = block {
                        if let Some(c) = field_re.captures(line.trim()) {
                            if &c[1] == field {
                                out.entry(b.clone()).or_insert_with(|| c[2].to_string());
                            }
                        }
                    }
                }
                let opens = line.bytes().filter(|&b| b == b'{').count() as i32;
                let closes = line.bytes().filter(|&b| b == b'}').count() as i32;
                depth = (depth + opens - closes).max(0);
            }
        }
    }
    out
}

fn load_situations(game_data_dirs: &[PathBuf]) -> FxHashMap<String, SituationDef> {
    let mut out = FxHashMap::default();
    let tok_re = Regex::new(r##"#[^\n]*|"[^"\n]*"|[{}]|[=<>]+|[^\s{}=<>"#]+"##).unwrap();
    for dir in game_data_dirs {
        let sub = dir.join("common").join("situations");
        let Ok(entries) = std::fs::read_dir(&sub) else {
            continue;
        };
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("txt"))
            .collect();
        files.sort();
        for f in files {
            let Ok(text) = std::fs::read_to_string(&f) else {
                continue;
            };
            let parsed = parse_script_simple(&text, &tok_re);
            for (key, block) in parsed {
                let ScriptVal::Block(items) = block else {
                    continue;
                };
                let mut title = None;
                let mut stages = Vec::new();
                let mut show_in_outliner = true;
                let mut category = None;
                let mut complete_category = None;
                for (fk, fv) in items {
                    match (fk.as_str(), fv) {
                        ("title", ScriptVal::Str(s)) => title = Some(s),
                        ("show_in_outliner", ScriptVal::Str(s)) => show_in_outliner = s != "no",
                        ("category", ScriptVal::Str(s)) => category = Some(s),
                        ("complete_category", ScriptVal::Str(s)) => complete_category = Some(s),
                        ("stages", ScriptVal::Block(s_items)) => {
                            stages = s_items.into_iter().map(|(sk, _)| sk).collect();
                        }
                        _ => {}
                    }
                }
                let negative = complete_category.as_deref().or(category.as_deref()) == Some("negative");
                out.insert(
                    key,
                    SituationDef {
                        title,
                        stages,
                        show_in_outliner,
                        negative,
                    },
                );
            }
        }
    }
    out
}

enum ScriptVal {
    Str(String),
    Block(Vec<(String, ScriptVal)>),
}

fn parse_script_simple(text: &str, tok_re: &Regex) -> Vec<(String, ScriptVal)> {
    let mut stack: Vec<Vec<(String, ScriptVal)>> = vec![Vec::new()];
    let mut keys: Vec<String> = Vec::new();
    let mut pending_key: Option<String> = None;
    for m in tok_re.find_iter(text) {
        let tok = m.as_str();
        let first = tok.as_bytes()[0];
        if first == b'#' || first == b'=' || first == b'<' || first == b'>' {
            continue;
        }
        if tok == "{" {
            keys.push(pending_key.take().unwrap_or_default());
            stack.push(Vec::new());
        } else if tok == "}" {
            if stack.len() > 1 {
                let block = stack.pop().unwrap();
                let k = keys.pop().unwrap_or_default();
                stack.last_mut().unwrap().push((k, ScriptVal::Block(block)));
            }
            pending_key = None;
        } else if pending_key.is_none() {
            pending_key = Some(tok.trim_matches('"').to_string());
        } else {
            let k = pending_key.take().unwrap();
            stack
                .last_mut()
                .unwrap()
                .push((k, ScriptVal::Str(tok.trim_matches('"').to_string())));
        }
    }
    let _ = Path::new("");
    stack.pop().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_templates_and_variants() {
        let mut loc = Localizer::empty();
        loc.name_mapping.insert("NAME_UNE".into(), "United Nations of Earth".into());
        loc.name_mapping.insert("adj_format".into(), "$1$ Empire".into());
        loc.name_mapping.insert("NAME_Sol".into(), "Sol".into());
        loc.name_mapping.insert("LEADER_FULL".into(), "$1$ $2$".into());

        assert_eq!(loc.render_name(r#"{"key":"NAME_UNE"}"#), "United Nations of Earth");
        assert_eq!(loc.render_name(r#"{"key":"Custom","literal":"yes"}"#), "Custom");
        assert_eq!(
            loc.render_name(r#"{"key":"LEADER_FULL","variables":[{"key":"1","value":{"key":"Jane"}},{"key":"2","value":{"key":"Doe"}}]}"#),
            "Jane Doe"
        );
        assert_eq!(strip_markup("§G£energy£ +2§!"), "Energy +2");
        assert_eq!(fmt_ord(1), "1st");
        assert_eq!(fmt_ord(11), "11th");
        assert_eq!(fmt_ord(23), "23rd");
        assert_eq!(fmt_roman(14), "XIV");
        assert_eq!(loc.render_name_or_prettify(r#"{"key":"NAME_star_forge_1"}"#), "Star Forge 1");
        assert_eq!(convert_id_to_name("pc_continental", "pc"), "Continental");
        assert_eq!(convert_id_to_name("sc_g", "sc"), "G");
    }
}
