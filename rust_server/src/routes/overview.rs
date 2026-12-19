use crate::dates::{days_to_date, format_compact, format_kpi_value};
use crate::routes::{html_response, internal_error, render_404};
use crate::state::AppState;
use crate::templates::{section_url, shell_ctx};
use crate::visibility::{effective_show_everything, is_hidden_country, is_real_country, IntelFlags};
use axum::extract::{Path, Query, State};
use axum::response::Response;
use rusqlite::Connection;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const SPARK_POINTS: usize = 60;
const SPARK_HEIGHT: f64 = 32.0;

#[derive(Deserialize)]
pub struct OverviewQuery {
    country: Option<i64>,
    span: Option<String>,
}

const SPANS: &[(&str, Option<i64>, &str)] = &[
    ("10", Some(10), "10 years"),
    ("50", Some(50), "50 years"),
    ("all", None, "Whole game"),
];

#[derive(Clone, Copy)]
enum KpiVis {
    Geo,
    Eco,
    Mil,
    Tech,
    Demo,
}

#[derive(Clone, Copy)]
struct KpiDef {
    key: &'static str,
    label: &'static str,
    vis: KpiVis,
    plot_id: &'static str,
    style: &'static str,
    higher_is_better: Option<bool>,
}

const GROUPS: &[(&str, &[KpiDef])] = &[
    (
        "Standing",
        &[
            KpiDef { key: "victory_rank", label: "Victory rank", vis: KpiVis::Geo, plot_id: "victory-rank", style: "rank", higher_is_better: Some(false) },
            KpiDef { key: "economy", label: "Economic power", vis: KpiVis::Geo, plot_id: "victory-economy-score", style: "count", higher_is_better: Some(true) },
            KpiDef { key: "military", label: "Military strength", vis: KpiVis::Mil, plot_id: "military-power", style: "count", higher_is_better: Some(true) },
            KpiDef { key: "techs", label: "Technologies", vis: KpiVis::Tech, plot_id: "tech-count", style: "count", higher_is_better: Some(true) },
        ],
    ),
    (
        "Monthly income",
        &[
            KpiDef { key: "energy", label: "Energy", vis: KpiVis::Eco, plot_id: "net-energy-income", style: "income", higher_is_better: Some(true) },
            KpiDef { key: "minerals", label: "Minerals", vis: KpiVis::Eco, plot_id: "net-mineral-income", style: "income", higher_is_better: Some(true) },
            KpiDef { key: "alloys", label: "Alloys", vis: KpiVis::Eco, plot_id: "net-alloys-income", style: "income", higher_is_better: Some(true) },
            KpiDef { key: "research", label: "Research", vis: KpiVis::Tech, plot_id: "empire-research-output-comparison", style: "income", higher_is_better: Some(true) },
        ],
    ),
    (
        "Realm",
        &[
            KpiDef { key: "pops", label: "Pops", vis: KpiVis::Demo, plot_id: "empire-species-distribution", style: "count", higher_is_better: Some(true) },
            KpiDef { key: "systems", label: "Systems", vis: KpiVis::Geo, plot_id: "system-count", style: "count", higher_is_better: Some(true) },
            KpiDef { key: "planets", label: "Planets", vis: KpiVis::Geo, plot_id: "planet-count", style: "count", higher_is_better: Some(true) },
            KpiDef { key: "empire_size", label: "Empire size", vis: KpiVis::Eco, plot_id: "empire-size", style: "count", higher_is_better: None },
        ],
    ),
];

#[derive(Clone)]
struct EmpireRow {
    country_id: i64,
    name: String,
    is_player: bool,
}

#[derive(Clone)]
struct CdRow {
    country_data_id: i64,
    country_id: i64,
    date: i64,
    victory_rank: Option<f64>,
    economy_power: Option<f64>,
    military_power: Option<f64>,
    tech_count: Option<f64>,
    net_energy: f64,
    net_minerals: f64,
    net_alloys: f64,
    net_research: f64,
    controlled_systems: Option<f64>,
    owned_planets: Option<f64>,
    empire_size: Option<f64>,
    attitude: String,
    has_sensor_link: bool,
    has_research_agreement: bool,
    has_migration_treaty: bool,
    has_defensive_pact: bool,
    has_federation: bool,
    pops: Option<f64>,
}

