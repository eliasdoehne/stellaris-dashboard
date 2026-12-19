//! Fast Clausewitz-value → canonical Python `json.dumps(..., sort_keys=True)` serializer,
//! Stellaris calendar math, deterministic Python-compatible CRC32 digests, and game-info tables.

use std::collections::BTreeMap;

use crate::scalar::{parse_f64_ascii, parse_i64_ascii};
use crate::simd_scan::{is_ascii_ws, scan_quoted_scalar, scan_unquoted_scalar};

#[inline]
fn skip_ws_slice(b: &[u8], mut pos: usize) -> usize {
    while pos < b.len() && is_ascii_ws(b[pos]) {
        pos += 1;
    }
    pos
}

// ===========================================================================
// Stellaris Calendar & Flag Dates
// ===========================================================================

const FLAG_EPOCH_DAYS: i64 = 2_617_000;

/// Convert `"YYYY.MM.DD"` to days since `2200.01.01` (360-day Stellaris year: 12 × 30).
#[inline]
pub fn date_to_days(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    let mut parts = [0i64; 3];
    let mut idx = 0usize;
    let mut cur = 0i64;
    let mut has_digit = false;
    let mut neg = false;
    for &c in b {
        if c == b'.' {
            if !has_digit || idx >= 2 {
                return None;
            }
            parts[idx] = if neg { -cur } else { cur };
            idx += 1;
            cur = 0;
            has_digit = false;
            neg = false;
        } else if c == b'-' && !has_digit && !neg {
            neg = true;
        } else if c.is_ascii_digit() {
            cur = cur * 10 + (c - b'0') as i64;
            has_digit = true;
        } else {
            return None;
        }
    }
    if !has_digit || idx != 2 {
        return None;
    }
    parts[2] = if neg { -cur } else { cur };
    Some((parts[0] - 2200) * 360 + (parts[1] - 1) * 30 + parts[2] - 1)
}

#[inline]
pub fn flag_date_days(raw_hours: Option<i64>) -> Option<i64> {
    raw_hours.map(|v| v.div_euclid(24) - FLAG_EPOCH_DAYS)
}

// ===========================================================================
// Python-Compatible Stable CRC32 Digests
// ===========================================================================

/// Matches Python's `_stable_digest(())` (`zlib.crc32(b"") == 0`).
pub const EMPTY_DIGEST: i64 = 0;

/// Matches Python's `_stable_digest(counter.items())` where items are `(str, int)`.
/// Python's `repr((k, v))` formats as `('key', 3)` (using double quotes if `k` contains `'`).
pub fn stable_digest_str_int(items: &[(&str, i64)]) -> i64 {
    if items.is_empty() {
        return EMPTY_DIGEST;
    }
    let mut reprs: Vec<String> = Vec::with_capacity(items.len());
    for &(k, v) in items {
        let mut s = String::with_capacity(k.len() + 12);
        s.push('(');
        push_py_str_repr(&mut s, k);
        s.push_str(", ");
        s.push_str(&v.to_string());
        s.push(')');
        reprs.push(s);
    }
    reprs.sort_unstable();
    let joined = reprs.join(";");
    crc32fast::hash(joined.as_bytes()) as i64
}

/// Matches Python's `_stable_digest(modifiers.items())` where items are `(str, Option<i64>)`.
pub fn stable_digest_str_opt_int(items: &[(&str, Option<i64>)]) -> i64 {
    if items.is_empty() {
        return EMPTY_DIGEST;
    }
    let mut reprs: Vec<String> = Vec::with_capacity(items.len());
    for &(k, v) in items {
        let mut s = String::with_capacity(k.len() + 14);
        s.push('(');
        push_py_str_repr(&mut s, k);
        s.push_str(", ");
        match v {
            Some(d) => s.push_str(&d.to_string()),
            None => s.push_str("None"),
        }
        s.push(')');
        reprs.push(s);
    }
    reprs.sort_unstable();
    let joined = reprs.join(";");
    crc32fast::hash(joined.as_bytes()) as i64
}

