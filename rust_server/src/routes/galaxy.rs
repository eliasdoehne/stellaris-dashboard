use crate::dates::days_to_date;
use crate::galaxy_voronoi::{build_voronoi, GalaxyPayload, RawSystem};
use crate::routes::{html_response, internal_error, render_404};
use crate::state::AppState;
use crate::templates::shell_ctx;
use crate::visibility::{effective_show_everything, has_met_player};
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use flate2::write::GzEncoder;
use flate2::Compression;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::VecDeque;
use std::io::Write;
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub struct CachedMap {
    pub last_gamestate_id: i64,
    pub etag: String,
    pub body: Arc<Vec<u8>>,
    pub gzipped: Arc<Vec<u8>>,
}

pub struct GalaxyCache {
    max_entries: usize,
    inner: Mutex<(VecDeque<(String, String)>, FxHashMap<(String, String), CachedMap>)>,
}

impl GalaxyCache {
    pub fn new(max_entries: usize) -> Self {
        Self {
            max_entries,
            inner: Mutex::new((VecDeque::new(), FxHashMap::default())),
        }
    }

    pub fn get(&self, key: &(String, String)) -> Option<CachedMap> {
        let mut g = self.inner.lock().unwrap();
        if let Some(entry) = g.1.get(key).cloned() {
            g.0.retain(|k| k != key);
            g.0.push_back(key.clone());
            return Some(entry);
        }
        None
    }

    pub fn put(&self, key: (String, String), entry: CachedMap) {
        let mut g = self.inner.lock().unwrap();
        g.0.retain(|k| k != &key);
        g.0.push_back(key.clone());
        g.1.insert(key, entry);
        while g.0.len() > self.max_entries {
            if let Some(old) = g.0.pop_front() {
                g.1.remove(&old);
            }
        }
    }
}

pub async fn galaxy_page_empty(State(state): State<Arc<AppState>>) -> Response {
    render_galaxy_page(state, String::new()).await
}

pub async fn galaxy_page(
    State(state): State<Arc<AppState>>,
    Path(game_id): Path<String>,
) -> Response {
    render_galaxy_page(state, game_id).await
}

async fn render_galaxy_page(state: Arc<AppState>, prefix: String) -> Response {
    let state_bg = Arc::clone(&state);
    let prefix_bg = prefix.clone();
    let res = tokio::task::spawn_blocking(move || -> Result<Option<String>, String> {
        let Some(game) = state_bg.game_index.resolve_available(&prefix_bg) else {
            return Ok(None);
        };
        let game_id = game.game_id.clone();
        let enc_g = urlencoding::encode(&game_id);
        let max_date = game.latest_date_days;
        let current_date = days_to_date(max_date);
        let galaxy_cfg = serde_json::json!({
            "gameName": game_id,
            "mapUrl": format!("/galaxy/{}/map.json", enc_g),
            "historyUrl": format!("/history/{}", enc_g),
            "maxDate": max_date,
            "labels": {
                "selectedSystem": "Selected system: %(system)s (%(owner)s)",
                "unclaimed": "Unclaimed",
                "loadFailed": "Failed to load galaxy map.",
            }
        });
        let (sections, games, tabs) =
            shell_ctx(&state_bg, "galaxy", Some(&game_id), Some(&game.country_name), Some(&current_date));
        let ctx = minijinja::context! {
            section => "galaxy",
            game_name => game_id,
            country => game.country_name,
            current_date => current_date,
            max_date => max_date,
            galaxy_config_json => galaxy_cfg.to_string(),
            game_sections => sections,
            shell_games => games,
            graph_tabs => tabs,
        };
        state_bg.render_template("galaxy_map.html", ctx).map(Some)
    })
    .await;

    match res {
        Ok(Ok(Some(html))) => html_response(html),
        Ok(Ok(None)) => render_404(&state, &prefix, true),
        Ok(Err(e)) => internal_error(e),
        Err(e) => internal_error(e),
    }
}

