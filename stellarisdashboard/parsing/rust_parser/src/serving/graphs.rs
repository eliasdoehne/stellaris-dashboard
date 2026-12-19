//! Native Rust graph-series computation and compact JSON fragment encoder.
//!
//! Mirrors `stellarisdashboard/dashboard_app/graph_data.py` (including power-of-two sampling,
//! exact visibility rules, first-non-default trace ordering, `_UNSET` vs `NaN`/`0.0` semantics,
//! and IEEE-754 ties-to-even rounding) while keeping all SQL reads and pivoting off the GIL.

use rustc_hash::{FxHashMap, FxHashSet};
use rusqlite::Connection;

use crate::serving::{jw, open_readonly};

const MARKET_INDICATOR_VALUE: f64 = -0.001;
const GALACTIC_MARKET_KEY: &str = "traded_on_galactic_market";
const INTERNAL_MARKET_KEY: &str = "traded_on_internal_market";

const ALLOWED_COUNTRY_SQL: &[&str] = &[
    "cd.owned_planets",
    "cd.controlled_systems",
    "cd.net_minerals",
    "cd.net_energy",
    "cd.net_alloys",
    "cd.net_trade",
    "cd.net_consumer_goods",
    "cd.net_food",
    "cd.net_biomass",
    "cd.empire_size",
    "cd.tech_count",
    "(cd.net_physics_research + cd.net_society_research + cd.net_engineering_research)",
    "cd.military_power",
    "cd.fleet_size",
    "cd.victory_rank",
    "cd.victory_score",
    "cd.economy_power",
    "(SELECT SUM(MAX(0, net_minerals)) FROM budget_item WHERE country_data_id = cd.country_data_id)",
    "(SELECT SUM(MAX(0, net_energy)) FROM budget_item WHERE country_data_id = cd.country_data_id)",
    "(SELECT SUM(MAX(0, net_alloys)) FROM budget_item WHERE country_data_id = cd.country_data_id)",
    "(SELECT SUM(MAX(0, net_consumer_goods)) FROM budget_item WHERE country_data_id = cd.country_data_id)",
    "(SELECT SUM(MAX(0, net_food)) FROM budget_item WHERE country_data_id = cd.country_data_id)",
    "(SELECT SUM(MIN(0, net_minerals)) FROM budget_item WHERE country_data_id = cd.country_data_id)",
    "(SELECT SUM(MIN(0, net_energy)) FROM budget_item WHERE country_data_id = cd.country_data_id)",
    "(SELECT SUM(MIN(0, net_alloys)) FROM budget_item WHERE country_data_id = cd.country_data_id)",
    "(SELECT SUM(MIN(0, net_consumer_goods)) FROM budget_item WHERE country_data_id = cd.country_data_id)",
    "(SELECT SUM(MIN(0, net_food)) FROM budget_item WHERE country_data_id = cd.country_data_id)",
];

const ALLOWED_BUDGET_COLS: &[&str] = &[
    "net_energy",
    "net_minerals",
    "net_food",
    "net_alloys",
    "net_consumer_goods",
    "net_trade",
    "net_volatile_motes",
    "net_exotic_gases",
    "net_rare_crystals",
    "net_living_metal",
    "net_zro",
    "net_dark_matter",
    "net_nanites",
    "net_minor_artifacts",
    "net_astral_threads",
    "net_biomass",
    "net_unity",
    "net_influence",
];

const ALLOWED_POP_COLS: &[&str] = &[
    "pop_count",
    "happiness",
    "power",
    "crime",
    "support",
    "faction_approval",
    "free_amenities",
    "stability",
    "free_housing",
];

#[derive(Clone, Debug)]
pub struct GraphSettings {
    pub show_everything: bool,
    pub show_all_country_types: bool,
    pub hide_other_players: bool,
    pub time_resolution: usize,
    pub market_fee_schedule: Vec<(i64, f64)>, // sorted by date_days ASC
    pub configured_market_base_prices: FxHashMap<String, Option<f64>>,
}

#[derive(Clone, Debug)]
pub enum PlotSourceSpec {
    CountryMetric {
        sql: String,
        category: u8, // 0=geography, 1=technology, 2=economy, 3=military
    },
    BudgetByItem {
        column: String,
    },
    PopStats {
        table: String, // species | faction | job | stratum | ethos | planet
        column: String,
        zero_default: bool,
    },
    ScienceByField,
    FleetComposition,
    MarketPrice {
        resource_name: String,
        base_price: f64,
        resource_index: i64,
    },
}

#[derive(Clone, Debug)]
pub struct PlotSpecInput {
    pub plot_id: String,
    pub style: String, // "line" | "stacked" | "budget"
    pub source: PlotSourceSpec,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TraceKey {
    Country(i64),
    Species(String, i64),
    Planet(String, i64),
    Faction(String),
    Str(String),
}

#[derive(Clone, Debug)]
pub struct ComputedPlot {
    pub plot_id: String,
    pub plot_kind: String, // "country"|"species"|"planet"|"faction"|"budget"|"job"|"stratum"|"ethos"|"science"|"fleet"|"market:<res>"
    pub is_line: bool,
    pub default: f64,
    pub dates: Vec<i64>, // only rows where present[i] == true
    pub keys: Vec<TraceKey>,
    pub values: Vec<Vec<Option<f64>>>, // parallel to keys, each len == dates.len()
}

pub struct PlotBatch {
    pub plots: Vec<ComputedPlot>,
    pub country_names: FxHashMap<i64, String>, // id_in_game -> raw country_name (last by country_id)
}

#[derive(Clone, Debug)]
pub struct PlotMeta {
    pub title: String,
    pub style: String,
    pub x_label: String,
    pub y_label: String,
    pub y_reversed: bool,
}

#[derive(Clone, Debug, Default)]
pub struct TraceMetadata {
    pub countries: FxHashMap<i64, (String, String)>, // ig -> (label, hex_color)
    pub species: FxHashMap<(String, i64), (String, String, String)>, // (raw, ig) -> (rendered_key, label, hex)
    pub planets: FxHashMap<(String, i64), (String, String, String)>, // (raw, ig) -> (rendered_key, label, hex)
    pub factions: FxHashMap<String, (String, String, String)>, // raw -> (rendered_key, label, hex)
    pub strings: FxHashMap<(String, String), (String, String)>, // (plot_kind, key) -> (label, hex)
}

#[derive(Clone, Debug, Default)]
pub struct NeededKeys {
    pub countries: Vec<(i64, String)>,
    pub species: Vec<(String, i64)>,
    pub planets: Vec<(String, i64)>,
    pub factions: Vec<String>,
    pub strings: Vec<(String, String)>,
}

/// Power-of-two thinning matching `graph_data.sample_indices`.
pub fn sample_indices(count: usize, resolution: usize) -> Vec<usize> {
    if resolution == 0 || count <= resolution {
        return (0..count).collect();
    }
    let mut step: usize = 1;
    while count.div_ceil(step) > resolution {
        step *= 2;
    }
    (0..count)
        .filter(|&i| i % step == 0 || i == count - 1)
        .collect()
}

#[inline]
fn is_military_attitude(att: &str) -> bool {
    matches!(att, "friendly" | "loyal" | "disloyal" | "overlord" | "is_player")
}

#[inline]
fn is_technology_attitude(att: &str) -> bool {
    matches!(
        att,
        "friendly" | "loyal" | "disloyal" | "overlord" | "is_player" | "protective"
    )
}

#[inline]
fn is_economy_attitude(att: &str) -> bool {
    matches!(
        att,
        "friendly"
            | "loyal"
            | "disloyal"
            | "overlord"
            | "is_player"
            | "protective"
            | "cordial"
            | "receptive"
    )
}

#[inline]
fn is_always_tradeable(name: &str) -> bool {
    matches!(
        name,
        "energy" | "minerals" | "food" | "consumer_goods" | "alloys"
    )
}

fn ensure_sorted_by_key<T>(rows: &mut [T], key_fn: impl Fn(&T) -> usize) {
    let mut prev: Option<usize> = None;
    let mut sorted = true;
    for r in rows.iter() {
        let k = key_fn(r);
        if let Some(p) = prev {
            if k < p {
                sorted = false;
                break;
            }
        }
        prev = Some(k);
    }
    if !sorted {
        rows.sort_by_key(key_fn);
    }
}

struct Series {
    plot_id: String,
    plot_kind: String,
    is_line: bool,
    default: f64,
    count: usize,
    present: Vec<bool>,
    keys: Vec<TraceKey>,
    index: FxHashMap<TraceKey, usize>,
    values: Vec<Vec<Option<f64>>>,
}

impl Series {
    fn new(spec: &PlotSpecInput, plot_kind: String, count: usize, default: f64) -> Self {
        Self {
            plot_id: spec.plot_id.clone(),
            plot_kind,
            is_line: spec.style == "line",
            default,
            count,
            present: vec![false; count],
            keys: Vec::new(),
            index: FxHashMap::default(),
            values: Vec::new(),
        }
    }