impl CdRow {
    fn kpi_val(&self, key: &str) -> Option<f64> {
        match key {
            "victory_rank" => self.victory_rank,
            "economy" => self.economy_power,
            "military" => self.military_power,
            "techs" => self.tech_count,
            "energy" => Some(self.net_energy),
            "minerals" => Some(self.net_minerals),
            "alloys" => Some(self.net_alloys),
            "research" => Some(self.net_research),
            "pops" => self.pops,
            "systems" => self.controlled_systems,
            "planets" => self.owned_planets,
            "empire_size" => self.empire_size,
            _ => None,
        }
    }

    fn is_visible(&self, vis: KpiVis, is_player: bool, override_vis: bool) -> bool {
        if is_player || override_vis {
            return true;
        }
        let flags = IntelFlags {
            is_player,
            attitude: &self.attitude,
            has_sensor_link: self.has_sensor_link,
            has_research_agreement: self.has_research_agreement,
            has_migration_treaty: self.has_migration_treaty,
            has_defensive_pact: self.has_defensive_pact,
            has_federation: self.has_federation,
        };
        match vis {
            KpiVis::Geo => flags.show_geography(),
            KpiVis::Eco => flags.show_economic(),
            KpiVis::Mil => flags.show_military(),
            KpiVis::Tech => flags.show_tech(),
            KpiVis::Demo => flags.show_demographic(),
        }
    }
}

#[derive(Serialize)]
struct DeltaView {
    text: String,
    arrow: &'static str,
    tone: &'static str,
    since: String,
}

#[derive(Serialize)]
struct SparkView {
    path: String,
    zero: Option<String>,
    end_x: f64,
    end_y: f64,
    points: String,
}

#[derive(Serialize)]
struct TileView {
    key: &'static str,
    label: &'static str,
    href: Option<String>,
    value: Option<String>,
    delta: Option<DeltaView>,
    rank: Option<String>,
    spark: Option<SparkView>,
    stale: Option<String>,
}

#[derive(Serialize)]
struct GroupView {
    label: &'static str,
    tiles: Vec<TileView>,
}

pub async fn overview_page_empty(
    State(state): State<Arc<AppState>>,
    Query(q): Query<OverviewQuery>,
) -> Response {
    render_overview(state, String::new(), q).await
}

pub async fn overview_page(
    State(state): State<Arc<AppState>>,
    Path(game_id): Path<String>,
    Query(q): Query<OverviewQuery>,
) -> Response {
    render_overview(state, game_id, q).await
}

