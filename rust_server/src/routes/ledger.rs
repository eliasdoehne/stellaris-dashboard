use crate::dates::{days_to_date, year_of, year_start_days};
use crate::events::{
    event_meta, event_types_matching, is_envoy_type, is_mirrored_contact, is_span_type,
    leader_class_label, render_event_sentence, render_storyline_sentence, stage_count_label,
    storyline_meta, storyline_state_label, Category, CombatInfo, SentenceCtx, Tier,
};
use crate::routes::{html_response, internal_error, render_404};
use crate::state::AppState;
use crate::templates::{html_escape, shell_ctx, strip_html_tags};
use crate::visibility::{
    effective_show_everything, is_crisis_country, is_hidden_country, is_real_country,
    REAL_COUNTRY_TYPES,
};
use axum::extract::{Path, RawQuery, State};
use axum::response::Response;
use rusqlite::Connection;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::Arc;

const PAGE_EVENTS: usize = 120;
const ENVOY_MAX_GAP_DAYS: i64 = 400;
const MAX_NAMED_ENVOYS: usize = 3;

const LEVELS: &[(&str, &str, Tier)] = &[
    ("headlines", "Headlines", Tier::Headline),
    ("notable", "Notable", Tier::Major),
    ("detailed", "Detailed", Tier::Routine),
    ("everything", "Everything", Tier::Trivia),
];
const DEFAULT_LEVEL: &str = "notable";

fn level_tier(level: &str) -> Tier {
    LEVELS
        .iter()
        .find(|(k, _, _)| *k == level)
        .map(|(_, _, t)| *t)
        .unwrap_or(Tier::Major)
}

fn step_level(level: &str, delta: isize) -> Option<&'static str> {
    let idx = LEVELS.iter().position(|(k, _, _)| *k == level)? as isize + delta;
    if idx >= 0 && (idx as usize) < LEVELS.len() {
        Some(LEVELS[idx as usize].0)
    } else {
        None
    }
}

#[derive(Clone)]
pub struct LedgerParams {
    pub game_id: String,
    pub level: String,
    pub categories: Vec<Category>,
    pub newest_first: bool,
    pub before: Option<i64>,
    pub after: Option<i64>,
    pub year: Option<i64>,
    pub part: Option<String>,
    pub base: Option<String>,
    pub focus_kind: Option<String>,
    pub focus_id: Option<i64>,
    pub focus_player: bool,
}

impl LedgerParams {
    pub fn from_raw_query(game_id: &str, raw: Option<&str>) -> Self {
        let mut p = Self {
            game_id: game_id.to_string(),
            level: DEFAULT_LEVEL.into(),
            categories: Category::ALL.to_vec(),
            newest_first: true,
            before: None,
            after: None,
            year: None,
            part: None,
            base: None,
            focus_kind: None,
            focus_id: None,
            focus_player: false,
        };
        let Some(qs) = raw else { return p };
        let mut cats = Vec::new();
        for pair in qs.split('&') {
            if pair.is_empty() {
                continue;
            }
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            let k = urlencoding::decode(k).unwrap_or_default();
            let v = urlencoding::decode(v).unwrap_or_default();
            match k.as_ref() {
                "level" if LEVELS.iter().any(|(lv, _, _)| *lv == v.as_ref()) => {
                    p.level = v.into_owned();
                }
                "cat" => {
                    if let Some(c) = Category::from_slug(&v) {
                        if !cats.contains(&c) {
                            cats.push(c);
                        }
                    }
                }
                "order" => p.newest_first = v.as_ref() != "oldest",
                "before" => p.before = v.parse().ok(),
                "after" => p.after = v.parse().ok(),
                "year" => {
                    if let Ok(y) = v.parse::<i32>() {
                        p.year = Some(y as i64);
                    }
                }
                "part" if matches!(v.as_ref(), "year" | "page") => p.part = Some(v.into_owned()),
                "base" if LEVELS.iter().any(|(lv, _, _)| *lv == v.as_ref()) => {
                    p.base = Some(v.into_owned());
                }
                "country" | "leader" | "war" | "system" | "planet" => {
                    if p.focus_kind.is_none() {
                        if let Ok(id) = v.parse::<i64>() {
                            p.focus_kind = Some(k.into_owned());
                            p.focus_id = Some(id);
                        }
                    }
                }
                "focus" if v.as_ref() == "player" => p.focus_player = true,
                _ => {}
            }
        }
        if !cats.is_empty() {
            p.categories = cats;
        }
        if p.focus_kind.is_some() {
            p.focus_player = false;
        }
        p
    }

    pub fn base_level(&self) -> &str {
        self.base.as_deref().unwrap_or(&self.level)
    }

    pub fn url(&self, overrides: &LedgerUrlPatch<'_>) -> String {
        let mut q = Vec::new();
        let fk = overrides.focus_kind.unwrap_or(self.focus_kind.as_deref());
        let fid = overrides.focus_id.unwrap_or(self.focus_id);
        let fp = overrides.focus_player.unwrap_or(self.focus_player);
        if let (Some(k), Some(id)) = (fk, fid) {
            q.push(format!("{}={}", k, id));
        } else if fp {
            q.push("focus=player".into());
        }
        let lvl = overrides.level.unwrap_or(&self.level);
        if lvl != DEFAULT_LEVEL {
            q.push(format!("level={}", lvl));
        }
        let cats = overrides.categories.unwrap_or(&self.categories);
        if cats.len() != Category::ALL.len() {
            let mut slugs: Vec<&str> = cats.iter().map(|c| c.slug()).collect();
            slugs.sort();
            for s in slugs {
                q.push(format!("cat={}", s));
            }
        }
        let nf = overrides.newest_first.unwrap_or(self.newest_first);
        if !nf {
            q.push("order=oldest".into());
        }
        if let Some(b) = overrides.before {
            q.push(format!("before={}", b));
        }
        if let Some(a) = overrides.after {
            q.push(format!("after={}", a));
        }
        if let Some(y) = overrides.year {
            q.push(format!("year={}", y));
        }
        if let Some(pt) = overrides.part {
            q.push(format!("part={}", pt));
        }
        if let Some(bs) = overrides.base {
            q.push(format!("base={}", bs));
        }
        let base = format!("/history/{}", urlencoding::encode(&self.game_id));
        if q.is_empty() {
            base
        } else {
            format!("{}?{}", base, q.join("&"))
        }
    }
}

#[derive(Default)]
pub struct LedgerUrlPatch<'a> {
    pub level: Option<&'a str>,
    pub categories: Option<&'a [Category]>,
    pub newest_first: Option<bool>,
    pub before: Option<i64>,
    pub after: Option<i64>,
    pub year: Option<i64>,
    pub part: Option<&'a str>,
    pub base: Option<&'a str>,
    pub focus_kind: Option<Option<&'a str>>,
    pub focus_id: Option<Option<i64>>,
    pub focus_player: Option<bool>,
}

#[derive(Clone)]
struct RawEvent {
    id: i64,
    event_type: String,
    start_days: i64,
    end_days: Option<i64>,
    known: bool,
    country_id: Option<i64>,
    target_country_id: Option<i64>,
    leader_id: Option<i64>,
    war_id: Option<i64>,
    combat_id: Option<i64>,
    system_id: Option<i64>,
    planet_id: Option<i64>,
    faction_id: Option<i64>,
    description_id: Option<i64>,
    fleet_id: Option<i64>,
    federation_id: Option<i64>,
    storyline_id: Option<i64>,
    stage_index: Option<i64>,
}

#[derive(Clone)]
struct StorylineRow {
    id: i64,
    stype: String,
    title: String,
    state: String,
    start_days: i64,
    end_days: Option<i64>,
    progress: Option<f64>,
    country_id: Option<i64>,
    target_country_id: Option<i64>,
    leader_id: Option<i64>,
    system_id: Option<i64>,
    planet_id: Option<i64>,
}

struct EntityMaps {
    enc_game: String,
    countries: FxHashMap<i64, (String, String, Option<String>, bool)>, // (plain, link, type, hidden)
    leaders: FxHashMap<i64, (String, String, String, Option<bool>, Option<i64>)>, // (class_label, plain, link, is_active, last_date)
    systems: FxHashMap<i64, (String, String)>,
    planets: FxHashMap<i64, (String, String, Option<String>, Option<i64>)>, // (plain, link, class_label, system_id)
    wars: FxHashMap<i64, (String, String, bool)>,
    factions: FxHashMap<i64, String>,
    federations: FxHashMap<i64, (String, String)>, // (name, title)
    fleets: FxHashMap<i64, (String, bool)>,
    descs: FxHashMap<i64, String>,
    combats: FxHashMap<i64, CombatInfo>,
    storylines: FxHashMap<i64, StorylineRow>,
}

#[derive(Serialize)]
pub struct StageView {
    pub start_date: String,
    pub html: String,
}