    #[inline]
    fn add(&mut self, i: usize, key: TraceKey, value: f64) {
        let slot = match self.index.get(&key) {
            Some(&s) => s,
            None => {
                // Note: NaN == NaN is false, matching Python `_Series.add`.
                if value == self.default {
                    return;
                }
                let s = self.values.len();
                self.index.insert(key.clone(), s);
                self.keys.push(key);
                self.values.push(vec![None; self.count]);
                s
            }
        };
        if self.values[slot][i].is_none() {
            self.values[slot][i] = Some(value);
        }
    }

    fn finish(self, all_dates: &[i64]) -> ComputedPlot {
        let keep_idx: Vec<usize> = (0..self.count).filter(|&i| self.present[i]).collect();
        if keep_idx.is_empty() {
            return ComputedPlot {
                plot_id: self.plot_id,
                plot_kind: self.plot_kind,
                is_line: self.is_line,
                default: self.default,
                dates: Vec::new(),
                keys: Vec::new(),
                values: Vec::new(),
            };
        }
        let dates: Vec<i64> = keep_idx.iter().map(|&i| all_dates[i]).collect();
        let values: Vec<Vec<Option<f64>>> = self
            .values
            .into_iter()
            .map(|row| keep_idx.iter().map(|&i| row[i]).collect())
            .collect();
        ComputedPlot {
            plot_id: self.plot_id,
            plot_kind: self.plot_kind,
            is_line: self.is_line,
            default: self.default,
            dates,
            keys: self.keys,
            values,
        }
    }
}

struct CountryInfo {
    country_id: i64,
    id_in_game: i64,
    name: String,
    is_player: bool,
    hidden: bool,
    override_vis: bool,
    keep: bool,
}

fn load_countries(conn: &Connection, settings: &GraphSettings) -> Result<Vec<CountryInfo>, String> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT country_id, country_id_in_game, country_name, country_type, is_player, \
                    is_other_player, first_player_contact_date FROM country ORDER BY country_id",
        )
        .map_err(|e| format!("prepare country: {e}"))?;
    let rows = stmt
        .query_map([], |r| {
            let cid: i64 = r.get(0)?;
            let id_in_game: i64 = r.get::<_, Option<i64>>(1)?.unwrap_or(0);
            let name: String = r.get::<_, Option<String>>(2)?.unwrap_or_default();
            let ctype: String = r.get::<_, Option<String>>(3)?.unwrap_or_default();
            let is_player: bool = r.get::<_, Option<bool>>(4)?.unwrap_or(false);
            let is_other: bool = r.get::<_, Option<bool>>(5)?.unwrap_or(false);
            let contact: Option<i64> = r.get(6)?;
            let has_met = is_player || contact.is_some();
            let hidden = (is_other && settings.hide_other_players)
                || (!has_met && !settings.show_everything);
            Ok(CountryInfo {
                country_id: cid,
                id_in_game,
                name,
                is_player,
                hidden,
                override_vis: settings.show_everything && !hidden,
                keep: settings.show_all_country_types || ctype == "default",
            })
        })
        .map_err(|e| format!("query country: {e}"))?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(|e| format!("read country: {e}"))?);
    }
    Ok(out)
}

fn join_i64(ids: &[i64]) -> String {
    let mut s = String::with_capacity(ids.len() * 8);
    let mut b = itoa::Buffer::new();
    for (idx, &v) in ids.iter().enumerate() {
        if idx > 0 {
            s.push(',');
        }
        s.push_str(b.format(v));
    }
    s
}

fn fee_at(schedule: &[(i64, f64)], day: i64) -> f64 {
    let mut current = 0.3;
    for &(start, fee) in schedule {
        if start > day {
            break;
        }
        current = fee;
    }
    current
}

fn compute_country_plots(
    conn: &Connection,
    gs_ids: &[i64],
    gs_id_list: &str,
    dates: &[i64],
    index_of: &FxHashMap<i64, usize>,
    countries: &FxHashMap<i64, &CountryInfo>,
    items: &[(&PlotSpecInput, &str, u8)],
) -> Result<Vec<ComputedPlot>, String> {
    if gs_ids.is_empty() || items.is_empty() {
        return Ok(items
            .iter()
            .map(|(spec, _, _)| ComputedPlot {
                plot_id: spec.plot_id.clone(),
                plot_kind: "country".to_string(),
                is_line: spec.style == "line",
                default: f64::NAN,
                dates: Vec::new(),
                keys: Vec::new(),
                values: Vec::new(),
            })
            .collect());
    }

    let mut exprs: Vec<&str> = Vec::new();
    let mut expr_idx: FxHashMap<&str, usize> = FxHashMap::default();
    for &(_, sql, _) in items {
        if !ALLOWED_COUNTRY_SQL.contains(&sql) {
            return Err(format!("unsupported country metric SQL: {sql}"));
        }
        if !expr_idx.contains_key(sql) {
            expr_idx.insert(sql, exprs.len());
            exprs.push(sql);
        }
    }

    let mut cols = String::new();
    for (i, expr) in exprs.iter().enumerate() {
        if i > 0 {
            cols.push_str(", ");
        }
        cols.push_str(expr);
        cols.push_str(" AS m");
        cols.push_str(&i.to_string());
    }

    let sql = format!(
        "SELECT cd.game_state_id, cd.country_id, cd.attitude_towards_player, \
                cd.has_research_agreement_with_player, cd.has_sensor_link_with_player, \
                cd.has_defensive_pact_with_player, cd.has_federation_with_player, {cols} \
         FROM country_data cd WHERE cd.game_state_id IN ({gs_id_list}) \
         ORDER BY cd.game_state_id, cd.country_data_id"
    );

    let m_count = exprs.len();
    let n = dates.len();

    struct CountryRow {
        gs_idx: usize,
        country_id: i64,
        attitude: Option<String>,
        research: bool,
        sensor: bool,
        pact: bool,
        fed: bool,
        vals: Vec<Option<f64>>,
    }

    let mut rows: Vec<CountryRow> = Vec::new();
    {
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| format!("prepare country_plots: {e}"))?;
        let mut q = stmt
            .query([])
            .map_err(|e| format!("query country_plots: {e}"))?;
        while let Some(r) = q.next().map_err(|e| format!("row country_plots: {e}"))? {
            let gs_id: i64 = r.get(0).map_err(|e| e.to_string())?;
            let Some(&gs_idx) = index_of.get(&gs_id) else {
                continue;
            };
            let cid: i64 = r.get(1).map_err(|e| e.to_string())?;
            let Some(info) = countries.get(&cid) else {
                continue;
            };
            if !info.keep {
                continue;
            }
            let mut vals = Vec::with_capacity(m_count);
            for j in 0..m_count {
                vals.push(r.get::<_, Option<f64>>(7 + j).map_err(|e| e.to_string())?);
            }
            rows.push(CountryRow {
                gs_idx,
                country_id: cid,
                attitude: r.get::<_, Option<String>>(2).map_err(|e| e.to_string())?,
                research: r.get::<_, Option<bool>>(3).map_err(|e| e.to_string())?.unwrap_or(false),
                sensor: r.get::<_, Option<bool>>(4).map_err(|e| e.to_string())?.unwrap_or(false),
                pact: r.get::<_, Option<bool>>(5).map_err(|e| e.to_string())?.unwrap_or(false),
                fed: r.get::<_, Option<bool>>(6).map_err(|e| e.to_string())?.unwrap_or(false),
                vals,
            });
        }
    }

    ensure_sorted_by_key(&mut rows, |r| r.gs_idx);

    let mut plots: Vec<(Series, usize, u8)> = items
        .iter()
        .map(|&(spec, sql, cat)| {
            (
                Series::new(spec, "country".to_string(), n, f64::NAN),
                expr_idx[sql],
                cat,
            )
        })
        .collect();

    for row in rows {
        let info = countries[&row.country_id];
        let visible = if info.override_vis || info.is_player {
            [true, true, true, true]
        } else {
            let att = row.attitude.as_deref();
            [
                matches!(att, Some(a) if a != "unknown"),
                row.research || att.is_some_and(is_technology_attitude),
                row.sensor || att.is_some_and(is_economy_attitude),
                row.sensor
                    || att.is_some_and(|a| is_military_attitude(a) || row.pact || row.fed),
            ]
        };
        let key = TraceKey::Country(info.id_in_game);
        let i = row.gs_idx;
        for (series, col_idx, cat) in &mut plots {
            if !visible[*cat as usize] {
                continue;
            }
            if let Some(val) = row.vals[*col_idx] {
                series.present[i] = true;
                series.add(i, key.clone(), val);
            }
        }
    }

    Ok(plots.into_iter().map(|(s, _, _)| s.finish(dates)).collect())
}

