use crate::state::AppState;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use std::path::Component;
use std::sync::Arc;

pub async fn serve_asset(
    State(state): State<Arc<AppState>>,
    Path(rel): Path<String>,
) -> Response {
    let rel_path = std::path::Path::new(&rel);
    // Reject traversal attempts
    if rel_path.components().any(|c| !matches!(c, Component::Normal(_))) {
        return StatusCode::BAD_REQUEST.into_response();
    }

    let cand1 = state.config.assets_override_dir.join(rel_path);
    let cand2 = state.config.assets_fallback_dir.join(rel_path);
    let chosen = if cand1.is_file() {
        cand1
    } else if cand2.is_file() {
        cand2
    } else {
        return StatusCode::NOT_FOUND.into_response();
    };

    let Ok(bytes) = tokio::fs::read(&chosen).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mime = guess_mime(&chosen);
    let mut headers = HeaderMap::new();
    headers.insert(header::CONTENT_TYPE, mime.parse().unwrap());
    headers.insert(header::CACHE_CONTROL, "public, max-age=300".parse().unwrap());
    (StatusCode::OK, headers, bytes).into_response()
}

fn guess_mime(path: &std::path::Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ico" => "image/x-icon",
        "html" => "text/html; charset=utf-8",
        "txt" | "md" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}