pub async fn galaxy_map_json(
    State(state): State<Arc<AppState>>,
    Path(prefix): Path<String>,
    req_headers: HeaderMap,
) -> Response {
    let state_bg = Arc::clone(&state);
    let res = tokio::task::spawn_blocking(move || -> Result<Option<CachedMap>, String> {
        let Some(game_id) = state_bg.game_index.resolve_known(&prefix) else {
            return Ok(None);
        };
        let conn = state_bg
            .db_pool
            .checkout(&game_id)
            .map_err(|e| format!("db open error: {}", e))?;
        let last_gs_id: i64 = conn
            .query_row(
                "SELECT COALESCE(MAX(gamestate_id), 0) FROM gamestate",
                [],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        let vis = state_bg.config.visibility_hash();
        let cache_key = (game_id.clone(), vis.clone());
        if let Some(entry) = state_bg.galaxy_cache.get(&cache_key) {
            if entry.last_gamestate_id == last_gs_id {
                return Ok(Some(entry));
            }
        }
        let payload = build_payload(&conn, &game_id, &state_bg)?;
        let body = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;
        let mut gz = GzEncoder::new(Vec::with_capacity(body.len() / 3), Compression::default());
        gz.write_all(&body).map_err(|e| e.to_string())?;
        let gzipped = gz.finish().map_err(|e| e.to_string())?;
        let entry = CachedMap {
            last_gamestate_id: last_gs_id,
            etag: format!("\"{}-{}-{}\"", game_id, last_gs_id, vis),
            body: Arc::new(body),
            gzipped: Arc::new(gzipped),
        };
        state_bg.galaxy_cache.put(cache_key, entry.clone());
        Ok(Some(entry))
    })
    .await;

    let entry = match res {
        Ok(Ok(Some(e))) => e,
        Ok(Ok(None)) => {
            return (
                StatusCode::NOT_FOUND,
                [(header::CONTENT_TYPE, "application/json")],
                r#"{"error":"unknown game"}"#,
            )
                .into_response();
        }
        Ok(Err(e)) => return internal_error(e),
        Err(e) => return internal_error(e),
    };

    let mut headers = HeaderMap::new();
    headers.insert(header::ETAG, entry.etag.parse().unwrap());
    headers.insert(header::CACHE_CONTROL, "private, no-cache".parse().unwrap());
    headers.insert(header::VARY, "Accept-Encoding".parse().unwrap());

    if let Some(inm) = req_headers.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()) {
        let matched = inm.split(',').map(str::trim).any(|tag| {
            tag == "*"
                || tag == entry.etag
                || tag.strip_prefix("W/").map(str::trim) == Some(entry.etag.as_str())
        });
        if matched {
            return (StatusCode::NOT_MODIFIED, headers).into_response();
        }
    }

    let wants_gzip = req_headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_ascii_lowercase().contains("gzip"))
        .unwrap_or(false);
    headers.insert(header::CONTENT_TYPE, "application/json".parse().unwrap());
    if wants_gzip {
        headers.insert(header::CONTENT_ENCODING, "gzip".parse().unwrap());
        (StatusCode::OK, headers, (*entry.gzipped).clone()).into_response()
    } else {
        (StatusCode::OK, headers, (*entry.body).clone()).into_response()
    }
}

pub async fn galaxy_timelapse_stub() -> Response {
    let html = r#"<div id="toast-slot" hx-swap-oob="innerHTML"><div class="toast toast--info" role="status">Timelapse export requires the Python dashboard server.</div></div>"#;
    html_response(html.into())
}