struct PerspRow {
    gs_idx: usize,
    cd_id: i64,
    net_physics: f64,
    net_society: f64,
    net_engineering: f64,
    frigates: f64,
    corvettes: f64,
    destroyers: f64,
    cruisers: f64,
    battleships: f64,
    titans: f64,
    colossi: f64,
    has_galactic_market_access: bool,
}

fn load_perspective_rows(
    conn: &Connection,
    country_id: i64,
    gs_id_list: &str,
    index_of: &FxHashMap<i64, usize>,
) -> Result<(Vec<PerspRow>, FxHashMap<i64, usize>), String> {
    let sql = format!(
        "SELECT cd.game_state_id, cd.country_data_id, \
                cd.net_physics_research, cd.net_society_research, cd.net_engineering_research, \
                cd.ship_count_frigate, cd.ship_count_corvette, cd.ship_count_destroyer, \
                cd.ship_count_cruiser, cd.ship_count_battleship, cd.ship_count_titan, \
                cd.ship_count_colossus, cd.has_galactic_market_access \
         FROM country_data cd \
         WHERE cd.country_id = ?1 AND cd.game_state_id IN ({gs_id_list}) \
         ORDER BY cd.game_state_id, cd.country_data_id"
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|e| format!("prepare perspective: {e}"))?;
    let mut rows = stmt
        .query([country_id])
        .map_err(|e| format!("query perspective: {e}"))?;
    let mut out: Vec<PerspRow> = Vec::new();
    let mut seen: FxHashSet<usize> = FxHashSet::default();
    let mut index_of_cd: FxHashMap<i64, usize> = FxHashMap::default();
    while let Some(r) = rows.next().map_err(|e| format!("row perspective: {e}"))? {
        let gs_id: i64 = r.get(0).map_err(|e| e.to_string())?;
        let Some(&gs_idx) = index_of.get(&gs_id) else {
            continue;
        };
        if !seen.insert(gs_idx) {
            continue; // first row of the country in a gamestate wins
        }
        let cd_id: i64 = r.get(1).map_err(|e| e.to_string())?;
        index_of_cd.insert(cd_id, gs_idx);
        out.push(PerspRow {
            gs_idx,
            cd_id,
            net_physics: r.get::<_, Option<f64>>(2).map_err(|e| e.to_string())?.unwrap_or(f64::NAN),
            net_society: r.get::<_, Option<f64>>(3).map_err(|e| e.to_string())?.unwrap_or(f64::NAN),
            net_engineering: r.get::<_, Option<f64>>(4).map_err(|e| e.to_string())?.unwrap_or(f64::NAN),
            frigates: r.get::<_, Option<f64>>(5).map_err(|e| e.to_string())?.unwrap_or(0.0),
            corvettes: r.get::<_, Option<f64>>(6).map_err(|e| e.to_string())?.unwrap_or(0.0),
            destroyers: r.get::<_, Option<f64>>(7).map_err(|e| e.to_string())?.unwrap_or(0.0),
            cruisers: r.get::<_, Option<f64>>(8).map_err(|e| e.to_string())?.unwrap_or(0.0),
            battleships: r.get::<_, Option<f64>>(9).map_err(|e| e.to_string())?.unwrap_or(0.0),
            titans: r.get::<_, Option<f64>>(10).map_err(|e| e.to_string())?.unwrap_or(0.0),
            colossi: r.get::<_, Option<f64>>(11).map_err(|e| e.to_string())?.unwrap_or(0.0),
            has_galactic_market_access: r
                .get::<_, Option<bool>>(12)
                .map_err(|e| e.to_string())?
                .unwrap_or(false),
        });
    }
    Ok((out, index_of_cd))
}

fn compute_budget_plots(
    conn: &Connection,
    cd_list: &str,
    index_of_cd: &FxHashMap<i64, usize>,
    dates: &[i64],
    items: &[(&PlotSpecInput, &str)],
) -> Result<Vec<ComputedPlot>, String> {
    let mut columns: Vec<&str> = Vec::new();
    for &(_, col) in items {
        if !ALLOWED_BUDGET_COLS.contains(&col) {
            return Err(format!("unsupported budget column: {col}"));
        }
        if !columns.contains(&col) {
            columns.push(col);
        }
    }
    columns.sort_unstable();
    let col_sql = columns
        .iter()
        .map(|c| format!("bi.{c}"))
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "SELECT bi.country_data_id, sd.text, {col_sql} FROM budget_item bi \
         JOIN shared_description sd ON sd.description_id = bi.budget_item_description_id \
         WHERE bi.country_data_id IN ({cd_list}) \
         ORDER BY bi.country_data_id, bi.budget_item_id"
    );

    let c_count = columns.len();
    struct BRow {
        gs_idx: usize,
        key: String,
        vals: Vec<Option<f64>>,
    }
    let mut rows: Vec<BRow> = Vec::new();
    {
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| format!("prepare budget: {e}"))?;
        let mut q = stmt.query([]).map_err(|e| format!("query budget: {e}"))?;
        while let Some(r) = q.next().map_err(|e| format!("row budget: {e}"))? {
            let cd_id: i64 = r.get(0).map_err(|e| e.to_string())?;
            let Some(&gs_idx) = index_of_cd.get(&cd_id) else {
                continue;
            };
            let key: String = r.get::<_, Option<String>>(1).map_err(|e| e.to_string())?.unwrap_or_default();
            let mut vals = Vec::with_capacity(c_count);
            for j in 0..c_count {
                vals.push(r.get::<_, Option<f64>>(2 + j).map_err(|e| e.to_string())?);
            }
            rows.push(BRow { gs_idx, key, vals });
        }
    }
    ensure_sorted_by_key(&mut rows, |r| r.gs_idx);

    let n = dates.len();
    let mut plots: Vec<(Series, usize)> = items
        .iter()
        .map(|&(spec, col)| {
            let idx = columns.iter().position(|&c| c == col).unwrap();
            (Series::new(spec, "budget".to_string(), n, 0.0), idx)
        })
        .collect();
    let mut has_items: Vec<bool> = vec![false; n];
    for row in rows {
        let i = row.gs_idx;
        has_items[i] = true;
        let key = TraceKey::Str(row.key);
        for (series, col_idx) in &mut plots {
            match row.vals[*col_idx] {
                Some(v) if v != 0.0 => series.add(i, key.clone(), v),
                _ => continue,
            }
        }
    }
    for (series, _) in &mut plots {
        for (i, &present) in has_items.iter().enumerate() {
            if present {
                series.present[i] = true;
            }
        }
    }
    Ok(plots.into_iter().map(|(s, _)| s.finish(dates)).collect())
}