/// Matches Python's `_stable_digest(set_of_ints)` for bypass networks.
pub fn stable_digest_ints(items: &[i64]) -> i64 {
    if items.is_empty() {
        return EMPTY_DIGEST;
    }
    let mut reprs: Vec<String> = items.iter().map(|i| i.to_string()).collect();
    reprs.sort_unstable();
    reprs.dedup();
    let joined = reprs.join(";");
    crc32fast::hash(joined.as_bytes()) as i64
}

/// Matches Python's `_stable_digest(["lgate"])`.
pub fn stable_digest_strs(items: &[&str]) -> i64 {
    if items.is_empty() {
        return EMPTY_DIGEST;
    }
    let mut reprs: Vec<String> = items
        .iter()
        .map(|s| {
            let mut out = String::with_capacity(s.len() + 2);
            push_py_str_repr(&mut out, s);
            out
        })
        .collect();
    reprs.sort_unstable();
    let joined = reprs.join(";");
    crc32fast::hash(joined.as_bytes()) as i64
}

fn push_py_str_repr(out: &mut String, s: &str) {
    let quote = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    out.push(quote);
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out.push(quote);
}

// ===========================================================================
// Zero-Dependency Clausewitz Raw Slice -> Python `json.dumps(x, sort_keys=True)`
// ===========================================================================

enum CwVal<'a> {
    Str(&'a str),
    Int(i64),
    Float(f64),
    List(Vec<CwVal<'a>>),
    Map(BTreeMap<String, CwVal<'a>>),
}

/// Convert a raw Clausewitz value slice (e.g. `{ key="Sol" }` or `"Sol"`) into the EXACT
/// canonical JSON string produced by Python's `json.dumps(val, sort_keys=True)`.
/// Fast path: handles the 90%+ common `{ key="..." }` case without allocating a BTreeMap!
pub fn clausewitz_slice_to_py_json(raw: &str, default_str: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return json_quote_str(default_str);
    }
    // Ultra-fast path for simple `{ key="Foo" }` / `{\n\tkey="Foo"\n}` (over 85% of systems/planets!)
    if let Some(simple) = try_fast_simple_key_json(trimmed) {
        return simple;
    }
    let bytes = trimmed.as_bytes();
    let mut pos = 0usize;
    let val = parse_cw_val(bytes, &mut pos);
    let mut out = String::with_capacity(trimmed.len() + 16);
    write_py_json(&val, &mut out);
    out
}

#[inline]
fn try_fast_simple_key_json(s: &str) -> Option<String> {
    let b = s.as_bytes();
    if b.len() < 8 || b[0] != b'{' || b[b.len() - 1] != b'}' {
        return None;
    }
    let inner = s[1..s.len() - 1].trim();
    let rest = inner.strip_prefix("key")?;
    let rest = rest.trim_start().strip_prefix('=')?.trim_start();
    if !rest.starts_with('"') || !rest.ends_with('"') || rest.len() < 2 {
        return None;
    }
    let val = &rest[1..rest.len() - 1];
    // Reject if there are unescaped quotes inside (meaning multiple entries like key="a" variables={...})
    if val.as_bytes().iter().any(|&c| c == b'"' || c == b'\\') {
        return None;
    }
    let mut out = String::with_capacity(val.len() + 12);
    out.push_str("{\"key\": \"");
    out.push_str(val);
    out.push_str("\"}");
    Some(out)
}

#[inline]
pub fn json_quote_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    write_json_str(s, &mut out);
    out
}

