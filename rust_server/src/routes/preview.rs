use crate::dates::{format_compact_short, year_of};
use crate::routes::ledger::{build_entity_facts, load_recent_events_html};
use crate::routes::{html_response, internal_error};
use crate::state::AppState;
use crate::visibility::{effective_show_everything, is_hidden_country, IntelFlags};
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use rusqlite::Connection;
use rustc_hash::FxHashSet;
use serde::Serialize;
use std::sync::Arc;

#[derive(Serialize)]
struct SparkCard {
    label: &'static str,
    value: String,
    path: String,
    first_year: i64,
    last_year: i64,
}

#[derive(Serialize)]
struct ExhaustionMeter {
    label: &'static str,
    percent: i64,
}

pub async fn entity_preview(
    State(state): State<Arc<AppState>>,
    Path((prefix, kind, entity_id)): Path<(String, String, i64)>,
) -> Response {
    if !matches!(kind.as_str(), "country" | "leader" | "war" | "system" | "planet") {
        return StatusCode::NOT_FOUND.into_response();
    }
    let state_bg = Arc::clone(&state);
    let res = tokio::task::spawn_blocking(move || -> Result<Option<String>, String> {
        let Some(game_id) = state_bg.game_index.resolve_known(&prefix) else {
            return Ok(None);
        };
        let conn = state_bg
            .db_pool
            .checkout(&game_id)
            .map_err(|e| format!("db open error: {}", e))?;
        let show_all = effective_show_everything(&conn, &state_bg.config);

        let mut hidden: FxHashSet<i64> = FxHashSet::default();
        if let Ok(mut stmt) = conn.prepare_cached(
            "SELECT country_id, is_player, is_other_player, first_player_contact_date FROM country",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Option<bool>>(1)?.unwrap_or(false),
                    r.get::<_, Option<bool>>(2)?.unwrap_or(false),
                    r.get::<_, Option<i64>>(3)?,
                ))
            }) {
                for r in rows.flatten() {
                    if is_hidden_country(r.1, r.2, r.3, show_all, &state_bg.config) {
                        hidden.insert(r.0);
                    }
                }
            }
        }

        if kind == "country" && hidden.contains(&entity_id) {
            return Ok(None);
        }

        let Some((name, is_player, facts)) =
            build_entity_facts(&conn, &game_id, &kind, entity_id, &hidden, &state_bg)?
        else {
            return Ok(None);
        };

        let sparks = if kind == "country" {
            build_country_sparks(&conn, entity_id, is_player, show_all)?
        } else {
            Vec::new()
        };

        let exhaustion = if kind == "war" {
            conn.query_row(
                "SELECT attacker_war_exhaustion, defender_war_exhaustion FROM war WHERE war_id = ?1",
                [entity_id],
                |r| Ok((r.get::<_, Option<f64>>(0)?.unwrap_or(0.0), r.get::<_, Option<f64>>(1)?.unwrap_or(0.0))),
            )
            .ok()
            .filter(|&(a, d)| a != 0.0 || d != 0.0)
            .map(|(a, d)| {
                vec![
                    ExhaustionMeter { label: "Attackers", percent: (100.0 * a).round().clamp(0.0, 100.0) as i64 },
                    ExhaustionMeter { label: "Defenders", percent: (100.0 * d).round().clamp(0.0, 100.0) as i64 },
                ]
            })
        } else {
            None
        };

        let recent_pairs =
            load_recent_events_html(&conn, &game_id, &kind, entity_id, show_all, &hidden, &state_bg)?;
        let recent: Vec<minijinja::Value> = recent_pairs
            .into_iter()
            .map(|(date, html)| minijinja::context! { date => date, html => html })
            .collect();

        let kind_label = match kind.as_str() {
            "country" => "Empire",
            "leader" => "Leader",
            "war" => "War",
            "system" => "System",
            "planet" => "Planet",
            _ => "Entity",
        };
        let ledger_url = format!("/history/{}?{}={}", urlencoding::encode(&game_id), kind, entity_id);
        let ctx = minijinja::context! {
            kind => kind,
            kind_label => kind_label,
            name => name,
            is_player => is_player,
            facts => facts,
            sparks => sparks,
            exhaustion => exhaustion,
            recent => recent,
            ledger_url => ledger_url,
        };
        state_bg.render_template("_entity_preview.html", ctx).map(Some)
    })
    .await;

    match res {
        Ok(Ok(Some(html))) => {
            let mut headers = HeaderMap::new();
            headers.insert(header::CACHE_CONTROL, "private, max-age=60".parse().unwrap());
            (StatusCode::OK, headers, html_response(html)).into_response()
        }
        Ok(Ok(None)) => StatusCode::NOT_FOUND.into_response(),
        Ok(Err(e)) => internal_error(e),
        Err(e) => internal_error(e),
    }
}

