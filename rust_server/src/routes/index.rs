use crate::config::VERSION;
use crate::routes::{html_response, internal_error};
use crate::state::AppState;
use crate::templates::shell_ctx;
use axum::extract::{Path, State};
use axum::response::Response;
use std::sync::Arc;

pub async fn index_page(State(state): State<Arc<AppState>>) -> Response {
    render_index(state, None).await
}

pub async fn index_page_version(
    State(state): State<Arc<AppState>>,
    Path(version): Path<String>,
) -> Response {
    render_index(state, Some(version)).await
}

fn is_old_version(requested: &str, actual: &str) -> bool {
    let parse = |s: &str| -> Vec<u64> {
        s.trim_start_matches('v')
            .split('-')
            .next()
            .unwrap_or("")
            .split('.')
            .filter_map(|p| p.parse().ok())
            .collect()
    };
    let a = parse(actual);
    let r = parse(requested);
    a < r
}

async fn render_index(state: Arc<AppState>, version: Option<String>) -> Response {
    let state_bg = Arc::clone(&state);
    let result = tokio::task::spawn_blocking(move || {
        let (sections, games, tabs) = shell_ctx(&state_bg, "games", None, None, None);
        let show_old = state_bg.config.check_version
            && version
                .as_deref()
                .map(|v| is_old_version(v, VERSION))
                .unwrap_or(false);
        let ctx = minijinja::context! {
            section => "games",
            game_name => minijinja::Value::UNDEFINED,
            country => minijinja::Value::UNDEFINED,
            current_date => minijinja::Value::UNDEFINED,
            game_sections => sections,
            shell_games => games.clone(),
            games => games,
            graph_tabs => tabs,
            show_old_version_notice => show_old,
            version => VERSION,
            update_version_id => version.unwrap_or_default(),
            save_file_path_is_valid => state_bg.config.save_file_path_is_valid(),
            stellaris_install_path_is_valid => state_bg.config.stellaris_install_path_is_valid(),
            stellaris_user_data_path_is_valid => state_bg.config.stellaris_user_data_path_is_valid(),
        };
        state_bg.render_template("game_index.html", ctx)
    })
    .await;

    match result {
        Ok(Ok(html)) => html_response(html),
        Ok(Err(e)) => internal_error(e),
        Err(e) => internal_error(e),
    }
}
