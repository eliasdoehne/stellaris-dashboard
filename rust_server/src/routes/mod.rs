pub mod assets;
pub mod codex;
pub mod galaxy;
pub mod graphs;
pub mod index;
pub mod ledger;
pub mod overview;
pub mod preview;
pub mod search;
pub mod shell_pages;

use crate::state::AppState;
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};

pub fn html_response(html: String) -> Response {
    Html(html).into_response()
}

pub fn render_404(state: &AppState, missing_game: &str, game_not_found: bool) -> Response {
    let (sections, games, tabs) = crate::templates::shell_ctx(state, "games", None, None, None);
    let ctx = minijinja::context! {
        section => "games",
        game_name => minijinja::Value::UNDEFINED,
        country => minijinja::Value::UNDEFINED,
        current_date => minijinja::Value::UNDEFINED,
        game_sections => sections,
        shell_games => games,
        graph_tabs => tabs,
        game_not_found => game_not_found,
        missing_game => missing_game,
    };
    match state.render_template("404_page.html", ctx) {
        Ok(body) => (StatusCode::NOT_FOUND, Html(body)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

pub fn internal_error(msg: impl std::fmt::Display) -> Response {
    (StatusCode::INTERNAL_SERVER_ERROR, msg.to_string()).into_response()
}
