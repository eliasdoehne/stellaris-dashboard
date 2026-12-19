use crate::plots::build_tab_payload;
use crate::routes::{html_response, internal_error, render_404};
use crate::state::AppState;
use crate::templates::shell_ctx;
use crate::visibility::{effective_show_everything, is_hidden_country, is_real_country};
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use flate2::write::GzEncoder;
use flate2::Compression;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::io::Write;
use std::sync::{Arc, Mutex};

#[derive(Clone, Hash, PartialEq, Eq)]
struct GraphCacheKey {
    game_id: String,
    tab: String,
    perspective: Option<i64>,
    normalize: bool,
    cfg_hash: String,
}

#[derive(Clone)]
struct CachedTab {
    last_gamestate_id: i64,
    body: Arc<Vec<u8>>,
    gzipped: Arc<Vec<u8>>,
}

pub struct GraphCache {
    max_entries: usize,
    inner: Mutex<(VecDeque<GraphCacheKey>, FxHashMap<GraphCacheKey, CachedTab>)>,
}

impl GraphCache {
    pub fn new(max_entries: usize) -> Self {
        Self {
            max_entries,
            inner: Mutex::new((VecDeque::new(), FxHashMap::default())),
        }
    }

    fn get(&self, key: &GraphCacheKey) -> Option<CachedTab> {
        let mut g = self.inner.lock().unwrap();
        if let Some(v) = g.1.get(key).cloned() {
            g.0.retain(|k| k != key);
            g.0.push_back(key.clone());
            return Some(v);
        }
        None
    }

    fn put(&self, key: GraphCacheKey, val: CachedTab) {
        let mut g = self.inner.lock().unwrap();
        g.0.retain(|k| k != &key);
        g.0.push_back(key.clone());
        g.1.insert(key, val);
        while g.0.len() > self.max_entries {
            if let Some(old) = g.0.pop_front() {
                g.1.remove(&old);
            }
        }
    }
}

#[derive(Deserialize)]
pub struct TimelinePageQuery {
    game_name: Option<String>,
    tab: Option<String>,
}

#[derive(Deserialize)]
pub struct TabApiQuery {
    tab: Option<String>,
    perspective: Option<i64>,
    normalize: Option<String>,
}

#[derive(Serialize)]
struct CountryOption {
    label: String,
    value: Option<i64>,
}

pub async fn timeline_page(
    State(state): State<Arc<AppState>>,
    Query(q): Query<TimelinePageQuery>,
) -> Response {
    let prefix = q.game_name.unwrap_or_default();
    let req_tab = q.tab.unwrap_or_default();
    let state_bg = Arc::clone(&state);
    let prefix_bg = prefix.clone();
    let res = tokio::task::spawn_blocking(move || -> Result<Option<String>, String> {
        let Some(game) = state_bg.game_index.resolve_available(&prefix_bg) else {
            return Ok(None);
        };
        let game_id = game.game_id.clone();
        let tab_names = state_bg.config.tab_names();
        let graph_tab = if tab_names.contains(&req_tab) {
            req_tab
        } else {
            tab_names.first().cloned().unwrap_or_else(|| "Budget".into())
        };
        let (sections, games, tabs) = shell_ctx(
            &state_bg,
            "graphs",
            Some(&game_id),
            Some(&game.country_name),
            Some(&game.game_date),
        );
        let ctx = minijinja::context! {
            section => "graphs",
            game_name => game_id,
            country => game.country_name,
            current_date => game.game_date,
            graph_tab => graph_tab,
            game_sections => sections,
            shell_games => games,
            graph_tabs => tabs,
        };
        state_bg.render_template("timeline_page.html", ctx).map(Some)
    })
    .await;

    match res {
        Ok(Ok(Some(html))) => html_response(html),
        Ok(Ok(None)) => render_404(&state, &prefix, true),
        Ok(Err(e)) => internal_error(e),
        Err(e) => internal_error(e),
    }
}