fn build_payload(
    conn: &rusqlite::Connection,
    game_id: &str,
    state: &AppState,
) -> Result<GalaxyPayload, String> {
    let show_everything = effective_show_everything(conn, &state.config);

    let mut systems: Vec<RawSystem> = Vec::new();
    let mut sys_stmt = conn
        .prepare_cached(
            "SELECT system_id, system_id_in_game, name, coordinate_x, coordinate_y, country_id \
             FROM system",
        )
        .map_err(|e| e.to_string())?;
    let sys_rows = sys_stmt
        .query_map([], |r| {
            Ok(RawSystem {
                system_id: r.get(0)?,
                system_id_in_game: r.get::<_, Option<i64>>(1)?.unwrap_or(0),
                name: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                x: r.get::<_, Option<f64>>(3)?.unwrap_or(0.0),
                y: r.get::<_, Option<f64>>(4)?.unwrap_or(0.0),
                owner_country_id: r.get(5)?,
            })
        })
        .map_err(|e| e.to_string())?;
    for row in sys_rows {
        systems.push(row.map_err(|e| e.to_string())?);
    }
    systems.sort_by_key(|s| s.system_id_in_game);

    let mut idx_by_in_game: FxHashMap<i64, usize> = FxHashMap::default();
    let mut idx_by_db_id: FxHashMap<i64, usize> = FxHashMap::default();
    let mut coords: Vec<(f64, f64)> = Vec::with_capacity(systems.len());
    let mut names: Vec<String> = Vec::with_capacity(systems.len());
    let mut sysids: Vec<i64> = Vec::with_capacity(systems.len());
    let mut xy: Vec<f64> = Vec::with_capacity(systems.len() * 2);

    for (i, s) in systems.iter().enumerate() {
        idx_by_in_game.insert(s.system_id_in_game, i);
        idx_by_db_id.insert(s.system_id, i);
        let fx = -s.x;
        let fy = -s.y;
        coords.push((fx, fy));
        xy.push((fx * 10.0).round() / 10.0);
        xy.push((fy * 10.0).round() / 10.0);
        names.push(state.loc.render_name(&s.name));
        sysids.push(s.system_id);
    }

    let voronoi = build_voronoi(&coords);

    // Hyperlanes (deduplicate undirected edges like nx.Graph does)
    let mut seen_lanes: FxHashSet<(usize, usize)> = FxHashSet::default();
    let mut lanes: Vec<usize> = Vec::new();
    let mut hl_stmt = conn
        .prepare_cached("SELECT system_one_id, system_two_id FROM hyperlane")
        .map_err(|e| e.to_string())?;
    let hl_rows = hl_stmt
        .query_map([], |r| Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, Option<i64>>(1)?)))
        .map_err(|e| e.to_string())?;
    for row in hl_rows {
        let (a, b) = row.map_err(|e| e.to_string())?;
        if let (Some(ia), Some(ib)) = (
            a.and_then(|id| idx_by_db_id.get(&id)),
            b.and_then(|id| idx_by_db_id.get(&id)),
        ) {
            let edge = ((*ia).min(*ib), (*ia).max(*ib));
            if seen_lanes.insert(edge) {
                lanes.push(*ia);
                lanes.push(*ib);
            }
        }
    }

    // Countries
    struct RawCountry {
        db_id: i64,
        key: i64,
        name: String,
        is_player: bool,
        first_contact: Option<i64>,
    }
    let mut countries = Vec::new();
    let mut key_by_db_id: FxHashMap<i64, i64> = FxHashMap::default();
    let mut c_stmt = conn
        .prepare_cached(
            "SELECT country_id, country_id_in_game, country_name, is_player, first_player_contact_date \
             FROM country",
        )
        .map_err(|e| e.to_string())?;
    let c_rows = c_stmt
        .query_map([], |r| {
            Ok(RawCountry {
                db_id: r.get(0)?,
                key: r.get::<_, Option<i64>>(1)?.unwrap_or(0),
                name: r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                is_player: r.get::<_, Option<bool>>(3)?.unwrap_or(false),
                first_contact: r.get(4)?,
            })
        })
        .map_err(|e| e.to_string())?;
    for row in c_rows {
        let c = row.map_err(|e| e.to_string())?;
        key_by_db_id.insert(c.db_id, c.key);
        countries.push(c);
    }

    // Ownership intervals
    let mut own: Vec<Vec<Option<i64>>> = vec![Vec::new(); systems.len()];
    let mut referenced: FxHashSet<i64> = FxHashSet::default();
    let mut o_stmt = conn
        .prepare_cached(
            "SELECT system_id, start_date_days, end_date_days, owner_country_id \
             FROM system_ownership \
             ORDER BY system_id ASC, start_date_days ASC, system_ownership_id ASC",
        )
        .map_err(|e| e.to_string())?;
    let o_rows = o_stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, Option<i64>>(0)?,
                r.get::<_, Option<i64>>(1)?,
                r.get::<_, Option<i64>>(2)?,
                r.get::<_, Option<i64>>(3)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    for row in o_rows {
        let (sid, start_d, end_d, owner_db) = row.map_err(|e| e.to_string())?;
        let Some(&idx) = sid.and_then(|id| idx_by_db_id.get(&id)) else {
            continue;
        };
        let key = owner_db.and_then(|id| key_by_db_id.get(&id).copied());
        own[idx].push(start_d);
        own[idx].push(end_d);
        own[idx].push(key);
        if let Some(k) = key {
            referenced.insert(k);
        }
    }

    let mut cur: Vec<Option<i64>> = vec![None; systems.len()];
    for (i, s) in systems.iter().enumerate() {
        let key = s.owner_country_id.and_then(|id| key_by_db_id.get(&id).copied());
        cur[i] = key;
        if let Some(k) = key {
            referenced.insert(k);
        }
    }

    let palette = state
        .colors
        .get_or_load(game_id, countries.len() as i64, conn, &state.config);
    let mut country_entries = FxHashMap::default();
    for c in countries {
        if !referenced.contains(&c.key) {
            continue;
        }
        if !(show_everything || has_met_player(c.is_player, c.first_contact)) {
            continue;
        }
        let rgb = palette.get_country(c.key);
        let label = format!("{} ({})", state.loc.render_name_or_prettify(&c.name), c.key);
        country_entries.insert(c.key.to_string(), (label, rgb, c.db_id));
    }

    Ok(GalaxyPayload {
        names,
        sysids,
        xy,
        verts: voronoi.verts,
        terr: voronoi.terr,
        ridges: voronoi.ridges,
        lanes,
        own,
        cur,
        countries: country_entries,
    })
}