#[derive(Serialize)]
pub struct RowView {
    pub key: String,
    pub keys: Vec<String>,
    pub category: &'static str,
    pub category_label: &'static str,
    pub tier: i32,
    pub date: String,
    pub date_year: Option<String>,
    pub end_date: Option<String>,
    pub html: String,
    pub is_new: bool,
    pub is_storyline: bool,
    pub state: String,
    pub state_label: String,
    pub stage_count_label: String,
    pub stages: Vec<StageView>,
}

#[derive(Serialize)]
struct YearSectionView {
    year: i64,
    rows: Vec<RowView>,
    hidden: usize,
    more_href: Option<String>,
    more_url: Option<String>,
    fewer_href: Option<String>,
    fewer_url: Option<String>,
}

#[derive(Serialize)]
pub struct FactView {
    pub label: String,
    pub value: String,
    pub is_long: bool,
    pub count: usize,
}

#[derive(Serialize)]
struct FocusView {
    kind: &'static str,
    name: String,
    is_player: bool,
    facts: Vec<FactView>,
    long_facts: Vec<FactView>,
}

pub async fn history_page_empty(
    State(state): State<Arc<AppState>>,
    raw_q: RawQuery,
) -> Response {
    render_history(state, String::new(), raw_q.0).await
}

pub async fn history_page(
    State(state): State<Arc<AppState>>,
    Path(prefix): Path<String>,
    raw_q: RawQuery,
) -> Response {
    render_history(state, prefix, raw_q.0).await
}

pub async fn history_page_version(
    State(state): State<Arc<AppState>>,
    Path((_ver, prefix)): Path<(String, String)>,
    raw_q: RawQuery,
) -> Response {
    render_history(state, prefix, raw_q.0).await
}

pub async fn history_page_version_empty(
    State(state): State<Arc<AppState>>,
    Path(_ver): Path<String>,
    raw_q: RawQuery,
) -> Response {
    render_history(state, String::new(), raw_q.0).await
}

async fn render_history(state: Arc<AppState>, prefix: String, raw_q: Option<String>) -> Response {
    let state_bg = Arc::clone(&state);
    let prefix_bg = prefix.clone();
    let res = tokio::task::spawn_blocking(move || -> Result<Option<String>, String> {
        let Some(game) = state_bg.game_index.resolve_available(&prefix_bg) else {
            return Ok(None);
        };
        let game_id = game.game_id.clone();
        let conn = state_bg
            .db_pool
            .checkout(&game_id)
            .map_err(|e| format!("db open error: {}", e))?;
        let show_all = effective_show_everything(&conn, &state_bg.config);

        let mut params = LedgerParams::from_raw_query(&game_id, raw_q.as_deref());
        let player_ids = query_player_ids(&conn)?;
        if params.focus_player {
            if let Some(&pid) = player_ids.first() {
                params.focus_kind = Some("country".into());
                params.focus_id = Some(pid);
            }
        }

        // Load all countries (tiny table, ~30-150 rows) and storylines once for accurate grouping
        let country_info = load_country_flags(&conn, show_all, &state_bg)?;
        let other_player_ids: FxHashSet<i64> = country_info
            .iter()
            .filter(|(_, c)| c.is_other_player)
            .map(|(id, _)| *id)
            .collect();
        let special_country_ids: FxHashSet<i64> = country_info
            .iter()
            .filter(|(_, c)| !is_real_country(c.ctype.as_deref()) && !is_crisis_country(c.ctype.as_deref()))
            .map(|(id, _)| *id)
            .collect();
        let hidden_country_ids: FxHashSet<i64> = country_info
            .iter()
            .filter(|(_, c)| c.is_hidden)
            .map(|(id, _)| *id)
            .collect();
        let storylines_all = load_all_storylines(&conn)?;
        let leader_status = load_leader_statuses(&conn)?;

        let all_events = load_candidate_events(
            &conn,
            &params,
            &player_ids,
            show_all,
            &state_bg.config,
            &other_player_ids,
            &special_country_ids,
            &hidden_country_ids,
        )?;

        let grouped_cur = group_events_for_level(
            &all_events,
            &storylines_all,
            &leader_status,
            &player_ids,
            params.focus_kind.is_some(),
            level_tier(&params.level),
        );
        let year_counts = grouped_cur.year_counts(&params.categories);
        let cat_counts = grouped_cur.category_counts();

        let years = compute_window(&year_counts, &params);
        let next_lvl = step_level(&params.level, 1);
        let prev_lvl = step_level(&params.level, -1);

        let hidden_counts: FxHashMap<i64, usize> = if let Some(nl) = next_lvl {
            let g_next = group_events_for_level(
                &all_events,
                &storylines_all,
                &leader_status,
                &player_ids,
                params.focus_kind.is_some(),
                level_tier(nl),
            );
            let yc_next = g_next.year_counts(&params.categories);
            yc_next
                .into_iter()
                .map(|(y, n)| (y, n.saturating_sub(*year_counts.get(&y).unwrap_or(&0))))
                .collect()
        } else {
            FxHashMap::default()
        };

        // Gather events belonging to the displayed years
        let year_set: FxHashSet<i64> = years.iter().copied().collect();
        let mut page_events: Vec<&RawEvent> = Vec::new();
        for row_group in &grouped_cur.rows {
            if !params.categories.contains(&row_group.category) {
                continue;
            }
            if year_set.contains(&row_group.year) {
                for ev in &row_group.events {
                    page_events.push(ev);
                }
            }
        }
        let maps = batch_load_entities(&conn, &game_id, &page_events, &storylines_all, &hidden_country_ids, &state_bg)?;
        let mut by_year: BTreeMap<i64, Vec<RowView>> = BTreeMap::new();
        for &y in &years {
            by_year.insert(y, Vec::new());
        }
        for row_group in &grouped_cur.rows {
            if !params.categories.contains(&row_group.category) || !year_set.contains(&row_group.year) {
                continue;
            }
            let rv = build_row_view(row_group, &maps, &state_bg.loc, &leader_status);
            by_year.entry(row_group.year).or_default().push(rv);
        }
        for rows in by_year.values_mut() {
            rows.sort_by(|a, b| {
                if params.newest_first {
                    b.date_year.cmp(&a.date_year).then_with(|| b.date.cmp(&a.date))
                } else {
                    a.date_year.cmp(&b.date_year).then_with(|| a.date.cmp(&b.date))
                }
            });
        }

        // Highlight new rows on `part=year` expansion
        let mut new_keys: FxHashSet<String> = FxHashSet::default();
        if params.part.as_deref() == Some("year") && params.level != params.base_level() {
            if let (Some(y), Some(pl)) = (params.year, prev_lvl) {
                let g_prev = group_events_for_level(
                    &all_events,
                    &storylines_all,
                    &leader_status,
                    &player_ids,
                    params.focus_kind.is_some(),
                    level_tier(pl),
                );
                let seen_keys: FxHashSet<String> = g_prev
                    .rows
                    .iter()
                    .filter(|r| r.year == y && params.categories.contains(&r.category))
                    .flat_map(|r| r.keys.iter().cloned())
                    .collect();
                if let Some(rows) = by_year.get(&y) {
                    for r in rows {
                        if !r.keys.iter().any(|k| seen_keys.contains(k)) {
                            new_keys.insert(r.key.clone());
                        }
                    }
                }
            }
        }

        let base_lvl = params.base_level().to_string();
        let year_sections: Vec<YearSectionView> = years
            .iter()
            .map(|&y| {
                let mut rows = by_year.remove(&y).unwrap_or_default();
                for r in &mut rows {
                    if new_keys.contains(&r.key) {
                        r.is_new = true;
                    }
                }
                let hidden = *hidden_counts.get(&y).unwrap_or(&0);
                let more_href = next_lvl.filter(|_| hidden > 0).map(|nl| {
                    params.url(&LedgerUrlPatch { level: Some(nl), year: Some(y), ..Default::default() })
                });
                let more_url = next_lvl.filter(|_| hidden > 0).map(|nl| {
                    params.url(&LedgerUrlPatch {
                        level: Some(nl),
                        year: Some(y),
                        part: Some("year"),
                        base: Some(&base_lvl),
                        ..Default::default()
                    })
                });
                let fewer_href = (params.level != base_lvl).then(|| {
                    params.url(&LedgerUrlPatch { level: Some(&base_lvl), year: Some(y), ..Default::default() })
                });
                let fewer_url = (params.level != base_lvl).then(|| {
                    params.url(&LedgerUrlPatch {
                        level: Some(&base_lvl),
                        year: Some(y),
                        part: Some("year"),
                        ..Default::default()
                    })
                });
                YearSectionView {
                    year: y,
                    rows,
                    hidden,
                    more_href,
                    more_url,
                    fewer_href,
                    fewer_url,
                }
            })
            .collect();

        if params.part.as_deref() == Some("year") {
            if let Some(ys) = year_sections.first() {
                return state_bg
                    .render_template("_ledger_year.html", minijinja::context! { ys => ys })
                    .map(Some);
            }
        }

        let last_year = years.last().copied();
        let remaining = last_year
            .map(|ly| {
                year_counts
                    .keys()
                    .filter(|&&y| if params.newest_first { y < ly } else { y > ly })
                    .count()
            })
            .unwrap_or(0);
        let pager_href = last_year.map(|ly| {
            let patch = if params.newest_first {
                LedgerUrlPatch { before: Some(ly), ..Default::default() }
            } else {
                LedgerUrlPatch { after: Some(ly), ..Default::default() }
            };
            params.url(&patch)
        });
        let pager_hx_get = last_year.map(|ly| {
            let patch = if params.newest_first {
                LedgerUrlPatch { before: Some(ly), part: Some("page"), ..Default::default() }
            } else {
                LedgerUrlPatch { after: Some(ly), part: Some("page"), ..Default::default() }
            };
            params.url(&patch)
        });
        let back_all_years_url = params.url(&LedgerUrlPatch::default());

        if params.part.as_deref() == Some("page") {
            return state_bg
                .render_template(
                    "_ledger_years.html",
                    minijinja::context! {
                        year_sections => year_sections,
                        is_single_year => params.year.is_some(),
                        back_all_years_url => back_all_years_url,
                        remaining => remaining,
                        newest_first => params.newest_first,
                        pager_href => pager_href,
                        pager_hx_get => pager_hx_get,
                    },
                )
                .map(Some);
        }

        // Full page render
        let focus = if let (Some(fk), Some(fid)) = (params.focus_kind.as_deref(), params.focus_id) {
            build_focus_view(&conn, &game_id, fk, fid, &hidden_country_ids, &state_bg)?
        } else {
            None
        };

        let levels_view: Vec<minijinja::Value> = LEVELS
            .iter()
            .map(|(k, label, _)| {
                minijinja::context! {
                    label => *label,
                    active => *k == params.level,
                    url => params.url(&LedgerUrlPatch { level: Some(k), ..Default::default() }),
                }
            })
            .collect();
        let cats_view: Vec<minijinja::Value> = Category::ALL
            .iter()
            .map(|&c| {
                let on = params.categories.contains(&c);
                let mut next_cats: Vec<Category> = if on {
                    params.categories.iter().copied().filter(|&x| x != c).collect()
                } else {
                    let mut v = params.categories.clone();
                    v.push(c);
                    v
                };
                if next_cats.is_empty() {
                    next_cats = params.categories.clone();
                }
                minijinja::context! {
                    slug => c.slug(),
                    label => c.label(),
                    active => on,
                    count => *cat_counts.get(&c).unwrap_or(&0),
                    url => params.url(&LedgerUrlPatch { categories: Some(&next_cats), ..Default::default() }),
                }
            })
            .collect();

        let mut decade_map: BTreeMap<i64, usize> = BTreeMap::new();
        for (&y, &n) in &year_counts {
            *decade_map.entry((y / 10) * 10).or_insert(0) += n;
        }
        let peak = decade_map.values().copied().max().unwrap_or(1).max(1) as f64;
        let min_y = years.iter().copied().min();
        let max_y = years.iter().copied().max();
        let mut decades_list: Vec<(i64, usize)> = decade_map.into_iter().collect();
        if params.newest_first {
            decades_list.reverse();
        }
        let decades_view: Vec<minijinja::Value> = decades_list
            .into_iter()
            .map(|(d, n)| {
                let in_view = match (min_y, max_y) {
                    (Some(lo), Some(hi)) => d <= hi && d + 9 >= lo,
                    _ => false,
                };
                let url = if params.newest_first {
                    format!(
                        "{}#y{}",
                        params.url(&LedgerUrlPatch { before: Some(d + 10), ..Default::default() }),
                        d + 9
                    )
                } else {
                    format!(
                        "{}#y{}",
                        params.url(&LedgerUrlPatch { after: Some(d - 1), ..Default::default() }),
                        d
                    )
                };
                minijinja::context! {
                    decade => d,
                    pct => ((100.0 * (n as f64)) / peak).round() as i64,
                    in_view => in_view,
                    url => url,
                }
            })
            .collect();

        let (sections, games, tabs) =
            shell_ctx(&state_bg, "ledger", Some(&game_id), Some(&game.country_name), Some(&game.game_date));
        let is_filtered_page = params.focus_kind.is_some() || params.focus_player;
        let is_focus_player = params.focus_player
            || (params.focus_kind.as_deref() == Some("country")
                && params.focus_id.map(|id| player_ids.contains(&id)).unwrap_or(false));
        let ctx = minijinja::context! {
            section => "ledger",
            game_name => game_id,
            country => game.country_name,
            current_date => game.game_date,
            is_filtered_page => is_filtered_page,
            is_focus_player => is_focus_player,
            game_sections => sections,
            shell_games => games,
            graph_tabs => tabs,
            focus => focus,
            back_to_galaxy_url => params.url(&LedgerUrlPatch {
                focus_kind: Some(None),
                focus_id: Some(None),
                focus_player: Some(false),
                ..Default::default()
            }),
            levels => levels_view,
            categories => cats_view,
            toggle_order_url => params.url(&LedgerUrlPatch {
                newest_first: Some(!params.newest_first),
                ..Default::default()
            }),
            newest_first => params.newest_first,
            year_sections => year_sections,
            is_single_year => params.year.is_some(),
            back_all_years_url => back_all_years_url,
            remaining => remaining,
            pager_href => pager_href,
            pager_hx_get => pager_hx_get,
            decades => decades_view,
        };
        state_bg.render_template("ledger_page.html", ctx).map(Some)
    })
    .await;

    match res {
        Ok(Ok(Some(html))) => html_response(html),
        Ok(Ok(None)) => render_404(&state, &prefix, true),
        Ok(Err(e)) => internal_error(e),
        Err(e) => internal_error(e),
    }
}