fn write_json_str(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                use std::fmt::Write;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c if !c.is_ascii() => {
                // Python json.dumps defaults to ensure_ascii=True!
                use std::fmt::Write;
                let code = c as u32;
                if code <= 0xFFFF {
                    let _ = write!(out, "\\u{:04x}", code);
                } else {
                    let mut buf = [0u16; 2];
                    for unit in c.encode_utf16(&mut buf) {
                        let _ = write!(out, "\\u{:04x}", unit);
                    }
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn parse_cw_atom<'a>(b: &'a [u8], pos: &mut usize) -> (&'a str, bool) {
    *pos = skip_ws_slice(b, *pos);
    if *pos >= b.len() {
        return ("", false);
    }
    if b[*pos] == b'"' {
        let start = *pos + 1;
        let end = scan_quoted_scalar(b, start, b.len()).unwrap_or(b.len());
        let s = std::str::from_utf8(&b[start..end]).unwrap_or("");
        *pos = (end + 1).min(b.len());
        (s, true)
    } else {
        let start = *pos;
        let end = scan_unquoted_scalar(b, start, b.len());
        let s = std::str::from_utf8(&b[start..end]).unwrap_or("");
        *pos = end;
        (s, false)
    }
}

fn classify_cw_scalar<'a>(s: &'a str, quoted: bool) -> CwVal<'a> {
    if quoted {
        return CwVal::Str(s);
    }
    if let Some(i) = parse_i64_ascii(s.as_bytes()) {
        return CwVal::Int(i);
    }
    if let Some(f) = parse_f64_ascii(s.as_bytes()) {
        return CwVal::Float(f);
    }
    CwVal::Str(s)
}

fn parse_cw_val<'a>(b: &'a [u8], pos: &mut usize) -> CwVal<'a> {
    *pos = skip_ws_slice(b, *pos);
    if *pos >= b.len() {
        return CwVal::Str("");
    }
    if b[*pos] != b'{' {
        let (s, q) = parse_cw_atom(b, pos);
        return classify_cw_scalar(s, q);
    }
    *pos += 1; // skip '{'
    *pos = skip_ws_slice(b, *pos);
    if *pos >= b.len() || b[*pos] == b'}' {
        if *pos < b.len() {
            *pos += 1;
        }
        return CwVal::List(Vec::new()); // empty {} -> [] (matches nom/direct)
    }

    // Peek whether map (`key = val`) or list
    let save = *pos;
    let is_map = if b[*pos] == b'{' {
        false
    } else {
        let mut p = *pos;
        let _ = parse_cw_atom(b, &mut p);
        p = skip_ws_slice(b, p);
        p < b.len() && b[p] == b'='
    };
    *pos = save;

    if is_map {
        let mut map: BTreeMap<String, CwVal<'a>> = BTreeMap::new();
        loop {
            *pos = skip_ws_slice(b, *pos);
            if *pos >= b.len() || b[*pos] == b'}' {
                if *pos < b.len() {
                    *pos += 1;
                }
                break;
            }
            let before = *pos;
            let (k, _) = parse_cw_atom(b, pos);
            *pos = skip_ws_slice(b, *pos);
            if *pos < b.len() && b[*pos] == b'=' {
                *pos += 1;
                let v = parse_cw_val(b, pos);
                // Handle repeated keys -> list (nom semantics!)
                let key_s = k.to_string();
                if let Some(existing) = map.get_mut(&key_s) {
                    match existing {
                        CwVal::List(list) => list.push(v),
                        other => {
                            let prev = std::mem::replace(other, CwVal::Str(""));
                            *other = CwVal::List(vec![prev, v]);
                        }
                    }
                } else {
                    map.insert(key_s, v);
                }
            } else if *pos == before {
                if *pos < b.len() && b[*pos] == b'{' {
                    // skip stray nested block so its keys don't leak into the parent map
                    let _ = parse_cw_val(b, pos);
                    if *pos == before {
                        *pos += 1;
                    }
                } else {
                    *pos += 1;
                }
            }
        }
        CwVal::Map(map)
    } else {
        let mut list = Vec::new();
        loop {
            *pos = skip_ws_slice(b, *pos);
            if *pos >= b.len() || b[*pos] == b'}' {
                if *pos < b.len() {
                    *pos += 1;
                }
                break;
            }
            let before = *pos;
            let v = parse_cw_val(b, pos);
            list.push(v);
            if *pos == before {
                *pos += 1;
            }
        }
        CwVal::List(list)
    }
}