fn compute_pop_plots(
    conn: &Connection,
    cd_list: &str,
    index_of_cd: &FxHashMap<i64, usize>,
    dates: &[i64],
    table: &str,
    items: &[(&PlotSpecInput, &str, bool)],
) -> Result<Vec<ComputedPlot>, String> {
    let mut columns: Vec<&str> = Vec::new();
    for &(_, col, _) in items {
        if !ALLOWED_POP_COLS.contains(&col) {
            return Err(format!("unsupported pop column: {col}"));
        }
        if !columns.contains(&col) {
            columns.push(col);
        }
    }
    columns.sort_unstable();
    let col_sql = columns
        .iter()
        .map(|c| format!("p.{c}"))
        .collect::<Vec<_>>()
        .join(", ");

    let (sql, key_width) = match table {
        "species" => (
            format!(
                "SELECT p.country_data_id, k.species_name, k.species_id_in_game, {col_sql} \
                 FROM popstats_species p JOIN species k ON k.species_id = p.species_id \
                 WHERE p.country_data_id IN ({cd_list}) ORDER BY p.rowid"
            ),
            2usize,
        ),
        "faction" => (
            format!(
                "SELECT p.country_data_id, k.faction_name, {col_sql} \
                 FROM popstats_faction p JOIN political_faction k ON k.faction_id = p.faction_id \
                 WHERE p.country_data_id IN ({cd_list}) ORDER BY p.rowid"
            ),
            1usize,
        ),
        "job" => (
            format!(
                "SELECT p.country_data_id, k.text, {col_sql} \
                 FROM popstats_job p JOIN shared_description k ON k.description_id = p.job_description_id \
                 WHERE p.country_data_id IN ({cd_list}) ORDER BY p.rowid"
            ),
            1usize,
        ),
        "stratum" => (
            format!(
                "SELECT p.country_data_id, k.text, {col_sql} \
                 FROM popstats_stratum p JOIN shared_description k ON k.description_id = p.stratum_description_id \
                 WHERE p.country_data_id IN ({cd_list}) ORDER BY p.rowid"
            ),
            1usize,
        ),
        "ethos" => (
            format!(
                "SELECT p.country_data_id, k.text, {col_sql} \
                 FROM popstats_ethos p JOIN shared_description k ON k.description_id = p.ethos_description_id \
                 WHERE p.country_data_id IN ({cd_list}) ORDER BY p.rowid"
            ),
            1usize,
        ),
        "planet" => (
            format!(
                "SELECT p.countrydata_id, k.planet_name, k.planet_id_in_game, {col_sql} \
                 FROM planetstats p JOIN planet k ON k.planet_id = p.planet_id \
                 WHERE p.countrydata_id IN ({cd_list}) ORDER BY p.rowid"
            ),
            2usize,
        ),
        other => return Err(format!("unsupported pop table: {other}")),
    };

    let c_count = columns.len();
    struct PRow {
        gs_idx: usize,
        key: TraceKey,
        vals: Vec<Option<f64>>,
    }
    let mut rows: Vec<PRow> = Vec::new();
    {
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| format!("prepare pop {table}: {e}"))?;
        let mut q = stmt
            .query([])
            .map_err(|e| format!("query pop {table}: {e}"))?;
        while let Some(r) = q.next().map_err(|e| format!("row pop {table}: {e}"))? {
            let cd_id: i64 = r.get(0).map_err(|e| e.to_string())?;
            let Some(&gs_idx) = index_of_cd.get(&cd_id) else {
                continue;
            };
            let key = match table {
                "species" => TraceKey::Species(
                    r.get::<_, Option<String>>(1).map_err(|e| e.to_string())?.unwrap_or_default(),
                    r.get::<_, Option<i64>>(2).map_err(|e| e.to_string())?.unwrap_or(0),
                ),
                "planet" => TraceKey::Planet(
                    r.get::<_, Option<String>>(1).map_err(|e| e.to_string())?.unwrap_or_default(),
                    r.get::<_, Option<i64>>(2).map_err(|e| e.to_string())?.unwrap_or(0),
                ),
                "faction" => TraceKey::Faction(
                    r.get::<_, Option<String>>(1).map_err(|e| e.to_string())?.unwrap_or_default(),
                ),
                _ => TraceKey::Str(
                    r.get::<_, Option<String>>(1).map_err(|e| e.to_string())?.unwrap_or_default(),
                ),
            };
            let mut vals = Vec::with_capacity(c_count);
            for j in 0..c_count {
                vals.push(r.get::<_, Option<f64>>(1 + key_width + j).map_err(|e| e.to_string())?);
            }
            rows.push(PRow { gs_idx, key, vals });
        }
    }
    ensure_sorted_by_key(&mut rows, |r| r.gs_idx);

    let n = dates.len();
    let mut plots: Vec<(Series, usize)> = items
        .iter()
        .map(|&(spec, col, zero_def)| {
            let idx = columns.iter().position(|&c| c == col).unwrap();
            let default = if zero_def { 0.0 } else { f64::NAN };
            (Series::new(spec, table.to_string(), n, default), idx)
        })
        .collect();
    let mut has_rows = vec![false; n];
    for row in rows {
        let i = row.gs_idx;
        has_rows[i] = true;
        for (series, col_idx) in &mut plots {
            if let Some(v) = row.vals[*col_idx] {
                series.add(i, row.key.clone(), v);
            }
        }
    }
    for (series, _) in &mut plots {
        for (i, &present) in has_rows.iter().enumerate() {
            if present {
                series.present[i] = true;
            }
        }
    }
    Ok(plots.into_iter().map(|(s, _)| s.finish(dates)).collect())
}

fn compute_research_plots(
    persp_rows: &[PerspRow],
    dates: &[i64],
    items: &[&PlotSpecInput],
) -> Vec<ComputedPlot> {
    let n = dates.len();
    items
        .iter()
        .map(|&spec| {
            let mut series = Series::new(spec, "science".to_string(), n, 0.0);
            for row in persp_rows {
                let i = row.gs_idx;
                series.present[i] = true;
                series.add(i, TraceKey::Str("Physics".to_string()), row.net_physics);
                series.add(i, TraceKey::Str("Society".to_string()), row.net_society);
                series.add(
                    i,
                    TraceKey::Str("Engineering".to_string()),
                    row.net_engineering,
                );
            }
            series.finish(dates)
        })
        .collect()
}

