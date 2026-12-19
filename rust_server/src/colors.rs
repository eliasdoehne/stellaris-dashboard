use crate::config::AppConfig;
use rusqlite::Connection;
use rustc_hash::{FxHashMap, FxHashSet};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

pub const COLOR_PHYSICS: [u8; 3] = [30, 102, 168];
pub const COLOR_SOCIETY: [u8; 3] = [58, 150, 89];
pub const COLOR_ENGINEERING: [u8; 3] = [191, 150, 30];

#[derive(Debug, Default)]
pub struct CountryColors {
    by_country_in_game: FxHashMap<i64, [u8; 3]>,
}

impl CountryColors {
    pub fn load(conn: &Connection, game_data_dirs: &[PathBuf]) -> Self {
        let map_colors = load_map_colors(game_data_dirs);
        let mut used_hsv: FxHashSet<(i32, i32, i32)> = FxHashSet::default();
        let mut by_country_in_game = FxHashMap::default();

        if let Ok(mut stmt) = conn.prepare(
            "SELECT country_id_in_game, primary_color, secondary_color FROM country ORDER BY country_id_in_game ASC",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, Option<i64>>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            }) {
                for row in rows.flatten() {
                    let (Some(cid), pcol, scol) = row else {
                        continue;
                    };
                    let chosen = match (pcol.as_deref(), scol.as_deref()) {
                        (Some(p), Some(s)) if !is_grayscale(p, &map_colors) => {
                            pick_rgb(p, &map_colors, &mut used_hsv, true)
                                .or_else(|| pick_rgb(s, &map_colors, &mut used_hsv, true))
                                .or_else(|| pick_rgb(p, &map_colors, &mut used_hsv, false))
                        }
                        (Some(p), Some(s)) => {
                            pick_rgb(s, &map_colors, &mut used_hsv, true)
                                .or_else(|| pick_rgb(p, &map_colors, &mut used_hsv, true))
                                .or_else(|| pick_rgb(p, &map_colors, &mut used_hsv, false))
                        }
                        (Some(p), None) => pick_rgb(p, &map_colors, &mut used_hsv, true)
                            .or_else(|| pick_rgb(p, &map_colors, &mut used_hsv, false)),
                        (None, Some(s)) => pick_rgb(s, &map_colors, &mut used_hsv, true)
                            .or_else(|| pick_rgb(s, &map_colors, &mut used_hsv, false)),
                        (None, None) => None,
                    };
                    if let Some(rgb) = chosen {
                        by_country_in_game.insert(cid, rgb);
                    }
                }
            }
        }
        Self { by_country_in_game }
    }

    pub fn get_country(&self, country_id_in_game: i64) -> [u8; 3] {
        if let Some(&rgb) = self.by_country_in_game.get(&country_id_in_game) {
            return rgb;
        }
        deterministic_color(&format!("country_{}", country_id_in_game))
    }

    pub fn get_key(&self, key: &str) -> [u8; 3] {
        if key.eq_ignore_ascii_case("physics") {
            return COLOR_PHYSICS;
        }
        if key.eq_ignore_ascii_case("society") {
            return COLOR_SOCIETY;
        }
        if key.eq_ignore_ascii_case("engineering") {
            return COLOR_ENGINEERING;
        }
        if key == "Unclaimed" {
            return [255, 255, 255];
        }
        if key.ends_with("galactic_market") {
            return [255, 0, 0];
        }
        if key.ends_with("internal_market") {
            return [0, 0, 255];
        }
        deterministic_color(key)
    }
}

pub struct ColorCache {
    entries: RwLock<FxHashMap<String, (i64, Arc<CountryColors>)>>,
}

impl Default for ColorCache {
    fn default() -> Self {
        Self {
            entries: RwLock::new(FxHashMap::default()),
        }
    }
}

impl ColorCache {
    pub fn get_or_load(
        &self,
        game_id: &str,
        country_count: i64,
        conn: &Connection,
        cfg: &AppConfig,
    ) -> Arc<CountryColors> {
        if let Some((cnt, c)) = self.entries.read().unwrap().get(game_id) {
            if *cnt == country_count {
                return Arc::clone(c);
            }
        }
        let dirs = cfg.game_data_dirs();
        let loaded = Arc::new(CountryColors::load(conn, &dirs));
        self.entries
            .write()
            .unwrap()
            .insert(game_id.to_string(), (country_count, Arc::clone(&loaded)));
        loaded
    }
}

fn load_map_colors(game_data_dirs: &[PathBuf]) -> FxHashMap<String, (f64, f64, f64)> {
    let mut out = FxHashMap::default();
    let Some(colors_path) = game_data_dirs
        .iter()
        .rev()
        .map(|d| d.join("flags/colors.txt"))
        .find(|p| p.is_file())
    else {
        return out;
    };
    let Ok(text) = std::fs::read_to_string(&colors_path) else {
        return out;
    };
    let mut current_name: Option<String> = None;
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line.ends_with("= {") || line.ends_with("={") {
            let name = line.split('=').next().unwrap_or("").trim();
            if name != "colors" && !name.is_empty() {
                current_name = Some(name.to_string());
            }
        } else if line.starts_with("map = {") || line.starts_with("map={") {
            if let Some(ref name) = current_name {
                if let Some(hsv) = parse_color_triple(line) {
                    out.insert(name.clone(), hsv);
                }
            }
        } else if line.starts_with("flag = {") || line.starts_with("flag={") {
            if let Some(ref name) = current_name {
                if !out.contains_key(name) {
                    if let Some(hsv) = parse_color_triple(line) {
                        out.insert(name.clone(), hsv);
                    }
                }
            }
        }
    }
    out
}