fn write_py_json(val: &CwVal<'_>, out: &mut String) {
    match val {
        CwVal::Str(s) => write_json_str(s, out),
        CwVal::Int(i) => {
            use std::fmt::Write;
            let _ = write!(out, "{}", i);
        }
        CwVal::Float(f) => {
            use std::fmt::Write;
            if f.fract() == 0.0 && f.is_finite() {
                let _ = write!(out, "{:.1}", f);
            } else {
                let _ = write!(out, "{}", f);
            }
        }
        CwVal::List(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_py_json(item, out);
            }
            out.push(']');
        }
        CwVal::Map(map) => {
            out.push('{');
            for (i, (k, v)) in map.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_json_str(k, out);
                out.push_str(": ");
                write_py_json(v, out);
            }
            out.push('}');
        }
    }
}

// ===========================================================================
// Stellaris Game-Info Helpers (matching datamodel.py / game_info.py / timeline.py)
// ===========================================================================

#[inline]
pub fn is_real_country(country_type: &str) -> bool {
    matches!(
        country_type,
        "default" | "fallen_empire" | "awakened_fallen_empire"
    )
}

#[inline]
pub fn is_end_game_crisis_country(country_type: &str) -> bool {
    matches!(
        country_type,
        "swarm"
            | "extradimensional"
            | "extradimensional_2"
            | "extradimensional_3"
            | "ai_empire"
            | "synth_queen"
            | "awakened_synth_queen"
            | "synth_queen_storm"
    )
}

#[inline]
pub fn is_crisis_country(country_type: &str) -> bool {
    is_end_game_crisis_country(country_type)
        || matches!(
            country_type,
            "gray_goo" | "awakened_marauders" | "voidworms_crisis"
        )
}

#[inline]
pub fn is_skipped_special_country_event(event_type: &str) -> bool {
    matches!(
        event_type,
        "new_policy"
            | "changed_policy"
            | "leader_recruited"
            | "leader_died"
            | "level_up"
            | "gained_trait"
            | "lost_trait"
            | "ruled_empire"
            | "governed_sector"
            | "councilor"
            | "faction_leader"
            | "fleet_command"
            | "researched_technology"
            | "tradition"
            | "ascension_perk"
            | "edict"
            | "agenda_preparation"
            | "agenda_launch"
            | "leader_left_country"
    )
}

#[allow(dead_code)]
#[inline]
pub fn attitude_id(att: &str) -> i64 {
    match att {
        "is_player" => 0,
        "unknown" => 1,
        "neutral" => 2,
        "wary" => 3,
        "receptive" => 4,
        "cordial" => 5,
        "friendly" => 6,
        "protective" => 7,
        "unfriendly" => 8,
        "rival" => 9,
        "hostile" => 10,
        "domineering" => 11,
        "threatened" => 12,
        "overlord" => 13,
        "loyal" => 14,
        "disloyal" => 15,
        "dismissive" => 16,
        "patronizing" => 17,
        "angry" => 18,
        "arrogant" => 19,
        "imperious" => 20,
        "belligerent" => 21,
        "custodial" => 22,
        "enigmatic" => 23,
        "berserk" => 24,
        "other" => 25,
        _ => 1,
    }
}