fn compute_fleet_plots(
    persp_rows: &[PerspRow],
    dates: &[i64],
    items: &[&PlotSpecInput],
) -> Vec<ComputedPlot> {
    let n = dates.len();
    items
        .iter()
        .map(|&spec| {
            let mut series = Series::new(spec, "fleet".to_string(), n, 0.0);
            for row in persp_rows {
                let i = row.gs_idx;
                series.present[i] = true;
                series.add(i, TraceKey::Str("frigates".to_string()), row.frigates);
                series.add(i, TraceKey::Str("corvettes".to_string()), row.corvettes);
                series.add(i, TraceKey::Str("destroyers".to_string()), row.destroyers * 2.0);
                series.add(i, TraceKey::Str("cruisers".to_string()), row.cruisers * 4.0);
                series.add(
                    i,
                    TraceKey::Str("battleships".to_string()),
                    row.battleships * 8.0,
                );
                series.add(i, TraceKey::Str("titans".to_string()), row.titans * 16.0);
                series.add(i, TraceKey::Str("colossi".to_string()), row.colossi * 32.0);
            }
            series.finish(dates)
        })
        .collect()
}

fn compute_market_plots(
    conn: &Connection,
    persp_rows: &[PerspRow],
    gs_id_list: &str,
    index_of: &FxHashMap<i64, usize>,
    index_of_cd: &FxHashMap<i64, usize>,
    dates: &[i64],
    settings: &GraphSettings,
    items: &[(&PlotSpecInput, &str, f64, i64)],
) -> Result<Vec<ComputedPlot>, String> {
    let any_galactic = persp_rows.iter().any(|r| r.has_galactic_market_access);
    let mut galactic: FxHashMap<(usize, i64), (i64, Option<f64>)> = FxHashMap::default();
    if any_galactic && !gs_id_list.is_empty() {
        let sql = format!(
            "SELECT game_state_id, resource_index, availability, fluctuation \
             FROM galactic_market_resource WHERE game_state_id IN ({gs_id_list}) \
             ORDER BY galactic_market_resource_id"
        );
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| format!("prepare galactic_market: {e}"))?;
        let mut q = stmt
            .query([])
            .map_err(|e| format!("query galactic_market: {e}"))?;
        while let Some(r) = q.next().map_err(|e| e.to_string())? {
            let gs_id: i64 = r.get(0).map_err(|e| e.to_string())?;
            let Some(&gs_idx) = index_of.get(&gs_id) else {
                continue;
            };
            let res_idx: i64 = r.get::<_, Option<i64>>(1).map_err(|e| e.to_string())?.unwrap_or(-1);
            let avail: i64 = r.get::<_, Option<i64>>(2).map_err(|e| e.to_string())?.unwrap_or(0);
            let fluct: Option<f64> = r.get(3).map_err(|e| e.to_string())?;
            galactic.entry((gs_idx, res_idx)).or_insert((avail, fluct));
        }
    }

    let internal_cds: Vec<i64> = persp_rows
        .iter()
        .filter(|r| !r.has_galactic_market_access)
        .map(|r| r.cd_id)
        .collect();
    let mut internal: FxHashMap<(usize, String), Option<f64>> = FxHashMap::default();
    if !internal_cds.is_empty() {
        let int_list = join_i64(&internal_cds);
        let sql = format!(
            "SELECT m.country_data_id, sd.text, m.fluctuation FROM internal_market_resource m \
             JOIN shared_description sd ON sd.description_id = m.resource_name_id \
             WHERE m.country_data_id IN ({int_list}) ORDER BY m.internal_market_resource_id"
        );
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| format!("prepare internal_market: {e}"))?;
        let mut q = stmt
            .query([])
            .map_err(|e| format!("query internal_market: {e}"))?;
        while let Some(r) = q.next().map_err(|e| e.to_string())? {
            let cd_id: i64 = r.get(0).map_err(|e| e.to_string())?;
            let Some(&gs_idx) = index_of_cd.get(&cd_id) else {
                continue;
            };
            let name: String = r.get::<_, Option<String>>(1).map_err(|e| e.to_string())?.unwrap_or_default();
            let fluct: Option<f64> = r.get(2).map_err(|e| e.to_string())?;
            internal.entry((gs_idx, name)).or_insert(fluct);
        }
    }

    let n = dates.len();
    let mut out = Vec::with_capacity(items.len());
    for &(spec, res_name, source_base_price, res_idx) in items {
        let mut series = Series::new(spec, format!("market:{res_name}"), n, f64::NAN);
        let base_key = TraceKey::Str(format!("{res_name}_base_price"));
        let buy_key = TraceKey::Str(format!("{res_name}_buy_price"));
        let sell_key = TraceKey::Str(format!("{res_name}_sell_price"));
        let gal_key = TraceKey::Str(GALACTIC_MARKET_KEY.to_string());
        let int_key = TraceKey::Str(INTERNAL_MARKET_KEY.to_string());

        for row in persp_rows {
            let i = row.gs_idx;
            series.present[i] = true;
            let fee = fee_at(&settings.market_fee_schedule, dates[i]);
            let (base_price, fluctuation, gal_ind, int_ind) = if row.has_galactic_market_access {
                let Some(&(avail, Some(fluct))) = galactic.get(&(i, res_idx)) else {
                    continue;
                };
                if avail == 0 {
                    continue;
                }
                (source_base_price, fluct, MARKET_INDICATOR_VALUE, f64::NAN)
            } else {
                let Some(Some(cfg_base)) = settings.configured_market_base_prices.get(res_name)
                else {
                    continue;
                };
                let default_fluct = if is_always_tradeable(res_name) {
                    Some(0.0)
                } else {
                    None
                };
                let fluct_opt = match internal.get(&(i, res_name.to_string())) {
                    Some(v) => *v,
                    None => default_fluct,
                };
                let Some(fluct) = fluct_opt else {
                    continue;
                };
                (*cfg_base, fluct, f64::NAN, MARKET_INDICATOR_VALUE)
            };
            let price = base_price * (1.0 + fluctuation / 100.0);
            let buy = price * (1.0 + fee);
            let sell = price * (1.0 - fee);
            series.add(i, base_key.clone(), price);
            if buy != sell {
                series.add(i, buy_key.clone(), buy);
                series.add(i, sell_key.clone(), sell);
            }
            series.add(i, gal_key.clone(), gal_ind);
            series.add(i, int_key.clone(), int_ind);
        }
        out.push(series.finish(dates));
    }
    Ok(out)
}

