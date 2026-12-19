//! Graph data spike: every series of the timeline's plots (per-country plots, player budget,
//! pop stats, planet stats, science/fleet composition) from the DB to one compact columnar JSON.
//! Same spec as spike_py.graph_json (see that file for the spec text).
use rusqlite::{params, Connection};
use rustc_hash::FxHashMap;

use crate::jw;
use crate::names::Renderer;

const NONE: u32 = u32::MAX;

pub struct Series {
    id: &'static str,
    default: f64,
    keys: Vec<String>,
    labels: Vec<String>,
    index: FxHashMap<String, usize>,
    ys: Vec<Vec<f64>>,
}

impl Series {
    fn new(id: &'static str, default: f64) -> Self {
        Series { id, default, keys: vec![], labels: vec![], index: FxHashMap::default(), ys: vec![] }
    }
    /// Mirrors AbstractPlotDataContainer._add_new_value_to_data_dict: a key's series starts at its
    /// first non-default value (earlier dates hold the default).
    #[inline]
    fn set(&mut self, key: &str, label: impl FnOnce() -> String, idx: usize, n: usize, v: f64) {
        let slot = match self.index.get(key) {
            Some(&s) => s,
            None => {
                if v == self.default || (v.is_nan() && self.default.is_nan()) {
                    return;
                }
                let s = self.ys.len();
                self.index.insert(key.to_string(), s);
                self.keys.push(key.to_string());
                self.labels.push(label());
                self.ys.push(vec![self.default; n]);
                s
            }
        };
        self.ys[slot][idx] = v;
    }
    fn write(&self, out: &mut String) {
        jw::string(out, self.id);
        out.push_str(":{\"keys\":[");
        for (i, k) in self.keys.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            jw::string(out, k);
        }
        out.push_str("],\"labels\":[");
        for (i, k) in self.labels.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            jw::string(out, k);
        }
        out.push_str("],\"y\":[");
        for (i, ys) in self.ys.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push('[');
            for (j, v) in ys.iter().enumerate() {
                if j > 0 {
                    out.push(',');
                }
                jw::num(out, *v);
            }
            out.push(']');
        }
        out.push_str("]}");
    }
}

/// The current app's downsampling (PlotDataManager.update_with_new_gamestate on a fresh load).
pub fn select_gamestates(n: usize, resolution: usize) -> Vec<bool> {
    let mut keep = vec![false; n];
    let nth = if resolution == 0 || n < resolution { 1 } else { n / resolution + 1 };
    let mut loaded = 0usize;
    for i in 0..n {
        if resolution == 0 || n < resolution || i % nth == 0 || (n - i + loaded) <= resolution {
            keep[i] = true;
            loaded += 1;
        }
    }
    keep
}

const CD_COLS: &[&str] = &[
    "owned_planets", "controlled_systems", "net_energy", "net_minerals", "net_alloys",
    "net_consumer_goods", "net_trade", "net_food", "net_biomass", "empire_size", "tech_count",
    "net_physics_research", "net_society_research", "net_engineering_research", "fleet_size",
    "military_power", "victory_score", "economy_power", "victory_rank", "ship_count_frigate",
    "ship_count_corvette", "ship_count_destroyer", "ship_count_cruiser", "ship_count_battleship",
    "ship_count_titan", "ship_count_colossus",
];
// per-country line plots: (plot id, column index in CD_COLS); total science is special-cased
const PER_COUNTRY: &[(&str, usize)] = &[
    ("planet-count", 0), ("system-count", 1), ("net-energy-income", 2), ("net-mineral-income", 3),
    ("net-alloys-income", 4), ("net-consumer-goods-income", 5), ("net-trade-income", 6),
    ("net-food-income", 7), ("net-biomass-income", 8), ("empire-size", 9), ("tech-count", 10),
    ("fleet-size", 14), ("military-power", 15), ("victory-score", 16), ("economy-score", 17),
    ("victory-rank", 18),
];
pub const BUDGET_RES: &[&str] = &[
    "energy", "minerals", "food", "consumer_goods", "alloys", "trade", "influence", "unity",
    "volatile_motes", "exotic_gases", "rare_crystals", "living_metal", "zro", "dark_matter",
    "nanites", "minor_artifacts", "astral_threads", "biomass",
];
const BUDGET_IDS: &[&str] = &[
    "energy-budget", "mineral-budget", "food-budget", "consumer-goods-budget", "alloys-budget",
    "trade-budget", "influence-budget", "unity-budget", "volatile-motes-budget", "exotic-gases-budget",
    "rare-crystals-budget", "living-metal-budget", "zro-budget", "dark-matter-budget", "nanites-budget",
    "minor-artifacts-budget", "astral-threads-budget", "biomass-budget",
];
const SHIPS: &[(&str, f64)] = &[
    ("frigates", 1.0), ("corvettes", 1.0), ("destroyers", 2.0), ("cruisers", 4.0),
    ("battleships", 8.0), ("titans", 16.0), ("colossi", 32.0),
];