pub async fn api_countries(
    State(state): State<Arc<AppState>>,
    Path(prefix): Path<String>,
) -> Response {
    let state_bg = Arc::clone(&state);
    let res = tokio::task::spawn_blocking(move || -> Result<Option<Vec<CountryOption>>, String> {
        let Some(game) = state_bg.game_index.resolve_available(&prefix) else {
            return Ok(None);
        };
        let conn = state_bg
            .db_pool
            .checkout(&game.game_id)
            .map_err(|e| format!("db open error: {}", e))?;
        let show_all = effective_show_everything(&conn, &state_bg.config);
        let mut opts = vec![CountryOption {
            label: "None".into(),
            value: None,
        }];
        let mut stmt = conn
            .prepare_cached(
                "SELECT country_name, country_id_in_game, country_type, is_player, is_other_player, first_player_contact_date \
                 FROM country",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                    r.get::<_, Option<i64>>(1)?.unwrap_or(0),
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<bool>>(3)?.unwrap_or(false),
                    r.get::<_, Option<bool>>(4)?.unwrap_or(false),
                    r.get::<_, Option<i64>>(5)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for row in rows {
            let (cname, ig, ctype, is_player, is_other, contact) =
                row.map_err(|e| e.to_string())?;
            if !is_real_country(ctype.as_deref()) {
                continue;
            }
            if is_hidden_country(is_player, is_other, contact, show_all, &state_bg.config) {
                continue;
            }
            let label = format!("{} ({})", state_bg.loc.render_name_or_prettify(&cname), ig);
            opts.push(CountryOption {
                label,
                value: Some(ig),
            });
        }
        Ok(Some(opts))
    })
    .await;

    match res {
        Ok(Ok(Some(opts))) => {
            let body = serde_json::to_vec(&opts).unwrap_or_else(|_| b"[]".to_vec());
            (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "application/json")],
                body,
            )
                .into_response()
        }
        Ok(Ok(None)) => (
            StatusCode::NOT_FOUND,
            [(header::CONTENT_TYPE, "application/json")],
            r#"{"error":"unknown game"}"#,
        )
            .into_response(),
        Ok(Err(e)) => internal_error(e),
        Err(e) => internal_error(e),
    }
}

pub async fn api_tab_data(
    State(state): State<Arc<AppState>>,
    Path(prefix): Path<String>,
    Query(q): Query<TabApiQuery>,
    req_headers: HeaderMap,
) -> Response {
    let normalize = matches!(q.normalize.as_deref(), Some("1") | Some("true") | Some("yes"));
    let state_bg = Arc::clone(&state);
    let res = tokio::task::spawn_blocking(move || -> Result<Option<CachedTab>, String> {
        let Some(game) = state_bg.game_index.resolve_available(&prefix) else {
            return Ok(None);
        };
        let game_id = game.game_id;
        let tab_names = state_bg.config.tab_names();
        let tab = q
            .tab
            .filter(|t| tab_names.contains(t))
            .unwrap_or_else(|| tab_names.first().cloned().unwrap_or_else(|| "Budget".into()));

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
        let key = GraphCacheKey {
            game_id: game_id.clone(),
            tab: tab.clone(),
            perspective: q.perspective,
            normalize,
            cfg_hash: state_bg.config.graph_config_hash(),
        };
        if let Some(entry) = state_bg.graph_cache.get(&key) {
            if entry.last_gamestate_id == last_gs_id {
                return Ok(Some(entry));
            }
        }
        let country_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM country", [], |r| r.get(0))
            .unwrap_or(0);
        let palette = state_bg
            .colors
            .get_or_load(&game_id, country_count, &conn, &state_bg.config);
        let payload = build_tab_payload(
            &conn,
            &game_id,
            &tab,
            q.perspective,
            normalize,
            &state_bg.config,
            &state_bg.loc,
            &palette,
        )?;
        let body = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;
        let mut gz = GzEncoder::new(Vec::with_capacity(body.len() / 3), Compression::default());
        gz.write_all(&body).map_err(|e| e.to_string())?;
        let gzipped = gz.finish().map_err(|e| e.to_string())?;
        let entry = CachedTab {
            last_gamestate_id: last_gs_id,
            body: Arc::new(body),
            gzipped: Arc::new(gzipped),
        };
        state_bg.graph_cache.put(key, entry.clone());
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

    let wants_gzip = req_headers
        .get(header::ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_ascii_lowercase().contains("gzip"))
        .unwrap_or(false);
    let mut headers = HeaderMap::new();
    headers.insert(header::CONTENT_TYPE, "application/json".parse().unwrap());
    headers.insert(header::VARY, "Accept-Encoding".parse().unwrap());
    headers.insert(header::CACHE_CONTROL, "private, no-cache".parse().unwrap());
    if wants_gzip {
        headers.insert(header::CONTENT_ENCODING, "gzip".parse().unwrap());
        (StatusCode::OK, headers, (*entry.gzipped).clone()).into_response()
    } else {
        (StatusCode::OK, headers, (*entry.body).clone()).into_response()
    }
}