async fn render_overview(
    state: Arc<AppState>,
    prefix: String,
    q: OverviewQuery,
) -> Response {
    let state_bg = Arc::clone(&state);
    let prefix_bg = prefix.clone();
    let res = tokio::task::spawn_blocking(move || -> Result<Option<String>, String> {
        let Some(game) = state_bg.game_index.resolve_available(&prefix_bg) else {
            return Ok(None);
        };
        let game_id = game.game_id.clone();
        let span = q
            .span
            .as_deref()
            .filter(|s| SPANS.iter().any(|(k, _, _)| k == s))
            .unwrap_or("10")
            .to_string();
        let years_opt = SPANS.iter().find(|(k, _, _)| *k == span).unwrap().1;

        let conn = state_bg
            .db_pool
            .checkout(&game_id)
            .map_err(|e| format!("db open error: {}", e))?;
        let show_all = effective_show_everything(&conn, &state_bg.config);

        let empires = query_known_empires(&conn, show_all, &state_bg)?;
        let (sections, games, tabs) =
            shell_ctx(&state_bg, "overview", Some(&game_id), Some(&game.country_name), Some(&game.game_date));

        if empires.is_empty() {
            let ctx = minijinja::context! {
                section => "overview",
                game_name => game_id,
                country => game.country_name,
                current_date => game.game_date,
                game_sections => sections,
                shell_games => games,
                graph_tabs => tabs,
                empire => minijinja::Value::UNDEFINED,
                empires => Vec::<minijinja::Value>::new(),
                spans => Vec::<minijinja::Value>::new(),
                groups => Vec::<GroupView>::new(),
            };
            return state_bg.render_template("overview_page.html", ctx).map(Some);
        }

        let empire = q
            .country
            .and_then(|cid| empires.iter().find(|e| e.country_id == cid))
            .unwrap_or(&empires[0]);

        let latest_date: Option<i64> = conn
            .query_row(
                "SELECT MAX(date) FROM country_data WHERE country_id = ?1",
                [empire.country_id],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;

        let (mut series_rows, mut rank_rows) = if let Some(latest) = latest_date {
            let since = years_opt.map(|y| latest - 360 * y).unwrap_or(i64::MIN / 2);
            let s_rows = query_sampled_series(&conn, empire.country_id, since)?;
            let emp_ids: Vec<i64> = empires.iter().map(|e| e.country_id).collect();
            let r_rows = query_rank_rows(&conn, latest, &emp_ids)?;
            (s_rows, r_rows)
        } else {
            (Vec::new(), Vec::new())
        };

        // Batch-fetch pop sums for ALL sampled + rank country_data_ids in ONE query
        let mut all_cd_ids: Vec<i64> = series_rows
            .iter()
            .chain(rank_rows.iter())
            .map(|r| r.country_data_id)
            .collect();
        all_cd_ids.sort_unstable();
        all_cd_ids.dedup();
        let pop_sums = query_pop_sums(&conn, &all_cd_ids)?;
        for r in series_rows.iter_mut().chain(rank_rows.iter_mut()) {
            r.pops = pop_sums.get(&r.country_data_id).copied();
        }

        let empire_by_id: FxHashMap<i64, &EmpireRow> =
            empires.iter().map(|e| (e.country_id, e)).collect();
        let override_vis = show_all;

        let mut points: FxHashMap<&'static str, Vec<(i64, Option<f64>)>> = FxHashMap::default();
        for (_, kpis) in GROUPS {
            for kpi in *kpis {
                points.insert(kpi.key, Vec::with_capacity(series_rows.len()));
            }
        }
        for row in &series_rows {
            for (_, kpis) in GROUPS {
                for kpi in *kpis {
                    let v = if row.is_visible(kpi.vis, empire.is_player, override_vis) {
                        row.kpi_val(kpi.key)
                    } else {
                        None
                    };
                    points.get_mut(kpi.key).unwrap().push((row.date, v));
                }
            }
        }

        let mut known_for_rank: FxHashMap<&'static str, Vec<f64>> = FxHashMap::default();
        for (_, kpis) in GROUPS {
            for kpi in *kpis {
                known_for_rank.insert(kpi.key, Vec::new());
            }
        }
        for row in &rank_rows {
            let Some(emp) = empire_by_id.get(&row.country_id) else {
                continue;
            };
            for (_, kpis) in GROUPS {
                for kpi in *kpis {
                    if row.is_visible(kpi.vis, emp.is_player, override_vis) {
                        if let Some(v) = row.kpi_val(kpi.key) {
                            known_for_rank.get_mut(kpi.key).unwrap().push(v);
                        }
                    }
                }
            }
        }

        let plot_tabs = crate::plots::plot_id_to_tab(&state_bg.config);
        let mut groups_view = Vec::with_capacity(GROUPS.len());
        for (g_label, kpis) in GROUPS {
            let mut tiles = Vec::with_capacity(kpis.len());
            for kpi in *kpis {
                let series = &points[kpi.key];
                let current_val = series.last().and_then(|(_, v)| *v);
                let rank = current_val.and_then(|cv| {
                    if kpi.style == "rank" {
                        return None;
                    }
                    let peers = &known_for_rank[kpi.key];
                    if peers.len() < 2 {
                        return None;
                    }
                    let r = 1 + peers.iter().filter(|&&pv| pv > cv).count();
                    Some((r, peers.len()))
                });
                let href = plot_tabs
                    .get(kpi.plot_id)
                    .map(|tab| section_url("graphs", &game_id, Some(tab)));
                tiles.push(build_tile(kpi, series, rank, href));
            }
            groups_view.push(GroupView {
                label: g_label,
                tiles,
            });
        }

        let enc_g = urlencoding::encode(&game_id);
        let overview_url = |s: &str, c_id: Option<i64>| -> String {
            let mut url = format!("/overview/{}?span={}", enc_g, urlencoding::encode(s));
            if let Some(cid) = c_id {
                url.push_str(&format!("&country={}", cid));
            }
            url
        };
        let selected_c_param = if empire.is_player {
            None
        } else {
            Some(empire.country_id)
        };
        let empires_view: Vec<minijinja::Value> = empires
            .iter()
            .map(|e| {
                let cp = if e.is_player { None } else { Some(e.country_id) };
                minijinja::context! {
                    name => e.name,
                    is_player => e.is_player,
                    is_active => e.country_id == empire.country_id,
                    url => overview_url(&span, cp),
                }
            })
            .collect();
        let spans_view: Vec<minijinja::Value> = SPANS
            .iter()
            .map(|(k, _, label)| {
                minijinja::context! {
                    label => *label,
                    active => *k == span,
                    url => overview_url(k, selected_c_param),
                }
            })
            .collect();
        let empire_view = minijinja::context! {
            name => empire.name,
            is_player => empire.is_player,
            ledger_url => format!("/history/{}?country={}", enc_g, empire.country_id),
            last_date => latest_date.map(days_to_date),
        };

        let ctx = minijinja::context! {
            section => "overview",
            game_name => game_id,
            country => game.country_name,
            current_date => game.game_date,
            game_sections => sections,
            shell_games => games,
            graph_tabs => tabs,
            empire => empire_view,
            empires => empires_view,
            spans => spans_view,
            groups => groups_view,
        };
        state_bg.render_template("overview_page.html", ctx).map(Some)
    })
    .await;

    match res {
        Ok(Ok(Some(html))) => html_response(html),
        Ok(Ok(None)) => render_404(&state, &prefix, true),
        Ok(Err(e)) => internal_error(e),
        Err(e) => internal_error(e),
    }
}

fn query_known_empires(
    conn: &Connection,
    show_all: bool,
    state: &AppState,
) -> Result<Vec<EmpireRow>, String> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT country_id, country_name, country_id_in_game, country_type, \
                    is_player, is_other_player, first_player_contact_date \
             FROM country",
        )
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<i64>>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<bool>>(4)?.unwrap_or(false),
                r.get::<_, Option<bool>>(5)?.unwrap_or(false),
                r.get::<_, Option<i64>>(6)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    for row in rows {
        let (cid, cname, cig, ctype, is_player, is_other, contact) =
            row.map_err(|e| e.to_string())?;
        if !state.config.show_all_country_types && !is_real_country(ctype.as_deref()) {
            continue;
        }
        if is_hidden_country(is_player, is_other, contact, show_all, &state.config) {
            continue;
        }
        let pretty = state
            .loc
            .render_name_or_prettify(cname.as_deref().unwrap_or("Unknown name"));
        let name = format!("{} ({})", pretty, cig.unwrap_or(0));
        out.push(EmpireRow {
            country_id: cid,
            name,
            is_player,
        });
    }
    out.sort_by(|a, b| {
        b.is_player
            .cmp(&a.is_player)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(out)
}

const CD_SELECT_COLS: &str = "\
    country_data_id, country_id, date, victory_rank, economy_power, military_power, tech_count, \
    net_energy, net_minerals, net_alloys, \
    (net_physics_research + net_society_research + net_engineering_research), \
    controlled_systems, owned_planets, empire_size, \
    attitude_towards_player, has_sensor_link_with_player, has_research_agreement_with_player, \
    has_migration_treaty_with_player, has_defensive_pact_with_player, has_federation_with_player";

fn row_to_cd(r: &rusqlite::Row<'_>) -> rusqlite::Result<CdRow> {
    Ok(CdRow {
        country_data_id: r.get(0)?,
        country_id: r.get(1)?,
        date: r.get(2)?,
        victory_rank: r.get::<_, Option<f64>>(3)?,
        economy_power: r.get::<_, Option<f64>>(4)?,
        military_power: r.get::<_, Option<f64>>(5)?,
        tech_count: r.get::<_, Option<f64>>(6)?,
        net_energy: r.get::<_, Option<f64>>(7)?.unwrap_or(0.0),
        net_minerals: r.get::<_, Option<f64>>(8)?.unwrap_or(0.0),
        net_alloys: r.get::<_, Option<f64>>(9)?.unwrap_or(0.0),
        net_research: r.get::<_, Option<f64>>(10)?.unwrap_or(0.0),
        controlled_systems: r.get::<_, Option<f64>>(11)?,
        owned_planets: r.get::<_, Option<f64>>(12)?,
        empire_size: r.get::<_, Option<f64>>(13)?,
        attitude: r
            .get::<_, Option<String>>(14)?
            .unwrap_or_else(|| "unknown".into()),
        has_sensor_link: r.get::<_, Option<bool>>(15)?.unwrap_or(false),
        has_research_agreement: r.get::<_, Option<bool>>(16)?.unwrap_or(false),
        has_migration_treaty: r.get::<_, Option<bool>>(17)?.unwrap_or(false),
        has_defensive_pact: r.get::<_, Option<bool>>(18)?.unwrap_or(false),
        has_federation: r.get::<_, Option<bool>>(19)?.unwrap_or(false),
        pops: None,
    })
}

fn query_sampled_series(
    conn: &Connection,
    country_id: i64,
    since: i64,
) -> Result<Vec<CdRow>, String> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT country_data_id, date FROM country_data \
             WHERE country_id = ?1 AND date >= ?2 \
             ORDER BY date ASC, country_data_id ASC",
        )
        .map_err(|e| e.to_string())?;
    let pairs: Vec<(i64, i64)> = stmt
        .query_map([country_id, since], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(|e| e.to_string())?
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    if pairs.is_empty() {
        return Ok(Vec::new());
    }
    let first = pairs[0].1;
    let last = pairs[pairs.len() - 1].1;
    let span = (last - first + 1).max(1) as f64;
    let bucket = (span / SPARK_POINTS as f64).ceil().max(1.0) as i64;
    let mut picked: FxHashMap<i64, i64> = FxHashMap::default();
    for (id, d) in pairs {
        picked.insert((d - first) / bucket, id);
    }
    let mut ids: Vec<i64> = picked.into_values().collect();
    ids.sort_unstable();
    let placeholders = vec!["?"; ids.len()].join(",");
    let sql = format!(
        "SELECT {} FROM country_data WHERE country_data_id IN ({}) ORDER BY date ASC",
        CD_SELECT_COLS, placeholders
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(ids), row_to_cd)
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    Ok(rows)
}

