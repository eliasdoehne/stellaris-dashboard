use crate::dates::days_to_date;
use crate::loc::convert_id_to_name;
use crate::routes::{html_response, internal_error, render_404};
use crate::state::AppState;
use crate::templates::{html_escape, shell_ctx};
use crate::visibility::{effective_show_everything, is_hidden_country, is_real_country};
use axum::extract::{Path, State};
use axum::response::Response;
use std::sync::Arc;

pub async fn codex_page_empty(State(state): State<Arc<AppState>>) -> Response {
    render_codex(state, String::new()).await
}

pub async fn codex_page(
    State(state): State<Arc<AppState>>,
    Path(game_id): Path<String>,
) -> Response {
    render_codex(state, game_id).await
}

async fn render_codex(state: Arc<AppState>, prefix: String) -> Response {
    let state_bg = Arc::clone(&state);
    let prefix_bg = prefix.clone();
    let res = tokio::task::spawn_blocking(move || -> Result<Option<String>, String> {
        let Some(game) = state_bg.game_index.resolve_available(&prefix_bg) else {
            return Ok(None);
        };
        let game_id = game.game_id.clone();
        let enc_g = urlencoding::encode(&game_id);
        let conn = state_bg
            .db_pool
            .checkout(&game_id)
            .map_err(|e| format!("db open error: {}", e))?;
        let show_all = effective_show_everything(&conn, &state_bg.config);

        let mut empires_raw: Vec<(bool, String, String, i64)> = Vec::new();
        let mut c_stmt = conn
            .prepare_cached(
                "SELECT country_id, country_name, country_id_in_game, country_type, \
                        is_player, is_other_player, first_player_contact_date \
                 FROM country",
            )
            .map_err(|e| e.to_string())?;
        let c_rows = c_stmt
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
        for row in c_rows {
            let (cid, cname, cig, ctype, is_player, is_other, contact) =
                row.map_err(|e| e.to_string())?;
            if !state_bg.config.show_all_country_types && !is_real_country(ctype.as_deref()) {
                continue;
            }
            if is_hidden_country(is_player, is_other, contact, show_all, &state_bg.config) {
                continue;
            }
            let rendered_name = format!(
                "{} ({})",
                state_bg
                    .loc
                    .render_name_or_prettify(cname.as_deref().unwrap_or("Unknown name")),
                cig.unwrap_or(0)
            );
            let rendered_type = match ctype.as_deref() {
                Some("default") => "Empire".to_string(),
                Some(t) => state_bg.loc.lookup_id_name(t, "", ""),
                None => "Unknown".to_string(),
            };
            empires_raw.push((is_player, rendered_name, rendered_type, cid));
        }
        empires_raw.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase()))
        });
        let empires: Vec<minijinja::Value> = empires_raw
            .into_iter()
            .map(|(is_player, name, ctype, cid)| {
                let link = format!(
                    r#"<a class="textlink" href="/history/{}?country={}">{}</a>"#,
                    enc_g,
                    cid,
                    html_escape(&name)
                );
                minijinja::context! {
                    link => link,
                    country_type => ctype,
                    is_player => is_player,
                }
            })
            .collect();

        // Wars ordered earliest first
        let mut w_stmt = conn
            .prepare_cached(
                "SELECT war_id, name, start_date_days, end_date_days FROM war ORDER BY start_date_days ASC",
            )
            .map_err(|e| e.to_string())?;
        let war_rows: Vec<(i64, Option<String>, Option<i64>, Option<i64>)> = w_stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .map_err(|e| e.to_string())?
            .collect::<Result<_, _>>()
            .map_err(|e| e.to_string())?;

        // Fallback names for unnamed wars: attacker vs defender
        let mut wp_stmt = conn
            .prepare_cached(
                "SELECT wp.war_id, wp.is_attacker, c.country_name, c.country_id_in_game \
                 FROM war_participant wp \
                 JOIN country c ON c.country_id = wp.country_id",
            )
            .map_err(|e| e.to_string())?;
        let mut war_sides: rustc_hash::FxHashMap<i64, (Vec<String>, Vec<String>)> =
            rustc_hash::FxHashMap::default();
        let wp_rows = wp_stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Option<bool>>(1)?.unwrap_or(false),
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<i64>>(3)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for row in wp_rows.flatten() {
            let nm = format!(
                "{} ({})",
                state_bg
                    .loc
                    .render_name_or_prettify(row.2.as_deref().unwrap_or("Unknown")),
                row.3.unwrap_or(0)
            );
            let entry = war_sides.entry(row.0).or_default();
            if row.1 {
                entry.0.push(nm);
            } else {
                entry.1.push(nm);
            }
        }

        let wars: Vec<minijinja::Value> = war_rows
            .into_iter()
            .map(|(wid, wname, start_d, end_d)| {
                let title = match wname.as_deref() {
                    Some(n) if !n.trim().is_empty() => state_bg.loc.render_name(n),
                    _ => {
                        if let Some((att, def)) = war_sides.get(&wid) {
                            let a = att.first().map(String::as_str).unwrap_or("Unknown");
                            let d = def.first().map(String::as_str).unwrap_or("Unknown");
                            format!("{} vs {}", a, d)
                        } else {
                            convert_id_to_name("war", "")
                        }
                    }
                };
                let link = format!(
                    r#"<a class="textlink" href="/history/{}?war={}">{}</a>"#,
                    enc_g,
                    wid,
                    html_escape(&title)
                );
                minijinja::context! {
                    link => link,
                    start_date => days_to_date(start_d.unwrap_or(0)),
                    end_date => end_d.map(days_to_date),
                }
            })
            .collect();

        let (sections, games, tabs) =
            shell_ctx(&state_bg, "codex", Some(&game_id), Some(&game.country_name), Some(&game.game_date));
        let ctx = minijinja::context! {
            section => "codex",
            game_name => game_id,
            country => game.country_name,
            current_date => game.game_date,
            game_sections => sections,
            shell_games => games,
            graph_tabs => tabs,
            empires => empires,
            wars => wars,
        };
        state_bg.render_template("codex_page.html", ctx).map(Some)
    })
    .await;

    match res {
        Ok(Ok(Some(html))) => html_response(html),
        Ok(Ok(None)) => render_404(&state, &prefix, true),
        Ok(Err(e)) => internal_error(e),
        Err(e) => internal_error(e),
    }
}