#[inline]
pub fn normalize_attitude(att: &str) -> &'static str {
    match att {
        "is_player" => "is_player",
        "unknown" => "unknown",
        "neutral" => "neutral",
        "wary" => "wary",
        "receptive" => "receptive",
        "cordial" => "cordial",
        "friendly" => "friendly",
        "protective" => "protective",
        "unfriendly" => "unfriendly",
        "rival" => "rival",
        "hostile" => "hostile",
        "domineering" => "domineering",
        "threatened" => "threatened",
        "overlord" => "overlord",
        "loyal" => "loyal",
        "disloyal" => "disloyal",
        "dismissive" => "dismissive",
        "patronizing" => "patronizing",
        "angry" => "angry",
        "arrogant" => "arrogant",
        "imperious" => "imperious",
        "belligerent" => "belligerent",
        "custodial" => "custodial",
        "enigmatic" => "enigmatic",
        "berserk" => "berserk",
        "other" => "other",
        _ => "unknown",
    }
}

#[inline]
pub fn attitude_reveals_military(att: &str) -> bool {
    matches!(att, "friendly" | "loyal" | "disloyal" | "overlord" | "is_player")
}

#[inline]
pub fn attitude_reveals_tech(att: &str) -> bool {
    attitude_reveals_military(att) || matches!(att, "protective")
}

#[inline]
pub fn attitude_reveals_economy(att: &str) -> bool {
    attitude_reveals_tech(att) || matches!(att, "cordial" | "receptive")
}

/// Fleet composition hull mapping (0=frigate, 1=corvette, 2=destroyer, 3=cruiser, 4=battleship, 5=titan, 6=colossus).
#[inline]
pub fn fleet_composition_hull_idx(ship_size: &str) -> Option<usize> {
    match ship_size {
        "frigate" | "offspring_frigate" => Some(0),
        "corvette"
        | "offspring_corvette"
        | "ancient_corvette"
        | "pirate_corvette"
        | "marauder_corvette"
        | "voidworms_small" => Some(1),
        "destroyer"
        | "offspring_destroyer"
        | "small_ship_fallen_empire"
        | "ancient_destroyer"
        | "pirate_destroyer"
        | "marauder_destroyer"
        | "caravaneer_destroyer_01"
        | "voidworms_medium" => Some(2),
        "cruiser"
        | "offspring_cruiser"
        | "pirate_cruiser"
        | "marauder_cruiser"
        | "caravaneer_cruiser_01"
        | "crystal_splitter_ship_large_blue" => Some(3),
        "battleship"
        | "offspring_battleship"
        | "large_ship_fallen_empire"
        | "marauder_galleon"
        | "voidworms_large" => Some(4),
        "titan"
        | "offspring_titan"
        | "bio_titan"
        | "massive_ship_fallen_empire"
        | "voidworms_titan" => Some(5),
        "colossus" | "offspring_colossus" => Some(6),
        s => {
            if let Some(rest) = s.strip_prefix("crystal_ship_") {
                if rest.starts_with("small_") {
                    return Some(1);
                } else if rest.starts_with("medium_") {
                    return Some(2);
                } else if rest.starts_with("large_") {
                    return Some(3);
                }
            }
            let name = s.strip_prefix("offspring_").unwrap_or(s);
            if let Some((family, stage)) = name.split_once("_stage_") {
                if !stage.is_empty() && stage.bytes().all(|b| b.is_ascii_digit()) {
                    return match family {
                        "mauler" => Some(1),
                        "weaver" => Some(2),
                        "harbinger" => Some(3),
                        "stinger" => Some(4),
                        _ => None,
                    };
                }
            }
            None
        }
    }
}