fn query_rank_rows(
    conn: &Connection,
    date: i64,
    empire_ids: &[i64],
) -> Result<Vec<CdRow>, String> {
    if empire_ids.is_empty() {
        return Ok(Vec::new());
    }
    let placeholders = vec!["?"; empire_ids.len()].join(",");
    let sql = format!(
        "SELECT {} FROM country_data WHERE date = ? AND country_id IN ({})",
        CD_SELECT_COLS, placeholders
    );
    let mut params = Vec::with_capacity(1 + empire_ids.len());
    params.push(date);
    params.extend_from_slice(empire_ids);
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(params), row_to_cd)
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    Ok(rows)
}

fn query_pop_sums(conn: &Connection, cd_ids: &[i64]) -> Result<FxHashMap<i64, f64>, String> {
    let mut out = FxHashMap::default();
    for chunk in cd_ids.chunks(500) {
        let placeholders = vec!["?"; chunk.len()].join(",");
        let sql = format!(
            "SELECT country_data_id, SUM(pop_count) FROM popstats_species \
             WHERE country_data_id IN ({}) GROUP BY country_data_id",
            placeholders
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(chunk.iter().copied()), |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, Option<f64>>(1)?))
            })
            .map_err(|e| e.to_string())?;
        for row in rows.flatten() {
            if let Some(s) = row.1 {
                out.insert(row.0, s);
            }
        }
    }
    Ok(out)
}