struct CountryFlags {
    ctype: Option<String>,
    is_other_player: bool,
    is_hidden: bool,
}

fn query_player_ids(conn: &Connection) -> Result<Vec<i64>, String> {
    let mut stmt = conn
        .prepare_cached("SELECT country_id FROM country WHERE is_player = 1")
        .map_err(|e| e.to_string())?;
    let ids = stmt
        .query_map([], |r| r.get::<_, i64>(0))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    Ok(ids)
}

fn load_country_flags(
    conn: &Connection,
    show_all: bool,
    state: &AppState,
) -> Result<FxHashMap<i64, CountryFlags>, String> {
    let mut out = FxHashMap::default();
    let mut stmt = conn
        .prepare_cached(
            "SELECT country_id, country_type, is_player, is_other_player, first_player_contact_date FROM country",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<bool>>(2)?.unwrap_or(false),
                r.get::<_, Option<bool>>(3)?.unwrap_or(false),
                r.get::<_, Option<i64>>(4)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    for row in rows {
        let (id, ctype, is_player, is_other, contact) = row.map_err(|e| e.to_string())?;
        let is_hidden = is_hidden_country(is_player, is_other, contact, show_all, &state.config);
        out.insert(
            id,
            CountryFlags {
                ctype,
                is_other_player: is_other,
                is_hidden,
            },
        );
    }
    Ok(out)
}

fn load_all_storylines(conn: &Connection) -> Result<FxHashMap<i64, StorylineRow>, String> {
    let mut out = FxHashMap::default();
    let mut stmt = conn
        .prepare_cached(
            "SELECT storyline_id, storyline_type, title, state, start_date_days, end_date_days, \
                    progress, country_id, target_country_id, leader_id, system_id, planet_id \
             FROM storyline",
        )
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok(StorylineRow {
                id: r.get(0)?,
                stype: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                title: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                state: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                start_days: r.get::<_, Option<i64>>(4)?.unwrap_or(0),
                end_days: r.get(5)?,
                progress: r.get(6)?,
                country_id: r.get(7)?,
                target_country_id: r.get(8)?,
                leader_id: r.get(9)?,
                system_id: r.get(10)?,
                planet_id: r.get(11)?,
            })
        })
        .map_err(|e| e.to_string())?;
    for row in rows {
        let s = row.map_err(|e| e.to_string())?;
        out.insert(s.id, s);
    }
    Ok(out)
}