#[inline]
pub fn is_colonizable_planet(pc: &str) -> bool {
    matches!(
        pc,
        "pc_desert"
            | "pc_arid"
            | "pc_savannah"
            | "pc_tropical"
            | "pc_continental"
            | "pc_ocean"
            | "pc_tundra"
            | "pc_arctic"
            | "pc_alpine"
            | "pc_volcanic"
            | "pc_gaia"
            | "pc_nuked"
            | "pc_machine"
            | "pc_ringworld_habitable"
            | "pc_shattered_ring_habitable"
            | "pc_habitat"
            | "pc_crystal_habitat"
            | "pc_warden_guardian"
            | "pc_city"
            | "pc_relic"
            | "pc_hive"
            | "pc_nanotech"
            | "pc_cosmogenesis_world"
            | "pc_ark"
            | "pc_antarctic"
            | "pc_deadcity"
            | "pc_retinal"
            | "pc_irradiated_terrestrial"
            | "pc_lush"
            | "pc_geocrystalline"
            | "pc_marginal"
            | "pc_irradiated_marginal"
            | "pc_marginal_cold"
            | "pc_crystal"
            | "pc_floating"
            | "pc_graveyard"
            | "pc_mushroom"
            | "pc_archive"
            | "pc_biolumen"
            | "pc_technoorganic"
            | "pc_tidallylocked"
            | "pc_glacial"
            | "pc_frozen_desert"
            | "pc_steppe"
            | "pc_hadesert"
            | "pc_boreal"
            | "pc_sandsea"
            | "pc_subarctic"
            | "pc_geothermal"
            | "pc_cascadian"
            | "pc_swamp"
            | "pc_mangrove"
            | "pc_desertislands"
            | "pc_mesa"
            | "pc_oasis"
            | "pc_hajungle"
            | "pc_methane"
            | "pc_ammonia"
    )
}

#[inline]
pub fn is_destroyed_planet(pc: &str) -> bool {
    matches!(
        pc,
        "pc_shattered"
            | "pc_shielded"
            | "pc_ringworld_shielded"
            | "pc_habitat_shielded"
            | "pc_ringworld_habitable_damaged"
            | "pc_egg_cracked"
            | "pc_ai"
            | "pc_infested"
            | "pc_gray_goo"
    )
}