fn build_tile(
    kpi: &KpiDef,
    series: &[(i64, Option<f64>)],
    rank: Option<(usize, usize)>,
    href: Option<String>,
) -> TileView {
    let last = series.iter().rev().find_map(|(d, v)| v.map(|val| (*d, val)));
    let first = series.iter().find_map(|(d, v)| v.map(|val| (*d, val)));
    let Some((ld, lv)) = last else {
        return TileView {
            key: kpi.key,
            label: kpi.label,
            href,
            value: None,
            delta: None,
            rank: None,
            spark: None,
            stale: None,
        };
    };
    let delta = first.and_then(|(fd, fv)| {
        if fd < ld {
            Some(format_delta(kpi, fv, lv, &days_to_date(fd)[..4]))
        } else {
            None
        }
    });
    let stale = if let Some((last_d, _)) = series.last() {
        if ld < *last_d {
            Some(days_to_date(ld))
        } else {
            None
        }
    } else {
        None
    };
    let rank_text = rank.map(|(r, total)| format!("#{} of {}", r, total));
    let spark = build_sparkline(series, kpi.style, kpi.style == "rank");
    TileView {
        key: kpi.key,
        label: kpi.label,
        href,
        value: Some(format_kpi_value(lv, kpi.style)),
        delta,
        rank: rank_text,
        spark,
        stale,
    }
}