fn load_leader_statuses(conn: &Connection) -> Result<FxHashMap<i64, (Option<bool>, Option<i64>)>, String> {
    let mut out = FxHashMap::default();
    let mut stmt = conn
        .prepare_cached("SELECT leader_id, is_active, last_date FROM leader")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, Option<bool>>(1)?,
                r.get::<_, Option<i64>>(2)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    for row in rows.flatten() {
        out.insert(row.0, (row.1, row.2));
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
fn load_candidate_events(
    conn: &Connection,
    params: &LedgerParams,
    _player_ids: &[i64],
    show_all: bool,
    cfg: &crate::config::AppConfig,
    other_player_ids: &FxHashSet<i64>,
    special_country_ids: &FxHashSet<i64>,
    hidden_country_ids: &FxHashSet<i64>,
) -> Result<Vec<RawEvent>, String> {
    let (where_sql, bind_id) = match (params.focus_kind.as_deref(), params.focus_id) {
        (Some("country"), Some(id)) => ("WHERE country_id = ?1 OR target_country_id = ?1", Some(id)),
        (Some("leader"), Some(id)) => ("WHERE leader_id = ?1", Some(id)),
        (Some("war"), Some(id)) => ("WHERE war_id = ?1", Some(id)),
        (Some("system"), Some(id)) => ("WHERE system_id = ?1", Some(id)),
        (Some("planet"), Some(id)) => ("WHERE planet_id = ?1", Some(id)),
        _ => ("", None),
    };
    let sql = format!(
        "SELECT historical_event_id, event_type, start_date_days, end_date_days, \
                event_is_known_to_player, country_id, target_country_id, leader_id, war_id, \
                combat_id, system_id, planet_id, faction_id, description_id, fleet_id, \
                federation_id, storyline_id, stage_index \
         FROM historical_event {} \
         ORDER BY start_date_days ASC, event_type ASC, historical_event_id ASC",
        where_sql
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let map_row = |r: &rusqlite::Row<'_>| {
        Ok(RawEvent {
            id: r.get(0)?,
            event_type: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
            start_days: r.get::<_, Option<i64>>(2)?.unwrap_or(0),
            end_days: r.get(3)?,
            known: r.get::<_, Option<bool>>(4)?.unwrap_or(false),
            country_id: r.get(5)?,
            target_country_id: r.get(6)?,
            leader_id: r.get(7)?,
            war_id: r.get(8)?,
            combat_id: r.get(9)?,
            system_id: r.get(10)?,
            planet_id: r.get(11)?,
            faction_id: r.get(12)?,
            description_id: r.get(13)?,
            fleet_id: r.get(14)?,
            federation_id: r.get(15)?,
            storyline_id: r.get(16)?,
            stage_index: r.get(17)?,
        })
    };
    let rows: Vec<RawEvent> = match bind_id {
        Some(id) => stmt
            .query_map([id], map_row)
            .map_err(|e| e.to_string())?
            .collect::<Result<_, _>>()
            .map_err(|e| e.to_string())?,
        None => stmt
            .query_map([], map_row)
            .map_err(|e| e.to_string())?
            .collect::<Result<_, _>>()
            .map_err(|e| e.to_string())?,
    };

    // Apply visibility rules
    let mut out = Vec::with_capacity(rows.len());
    for ev in rows {
        if !show_all && !ev.known {
            continue;
        }
        if !ev.known && cfg.hide_other_players {
            if ev.country_id.map(|id| other_player_ids.contains(&id)).unwrap_or(false)
                || ev.target_country_id.map(|id| other_player_ids.contains(&id)).unwrap_or(false)
            {
                continue;
            }
        }
        if !ev.known && ev.country_id.is_some() {
            if ev.country_id.map(|id| hidden_country_ids.contains(&id)).unwrap_or(false)
                || ev.target_country_id.map(|id| hidden_country_ids.contains(&id)).unwrap_or(false)
            {
                continue;
            }
        }
        if !cfg.show_all_country_types {
            if let Some(cid) = ev.country_id {
                if special_country_ids.contains(&cid)
                    && ev.event_type != "pre_ftl_age_change"
                    && ev.event_type != "galactic_crisis"
                {
                    continue;
                }
            }
        }
        out.push(ev);
    }
    let _ = REAL_COUNTRY_TYPES;
    Ok(out)
}

struct RowGroup<'a> {
    key: String,
    keys: Vec<String>,
    year: i64,
    start_days: i64,
    end_days: Option<i64>,
    category: Category,
    tier: Tier,
    storylines: Vec<&'a StorylineRow>,
    events: Vec<&'a RawEvent>,
}

struct GroupedResult<'a> {
    rows: Vec<RowGroup<'a>>,
}

impl<'a> GroupedResult<'a> {
    fn year_counts(&self, cats: &[Category]) -> BTreeMap<i64, usize> {
        let mut m = BTreeMap::new();
        for r in &self.rows {
            if cats.contains(&r.category) {
                *m.entry(r.year).or_insert(0) += 1;
            }
        }
        m
    }

    fn category_counts(&self) -> FxHashMap<Category, usize> {
        let mut m = FxHashMap::default();
        for r in &self.rows {
            *m.entry(r.category).or_insert(0) += 1;
        }
        m
    }
}

fn spans_overlap(a: &StorylineRow, b: &StorylineRow) -> bool {
    let ae = a.end_days.unwrap_or(i64::MAX);
    let be = b.end_days.unwrap_or(i64::MAX);
    a.start_days <= be && b.start_days <= ae
}

fn group_events_for_level<'a>(
    events: &'a [RawEvent],
    storylines: &'a FxHashMap<i64, StorylineRow>,
    leader_status: &FxHashMap<i64, (Option<bool>, Option<i64>)>,
    player_ids: &[i64],
    focused: bool,
    min_tier: Tier,
) -> GroupedResult<'a> {
    let other_min = match min_tier {
        Tier::Trivia => Tier::Routine,
        Tier::Routine => Tier::Major,
        Tier::Major | Tier::Headline => Tier::Headline,
    };

    // Filter events by tier (+1 boost for player in galaxy-wide view)
    let mut filtered: Vec<&'a RawEvent> = Vec::new();
    for ev in events {
        let (_, tier) = event_meta(&ev.event_type);
        let allowed = if focused {
            tier >= min_tier
        } else {
            let involves_player = ev.country_id.map(|id| player_ids.contains(&id)).unwrap_or(false)
                || ev.target_country_id.map(|id| player_ids.contains(&id)).unwrap_or(false);
            if involves_player { tier >= min_tier } else { tier >= other_min }
        };
        if allowed {
            filtered.push(ev);
        }
    }

    // Deduplicate mirrored contacts outside storylines
    let mut seen_mirror: FxHashSet<(&str, i64, i64, i64)> = FxHashSet::default();
    let mut deduped: Vec<&'a RawEvent> = Vec::with_capacity(filtered.len());
    for ev in filtered {
        if ev.storyline_id.is_none() && is_mirrored_contact(&ev.event_type) {
            if let (Some(c1), Some(c2)) = (ev.country_id, ev.target_country_id) {
                let key = (ev.event_type.as_str(), c1.min(c2), c1.max(c2), ev.start_days);
                if !seen_mirror.insert(key) {
                    continue;
                }
            }
        }
        deduped.push(ev);
    }

    // Group storylines (merging overlapping first_contact sides), envoy runs, and single events
    let mut rows: Vec<RowGroup<'a>> = Vec::new();
    let mut storyline_idx: FxHashMap<i64, usize> = FxHashMap::default();
    let mut contact_pairs: FxHashMap<(Option<i64>, Option<i64>), Vec<usize>> = FxHashMap::default();
    let mut envoy_idx: FxHashMap<(&str, Option<i64>, Option<i64>, Option<i64>), usize> =
        FxHashMap::default();

    for ev in deduped {
        if let Some(sid) = ev.storyline_id {
            if let Some(&ri) = storyline_idx.get(&sid) {
                rows[ri].events.push(ev);
                continue;
            }
            if let Some(st) = storylines.get(&sid) {
                let pair_key = if st.stype == "first_contact" {
                    let a = st.country_id;
                    let b = st.target_country_id;
                    Some(if a <= b { (a, b) } else { (b, a) })
                } else {
                    None
                };
                let mut merged_into = None;
                if let Some(pk) = pair_key {
                    if let Some(cands) = contact_pairs.get(&pk) {
                        for &ri in cands {
                            let existing = &rows[ri].storylines;
                            if existing.iter().all(|s| s.country_id != st.country_id)
                                && existing.iter().any(|s| spans_overlap(s, st))
                            {
                                merged_into = Some(ri);
                                break;
                            }
                        }
                    }
                }
                if let Some(ri) = merged_into {
                    rows[ri].storylines.push(st);
                    rows[ri].keys.push(format!("s{}", sid));
                    rows[ri].start_days = rows[ri].start_days.min(st.start_days);
                    rows[ri].year = year_of(rows[ri].start_days);
                    rows[ri].events.push(ev);
                    storyline_idx.insert(sid, ri);
                } else {
                    let (cat, tier) = storyline_meta(&st.stype);
                    let ri = rows.len();
                    let k = format!("s{}", sid);
                    rows.push(RowGroup {
                        key: k.clone(),
                        keys: vec![k],
                        year: year_of(st.start_days),
                        start_days: st.start_days,
                        end_days: st.end_days,
                        category: cat,
                        tier,
                        storylines: vec![st],
                        events: vec![ev],
                    });
                    storyline_idx.insert(sid, ri);
                    if let Some(pk) = pair_key {
                        contact_pairs.entry(pk).or_default().push(ri);
                    }
                }
                continue;
            }
        }

        if is_envoy_type(&ev.event_type) {
            let end_d = ev.end_days.or_else(|| {
                let lid = ev.leader_id?;
                let &(active, last_d) = leader_status.get(&lid)?;
                if active == Some(false) {
                    last_d.map(|ld| ev.start_days.max(ld - 1))
                } else {
                    None
                }
            });
            let key = (
                ev.event_type.as_str(),
                ev.country_id,
                ev.target_country_id,
                ev.description_id,
            );
            if let Some(&ri) = envoy_idx.get(&key) {
                let cur_end = rows[ri].end_days;
                if cur_end.is_none() || ev.start_days <= cur_end.unwrap() + ENVOY_MAX_GAP_DAYS {
                    rows[ri].events.push(ev);
                    rows[ri].end_days = match (cur_end, end_d) {
                        (None, _) | (_, None) => None,
                        (Some(a), Some(b)) => Some(a.max(b)),
                    };
                    continue;
                }
            }
            let (cat, tier) = event_meta(&ev.event_type);
            let ri = rows.len();
            let k = format!("e{}", ev.id);
            rows.push(RowGroup {
                key: k.clone(),
                keys: vec![k],
                year: year_of(ev.start_days),
                start_days: ev.start_days,
                end_days: end_d,
                category: cat,
                tier,
                storylines: Vec::new(),
                events: vec![ev],
            });
            envoy_idx.insert(key, ri);
            continue;
        }

        let (cat, tier) = event_meta(&ev.event_type);
        let k = format!("e{}", ev.id);
        rows.push(RowGroup {
            key: k.clone(),
            keys: vec![k],
            year: year_of(ev.start_days),
            start_days: ev.start_days,
            end_days: ev.end_days,
            category: cat,
            tier,
            storylines: Vec::new(),
            events: vec![ev],
        });
    }

    let _ = event_types_matching;
    GroupedResult { rows }
}

