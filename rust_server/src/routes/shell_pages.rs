use crate::routes::{html_response, internal_error};
use crate::state::AppState;
use crate::templates::{make_run_chip, shell_ctx};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use std::sync::Arc;

#[derive(Deserialize)]
pub struct ChipQuery {
    game: Option<String>,
    date: Option<String>,
    v: Option<String>,
}

pub async fn activity_chip(
    State(state): State<Arc<AppState>>,
    Query(q): Query<ChipQuery>,
) -> Response {
    let game_id = q
        .game
        .as_deref()
        .filter(|g| !g.is_empty())
        .and_then(|g| state.game_index.available_game(g).map(|s| s.game_id));
    let chip = make_run_chip(game_id.as_deref(), q.date.as_deref());
    let version = chip
        .get_attr("version")
        .ok()
        .and_then(|v| v.as_str().map(String::from))
        .unwrap_or_default();
    if q.v.as_deref() == Some(version.as_str()) {
        return StatusCode::NO_CONTENT.into_response();
    }
    match state.render_template("_run_chip.html", minijinja::context! { chip => chip }) {
        Ok(html) => html_response(html),
        Err(e) => internal_error(e),
    }
}

pub async fn activity_page_empty(State(state): State<Arc<AppState>>) -> Response {
    render_activity(state, None).await
}

pub async fn activity_page(
    State(state): State<Arc<AppState>>,
    Path(game_id): Path<String>,
) -> Response {
    render_activity(state, Some(game_id)).await
}

async fn render_activity(state: Arc<AppState>, prefix: Option<String>) -> Response {
    let state_bg = Arc::clone(&state);
    let res = tokio::task::spawn_blocking(move || {
        let selected = prefix
            .as_deref()
            .and_then(|p| state_bg.game_index.resolve_available(p));
        let gname = selected.as_ref().map(|g| g.game_id.as_str());
        let cname = selected.as_ref().map(|g| g.country_name.as_str());
        let cdate = selected.as_ref().map(|g| g.game_date.as_str());
        let (sections, games, tabs) = shell_ctx(&state_bg, "activity", gname, cname, cdate);
        let games_count = games.len();
        let ctx = minijinja::context! {
            section => "activity",
            game_name => gname,
            country => cname,
            current_date => cdate,
            game_sections => sections,
            shell_games => games,
            graph_tabs => tabs,
            output_dir => state_bg.config.base_output_path.display().to_string(),
            games_count => games_count,
            loc_keys => state_bg.loc.loaded_keys_count(),
            selected_game => selected,
        };
        state_bg.render_template("activity_page.html", ctx)
    })
    .await;
    match res {
        Ok(Ok(html)) => html_response(html),
        Ok(Err(e)) => internal_error(e),
        Err(e) => internal_error(e),
    }
}

pub async fn import_page(State(state): State<Arc<AppState>>) -> Response {
    let (sections, games, tabs) = shell_ctx(&state, "import", None, None, None);
    let ctx = minijinja::context! {
        section => "import",
        game_name => minijinja::Value::UNDEFINED,
        country => minijinja::Value::UNDEFINED,
        current_date => minijinja::Value::UNDEFINED,
        game_sections => sections,
        shell_games => games,
        graph_tabs => tabs,
        output_dir => state.config.base_output_path.display().to_string(),
    };
    match state.render_template("import_page.html", ctx) {
        Ok(html) => html_response(html),
        Err(e) => internal_error(e),
    }
}

pub async fn settings_page(State(state): State<Arc<AppState>>) -> Response {
    let (sections, games, tabs) = shell_ctx(&state, "settings", None, None, None);
    let settings_rows: Vec<minijinja::Value> = state
        .config
        .settings_summary()
        .into_iter()
        .map(|(k, v)| minijinja::context! { key => k, value => v })
        .collect();
    let ctx = minijinja::context! {
        section => "settings",
        game_name => minijinja::Value::UNDEFINED,
        country => minijinja::Value::UNDEFINED,
        current_date => minijinja::Value::UNDEFINED,
        game_sections => sections,
        shell_games => games,
        graph_tabs => tabs,
        settings_rows => settings_rows,
    };
    match state.render_template("settings_page.html", ctx) {
        Ok(html) => html_response(html),
        Err(e) => internal_error(e),
    }
}