fn format_delta(kpi: &KpiDef, old: f64, new: f64, since_year: &str) -> DeltaView {
    let (change, text) = if kpi.style == "rank" {
        let ch = old - new;
        let abs_n = ch.abs() as i64;
        let noun = if abs_n == 1 { "place" } else { "places" };
        (ch, format!("{} {}", abs_n, noun))
    } else if kpi.style == "income" || old <= 0.0 {
        let ch = new - old;
        (ch, format_compact(ch))
    } else {
        let ch = new - old;
        let pct = 100.0 * ch / old;
        let txt = if pct.abs() < 10.0 {
            format!("{:.1}%", pct.abs())
        } else {
            format!("{:.0}%", pct.abs())
        };
        (ch, txt)
    };
    if change == 0.0 || matches!(text.as_str(), "0" | "0.0" | "0.0%") {
        return DeltaView {
            text: "±0".into(),
            arrow: "",
            tone: "neutral",
            since: since_year.to_string(),
        };
    }
    let up = change > 0.0;
    let better = if kpi.style == "rank" {
        Some(up)
    } else {
        kpi.higher_is_better.map(|hib| up == hib)
    };
    let sign = if kpi.style == "rank" {
        ""
    } else if up {
        "+"
    } else {
        "−"
    };
    DeltaView {
        text: format!("{}{}", sign, text),
        arrow: if up { "up" } else { "down" },
        tone: match better {
            None => "neutral",
            Some(true) => "good",
            Some(false) => "bad",
        },
        since: since_year.to_string(),
    }
}

fn build_sparkline(
    series: &[(i64, Option<f64>)],
    style: &str,
    invert: bool,
) -> Option<SparkView> {
    let known: Vec<(i64, f64)> = series.iter().filter_map(|(d, v)| v.map(|x| (*d, x))).collect();
    if known.len() < 2 {
        return None;
    }
    let d0 = series[0].0 as f64;
    let d1 = series[series.len() - 1].0 as f64;
    let dx = (d1 - d0).max(1.0);
    let mut lo = known.iter().map(|(_, v)| *v).fold(f64::INFINITY, f64::min);
    let mut hi = known.iter().map(|(_, v)| *v).fold(f64::NEG_INFINITY, f64::max);
    if hi == lo {
        lo -= 1.0;
        hi += 1.0;
    }
    let pad = 3.0;
    let xy = |d: f64, v: f64| -> (f64, f64) {
        let frac = (v - lo) / (hi - lo);
        let y_frac = if invert { frac } else { 1.0 - frac };
        (100.0 * (d - d0) / dx, pad + y_frac * (SPARK_HEIGHT - 2.0 * pad))
    };

    let mut path = Vec::with_capacity(series.len());
    let mut points = Vec::with_capacity(known.len());
    let mut pen_down = false;
    let mut end_x = 0.0;
    let mut end_y = 0.0;
    for &(d, v_opt) in series {
        let Some(v) = v_opt else {
            pen_down = false;
            continue;
        };
        let (x, y) = xy(d as f64, v);
        path.push(format!("{}{:.2} {:.2}", if pen_down { "L" } else { "M" }, x, y));
        pen_down = true;
        end_x = (x * 100.0).round() / 100.0;
        end_y = ((100.0 * y / SPARK_HEIGHT) * 100.0).round() / 100.0;
        points.push(serde_json::json!([
            end_x,
            end_y,
            format!("{} · {}", days_to_date(d), format_kpi_value(v, style))
        ]));
    }
    let zero = if lo < 0.0 && hi > 0.0 {
        Some(format!("{:.2}", xy(d0, 0.0).1))
    } else {
        None
    };
    Some(SparkView {
        path: path.join(" "),
        zero,
        end_x,
        end_y,
        points: serde_json::to_string(&points).unwrap_or_else(|_| "[]".into()),
    })
}