fn compute_window(year_counts: &BTreeMap<i64, usize>, params: &LedgerParams) -> Vec<i64> {
    if let Some(y) = params.year {
        return vec![y];
    }
    let mut years: Vec<i64> = year_counts.keys().copied().collect();
    if params.newest_first {
        years.reverse();
        if let Some(b) = params.before {
            years.retain(|&y| y < b);
        }
    } else if let Some(a) = params.after {
        years.retain(|&y| y > a);
    }
    let mut page = Vec::new();
    let mut total = 0;
    for y in years {
        page.push(y);
        total += year_counts.get(&y).copied().unwrap_or(0);
        if total >= PAGE_EVENTS {
            break;
        }
    }
    page
}

fn batch_load_entities(
    conn: &Connection,
    game_id: &str,
    events: &[&RawEvent],
    storylines: &FxHashMap<i64, StorylineRow>,
    hidden_countries: &FxHashSet<i64>,
    state: &AppState,
) -> Result<EntityMaps, String> {
    let enc_game = urlencoding::encode(game_id).into_owned();
    let mut c_ids = FxHashSet::default();
    let mut l_ids = FxHashSet::default();
    let mut s_ids = FxHashSet::default();
    let mut p_ids = FxHashSet::default();
    let mut w_ids = FxHashSet::default();
    let mut f_ids = FxHashSet::default();
    let mut fed_ids = FxHashSet::default();
    let mut fl_ids = FxHashSet::default();
    let mut d_ids = FxHashSet::default();
    let mut cb_ids = FxHashSet::default();

    for ev in events {
        if let Some(x) = ev.country_id { c_ids.insert(x); }
        if let Some(x) = ev.target_country_id { c_ids.insert(x); }
        if let Some(x) = ev.leader_id { l_ids.insert(x); }
        if let Some(x) = ev.system_id { s_ids.insert(x); }
        if let Some(x) = ev.planet_id { p_ids.insert(x); }
        if let Some(x) = ev.war_id { w_ids.insert(x); }
        if let Some(x) = ev.faction_id { f_ids.insert(x); }
        if let Some(x) = ev.federation_id { fed_ids.insert(x); }
        if let Some(x) = ev.fleet_id { fl_ids.insert(x); }
        if let Some(x) = ev.description_id { d_ids.insert(x); }
        if let Some(x) = ev.combat_id { cb_ids.insert(x); }
        if let Some(sid) = ev.storyline_id {
            if let Some(st) = storylines.get(&sid) {
                if let Some(x) = st.country_id { c_ids.insert(x); }
                if let Some(x) = st.target_country_id { c_ids.insert(x); }
                if let Some(x) = st.leader_id { l_ids.insert(x); }
                if let Some(x) = st.system_id { s_ids.insert(x); }
                if let Some(x) = st.planet_id { p_ids.insert(x); }
            }
        }
    }

    // Load combats first to discover participant countries
    let mut combat_raw: FxHashMap<i64, (bool, f64, f64, Vec<(i64, bool)>)> = FxHashMap::default();
    let cb_vec: Vec<i64> = cb_ids.into_iter().collect();
    for chunk in cb_vec.chunks(500) {
        let ph = vec!["?"; chunk.len()].join(",");
        let sql = format!(
            "SELECT combat_id, attacker_victory, attacker_war_exhaustion, defender_war_exhaustion \
             FROM combat WHERE combat_id IN ({})",
            ph
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        for r in stmt.query_map(rusqlite::params_from_iter(chunk.iter().copied()), |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, Option<bool>>(1)?.unwrap_or(false),
                r.get::<_, Option<f64>>(2)?.unwrap_or(0.0),
                r.get::<_, Option<f64>>(3)?.unwrap_or(0.0),
            ))
        }).map_err(|e| e.to_string())?.flatten() {
            combat_raw.insert(r.0, (r.1, r.2, r.3, Vec::new()));
        }
        let psql = format!(
            "SELECT cp.combat_id, wp.country_id, cp.is_attacker \
             FROM combat_participant cp \
             JOIN war_participant wp ON wp.warparticipant_id = cp.war_participant_id \
             WHERE cp.combat_id IN ({})",
            ph
        );
        let mut pstmt = conn.prepare(&psql).map_err(|e| e.to_string())?;
        for r in pstmt.query_map(rusqlite::params_from_iter(chunk.iter().copied()), |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, Option<i64>>(1)?,
                r.get::<_, Option<bool>>(2)?.unwrap_or(false),
            ))
        }).map_err(|e| e.to_string())?.flatten() {
            if let Some(cid) = r.1 {
                c_ids.insert(cid);
                if let Some(entry) = combat_raw.get_mut(&r.0) {
                    entry.3.push((cid, r.2));
                }
            }
        }
    }

    // Load war participant countries for fallback war names
    let w_vec: Vec<i64> = w_ids.iter().copied().collect();
    let mut war_parts: FxHashMap<i64, Vec<(i64, bool)>> = FxHashMap::default();
    for chunk in w_vec.chunks(500) {
        let ph = vec!["?"; chunk.len()].join(",");
        let sql = format!("SELECT war_id, country_id, is_attacker FROM war_participant WHERE war_id IN ({})", ph);
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        for r in stmt.query_map(rusqlite::params_from_iter(chunk.iter().copied()), |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, Option<i64>>(1)?, r.get::<_, Option<bool>>(2)?.unwrap_or(false)))
        }).map_err(|e| e.to_string())?.flatten() {
            if let Some(cid) = r.1 {
                c_ids.insert(cid);
                war_parts.entry(r.0).or_default().push((cid, r.2));
            }
        }
    }

    let link_of = |kind: &str, id: i64, text: &str| {
        format!(r#"<a class="textlink" href="/history/{}?{}={}">{}</a>"#, enc_game, kind, id, html_escape(text))
    };

    // Countries
    let mut countries = FxHashMap::default();
    let c_vec: Vec<i64> = c_ids.into_iter().collect();
    for chunk in c_vec.chunks(500) {
        let ph = vec!["?"; chunk.len()].join(",");
        let sql = format!("SELECT country_id, country_name, country_id_in_game, country_type FROM country WHERE country_id IN ({})", ph);
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        for r in stmt.query_map(rusqlite::params_from_iter(chunk.iter().copied()), |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?.unwrap_or_default(), r.get::<_, Option<i64>>(2)?.unwrap_or(0), r.get::<_, Option<String>>(3)?))
        }).map_err(|e| e.to_string())?.flatten() {
            let plain = format!("{} ({})", state.loc.render_name_or_prettify(&r.1), r.2);
            let link = link_of("country", r.0, &plain);
            countries.insert(r.0, (plain, link, r.3, hidden_countries.contains(&r.0)));
        }
    }

    // Leaders
    let mut leaders = FxHashMap::default();
    let l_vec: Vec<i64> = l_ids.into_iter().collect();
    for chunk in l_vec.chunks(500) {
        let ph = vec!["?"; chunk.len()].join(",");
        let sql = format!("SELECT leader_id, first_name, second_name, leader_class, is_active, last_date FROM leader WHERE leader_id IN ({})", ph);
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        for r in stmt.query_map(rusqlite::params_from_iter(chunk.iter().copied()), |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                r.get::<_, Option<bool>>(4)?,
                r.get::<_, Option<i64>>(5)?,
            ))
        }).map_err(|e| e.to_string())?.flatten() {
            let plain = format!("{} {}", state.loc.render_name(&r.1), state.loc.render_name(&r.2)).trim().to_string();
            let link = link_of("leader", r.0, &plain);
            leaders.insert(r.0, (leader_class_label(&r.3), plain, link, r.4, r.5));
        }
    }

    // Planets (and collect their system_ids)
    let mut planets = FxHashMap::default();
    let p_vec: Vec<i64> = p_ids.into_iter().collect();
    for chunk in p_vec.chunks(500) {
        let ph = vec!["?"; chunk.len()].join(",");
        let sql = format!("SELECT planet_id, planet_name, planet_class, system_id FROM planet WHERE planet_id IN ({})", ph);
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        for r in stmt.query_map(rusqlite::params_from_iter(chunk.iter().copied()), |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?.unwrap_or_default(), r.get::<_, Option<String>>(2)?, r.get::<_, Option<i64>>(3)?))
        }).map_err(|e| e.to_string())?.flatten() {
            let plain = state.loc.render_name(&r.1);
            let link = link_of("planet", r.0, &plain);
            let cls = r.2.as_deref().map(|pc| state.loc.lookup_id_name(pc, "pc", ""));
            if let Some(sid) = r.3 {
                s_ids.insert(sid);
            }
            planets.insert(r.0, (plain, link, cls, r.3));
        }
    }

    // Systems
    let mut systems = FxHashMap::default();
    let s_vec: Vec<i64> = s_ids.into_iter().collect();
    for chunk in s_vec.chunks(500) {
        let ph = vec!["?"; chunk.len()].join(",");
        let sql = format!("SELECT system_id, name FROM system WHERE system_id IN ({})", ph);
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        for r in stmt.query_map(rusqlite::params_from_iter(chunk.iter().copied()), |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?.unwrap_or_default()))
        }).map_err(|e| e.to_string())?.flatten() {
            let plain = state.loc.render_name(&r.1);
            let link = link_of("system", r.0, &plain);
            systems.insert(r.0, (plain, link));
        }
    }

    // Wars
    let mut wars = FxHashMap::default();
    for chunk in w_vec.chunks(500) {
        let ph = vec!["?"; chunk.len()].join(",");
        let sql = format!("SELECT war_id, name FROM war WHERE war_id IN ({})", ph);
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        for r in stmt.query_map(rusqlite::params_from_iter(chunk.iter().copied()), |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?))
        }).map_err(|e| e.to_string())?.flatten() {
            let has_ingame = r.1.as_deref().map(|n| !n.trim().is_empty()).unwrap_or(false);
            let plain = if has_ingame {
                state.loc.render_name(r.1.as_deref().unwrap_or(""))
            } else if let Some(ps) = war_parts.get(&r.0) {
                let a = ps.iter().find(|p| p.1).and_then(|p| countries.get(&p.0)).map(|c| c.0.as_str()).unwrap_or("Unknown");
                let d = ps.iter().find(|p| !p.1).and_then(|p| countries.get(&p.0)).map(|c| c.0.as_str()).unwrap_or("Unknown");
                format!("{} vs {}", a, d)
            } else {
                format!("War #{}", r.0)
            };
            let link = link_of("war", r.0, &plain);
            wars.insert(r.0, (plain, link, has_ingame));
        }
    }

    // Factions
    let mut factions = FxHashMap::default();
    let f_vec: Vec<i64> = f_ids.into_iter().collect();
    for chunk in f_vec.chunks(500) {
        let ph = vec!["?"; chunk.len()].join(",");
        let sql = format!("SELECT faction_id, faction_name FROM political_faction WHERE faction_id IN ({})", ph);
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        for r in stmt.query_map(rusqlite::params_from_iter(chunk.iter().copied()), |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?.unwrap_or_default()))
        }).map_err(|e| e.to_string())?.flatten() {
            factions.insert(r.0, state.loc.render_name_or_prettify(&r.1));
        }
    }

    // Federations
    let mut federations = FxHashMap::default();
    let fed_vec: Vec<i64> = fed_ids.into_iter().collect();
    for chunk in fed_vec.chunks(500) {
        let ph = vec!["?"; chunk.len()].join(",");
        let sql = format!("SELECT federation_id, name, federation_type FROM federation WHERE federation_id IN ({})", ph);
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        for r in stmt.query_map(rusqlite::params_from_iter(chunk.iter().copied()), |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?.unwrap_or_default(), r.get::<_, Option<String>>(2)?.unwrap_or_default()))
        }).map_err(|e| e.to_string())?.flatten() {
            let nm = state.loc.render_name(&r.1);
            let ty = state.loc.lookup_id_name(&r.2, "", "");
            let title = format!(r#"{} "{}""#, ty, nm);
            federations.insert(r.0, (nm, title));
        }
    }

    // Fleets
    let mut fleets = FxHashMap::default();
    let fl_vec: Vec<i64> = fl_ids.into_iter().collect();
    for chunk in fl_vec.chunks(500) {
        let ph = vec!["?"; chunk.len()].join(",");
        let sql = format!("SELECT fleet_id, name, is_civilian_fleet FROM fleet WHERE fleet_id IN ({})", ph);
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        for r in stmt.query_map(rusqlite::params_from_iter(chunk.iter().copied()), |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?.unwrap_or_default(), r.get::<_, Option<bool>>(2)?.unwrap_or(false)))
        }).map_err(|e| e.to_string())?.flatten() {
            fleets.insert(r.0, (state.loc.render_name(&r.1), r.2));
        }
    }

    // Shared descriptions
    let mut descs = FxHashMap::default();
    let d_vec: Vec<i64> = d_ids.into_iter().collect();
    for chunk in d_vec.chunks(500) {
        let ph = vec!["?"; chunk.len()].join(",");
        let sql = format!("SELECT description_id, text FROM shared_description WHERE description_id IN ({})", ph);
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        for r in stmt.query_map(rusqlite::params_from_iter(chunk.iter().copied()), |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?.unwrap_or_default()))
        }).map_err(|e| e.to_string())?.flatten() {
            descs.insert(r.0, r.1);
        }
    }

    // Finalize combats
    let mut combats = FxHashMap::default();
    for (cb_id, (att_vic, att_exh, def_exh, parts)) in combat_raw {
        let mut attackers = Vec::new();
        let mut defenders = Vec::new();
        for (cid, is_att) in parts {
            if let Some(c) = countries.get(&cid) {
                let pair = (c.0.clone(), c.1.clone());
                if is_att { attackers.push(pair); } else { defenders.push(pair); }
            }
        }
        attackers.sort_by(|a, b| a.0.cmp(&b.0));
        defenders.sort_by(|a, b| a.0.cmp(&b.0));
        combats.insert(
            cb_id,
            CombatInfo {
                attackers,
                defenders,
                attacker_victory: att_vic,
                att_exh: format!("{:.1}%", 100.0 * att_exh),
                def_exh: format!("{:.1}%", 100.0 * def_exh),
            },
        );
    }

    Ok(EntityMaps {
        enc_game,
        countries,
        leaders,
        systems,
        planets,
        wars,
        factions,
        federations,
        fleets,
        descs,
        combats,
        storylines: storylines.clone(),
    })
}

