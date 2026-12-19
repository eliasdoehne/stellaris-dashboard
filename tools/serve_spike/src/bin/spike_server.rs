//! Shape B/C spike: a standalone axum server for the graph-data and ledger endpoints (+ a static
//! graphs page rendering the compact JSON with plotly.js).
//! usage: spike_server <db dir> <fixtures dir> <plotly.min.js> <port>
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use axum::{
    extract::{Path, Query, State},
    http::{header, HeaderMap, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::get,
    Router,
};
use serve_spike::{graph, ledger, names::Renderer, open};

struct Game {
    conn: rusqlite::Connection,
    r: Renderer,
}

struct AppState {
    db_dir: String,
    fixtures: String,
    plotly: Vec<u8>,
    tpl: ledger::Templates,
    notable: Vec<String>,
    everything: Vec<String>,
    // one connection + name cache per game; a single-user desktop app, so a mutex per game is enough
    games: Mutex<HashMap<String, Arc<Mutex<Game>>>>,
    // compact graph JSON per (game, resolution), valid while the DB file's mtime is unchanged
    graph_cache: Mutex<HashMap<(String, usize), (SystemTime, Arc<Vec<u8>>)>>,
}

impl AppState {
    fn db_path(&self, game: &str) -> String {
        format!("{}/{}.db", self.db_dir, game)
    }
    fn game(&self, game: &str) -> Result<Arc<Mutex<Game>>, String> {
        if game.contains('/') || game.contains("..") {
            return Err("bad game".into());
        }
        let mut g = self.games.lock().unwrap();
        if let Some(x) = g.get(game) {
            return Ok(x.clone());
        }
        let conn = open(&self.db_path(game)).map_err(|e| e.to_string())?;
        let r = Renderer::from_json_file(&format!("{}/mapping.json", self.fixtures));
        let x = Arc::new(Mutex::new(Game { conn, r }));
        g.insert(game.to_string(), x.clone());
        Ok(x)
    }
    fn mtime(&self, game: &str) -> SystemTime {
        let p = self.db_path(game);
        let wal = format!("{p}-wal");
        let a = std::fs::metadata(&p).and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
        let b = std::fs::metadata(&wal).and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
        a.max(b)
    }
}

fn err(e: impl ToString) -> Response {
    (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response()
}

async fn graph_api(
    State(st): State<Arc<AppState>>,
    Path(game): Path<String>,
    Query(q): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let res: usize = q.get("res").and_then(|s| s.parse().ok()).unwrap_or(500);
    let nocache = q.contains_key("nocache");
    let st2 = st.clone();
    let out = tokio::task::spawn_blocking(move || -> Result<(String, Arc<Vec<u8>>), String> {
        let mtime = st2.mtime(&game);
        let etag = format!(
            "\"{}-{}\"",
            mtime.duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0),
            res
        );
        if !nocache {
            if let Some((t, b)) = st2.graph_cache.lock().unwrap().get(&(game.clone(), res)) {
                if *t == mtime {
                    return Ok((etag, b.clone()));
                }
            }
        }
        let g = st2.game(&game)?;
        let mut g = g.lock().unwrap();
        let Game { conn, r } = &mut *g;
        let s = graph::graph_json(conn, r, res).map_err(|e| e.to_string())?;
        let b = Arc::new(s.into_bytes());
        st2.graph_cache.lock().unwrap().insert((game, res), (mtime, b.clone()));
        Ok((etag, b))
    })
    .await;
    match out {
        Ok(Ok((etag, body))) => {
            if headers.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()) == Some(etag.as_str()) {
                return (StatusCode::NOT_MODIFIED, [(header::ETAG, etag)]).into_response();
            }
            ([(header::CONTENT_TYPE, "application/json".to_string()), (header::ETAG, etag)], body.as_ref().clone())
                .into_response()
        }
        Ok(Err(e)) => err(e),
        Err(e) => err(e),
    }
}

async fn ledger_api(
    State(st): State<Arc<AppState>>,
    Path(game): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let st2 = st.clone();
    let out = tokio::task::spawn_blocking(move || -> Result<String, String> {
        let types = if q.get("level").map(|s| s.as_str()) == Some("everything") { &st2.everything } else { &st2.notable };
        let mode = match q.get("mode").map(|s| s.as_str()) {
            Some("year") => ledger::Mode::Year(q.get("year").and_then(|y| y.parse().ok()).unwrap_or(2200)),
            Some("all") => ledger::Mode::All,
            _ => ledger::Mode::Page,
        };
        let g = st2.game(&game)?;
        let mut g = g.lock().unwrap();
        let Game { conn, r } = &mut *g;
        ledger::ledger_html(conn, r, &st2.tpl, &game, types, mode).map_err(|e| e.to_string())
    })
    .await;
    match out {
        Ok(Ok(s)) => Html(s).into_response(),
        Ok(Err(e)) => err(e),
        Err(e) => err(e),
    }
}

async fn graphs_page() -> Html<&'static str> {
    Html(include_str!("../graphs_page.html"))
}

async fn plotly(State(st): State<Arc<AppState>>) -> Response {
    ([(header::CONTENT_TYPE, "text/javascript"), (header::CACHE_CONTROL, "max-age=86400")], st.plotly.clone()).into_response()
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() {
    let a: Vec<String> = std::env::args().collect();
    let types: serde_json::Value = serde_json::from_slice(&std::fs::read(format!("{}/types.json", a[2])).unwrap()).unwrap();
    let list = |k: &str| -> Vec<String> { types[k].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect() };
    let st = Arc::new(AppState {
        db_dir: a[1].clone(),
        fixtures: a[2].clone(),
        plotly: std::fs::read(&a[3]).unwrap(),
        tpl: ledger::Templates::from_json_file(&format!("{}/templates.json", a[2])),
        notable: list("notable"),
        everything: list("everything"),
        games: Mutex::new(HashMap::new()),
        graph_cache: Mutex::new(HashMap::new()),
    });
    let app = Router::new()
        .route("/api/graph/{game}", get(graph_api))
        .route("/api/ledger/{game}", get(ledger_api))
        .route("/spike/graphs/{game}", get(graphs_page))
        .route("/static/plotly.min.js", get(plotly))
        .with_state(st);
    let listener = tokio::net::TcpListener::bind(format!("127.0.0.1:{}", a[4])).await.unwrap();
    axum::serve(listener, app).await.unwrap();
}