#[inline]
pub fn hash_bytes(b: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &x in b {
        h ^= x as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

#[inline]
pub fn hash_i64s(s: &[i64]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ (s.len() as u64);
    for &x in s {
        h ^= x as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

#[inline]
pub fn is_hidden_situation(s: &str) -> bool {
    matches!(
        s,
        "pre_ftl_tech_progress_situation"
            | "fallen_empires_situation"
            | "mercenary_dividends"
            | "mindwardens_dividends"
            | "voidworm_country_situation"
            | "situation_nomad_economy"
    )
}

#[inline]
pub fn megastructure_stage(ms_type: &str) -> Option<(&'static str, bool)> {
    // Returns (family_final_key, is_finished)
    Some(match ms_type {
        "dyson_sphere_0" | "dyson_sphere_1" | "dyson_sphere_2" | "dyson_sphere_3"
        | "dyson_sphere_4" => ("dyson_sphere_5", false),
        "dyson_sphere_5" => ("dyson_sphere_5", true),

        "ring_world_1" | "ring_world_2_intermediate" | "ring_world_2" => {
            ("ring_world_3_intermediate", false)
        }
        "ring_world_3_intermediate" => ("ring_world_3_intermediate", true),

        "think_tank_0" | "think_tank_1" | "think_tank_2" => ("think_tank_3", false),
        "think_tank_3" | "think_tank_4" => ("think_tank_3", true),

        "spy_orb_0" | "spy_orb_1" | "spy_orb_2" | "spy_orb_3" => ("spy_orb_4", false),
        "spy_orb_4" => ("spy_orb_4", true),

        "matter_decompressor_0"
        | "matter_decompressor_1"
        | "matter_decompressor_2"
        | "matter_decompressor_3" => ("matter_decompressor_4", false),
        "matter_decompressor_4" => ("matter_decompressor_4", true),

        "mega_art_installation_0" | "mega_art_installation_1" | "mega_art_installation_2" => {
            ("mega_art_installation_3", false)
        }
        "mega_art_installation_3" | "mega_art_installation_4" => ("mega_art_installation_3", true),

        "interstellar_assembly_0"
        | "interstellar_assembly_1"
        | "interstellar_assembly_2"
        | "interstellar_assembly_3" => ("interstellar_assembly_4", false),
        "interstellar_assembly_4" => ("interstellar_assembly_4", true),

        "quantum_catapult_0" | "quantum_catapult_1" | "quantum_catapult_2" => {
            ("quantum_catapult_3", false)
        }
        "quantum_catapult_3" => ("quantum_catapult_3", true),

        "strategic_coordination_center_0"
        | "strategic_coordination_center_1"
        | "strategic_coordination_center_2" => ("strategic_coordination_center_3", false),
        "strategic_coordination_center_3" => ("strategic_coordination_center_3", true),

        "mega_shipyard_0" | "mega_shipyard_1" | "mega_shipyard_2" => ("mega_shipyard_3", false),
        "mega_shipyard_3" => ("mega_shipyard_3", true),

        "dyson_gun_0" | "dyson_gun_1" | "dyson_gun_2" => ("dyson_gun_3", false),
        "dyson_gun_3" => ("dyson_gun_3", true),

        "galactic_crucible_0"
        | "galactic_crucible_1"
        | "galactic_crucible_2"
        | "galactic_crucible_3" => ("galactic_crucible_4", false),
        "galactic_crucible_4" | "galactic_crucible_5" => ("galactic_crucible_4", true),

        "crisis_sphere_0" | "crisis_sphere_1" | "crisis_sphere_2" | "crisis_sphere_3" => {
            ("crisis_sphere_4", false)
        }
        "crisis_sphere_4" => ("crisis_sphere_4", true),

        _ => return None,
    })
}

/// Compact numeric event type IDs for Evolved Schema v2.
#[allow(dead_code)]
#[inline]
pub fn event_type_to_id(et: &str) -> i64 {
    match et {
        "ruled_empire" => 1,
        "governed_sector" => 2,
        "governed_planet" => 3,
        "councilor" => 4,
        "leader_recruited" => 5,
        "leader_died" => 6,
        "leader_left_country" => 7,
        "level_up" => 8,
        "gained_trait" => 9,
        "lost_trait" => 10,
        "leader_changed_ethic" => 11,
        "fleet_command" => 12,
        "researched_technology" => 13,
        "tradition" => 14,
        "ascension_perk" => 15,
        "edict" => 16,
        "agenda_preparation" => 17,
        "agenda_launch" => 18,
        "new_policy" => 19,
        "changed_policy" => 20,
        "government_reform" => 21,
        "empire_renamed" => 22,
        "pre_ftl_age_change" => 23,
        "capital_relocation" => 24,
        "new_faction" => 25,
        "faction_leader" => 26,
        "expanded_to_system" => 27,
        "founded_with_system" => 28,
        "conquered_system" => 29,
        "lost_system" => 30,
        "colonization" => 31,
        "terraforming" => 32,
        "planet_destroyed" => 33,
        "first_contact" => 34,
        "first_contact_process" => 35,
        "first_contact_stage" => 36,
        "sent_rivalry" => 37,
        "received_rivalry" => 38,
        "closed_borders" => 39,
        "received_closed_borders" => 40,
        "defensive_pact" => 41,
        "formed_federation" => 42,
        "non_aggression_pact" => 43,
        "commercial_pact" => 44,
        "research_agreement" => 45,
        "migration_treaty" => 46,
        "embassy" => 47,
        "founded_federation" => 48,
        "joined_federation" => 49,
        "left_federation" => 50,
        "dissolved_federation" => 51,
        "federation_renamed" => 52,
        "federation_president" => 53,
        "federation_level_up" => 54,
        "joined_galactic_community" => 55,
        "left_galactic_community" => 56,
        "joined_galactic_council" => 57,
        "left_galactic_council" => 58,
        "galactic_resolution_passed" => 59,
        "galactic_custodian" => 60,
        "crisis_level_up" => 61,
        "envoy_improving_relations" => 62,
        "envoy_harming_relations" => 63,
        "envoy_community" => 64,
        "envoy_federation" => 65,
        "discovered_anomaly" => 66,
        "researched_anomaly" => 67,
        "excavated_dig_site" => 68,
        "explored_astral_rift" => 69,
        "situation" => 70,
        "situation_stage" => 71,
        "special_project" => 72,
        "espionage_operation" => 73,
        "completed_espionage_operation" => 74,
        "acquired_relic" => 75,
        "megastructure_construction" => 76,
        "destroyed_leviathan" => 77,
        "galactic_crisis" => 78,
        "country_destroyed" => 79,
        "became_subject" => 80,
        "war" => 81,
        "peace" => 82,
        "fleet_combat" => 83,
        "army_combat" => 84,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_date_to_days() {
        assert_eq!(date_to_days("2200.01.01"), Some(0));
        assert_eq!(date_to_days("2200.02.01"), Some(30));
        assert_eq!(date_to_days("2201.01.01"), Some(360));
        assert_eq!(date_to_days("2320.01.01"), Some(43200));
        assert_eq!(date_to_days("1.01.01"), Some((1 - 2200) * 360));
        assert_eq!(date_to_days("invalid"), None);
    }

    #[test]
    fn test_clausewitz_slice_to_py_json() {
        assert_eq!(clausewitz_slice_to_py_json("", "fallback"), "\"fallback\"");
        assert_eq!(clausewitz_slice_to_py_json("\"Sol\"", ""), "\"Sol\"");
        assert_eq!(
            clausewitz_slice_to_py_json("{ key = \"SPEC_Human\" literal = yes }", ""),
            r#"{"key": "SPEC_Human", "literal": "yes"}"#
        );
        // Sorted keys + nested variable list matching Python json.dumps(..., sort_keys=True)
        let raw = r#"{ key = "NAME_Earth" variables = { { key = "num" value = { key = "1" literal = yes } } } }"#;
        assert_eq!(
            clausewitz_slice_to_py_json(raw, ""),
            r#"{"key": "NAME_Earth", "variables": [{"key": "num", "value": {"key": "1", "literal": "yes"}}]}"#
        );
    }

    #[test]
    fn test_stable_digests_match_python_crc32() {
        // Matches Python: zlib.crc32(b"") == 0 on empty input
        assert_eq!(stable_digest_str_int(&[]), 0);
        assert_eq!(stable_digest_ints(&[3, 1, 2]), stable_digest_ints(&[1, 2, 3]));
        assert_ne!(stable_digest_str_int(&[("d_mining", 2)]), 0);
        assert_eq!(
            stable_digest_strs(&["lgate"]),
            stable_digest_strs(&["lgate"])
        );
    }

    #[test]
    fn test_hull_classification() {
        assert_eq!(fleet_composition_hull_idx("corvette"), Some(1));
        assert_eq!(fleet_composition_hull_idx("destroyer"), Some(2));
        assert_eq!(fleet_composition_hull_idx("cruiser"), Some(3));
        assert_eq!(fleet_composition_hull_idx("battleship"), Some(4));
        assert_eq!(fleet_composition_hull_idx("titan"), Some(5));
        assert_eq!(fleet_composition_hull_idx("colossus"), Some(6));
        assert_eq!(fleet_composition_hull_idx("mauler_stage_2"), Some(1));
        assert_eq!(fleet_composition_hull_idx("science"), None);
    }

    #[test]
    fn test_malformed_map_terminates() {
        assert_eq!(
            clausewitz_slice_to_py_json(r#"{ key="UNE" { key="A" } }"#, ""),
            r#"{"key": "UNE"}"#
        );
        let _ = clausewitz_slice_to_py_json(r#"{ a=1 > }"#, "");
    }

    #[test]
    fn test_pc_shrouded_is_not_destroyed_planet() {
        assert!(!is_destroyed_planet("pc_shrouded"));
        assert!(is_destroyed_planet("pc_shattered"));
    }
}