fn build_row_view(
    rg: &RowGroup<'_>,
    maps: &EntityMaps,
    loc: &crate::loc::Localizer,
    _leader_status: &FxHashMap<i64, (Option<bool>, Option<i64>)>,
) -> RowView {
    let start_str = days_to_date(rg.start_days);
    let (sy, md) = start_str.split_once('.').unwrap_or(("2200", "01.01"));
    let date_year = (sy.parse::<i64>().unwrap_or(rg.year) != rg.year).then(|| sy.to_string());

    if !rg.storylines.is_empty() {
        let st = rg.storylines[0];
        let title = if st.stype == "situation" {
            loc.situation_name(&st.title)
        } else {
            loc.render_name(&st.title)
        };
        let country = st.country_id.and_then(|id| maps.countries.get(&id)).map(|c| (c.0.clone(), c.1.clone()));
        let target = st.target_country_id.and_then(|id| maps.countries.get(&id)).map(|c| (c.0.clone(), c.1.clone()));
        let leader = st.leader_id.and_then(|id| maps.leaders.get(&id)).map(|l| (l.0.clone(), l.1.clone(), l.2.clone()));
        let system = st.system_id.and_then(|id| maps.systems.get(&id)).map(|s| (s.0.clone(), s.1.clone()));
        let planet = st.planet_id.and_then(|id| maps.planets.get(&id)).map(|p| (p.0.clone(), p.1.clone(), p.2.clone()));
        let html = render_storyline_sentence(
            &st.stype,
            &title,
            country.as_ref(),
            target.as_ref(),
            leader.as_ref(),
            system.as_ref(),
            planet.as_ref(),
        );
        let neg = st.stype == "situation"
            && loc.situation_type(&st.title).map(|d| d.negative).unwrap_or(false);
        let st_label = storyline_state_label(&st.stype, &st.state, neg, st.progress);
        let mut stages: Vec<StageView> = rg
            .events
            .iter()
            .filter_map(|ev| {
                let idx = ev.stage_index?;
                let prefix = match st.stype.as_str() {
                    "dig_site" => "Chapter",
                    "astral_rift" => "Step",
                    _ => "Stage",
                };
                let detail = ev.description_id.and_then(|id| maps.descs.get(&id)).map(|s| s.as_str()).unwrap_or("");
                let shtml = if detail.is_empty() {
                    format!("{} {}", prefix, idx)
                } else {
                    format!("{} {}: {}", prefix, idx, html_escape(&loc.lookup_key(detail)))
                };
                Some(StageView {
                    start_date: days_to_date(ev.start_days),
                    html: shtml,
                })
            })
            .collect();
        stages.sort_by(|a, b| a.start_date.cmp(&b.start_date));
        let sc_label = if !stages.is_empty() {
            stage_count_label(&st.stype, stages.len())
        } else {
            String::new()
        };
        return RowView {
            key: rg.key.clone(),
            keys: rg.keys.clone(),
            category: rg.category.slug(),
            category_label: rg.category.label(),
            tier: rg.tier as i32,
            date: md.to_string(),
            date_year,
            end_date: None,
            html,
            is_new: false,
            is_storyline: true,
            state: st.state.clone(),
            state_label: st_label,
            stage_count_label: sc_label,
            stages,
        };
    }

    let ev = rg.events[0];
    let desc_raw = ev
        .description_id
        .and_then(|id| maps.descs.get(&id))
        .map(String::as_str)
        .unwrap_or("");
    let desc_rendered = if desc_raw.starts_with('{') {
        loc.render_name(desc_raw)
    } else if !desc_raw.is_empty() {
        loc.lookup_key(desc_raw)
    } else {
        String::new()
    };

    let mut leaders_merged = Vec::new();
    let mut seen_l = FxHashSet::default();
    if rg.events.len() > 1 {
        for e in &rg.events {
            if let Some(lid) = e.leader_id {
                if seen_l.insert(lid) {
                    if let Some(l) = maps.leaders.get(&lid) {
                        leaders_merged.push((l.0.clone(), l.1.clone(), l.2.clone()));
                    }
                }
            }
        }
    }
    let other_envoys = (leaders_merged.len() as i64 - MAX_NAMED_ENVOYS as i64).max(0);
    if leaders_merged.len() > MAX_NAMED_ENVOYS {
        leaders_merged.truncate(MAX_NAMED_ENVOYS);
    }

    let planet = ev
        .planet_id
        .and_then(|id| maps.planets.get(&id))
        .map(|p| (p.0.clone(), p.1.clone(), p.2.clone()));
    let system = ev
        .system_id
        .and_then(|id| maps.systems.get(&id))
        .map(|s| (s.0.clone(), s.1.clone()))
        .or_else(|| {
            ev.planet_id
                .and_then(|id| maps.planets.get(&id))
                .and_then(|p| p.3)
                .and_then(|sid| maps.systems.get(&sid))
                .map(|s| (s.0.clone(), s.1.clone()))
        });
    let fed = ev.federation_id.and_then(|id| maps.federations.get(&id));
    let end_date = if is_span_type(&ev.event_type) {
        rg.end_days.map(days_to_date)
    } else {
        None
    };

    let sctx = SentenceCtx {
        event_type: &ev.event_type,
        desc_raw,
        desc_rendered,
        country: ev.country_id.and_then(|id| maps.countries.get(&id)).map(|c| (c.0.clone(), c.1.clone())),
        target: ev.target_country_id.and_then(|id| maps.countries.get(&id)).map(|c| (c.0.clone(), c.1.clone())),
        leader: ev.leader_id.and_then(|id| maps.leaders.get(&id)).map(|l| (l.0.clone(), l.1.clone(), l.2.clone())),
        leaders: leaders_merged,
        other_envoys,
        assignment_count: rg.events.len(),
        system,
        planet,
        war: ev.war_id.and_then(|id| maps.wars.get(&id)).cloned(),
        federation_name: fed.map(|f| f.0.clone()),
        federation_title: fed.map(|f| f.1.clone()),
        faction_name: ev.faction_id.and_then(|id| maps.factions.get(&id)).cloned(),
        fleet_name: ev.fleet_id.and_then(|id| maps.fleets.get(&id)).cloned(),
        end_date: end_date.clone(),
        combat: ev.combat_id.and_then(|id| maps.combats.get(&id).map(|cb| CombatInfo {
            attackers: cb.attackers.clone(),
            defenders: cb.defenders.clone(),
            attacker_victory: cb.attacker_victory,
            att_exh: cb.att_exh.clone(),
            def_exh: cb.def_exh.clone(),
        })),
        loc,
    };
    let _ = &maps.enc_game;
    let _ = &maps.storylines;
    let html = render_event_sentence(&sctx);

    RowView {
        key: rg.key.clone(),
        keys: rg.keys.clone(),
        category: rg.category.slug(),
        category_label: rg.category.label(),
        tier: rg.tier as i32,
        date: md.to_string(),
        date_year,
        end_date,
        html,
        is_new: false,
        is_storyline: false,
        state: String::new(),
        state_label: String::new(),
        stage_count_label: String::new(),
        stages: Vec::new(),
    }
}