fn build_country_sparks(
    conn: &Connection,
    country_id: i64,
    is_player: bool,
    show_all: bool,
) -> Result<Vec<SparkCard>, String> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT date, victory_score, military_power, attitude_towards_player, \
                    has_sensor_link_with_player, has_defensive_pact_with_player, has_federation_with_player \
             FROM country_data WHERE country_id = ?1 ORDER BY date ASC",
        )
        .map_err(|e| e.to_string())?;
    let mut vic = Vec::new();
    let mut mil = Vec::new();
    let rows = stmt
        .query_map([country_id], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, Option<f64>>(1)?,
                r.get::<_, Option<f64>>(2)?,
                r.get::<_, Option<String>>(3)?.unwrap_or_else(|| "unknown".into()),
                r.get::<_, Option<bool>>(4)?.unwrap_or(false),
                r.get::<_, Option<bool>>(5)?.unwrap_or(false),
                r.get::<_, Option<bool>>(6)?.unwrap_or(false),
            ))
        })
        .map_err(|e| e.to_string())?;
    for row in rows {
        let (d, vs, mp, att, sensor, def, fed) = row.map_err(|e| e.to_string())?;
        let flags = IntelFlags {
            is_player,
            attitude: &att,
            has_sensor_link: sensor,
            has_research_agreement: false,
            has_migration_treaty: false,
            has_defensive_pact: def,
            has_federation: fed,
        };
        if show_all || flags.show_geography() {
            if let Some(v) = vs {
                vic.push((d, v));
            }
        }
        if show_all || flags.show_military() {
            if let Some(v) = mp {
                mil.push((d, v));
            }
        }
    }

    let mut out = Vec::new();
    for (label, pts) in [("Victory score", vic), ("Military power", mil)] {
        if pts.len() < 2 {
            continue;
        }
        let step = (pts.len() / 60).max(1);
        let mut sampled: Vec<(i64, f64)> = pts.iter().step_by(step).copied().collect();
        if sampled.last() != pts.last() {
            sampled.push(*pts.last().unwrap());
        }
        let d0 = sampled[0].0 as f64;
        let d1 = sampled.last().unwrap().0 as f64;
        let xspan = (d1 - d0).max(1.0);
        let lo = sampled.iter().map(|(_, v)| *v).fold(f64::INFINITY, f64::min);
        let hi = sampled.iter().map(|(_, v)| *v).fold(f64::NEG_INFINITY, f64::max);
        let yspan = (hi - lo).max(1.0);
        let path = sampled
            .iter()
            .map(|&(d, v)| {
                let x = 100.0 * (d as f64 - d0) / xspan;
                let y = 23.0 - 22.0 * (v - lo) / yspan;
                format!("{:.1},{:.1}", x, y)
            })
            .collect::<Vec<_>>()
            .join(" ");
        out.push(SparkCard {
            label,
            value: format_compact_short(pts.last().unwrap().1),
            path,
            first_year: year_of(sampled[0].0),
            last_year: year_of(sampled.last().unwrap().0),
        });
    }
    Ok(out)
}