/// Compute all requested plot fragments inside a single read-only SQLite snapshot transaction.
pub fn compute_graph_batch(
    db_path: &str,
    settings: &GraphSettings,
    perspective: Option<i64>,
    specs: &[PlotSpecInput],
) -> Result<PlotBatch, String> {
    let conn = open_readonly(db_path).map_err(|e| format!("open graph db: {e}"))?;
    let tx = conn
        .unchecked_transaction()
        .map_err(|e| format!("begin graph tx: {e}"))?;

    // Load ordered gamestates and thin with exact power-of-two sampling.
    let mut all_gs: Vec<(i64, i64)> = Vec::new();
    {
        let mut stmt = tx
            .prepare_cached("SELECT gamestate_id, date FROM gamestate ORDER BY date, gamestate_id")
            .map_err(|e| format!("prepare gamestate: {e}"))?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))
            .map_err(|e| format!("query gamestate: {e}"))?;
        for r in rows {
            all_gs.push(r.map_err(|e| format!("read gamestate: {e}"))?);
        }
    }

    let picked = sample_indices(all_gs.len(), settings.time_resolution);
    let mut gs_ids = Vec::with_capacity(picked.len());
    let mut dates = Vec::with_capacity(picked.len());
    let mut index_of: FxHashMap<i64, usize> =
        FxHashMap::with_capacity_and_hasher(picked.len(), Default::default());
    for (out_idx, &src_idx) in picked.iter().enumerate() {
        let (gs_id, d) = all_gs[src_idx];
        gs_ids.push(gs_id);
        dates.push(d);
        index_of.insert(gs_id, out_idx);
    }
    let gs_id_list = join_i64(&gs_ids);

    let country_vec = load_countries(&tx, settings)?;
    let country_by_id: FxHashMap<i64, &CountryInfo> =
        country_vec.iter().map(|c| (c.country_id, c)).collect();
    let mut country_names: FxHashMap<i64, String> = FxHashMap::default();
    for c in &country_vec {
        country_names.insert(c.id_in_game, c.name.clone());
    }

    let mut country_items: Vec<(&PlotSpecInput, &str, u8)> = Vec::new();
    let mut budget_items: Vec<(&PlotSpecInput, &str)> = Vec::new();
    let mut pop_groups: FxHashMap<&str, Vec<(&PlotSpecInput, &str, bool)>> = FxHashMap::default();
    let mut science_items: Vec<&PlotSpecInput> = Vec::new();
    let mut fleet_items: Vec<&PlotSpecInput> = Vec::new();
    let mut market_items: Vec<(&PlotSpecInput, &str, f64, i64)> = Vec::new();

    for spec in specs {
        match &spec.source {
            PlotSourceSpec::CountryMetric { sql, category } => {
                country_items.push((spec, sql.as_str(), *category));
            }
            PlotSourceSpec::BudgetByItem { column } => {
                budget_items.push((spec, column.as_str()));
            }
            PlotSourceSpec::PopStats {
                table,
                column,
                zero_default,
            } => {
                pop_groups
                    .entry(table.as_str())
                    .or_default()
                    .push((spec, column.as_str(), *zero_default));
            }
            PlotSourceSpec::ScienceByField => science_items.push(spec),
            PlotSourceSpec::FleetComposition => fleet_items.push(spec),
            PlotSourceSpec::MarketPrice {
                resource_name,
                base_price,
                resource_index,
            } => {
                market_items.push((spec, resource_name.as_str(), *base_price, *resource_index));
            }
        }
    }

    let mut plots: Vec<ComputedPlot> = Vec::with_capacity(specs.len());
    if !country_items.is_empty() {
        plots.extend(compute_country_plots(
            &tx,
            &gs_ids,
            &gs_id_list,
            &dates,
            &index_of,
            &country_by_id,
            &country_items,
        )?);
    }

    let need_persp = !budget_items.is_empty()
        || !pop_groups.is_empty()
        || !science_items.is_empty()
        || !fleet_items.is_empty()
        || !market_items.is_empty();

    if need_persp {
        let persp_country = country_vec.iter().find(|c| {
            !c.hidden
                && match perspective {
                    None => c.is_player,
                    Some(ig) => c.id_in_game == ig,
                }
        });

        let persp_data = if let (Some(pc), false) = (persp_country, gs_ids.is_empty()) {
            let (rows, idx_cd) = load_perspective_rows(&tx, pc.country_id, &gs_id_list, &index_of)?;
            if rows.is_empty() {
                None
            } else {
                let cd_ids: Vec<i64> = rows.iter().map(|r| r.cd_id).collect();
                let cd_list = join_i64(&cd_ids);
                Some((rows, idx_cd, cd_list))
            }
        } else {
            None
        };

        if let Some((persp_rows, index_of_cd, cd_list)) = persp_data {
            if !budget_items.is_empty() {
                plots.extend(compute_budget_plots(
                    &tx,
                    &cd_list,
                    &index_of_cd,
                    &dates,
                    &budget_items,
                )?);
            }
            // Iterate in deterministic order for clean debugging/tests.
            let mut tables: Vec<&str> = pop_groups.keys().copied().collect();
            tables.sort_unstable();
            for tbl in tables {
                let items = &pop_groups[tbl];
                plots.extend(compute_pop_plots(
                    &tx,
                    &cd_list,
                    &index_of_cd,
                    &dates,
                    tbl,
                    items,
                )?);
            }
            if !science_items.is_empty() {
                plots.extend(compute_research_plots(&persp_rows, &dates, &science_items));
            }
            if !fleet_items.is_empty() {
                plots.extend(compute_fleet_plots(&persp_rows, &dates, &fleet_items));
            }
            if !market_items.is_empty() {
                plots.extend(compute_market_plots(
                    &tx,
                    &persp_rows,
                    &gs_id_list,
                    &index_of,
                    &index_of_cd,
                    &dates,
                    settings,
                    &market_items,
                )?);
            }
        }
    }

    Ok(PlotBatch {
        plots,
        country_names,
    })
}

impl PlotBatch {
    /// Collect all unique trace keys that need Python-side name/color/i18n resolution.
    pub fn needed_keys(&self) -> NeededKeys {
        let mut out = NeededKeys::default();
        let mut seen_c: FxHashSet<i64> = FxHashSet::default();
        let mut seen_sp: FxHashSet<(String, i64)> = FxHashSet::default();
        let mut seen_pl: FxHashSet<(String, i64)> = FxHashSet::default();
        let mut seen_fa: FxHashSet<String> = FxHashSet::default();
        let mut seen_st: FxHashSet<(String, String)> = FxHashSet::default();

        for p in &self.plots {
            if p.dates.is_empty() {
                continue;
            }
            for k in &p.keys {
                match k {
                    TraceKey::Country(ig) => {
                        if seen_c.insert(*ig) {
                            let name = self.country_names.get(ig).cloned().unwrap_or_default();
                            out.countries.push((*ig, name));
                        }
                    }
                    TraceKey::Species(raw, ig) => {
                        let pair = (raw.clone(), *ig);
                        if seen_sp.insert(pair.clone()) {
                            out.species.push(pair);
                        }
                    }
                    TraceKey::Planet(raw, ig) => {
                        let pair = (raw.clone(), *ig);
                        if seen_pl.insert(pair.clone()) {
                            out.planets.push(pair);
                        }
                    }
                    TraceKey::Faction(raw) => {
                        if seen_fa.insert(raw.clone()) {
                            out.factions.push(raw.clone());
                        }
                    }
                    TraceKey::Str(s) => {
                        let pair = (p.plot_kind.clone(), s.clone());
                        if seen_st.insert(pair.clone()) {
                            out.strings.push(pair);
                        }
                    }
                }
            }
        }
        out
    }