pub fn build_entity_facts(
    conn: &Connection,
    game_id: &str,
    kind: &str,
    entity_id: i64,
    hidden_countries: &FxHashSet<i64>,
    state: &AppState,
) -> Result<Option<(String, bool, Vec<FactView>)>, String> {
    let enc_g = urlencoding::encode(game_id);
    let link_of = |k: &str, id: i64, text: &str| {
        format!(r#"<a class="textlink" href="/history/{}?{}={}">{}</a>"#, enc_g, k, id, html_escape(text))
    };
    let push_fact = |out: &mut Vec<FactView>, label: &str, value: String| {
        let plain = strip_html_tags(&value);
        if plain.trim().is_empty() || plain.trim() == "-" {
            return;
        }
        let is_long = plain.chars().count() > 70;
        let count = if is_long { value.matches(", ").count() + 1 } else { 0 };
        out.push(FactView {
            label: label.to_string(),
            value,
            is_long,
            count,
        });
    };

    let mut facts = Vec::new();
    match kind {
        "country" => {
            let Ok((cname, cig, ctype, origin, is_player, ruler_id)) = conn.query_row(
                "SELECT country_name, country_id_in_game, country_type, origin, is_player, ruler_id FROM country WHERE country_id = ?1",
                [entity_id],
                |r| Ok((
                    r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                    r.get::<_, Option<i64>>(1)?.unwrap_or(0),
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<bool>>(4)?.unwrap_or(false),
                    r.get::<_, Option<i64>>(5)?,
                )),
            ) else {
                return Ok(None);
            };
            let name = format!("{} ({})", state.loc.render_name_or_prettify(&cname), cig);
            let ct_label = match ctype.as_deref() {
                Some("default") => "Empire".into(),
                Some(t) => state.loc.lookup_id_name(t, "", ""),
                None => "Unknown".into(),
            };
            push_fact(&mut facts, "Country Type", html_escape(&ct_label));
            if let Ok((gov_type, pers, auth, e1, e2, e3, e4, e5)) = conn.query_row(
                "SELECT gov_type, personality, authority, ethics_1, ethics_2, ethics_3, ethics_4, ethics_5 \
                 FROM government WHERE country_id = ?1 ORDER BY start_date_days DESC LIMIT 1",
                [entity_id],
                |r| Ok((
                    r.get::<_, Option<String>>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<String>>(5)?,
                    r.get::<_, Option<String>>(6)?,
                    r.get::<_, Option<String>>(7)?,
                )),
            ) {
                if let Some(p) = pers {
                    push_fact(&mut facts, "Personality", html_escape(&state.loc.lookup_id_name(&p, "", "personality_")));
                }
                if let Some(gt) = gov_type {
                    push_fact(&mut facts, "Government Type", html_escape(&state.loc.lookup_key(&gt)));
                }
                if let Some(au) = auth {
                    push_fact(&mut facts, "Authority", html_escape(&state.loc.lookup_key(&au)));
                }
                let mut ethics: Vec<String> = [e1, e2, e3, e4, e5]
                    .into_iter()
                    .flatten()
                    .map(|e| state.loc.lookup_key(&e))
                    .collect();
                ethics.sort();
                if !ethics.is_empty() {
                    push_fact(&mut facts, "Ethics", html_escape(&ethics.join(", ")));
                }
            }
            if let Some(org) = origin {
                push_fact(&mut facts, "Origin", html_escape(&state.loc.lookup_key(&org)));
            }
            if let Some(rid) = ruler_id {
                if let Ok((f, s)) = conn.query_row("SELECT first_name, second_name FROM leader WHERE leader_id = ?1", [rid], |r| {
                    Ok((r.get::<_, Option<String>>(0)?.unwrap_or_default(), r.get::<_, Option<String>>(1)?.unwrap_or_default()))
                }) {
                    let rn = format!("{} {}", state.loc.render_name(&f), state.loc.render_name(&s)).trim().to_string();
                    push_fact(&mut facts, "Ruler", link_of("leader", rid, &rn));
                }
            }
            let _ = hidden_countries;
            Ok(Some((name, is_player, facts)))
        }
        "leader" => {
            let Ok((fn_r, sn_r, lcls, sub, active, hired, cid)) = conn.query_row(
                "SELECT first_name, second_name, leader_class, subclass, is_active, date_hired, country_id FROM leader WHERE leader_id = ?1",
                [entity_id],
                |r| Ok((
                    r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                    r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, Option<bool>>(4)?.unwrap_or(false),
                    r.get::<_, Option<i64>>(5)?,
                    r.get::<_, Option<i64>>(6)?,
                )),
            ) else {
                return Ok(None);
            };
            let name = format!("{} {}", state.loc.render_name(&fn_r), state.loc.render_name(&sn_r)).trim().to_string();
            let mut cls_val = html_escape(&leader_class_label(&lcls));
            if let Some(country_id) = cid {
                if let Ok((cn, cig)) = conn.query_row("SELECT country_name, country_id_in_game FROM country WHERE country_id = ?1", [country_id], |r| {
                    Ok((r.get::<_, Option<String>>(0)?.unwrap_or_default(), r.get::<_, Option<i64>>(1)?.unwrap_or(0)))
                }) {
                    let cl = format!("{} ({})", state.loc.render_name_or_prettify(&cn), cig);
                    cls_val = format!("{} in the {}", cls_val, link_of("country", country_id, &cl));
                }
            }
            push_fact(&mut facts, "Class", cls_val);
            if let Some(sc) = sub {
                push_fact(&mut facts, "Subclass", html_escape(&state.loc.lookup_key(&sc)));
            }
            if let Some(hd) = hired {
                push_fact(&mut facts, "Hired", days_to_date(hd));
            }
            push_fact(&mut facts, "Status", if active { "Active".into() } else { "Dead or retired".into() });
            Ok(Some((name, false, facts)))
        }
        "war" => {
            let Ok((wname, sd, ed, outcome)) = conn.query_row(
                "SELECT name, start_date_days, end_date_days, outcome FROM war WHERE war_id = ?1",
                [entity_id],
                |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<i64>>(1)?, r.get::<_, Option<i64>>(2)?, r.get::<_, Option<String>>(3)?)),
            ) else {
                return Ok(None);
            };
            let name = wname.as_deref().filter(|s| !s.trim().is_empty()).map(|s| state.loc.render_name(s)).unwrap_or_else(|| format!("War #{}", entity_id));
            if let Some(s) = sd { push_fact(&mut facts, "Start date", days_to_date(s)); }
            if let Some(e) = ed { push_fact(&mut facts, "End date", days_to_date(e)); }
            if let Some(o) = outcome { push_fact(&mut facts, "Outcome", html_escape(&o.replace('_', " "))); }
            Ok(Some((name, false, facts)))
        }
        "system" => {
            let Ok((sname, sc, cid)) = conn.query_row(
                "SELECT name, star_class, country_id FROM system WHERE system_id = ?1",
                [entity_id],
                |r| Ok((r.get::<_, Option<String>>(0)?.unwrap_or_default(), r.get::<_, Option<String>>(1)?, r.get::<_, Option<i64>>(2)?)),
            ) else {
                return Ok(None);
            };
            let name = state.loc.render_name(&sname);
            if let Some(s) = sc {
                push_fact(&mut facts, "Star Class", html_escape(&state.loc.lookup_id_name(&s, "sc", "")));
            }
            if let Some(owner) = cid {
                if !hidden_countries.contains(&owner) {
                    if let Ok((cn, cig)) = conn.query_row("SELECT country_name, country_id_in_game FROM country WHERE country_id = ?1", [owner], |r| {
                        Ok((r.get::<_, Option<String>>(0)?.unwrap_or_default(), r.get::<_, Option<i64>>(1)?.unwrap_or(0)))
                    }) {
                        let cl = format!("{} ({})", state.loc.render_name_or_prettify(&cn), cig);
                        push_fact(&mut facts, "Owner", link_of("country", owner, &cl));
                    }
                }
            }
            Ok(Some((name, false, facts)))
        }
        "planet" => {
            let Ok((pname, pc, sid)) = conn.query_row(
                "SELECT planet_name, planet_class, system_id FROM planet WHERE planet_id = ?1",
                [entity_id],
                |r| Ok((r.get::<_, Option<String>>(0)?.unwrap_or_default(), r.get::<_, Option<String>>(1)?, r.get::<_, Option<i64>>(2)?)),
            ) else {
                return Ok(None);
            };
            let name = state.loc.render_name(&pname);
            if let Some(s) = sid {
                if let Ok(sn) = conn.query_row("SELECT name FROM system WHERE system_id = ?1", [s], |r| r.get::<_, Option<String>>(0)) {
                    let sname = state.loc.render_name(sn.as_deref().unwrap_or(""));
                    push_fact(&mut facts, "System", link_of("system", s, &sname));
                }
            }
            let pc_label = pc.as_deref().map(|p| state.loc.lookup_id_name(p, "pc", "")).unwrap_or_else(|| "Destroyed (no trace remains)".into());
            push_fact(&mut facts, "Planet Class", html_escape(&pc_label));
            Ok(Some((name, false, facts)))
        }
        _ => Ok(None),
    }
}