fn parse_color_triple(line: &str) -> Option<(f64, f64, f64)> {
    let is_hsv = line.contains("hsv");
    let start = line.rfind('{')?;
    let end = line[start..].find('}')?;
    let nums: Vec<f64> = line[start + 1..start + end]
        .split_whitespace()
        .filter_map(|t| t.parse::<f64>().ok())
        .collect();
    if nums.len() < 3 {
        return None;
    }
    if is_hsv {
        Some((nums[0].clamp(0.0, 1.0), nums[1].clamp(0.0, 1.0), nums[2].clamp(0.0, 1.0)))
    } else {
        Some(rgb_to_hsv(nums[0] / 255.0, nums[1] / 255.0, nums[2] / 255.0))
    }
}

fn is_grayscale(key: &str, map: &FxHashMap<String, (f64, f64, f64)>) -> bool {
    map.get(key).map(|(_, s, _)| *s < 0.2).unwrap_or(true)
}

fn round_hsv(h: f64, s: f64, v: f64) -> (i32, i32, i32) {
    ((h * 20.0).round() as i32, (s * 10.0).round() as i32, (v * 10.0).round() as i32)
}

fn pick_rgb(
    key: &str,
    map: &FxHashMap<String, (f64, f64, f64)>,
    used: &mut FxHashSet<(i32, i32, i32)>,
    avoid_used: bool,
) -> Option<[u8; 3]> {
    let &(h, s, v0) = map.get(key)?;
    let mut v = v0.clamp(0.4, 1.0);
    if avoid_used && used.contains(&round_hsv(h, s, v)) {
        let mut found = None;
        for shift in [0.2, 0.4, 0.6] {
            let cand = (v0 + shift).clamp(0.4, 1.0);
            if !used.contains(&round_hsv(h, s, cand)) {
                found = Some(cand);
                break;
            }
            let cand2 = (v0 - shift).clamp(0.4, 1.0);
            if !used.contains(&round_hsv(h, s, cand2)) {
                found = Some(cand2);
                break;
            }
        }
        v = found?;
    }
    used.insert(round_hsv(h, s, v));
    let (r, g, b) = hsv_to_rgb(h, s, v);
    Some([
        (r * 255.0).round().clamp(0.0, 255.0) as u8,
        (g * 255.0).round().clamp(0.0, 255.0) as u8,
        (b * 255.0).round().clamp(0.0, 255.0) as u8,
    ])
}

pub fn deterministic_color(seed: &str) -> [u8; 3] {
    // Fast FNV/SplitMix64 seeded per string key
    let mut h: u64 = 0xcbf29ce484222325;
    for b in seed.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    let next = |state: &mut u64| -> f64 {
        *state = state.wrapping_add(0x9e3779b97f4a7c15);
        let mut z = *state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        z = z ^ (z >> 31);
        (z >> 11) as f64 / ((1u64 << 53) as f64)
    };
    let hue = next(&mut h);
    let light = 0.4 + 0.2 * next(&mut h);
    let sat = 0.5 + 0.5 * next(&mut h);
    let (r, g, b) = hsl_to_rgb(hue, light, sat);
    [
        if r > 0.01 { (r * 255.0) as u8 } else { 0 },
        if g > 0.01 { (g * 255.0) as u8 } else { 0 },
        if b > 0.01 { (b * 255.0) as u8 } else { 0 },
    ]
}

fn hsv_to_rgb(h: f64, s: f64, v: f64) -> (f64, f64, f64) {
    if s == 0.0 {
        return (v, v, v);
    }
    let h6 = (h.fract() + 1.0).fract() * 6.0;
    let i = h6.floor() as i32;
    let f = h6 - i as f64;
    let p = v * (1.0 - s);
    let q = v * (1.0 - s * f);
    let t = v * (1.0 - s * (1.0 - f));
    match i % 6 {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    }
}

fn rgb_to_hsv(r: f64, g: f64, b: f64) -> (f64, f64, f64) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let v = max;
    let d = max - min;
    let s = if max == 0.0 { 0.0 } else { d / max };
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        ((g - b) / d + if g < b { 6.0 } else { 0.0 }) / 6.0
    } else if max == g {
        ((b - r) / d + 2.0) / 6.0
    } else {
        ((r - g) / d + 4.0) / 6.0
    };
    (h, s, v)
}

fn hsl_to_rgb(h: f64, l: f64, s: f64) -> (f64, f64, f64) {
    if s == 0.0 {
        return (l, l, l);
    }
    let m2 = if l <= 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let m1 = 2.0 * l - m2;
    let chan = |mut hue: f64| {
        hue = (hue.fract() + 1.0).fract();
        if hue < 1.0 / 6.0 {
            m1 + (m2 - m1) * hue * 6.0
        } else if hue < 0.5 {
            m2
        } else if hue < 2.0 / 3.0 {
            m1 + (m2 - m1) * (2.0 / 3.0 - hue) * 6.0
        } else {
            m1
        }
    };
    (chan(h + 1.0 / 3.0), chan(h), chan(h - 1.0 / 3.0))
}