    /// Encode each computed plot to compact UTF-8 JSON bytes matching `graph_data._build_fragment`.
    pub fn encode_fragments(
        &self,
        plot_meta: &FxHashMap<String, PlotMeta>,
        trace_meta: &TraceMetadata,
    ) -> FxHashMap<String, Vec<u8>> {
        let mut result: FxHashMap<String, Vec<u8>> =
            FxHashMap::with_capacity_and_hasher(self.plots.len(), Default::default());

        for plot in &self.plots {
            if plot.dates.is_empty() {
                result.insert(plot.plot_id.clone(), Vec::new());
                continue;
            }
            let Some(meta) = plot_meta.get(&plot.plot_id) else {
                result.insert(plot.plot_id.clone(), Vec::new());
                continue;
            };

            // Resolve trace keys and merge rare collisions when two raw names render identically.
            enum OutKey<'a> {
                Int(i64),
                Str(&'a str),
            }
            struct MergedTrace<'a> {
                key: OutKey<'a>,
                name: &'a str,
                color: &'a str,
                vals: Vec<Option<f64>>,
            }
            let mut merged: Vec<MergedTrace<'_>> = Vec::with_capacity(plot.keys.len());
            let mut seen_str_key: FxHashMap<&str, usize> = FxHashMap::default();
            let mut seen_int_key: FxHashMap<i64, usize> = FxHashMap::default();

            for (t_idx, raw_key) in plot.keys.iter().enumerate() {
                let row = &plot.values[t_idx];
                match raw_key {
                    TraceKey::Country(ig) => {
                        let Some((label, color)) = trace_meta.countries.get(ig) else {
                            continue;
                        };
                        if let Some(&pos) = seen_int_key.get(ig) {
                            for (dst, &src) in merged[pos].vals.iter_mut().zip(row.iter()) {
                                if dst.is_none() {
                                    *dst = src;
                                }
                            }
                        } else {
                            seen_int_key.insert(*ig, merged.len());
                            merged.push(MergedTrace {
                                key: OutKey::Int(*ig),
                                name: label.as_str(),
                                color: color.as_str(),
                                vals: row.clone(),
                            });
                        }
                    }
                    TraceKey::Species(raw, ig) => {
                        let Some((rkey, label, color)) =
                            trace_meta.species.get(&(raw.clone(), *ig))
                        else {
                            continue;
                        };
                        if let Some(&pos) = seen_str_key.get(rkey.as_str()) {
                            for (dst, &src) in merged[pos].vals.iter_mut().zip(row.iter()) {
                                if dst.is_none() {
                                    *dst = src;
                                }
                            }
                        } else {
                            seen_str_key.insert(rkey.as_str(), merged.len());
                            merged.push(MergedTrace {
                                key: OutKey::Str(rkey.as_str()),
                                name: label.as_str(),
                                color: color.as_str(),
                                vals: row.clone(),
                            });
                        }
                    }
                    TraceKey::Planet(raw, ig) => {
                        let Some((rkey, label, color)) =
                            trace_meta.planets.get(&(raw.clone(), *ig))
                        else {
                            continue;
                        };
                        if let Some(&pos) = seen_str_key.get(rkey.as_str()) {
                            for (dst, &src) in merged[pos].vals.iter_mut().zip(row.iter()) {
                                if dst.is_none() {
                                    *dst = src;
                                }
                            }
                        } else {
                            seen_str_key.insert(rkey.as_str(), merged.len());
                            merged.push(MergedTrace {
                                key: OutKey::Str(rkey.as_str()),
                                name: label.as_str(),
                                color: color.as_str(),
                                vals: row.clone(),
                            });
                        }
                    }
                    TraceKey::Faction(raw) => {
                        let Some((rkey, label, color)) = trace_meta.factions.get(raw) else {
                            continue;
                        };
                        if let Some(&pos) = seen_str_key.get(rkey.as_str()) {
                            for (dst, &src) in merged[pos].vals.iter_mut().zip(row.iter()) {
                                if dst.is_none() {
                                    *dst = src;
                                }
                            }
                        } else {
                            seen_str_key.insert(rkey.as_str(), merged.len());
                            merged.push(MergedTrace {
                                key: OutKey::Str(rkey.as_str()),
                                name: label.as_str(),
                                color: color.as_str(),
                                vals: row.clone(),
                            });
                        }
                    }
                    TraceKey::Str(s) => {
                        let Some((label, color)) =
                            trace_meta.strings.get(&(plot.plot_kind.clone(), s.clone()))
                        else {
                            continue;
                        };
                        if let Some(&pos) = seen_str_key.get(s.as_str()) {
                            for (dst, &src) in merged[pos].vals.iter_mut().zip(row.iter()) {
                                if dst.is_none() {
                                    *dst = src;
                                }
                            }
                        } else {
                            seen_str_key.insert(s.as_str(), merged.len());
                            merged.push(MergedTrace {
                                key: OutKey::Str(s.as_str()),
                                name: label.as_str(),
                                color: color.as_str(),
                                vals: row.clone(),
                            });
                        }
                    }
                }
            }

            let mut kept: Vec<&MergedTrace<'_>> = Vec::with_capacity(merged.len());
            for tr in &merged {
                let keep = if plot.is_line {
                    tr.vals.iter().any(|v| !v.unwrap_or(plot.default).is_nan())
                } else {
                    tr.vals.iter().any(|v| {
                        let x = v.unwrap_or(plot.default);
                        x != 0.0 && !x.is_nan()
                    })
                };
                if keep {
                    kept.push(tr);
                }
            }
            if kept.is_empty() {
                result.insert(plot.plot_id.clone(), Vec::new());
                continue;
            }

            let est_cap = 160 + plot.dates.len() * (6 + kept.len() * 6);
            let mut out = String::with_capacity(est_cap);
            out.push_str("{\"id\":");
            jw::string(&mut out, &plot.plot_id);
            out.push_str(",\"title\":");
            jw::string(&mut out, &meta.title);
            out.push_str(",\"style\":");
            jw::string(&mut out, &meta.style);
            out.push_str(",\"x_label\":");
            jw::string(&mut out, &meta.x_label);
            out.push_str(",\"y_label\":");
            jw::string(&mut out, &meta.y_label);
            out.push_str(",\"y_reversed\":");
            out.push_str(if meta.y_reversed { "true" } else { "false" });
            out.push_str(",\"x\":[");
            for (i, &d) in plot.dates.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                jw::int(&mut out, d);
            }
            out.push_str("],\"traces\":[");
            for (ti, tr) in kept.iter().enumerate() {
                if ti > 0 {
                    out.push(',');
                }
                out.push_str("{\"key\":");
                match tr.key {
                    OutKey::Int(v) => jw::int(&mut out, v),
                    OutKey::Str(s) => jw::string(&mut out, s),
                }
                out.push_str(",\"name\":");
                jw::string(&mut out, tr.name);
                out.push_str(",\"color\":");
                jw::string(&mut out, tr.color);
                out.push_str(",\"y\":[");
                for (i, v) in tr.vals.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    jw::plot_num(&mut out, v.unwrap_or(plot.default));
                }
                out.push_str("]}");
            }
            out.push_str("]}");
            result.insert(plot.plot_id.clone(), out.into_bytes());
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_graph_db() -> String {
        let path = std::env::temp_dir().join(format!(
            "sd_graph_test_{}_{}.db",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path_str = path.to_string_lossy().to_string();
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE gamestate (gamestate_id INTEGER PRIMARY KEY, date INTEGER);
            CREATE TABLE country (
                country_id INTEGER PRIMARY KEY,
                country_id_in_game INTEGER,
                country_name TEXT,
                country_type TEXT,
                is_player INTEGER,
                is_other_player INTEGER,
                first_player_contact_date INTEGER
            );
            CREATE TABLE country_data (
                country_data_id INTEGER PRIMARY KEY,
                country_id INTEGER,
                game_state_id INTEGER,
                attitude_towards_player TEXT,
                has_research_agreement_with_player INTEGER,
                has_sensor_link_with_player INTEGER,
                has_defensive_pact_with_player INTEGER,
                has_federation_with_player INTEGER,
                owned_planets REAL,
                net_energy REAL,
                net_physics_research REAL,
                net_society_research REAL,
                net_engineering_research REAL,
                ship_count_frigate REAL,
                ship_count_corvette REAL,
                ship_count_destroyer REAL,
                ship_count_cruiser REAL,
                ship_count_battleship REAL,
                ship_count_titan REAL,
                ship_count_colossus REAL,
                has_galactic_market_access INTEGER
            );
            CREATE TABLE shared_description (description_id INTEGER PRIMARY KEY, text TEXT);
            CREATE TABLE budget_item (
                budget_item_id INTEGER PRIMARY KEY,
                country_data_id INTEGER,
                budget_item_description_id INTEGER,
                net_energy REAL
            );
            CREATE TABLE galactic_market_resource (
                galactic_market_resource_id INTEGER PRIMARY KEY,
                game_state_id INTEGER,
                resource_index INTEGER,
                availability INTEGER,
                fluctuation REAL
            );
            CREATE TABLE internal_market_resource (
                internal_market_resource_id INTEGER PRIMARY KEY,
                country_data_id INTEGER,
                resource_name_id INTEGER,
                fluctuation REAL
            );
            INSERT INTO gamestate VALUES (1, 0), (2, 360);
            INSERT INTO country VALUES (1, 0, 'Player', 'default', 1, 0, 0);
            INSERT INTO country VALUES (2, 1, 'Friend', 'default', 0, 0, 0);
            INSERT INTO country VALUES (3, 2, 'Unmet', 'default', 0, 0, NULL);
            INSERT INTO country_data VALUES (10, 1, 1, 'is_player', 0, 0, 0, 0, 1, 10.5, 5, 6, 7, 1, 2, 1, 0, 0, 0, 0, 0);
            INSERT INTO country_data VALUES (11, 2, 1, 'unknown', 0, 0, 0, 0, 3, 20.0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0);
            INSERT INTO country_data VALUES (12, 3, 1, 'friendly', 0, 0, 0, 0, 9, 99.0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0);
            INSERT INTO country_data VALUES (20, 1, 2, 'is_player', 0, 0, 0, 0, 2, 12.25, 8, 9, 10, 0, 4, 0, 1, 0, 0, 0, 1);
            INSERT INTO country_data VALUES (21, 2, 2, 'friendly', 0, 0, 0, 0, 4, 25.0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0);
            INSERT INTO shared_description VALUES (1, 'pop_jobs'), (2, 'energy');
            INSERT INTO budget_item VALUES (1, 10, 1, 15.0), (2, 20, 1, 0.0);
            INSERT INTO internal_market_resource VALUES (1, 10, 2, 10.0);
            INSERT INTO galactic_market_resource VALUES (1, 2, 0, 1, 25.0);",
        )
        .unwrap();
        path_str
    }

    #[test]
    fn sample_indices_is_power_of_two_and_keeps_last() {
        assert_eq!(sample_indices(10, 0), (0..10).collect::<Vec<_>>());
        assert_eq!(sample_indices(10, 20), (0..10).collect::<Vec<_>>());
        for n in [101usize, 500, 1001, 4000] {
            let picked = sample_indices(n, 100);
            assert!(picked.len() <= 101);
            assert_eq!(picked[0], 0);
            assert_eq!(*picked.last().unwrap(), n - 1);
        }
        let a: FxHashSet<_> = sample_indices(1000, 100).into_iter().take_while(|&x| x < 999).collect();
        let b: FxHashSet<_> = sample_indices(1010, 100).into_iter().take_while(|&x| x < 1009).collect();
        assert!(a.is_subset(&b));
    }

    #[test]
    fn computes_visibility_budget_science_fleet_market_and_encodes_json() {
        let path = temp_graph_db();
        let mut cfg_prices = FxHashMap::default();
        cfg_prices.insert("energy".to_string(), Some(1.0));
        let settings = GraphSettings {
            show_everything: false,
            show_all_country_types: false,
            hide_other_players: true,
            time_resolution: 500,
            market_fee_schedule: vec![(0, 0.3)],
            configured_market_base_prices: cfg_prices,
        };
        let specs = vec![
            PlotSpecInput {
                plot_id: "planet-count".into(),
                style: "line".into(),
                source: PlotSourceSpec::CountryMetric {
                    sql: "cd.owned_planets".into(),
                    category: 0,
                },
            },
            PlotSpecInput {
                plot_id: "energy-budget".into(),
                style: "budget".into(),
                source: PlotSourceSpec::BudgetByItem {
                    column: "net_energy".into(),
                },
            },
            PlotSpecInput {
                plot_id: "empire-research-output".into(),
                style: "stacked".into(),
                source: PlotSourceSpec::ScienceByField,
            },
            PlotSpecInput {
                plot_id: "empire-fleet-composition".into(),
                style: "stacked".into(),
                source: PlotSourceSpec::FleetComposition,
            },
            PlotSpecInput {
                plot_id: "trade-price-energy".into(),
                style: "line".into(),
                source: PlotSourceSpec::MarketPrice {
                    resource_name: "energy".into(),
                    base_price: 1.0,
                    resource_index: 0,
                },
            },
        ];

        let batch = compute_graph_batch(&path, &settings, None, &specs).unwrap();
        let _ = std::fs::remove_file(&path);

        // Country 1 is hidden at date 0 (attitude='unknown') and visible at date 360 ('friendly').
        // Country 2 follows graph_data.py's per-row CountryData visibility rule (attitude='friendly' reveals it even with NULL contact).
        let planet = batch.plots.iter().find(|p| p.plot_id == "planet-count").unwrap();
        assert_eq!(
            planet.keys,
            vec![TraceKey::Country(0), TraceKey::Country(2), TraceKey::Country(1)]
        );
        assert_eq!(planet.values[2], vec![None, Some(4.0)]);

        // Encode JSON and verify integer keys for CountryMetric and string keys otherwise.
        let mut pmeta = FxHashMap::default();
        for s in &specs {
            pmeta.insert(
                s.plot_id.clone(),
                PlotMeta {
                    title: s.plot_id.clone(),
                    style: s.style.clone(),
                    x_label: "Year".into(),
                    y_label: "".into(),
                    y_reversed: false,
                },
            );
        }
        let mut tmeta = TraceMetadata::default();
        tmeta.countries.insert(0, ("Player (0)".into(), "#112233".into()));
        tmeta.countries.insert(1, ("Friend (1)".into(), "#445566".into()));
        tmeta.countries.insert(2, ("Unmet (2)".into(), "#778899".into()));
        tmeta.strings.insert(("budget".into(), "pop_jobs".into()), ("Pop jobs".into(), "#aa0000".into()));
        tmeta.strings.insert(("market:energy".into(), "energy_base_price".into()), ("Energy base price".into(), "#00aa00".into()));
        tmeta.strings.insert(("market:energy".into(), "energy_buy_price".into()), ("Energy buy price".into(), "#00bb00".into()));
        tmeta.strings.insert(("market:energy".into(), "energy_sell_price".into()), ("Energy sell price".into(), "#00cc00".into()));
        tmeta.strings.insert(("market:energy".into(), GALACTIC_MARKET_KEY.into()), ("Traded on galactic market".into(), "#ff0000".into()));
        tmeta.strings.insert(("market:energy".into(), INTERNAL_MARKET_KEY.into()), ("Traded on internal market".into(), "#0000ff".into()));

        let frags = batch.encode_fragments(&pmeta, &tmeta);
        let planet_json = String::from_utf8(frags["planet-count"].clone()).unwrap();
        assert!(planet_json.contains("\"key\":0,"), "got: {planet_json}");
        assert!(planet_json.contains("\"key\":1,"), "got: {planet_json}");
        assert!(planet_json.contains("[null,4]"), "got: {planet_json}");

        let budget_json = String::from_utf8(frags["energy-budget"].clone()).unwrap();
        assert!(budget_json.contains("\"key\":\"pop_jobs\""), "got: {budget_json}");
        assert!(budget_json.contains("[15,0]"), "got: {budget_json}");

        let market_json = String::from_utf8(frags["trade-price-energy"].clone()).unwrap();
        assert!(market_json.contains("[1.1,1.25]"), "got: {market_json}");
        assert!(market_json.contains("[null,-0.001]"), "got: {market_json}");
        assert!(market_json.contains("[-0.001,null]"), "got: {market_json}");
    }

    #[test]
    fn rejects_disallowed_country_sql() {
        let path = temp_graph_db();
        let settings = GraphSettings {
            show_everything: true,
            show_all_country_types: false,
            hide_other_players: false,
            time_resolution: 500,
            market_fee_schedule: vec![],
            configured_market_base_prices: FxHashMap::default(),
        };
        let specs = vec![PlotSpecInput {
            plot_id: "evil".into(),
            style: "line".into(),
            source: PlotSourceSpec::CountryMetric {
                sql: "1); DROP TABLE country; --".into(),
                category: 0,
            },
        }];
        let err = compute_graph_batch(&path, &settings, None, &specs).err().unwrap();
        let _ = std::fs::remove_file(&path);
        assert!(err.contains("unsupported country metric SQL"));
    }
}