fn build_focus_view(
    conn: &Connection,
    game_id: &str,
    kind: &str,
    entity_id: i64,
    hidden_countries: &FxHashSet<i64>,
    state: &AppState,
) -> Result<Option<FocusView>, String> {
    let Some((name, is_player, all_facts)) =
        build_entity_facts(conn, game_id, kind, entity_id, hidden_countries, state)?
    else {
        return Ok(None);
    };
    let kind_label = match kind {
        "country" => "Empire",
        "leader" => "Leader",
        "war" => "War",
        "system" => "System",
        "planet" => "Planet",
        _ => kind,
    };
    let long_facts: Vec<FactView> = all_facts.iter().filter(|f| f.is_long).map(|f| FactView {
        label: f.label.clone(),
        value: f.value.clone(),
        is_long: true,
        count: f.count,
    }).collect();
    let short_facts: Vec<FactView> = all_facts.into_iter().filter(|f| !f.is_long).collect();
    let _ = year_start_days;
    Ok(Some(FocusView {
        kind: match kind_label {
            "Empire" => "Empire",
            "Leader" => "Leader",
            "War" => "War",
            "System" => "System",
            "Planet" => "Planet",
            _ => "Entity",
        },
        name,
        is_player,
        facts: short_facts,
        long_facts,
    }))
}

pub fn load_recent_events_html(
    conn: &Connection,
    game_id: &str,
    kind: &str,
    entity_id: i64,
    show_all: bool,
    hidden_countries: &FxHashSet<i64>,
    state: &AppState,
) -> Result<Vec<(String, String)>, String> {
    let params = LedgerParams {
        game_id: game_id.to_string(),
        level: "notable".into(),
        categories: Category::ALL.to_vec(),
        newest_first: true,
        before: None,
        after: None,
        year: None,
        part: None,
        base: None,
        focus_kind: Some(kind.to_string()),
        focus_id: Some(entity_id),
        focus_player: false,
    };
    let country_info = load_country_flags(conn, show_all, state)?;
    let other_ids: FxHashSet<i64> = country_info.iter().filter(|(_, c)| c.is_other_player).map(|(i, _)| *i).collect();
    let special_ids: FxHashSet<i64> = country_info.iter().filter(|(_, c)| !is_real_country(c.ctype.as_deref()) && !is_crisis_country(c.ctype.as_deref())).map(|(i, _)| *i).collect();
    let evs = load_candidate_events(conn, &params, &[], show_all, &state.config, &other_ids, &special_ids, hidden_countries)?;
    let storylines = load_all_storylines(conn)?;
    let leader_status = load_leader_statuses(conn)?;

    for min_tier in [Tier::Major, Tier::Routine] {
        let grouped = group_events_for_level(&evs, &storylines, &leader_status, &[], true, min_tier);
        if grouped.rows.is_empty() {
            continue;
        }
        let mut sorted: Vec<&RowGroup<'_>> = grouped.rows.iter().collect();
        sorted.sort_by(|a, b| b.start_days.cmp(&a.start_days));
        sorted.truncate(3);
        let refs: Vec<&RawEvent> = sorted.iter().flat_map(|r| r.events.iter().copied()).collect();
        let maps = batch_load_entities(conn, game_id, &refs, &storylines, hidden_countries, state)?;
        let out = sorted
            .into_iter()
            .map(|rg| {
                let rv = build_row_view(rg, &maps, &state.loc, &leader_status);
                (days_to_date(rg.start_days), rv.html)
            })
            .collect();
        return Ok(out);
    }
    Ok(Vec::new())
}