fn ps_ids(prefix: &str) -> [&'static str; 4] {
    match prefix {
        "species" => ["species-distribution", "species-happiness", "species-power", "species-crime"],
        "job" => ["job-distribution", "job-happiness", "job-power", "job-crime"],
        "ethos" => ["ethos-distribution", "ethos-happiness", "ethos-power", "ethos-crime"],
        "strata" => ["strata-distribution", "strata-happiness", "strata-power", "strata-crime"],
        _ => ["faction-distribution", "faction-happiness", "faction-power", "faction-crime"],
    }
}

#[inline]
fn opt_f(row: &rusqlite::Row, i: usize) -> rusqlite::Result<f64> {
    Ok(row.get::<_, Option<f64>>(i)?.unwrap_or(f64::NAN))
}

pub fn graph_json(conn: &Connection, r: &mut Renderer, resolution: usize) -> rusqlite::Result<String> {
    // gamestates -> x index
    let mut gs: Vec<(i64, i64)> = Vec::new();
    {
        let mut st = conn.prepare_cached("SELECT gamestate_id, date FROM gamestate ORDER BY date")?;
        let rows = st.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        for x in rows {
            gs.push(x?);
        }
    }
    let keep = select_gamestates(gs.len(), resolution);
    let max_gs = gs.iter().map(|g| g.0).max().unwrap_or(0) as usize;
    let mut gs_idx = vec![NONE; max_gs + 1];
    let mut xs = Vec::new();
    for (i, (id, date)) in gs.iter().enumerate() {
        if keep[i] {
            gs_idx[*id as usize] = xs.len() as u32;
            xs.push(*date as f64 / 360.0 + 2200.0);
        }
    }
    let n = xs.len();

    // countries
    struct C {
        id_in_game: i64,
        name: String,
        default_type: bool,
        label: Option<String>,
    }
    let mut countries: FxHashMap<i64, C> = FxHashMap::default();
    let mut player: Option<i64> = None;
    {
        let mut st = conn.prepare_cached(
            "SELECT country_id, country_id_in_game, country_name, country_type, is_player FROM country",
        )?;
        let mut rows = st.query([])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let ty: Option<String> = row.get(3)?;
            if row.get::<_, Option<bool>>(4)?.unwrap_or(false) {
                player = Some(id);
            }
            countries.insert(
                id,
                C {
                    id_in_game: row.get::<_, Option<i64>>(1)?.unwrap_or(-1),
                    name: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    default_type: ty.as_deref() == Some("default"),
                    label: None,
                },
            );
        }
    }
    let player = player.unwrap_or(-1);

    let mut per_country: Vec<Series> = PER_COUNTRY.iter().map(|(id, _)| Series::new(id, f64::NAN)).collect();
    let mut total_science = Series::new("total-science", f64::NAN);
    let mut science_by_field = Series::new("science-by-field", 0.0);
    let mut fleet_comp = Series::new("fleet-composition", 0.0);
    let mut player_cd: FxHashMap<i64, u32> = FxHashMap::default();
    {
        let sql = format!(
            "SELECT country_data_id, game_state_id, country_id, {} FROM country_data \
             WHERE country_id IN (SELECT country_id FROM country WHERE country_type = 'default' OR is_player)",
            CD_COLS.join(", ")
        );
        let mut st = conn.prepare_cached(&sql)?;
        let mut rows = st.query([])?;
        let mut vals = [0f64; 26];
        let mut keybuf = String::new();
        while let Some(row) = rows.next()? {
            let gsid: i64 = row.get(1)?;
            let idx = *gs_idx.get(gsid as usize).unwrap_or(&NONE);
            if idx == NONE {
                continue;
            }
            let idx = idx as usize;
            let cid: i64 = row.get(2)?;
            let Some(c) = countries.get_mut(&cid) else { continue };
            let is_player = cid == player;
            if !c.default_type && !is_player {
                continue;
            }
            for (k, v) in vals.iter_mut().enumerate() {
                *v = opt_f(row, 3 + k)?;
            }
            if is_player {
                player_cd.insert(row.get(0)?, idx as u32);
                for (k, name) in ["Physics", "Society", "Engineering"].iter().enumerate() {
                    science_by_field.set(name, || name.to_string(), idx, n, vals[11 + k]);
                }
                for (k, (name, mul)) in SHIPS.iter().enumerate() {
                    fleet_comp.set(name, || name.to_string(), idx, n, vals[19 + k] * mul);
                }
            }
            if !c.default_type {
                continue;
            }
            if c.label.is_none() {
                c.label = Some(format!("{} ({})", r.render(&c.name), c.id_in_game));
            }
            keybuf.clear();
            jw::int(&mut keybuf, c.id_in_game);
            let label = c.label.as_ref().unwrap();
            for (s, (_, col)) in per_country.iter_mut().zip(PER_COUNTRY.iter()) {
                let v = vals[*col];
                if !v.is_nan() {
                    s.set(&keybuf, || label.clone(), idx, n, v);
                }
            }
            let sci = vals[11] + vals[12] + vals[13];
            total_science.set(&keybuf, || label.clone(), idx, n, sci);
        }
    }

    // shared descriptions (budget item names, jobs, ethics, strata)
    let mut descr: FxHashMap<i64, String> = FxHashMap::default();
    {
        let mut st = conn.prepare_cached("SELECT description_id, text FROM shared_description")?;
        let mut rows = st.query([])?;
        while let Some(row) = rows.next()? {
            descr.insert(row.get(0)?, row.get::<_, Option<String>>(1)?.unwrap_or_default());
        }
    }
    let empty = String::new();

    // budget of the player
    let mut budget: Vec<Series> = BUDGET_IDS.iter().map(|id| Series::new(id, 0.0)).collect();
    {
        let cols: Vec<String> = BUDGET_RES.iter().map(|r| format!("bi.net_{r}")).collect();
        let sql = format!(
            "SELECT bi.country_data_id, bi.budget_item_description_id, {} FROM budget_item bi \
             JOIN country_data cd ON cd.country_data_id = bi.country_data_id WHERE cd.country_id = ?1",
            cols.join(", ")
        );
        let mut st = conn.prepare_cached(&sql)?;
        let mut rows = st.query(params![player])?;
        while let Some(row) = rows.next()? {
            let Some(&idx) = player_cd.get(&row.get::<_, i64>(0)?) else { continue };
            let d: Option<i64> = row.get(1)?;
            let name = d.and_then(|d| descr.get(&d)).unwrap_or(&empty);
            for (k, s) in budget.iter_mut().enumerate() {
                let v = row.get::<_, Option<f64>>(2 + k)?.unwrap_or(0.0);
                if v != 0.0 {
                    s.set(name, || name.clone(), idx as usize, n, v);
                }
            }
        }
    }

    // pop stats of the player
    let mut species: FxHashMap<i64, (String, i64)> = FxHashMap::default();
    {
        let mut st = conn.prepare_cached("SELECT species_id, species_name, species_id_in_game FROM species")?;
        let mut rows = st.query([])?;
        while let Some(row) = rows.next()? {
            species.insert(
                row.get(0)?,
                (row.get::<_, Option<String>>(1)?.unwrap_or_default(), row.get::<_, Option<i64>>(2)?.unwrap_or(-1)),
            );
        }
    }
    let mut factions: FxHashMap<i64, String> = FxHashMap::default();
    {
        let mut st = conn.prepare_cached("SELECT faction_id, faction_name FROM political_faction")?;
        let mut rows = st.query([])?;
        while let Some(row) = rows.next()? {
            factions.insert(row.get(0)?, row.get::<_, Option<String>>(1)?.unwrap_or_default());
        }
    }
    let mut popstats: Vec<Series> = Vec::new();
    for (prefix, table, keycol) in [
        ("species", "popstats_species", "species_id"),
        ("job", "popstats_job", "job_description_id"),
        ("ethos", "popstats_ethos", "ethos_description_id"),
        ("strata", "popstats_stratum", "stratum_description_id"),
        ("faction", "popstats_faction", "faction_id"),
    ] {
        let ids = ps_ids(prefix);
        let mut ss: Vec<Series> =
            ids.iter().enumerate().map(|(i, id)| Series::new(id, if i == 0 { 0.0 } else { f64::NAN })).collect();
        let extra = if prefix == "faction" { ", ps.faction_approval, ps.support" } else { "" };
        if prefix == "faction" {
            ss.push(Series::new("faction-approval", f64::NAN));
            ss.push(Series::new("faction-support", 0.0));
        }
        let sql = format!(
            "SELECT ps.country_data_id, ps.{keycol}, ps.pop_count, ps.happiness, ps.power, ps.crime{extra} \
             FROM {table} ps JOIN country_data cd ON cd.country_data_id = ps.country_data_id WHERE cd.country_id = ?1"
        );
        let mut st = conn.prepare_cached(&sql)?;
        let mut rows = st.query(params![player])?;
        let mut keybuf = String::new();
        while let Some(row) = rows.next()? {
            let Some(&idx) = player_cd.get(&row.get::<_, i64>(0)?) else { continue };
            let kid: i64 = row.get::<_, Option<i64>>(1)?.unwrap_or(-1);
            keybuf.clear();
            match prefix {
                "species" => {
                    let (nm, sid) = species.get(&kid).cloned().unwrap_or_default();
                    keybuf.push_str(&r.render(&nm));
                    keybuf.push_str(" (");
                    jw::int(&mut keybuf, sid);
                    keybuf.push(')');
                }
                "faction" => keybuf.push_str(&r.render(factions.get(&kid).unwrap_or(&empty))),
                _ => keybuf.push_str(descr.get(&kid).unwrap_or(&empty)),
            }
            for (k, s) in ss.iter_mut().enumerate() {
                let v = opt_f(row, 2 + k)?;
                s.set(&keybuf, || keybuf.clone(), idx as usize, n, v);
            }
        }
        popstats.extend(ss);
    }
    // planet stats of the player
    let pl_ids = [
        "planet-pop-distribution", "planet-happiness", "planet-power", "planet-crime",
        "planet-migration", "planet-amenities", "planet-housing", "planet-stability",
    ];
    let mut planet: Vec<Series> =
        pl_ids.iter().enumerate().map(|(i, id)| Series::new(id, if i == 0 { 0.0 } else { f64::NAN })).collect();
    {
        let mut st = conn.prepare_cached(
            "SELECT ps.countrydata_id, p.planet_name, p.planet_id_in_game, ps.pop_count, ps.happiness, ps.power, \
             ps.crime, ps.migration, ps.free_amenities, ps.free_housing, ps.stability FROM planetstats ps \
             JOIN country_data cd ON cd.country_data_id = ps.countrydata_id JOIN planet p ON p.planet_id = ps.planet_id \
             WHERE cd.country_id = ?1",
        )?;
        let mut rows = st.query(params![player])?;
        let mut keybuf = String::new();
        while let Some(row) = rows.next()? {
            let Some(&idx) = player_cd.get(&row.get::<_, i64>(0)?) else { continue };
            keybuf.clear();
            let nm: Option<String> = row.get(1)?;
            keybuf.push_str(&r.render(nm.as_deref().unwrap_or("")));
            keybuf.push_str(" (");
            jw::int(&mut keybuf, row.get::<_, Option<i64>>(2)?.unwrap_or(-1));
            keybuf.push(')');
            for (k, s) in planet.iter_mut().enumerate() {
                let v = opt_f(row, 3 + k)?;
                s.set(&keybuf, || keybuf.clone(), idx as usize, n, v);
            }
        }
    }

    // write
    let mut out = String::with_capacity(1 << 20);
    out.push_str("{\"x\":[");
    for (i, x) in xs.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        jw::num(&mut out, (x * 1e6).round() / 1e6);
    }
    out.push_str("],\"plots\":{");
    let all = per_country
        .iter()
        .chain(std::iter::once(&total_science))
        .chain(std::iter::once(&science_by_field))
        .chain(std::iter::once(&fleet_comp))
        .chain(budget.iter())
        .chain(popstats.iter())
        .chain(planet.iter());
    for (i, s) in all.enumerate() {
        if i > 0 {
            out.push(',');
        }
        s.write(&mut out);
    }
    out.push_str("}}");
    Ok(out)
}
