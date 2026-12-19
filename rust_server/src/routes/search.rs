use crate::events::leader_class_label;
use crate::routes::{html_response, internal_error};
use crate::state::AppState;
use crate::visibility::{effective_show_everything, is_hidden_country, is_real_country};
use axum::extract::{Path, Query, State};
use axum::response::Response;
use rusqlite::Connection;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::Deserialize;
use std::sync::{Arc, Mutex};
use unicode_normalization::UnicodeNormalization;

const KINDS: &[(&str, &str)] = &[
    ("country", "Empires"),
    ("leader", "Leaders"),
    ("war", "Wars"),
    ("system", "Systems"),
    ("planet", "Planets"),
];
const PER_KIND: usize = 5;
const PER_KIND_EXPANDED: usize = 50;
const MAX_QUERY_LEN: usize = 80;

#[derive(Clone)]
pub struct SearchEntry {
    pub kind: &'static str,
    pub entity_id: i64,
    pub name: String,
    pub norm: String,
    pub meta: String,
    pub weight: (bool, i64),
}

#[derive(Clone)]
struct CachedIndex {
    key: String,
    entries: Arc<Vec<SearchEntry>>,
}

#[derive(Default)]
pub struct SearchCache {
    entries: Mutex<FxHashMap<String, CachedIndex>>,
}

impl SearchCache {
    fn get(&self, game_id: &str, key: &str) -> Option<Arc<Vec<SearchEntry>>> {
        let g = self.entries.lock().unwrap();
        g.get(game_id)
            .filter(|c| c.key == key)
            .map(|c| Arc::clone(&c.entries))
    }

    fn put(&self, game_id: String, key: String, entries: Arc<Vec<SearchEntry>>) {
        let mut g = self.entries.lock().unwrap();
        g.insert(game_id, CachedIndex { key, entries });
    }
}

#[derive(Deserialize)]
pub struct SearchQuery {
    q: Option<String>,
    kind: Option<String>,
    warm: Option<String>,
}

pub fn normalize_text(text: &str) -> String {
    text.chars()
        .map(|c| {
            let mut folded = String::new();
            for nc in c.nfd() {
                if !is_combining(nc) {
                    for lc in nc.to_lowercase() {
                        folded.push(lc);
                    }
                }
            }
            folded.chars().next().unwrap_or(c)
        })
        .collect()
}

fn is_combining(c: char) -> bool {
    ('\u{0300}'..='\u{036f}').contains(&c)
}

fn word_start(norm: &str, query: &str) -> Option<usize> {
    let mut from = norm.chars().next()?.len_utf8();
    while from <= norm.len() {
        let rel = norm[from..].find(query)?;
        let idx = from + rel;
        let prev = norm[..idx].chars().next_back()?;
        if !prev.is_alphanumeric() {
            return Some(idx);
        }
        from = idx + norm[idx..].chars().next()?.len_utf8();
    }
    None
}

fn match_rank(norm: &str, query: &str, tokens: &[&str]) -> Option<u8> {
    if norm.contains(query) {
        if norm == query {
            return Some(0);
        }
        if norm.starts_with(query) {
            return Some(1);
        }
        return Some(if word_start(norm, query).is_some() { 2 } else { 3 });
    }
    if tokens.len() > 1
        && tokens
            .iter()
            .all(|t| norm.starts_with(t) || word_start(norm, t).is_some())
    {
        return Some(4);
    }
    None
}

fn highlight_parts(name: &str, query: &str) -> (String, String, String) {
    let q_joined = query.split_whitespace().collect::<Vec<_>>().join(" ");
    let qn = normalize_text(&q_joined);
    let norm = normalize_text(name);
    let first_tok = qn.split(' ').next().unwrap_or("");
    for part in [qn.as_str(), first_tok] {
        if part.is_empty() {
            continue;
        }
        let start_byte = if norm.starts_with(part) {
            Some(0)
        } else {
            word_start(&norm, part).or_else(|| norm.find(part))
        };
        if let Some(sb) = start_byte {
            let char_start = norm[..sb].chars().count();
            let char_len = part.chars().count();
            let chars: Vec<char> = name.chars().collect();
            let end = (char_start + char_len).min(chars.len());
            if char_start <= chars.len() {
                return (
                    chars[..char_start].iter().collect(),
                    chars[char_start..end].iter().collect(),
                    chars[end..].iter().collect(),
                );
            }
        }
    }
    (name.to_string(), String::new(), String::new())
}

fn index_key(conn: &Connection, state: &AppState) -> String {
    let (cnt, latest): (i64, Option<i64>) = conn
        .query_row("SELECT COUNT(*), MAX(date) FROM gamestate", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .unwrap_or((0, None));
    format!(
        "{}|{:?}|{}|{}",
        cnt,
        latest,
        effective_show_everything(conn, &state.config),
        state.config.visibility_hash()
    )
}

fn build_index(conn: &Connection, state: &AppState) -> Result<Vec<SearchEntry>, String> {
    let show_all = effective_show_everything(conn, &state.config);
    let mut entries = Vec::new();

    let mut hidden: FxHashSet<i64> = FxHashSet::default();
    let mut unnamed: FxHashSet<i64> = FxHashSet::default();
    let mut player_ids: FxHashSet<i64> = FxHashSet::default();
    let mut cnames: FxHashMap<i64, String> = FxHashMap::default();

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
                r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                r.get::<_, Option<i64>>(2)?.unwrap_or(0),
                r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                r.get::<_, Option<bool>>(4)?.unwrap_or(false),
                r.get::<_, Option<bool>>(5)?.unwrap_or(false),
                r.get::<_, Option<i64>>(6)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    for row in c_rows {
        let (cid, cname, cig, ctype, is_player, is_other, contact) =
            row.map_err(|e| e.to_string())?;
        let rendered = format!("{} ({})", state.loc.render_name_or_prettify(&cname), cig);
        cnames.insert(cid, rendered.clone());
        let is_hid = is_hidden_country(is_player, is_other, contact, show_all, &state.config);
        if is_hid {
            hidden.insert(cid);
            unnamed.insert(cid);
        }
        if ctype == "faction" {
            unnamed.insert(cid);
        }
        if is_player {
            player_ids.insert(cid);
        }
        let is_real = is_real_country(Some(&ctype));
        if !is_hid && (state.config.show_all_country_types || is_real) {
            let meta = if is_player {
                "Your empire".to_string()
            } else if ctype == "default" {
                "Empire".to_string()
            } else {
                state.loc.lookup_id_name(&ctype, "", "")
            };
            entries.push(SearchEntry {
                kind: "country",
                entity_id: cid,
                norm: normalize_text(&rendered),
                name: rendered,
                meta,
                weight: (!is_player, if is_real { 0 } else { 1 }),
            });
        }
    }

    let owner_name = |cid: Option<i64>| -> Option<&str> {
        let id = cid?;
        if unnamed.contains(&id) {
            None
        } else {
            cnames.get(&id).map(String::as_str)
        }
    };

    // Leaders
    let mut l_stmt = conn
        .prepare_cached(
            "SELECT leader_id, first_name, second_name, leader_class, country_id, creator_id, is_active \
             FROM leader",
        )
        .map_err(|e| e.to_string())?;
    let l_rows = l_stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                r.get::<_, Option<i64>>(4)?,
                r.get::<_, Option<i64>>(5)?,
                r.get::<_, Option<bool>>(6)?.unwrap_or(false),
            ))
        })
        .map_err(|e| e.to_string())?;
    for row in l_rows {
        let (lid, fname, sname, lcls, cid, crid, active) = row.map_err(|e| e.to_string())?;
        let owner = cid.or(crid);
        if owner.map(|id| hidden.contains(&id)).unwrap_or(false) {
            continue;
        }
        let fn_r = state.loc.render_name(&fname);
        let sn_r = state.loc.render_name(&sname);
        let full = format!("{} {}", fn_r, sn_r).trim().to_string();
        if full.is_empty() {
            continue;
        }
        let mut meta_parts = vec![leader_class_label(&lcls)];
        if let Some(on) = owner_name(owner) {
            meta_parts.push(on.to_string());
        }
        if !active {
            meta_parts.push("dead or retired".into());
        }
        let not_player = owner.map(|id| !player_ids.contains(&id)).unwrap_or(true);
        entries.push(SearchEntry {
            kind: "leader",
            entity_id: lid,
            norm: normalize_text(&full),
            name: full,
            meta: meta_parts.join(" · "),
            weight: (not_player, if active { 0 } else { 1 }),
        });
    }

    // Wars
    let mut wp_map: FxHashMap<i64, Vec<i64>> = FxHashMap::default();
    if let Ok(mut wp_stmt) = conn.prepare_cached("SELECT war_id, country_id FROM war_participant") {
        if let Ok(rows) = wp_stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<i64>>(1)?))) {
            for r in rows.flatten() {
                if let Some(c) = r.1 {
                    wp_map.entry(r.0).or_default().push(c);
                }
            }
        }
    }
    let mut w_stmt = conn
        .prepare_cached("SELECT war_id, name, start_date_days, end_date_days FROM war")
        .map_err(|e| e.to_string())?;
    let w_rows = w_stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<i64>>(2)?,
                r.get::<_, Option<i64>>(3)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    for row in w_rows {
        let (wid, wname, sd, ed) = row.map_err(|e| e.to_string())?;
        let sides = wp_map.get(&wid);
        if let Some(s) = sides {
            if !s.is_empty() && s.iter().all(|c| hidden.contains(c)) {
                continue;
            }
        }
        let rendered = match wname.as_deref() {
            Some(n) if !n.trim().is_empty() => state.loc.render_name(n),
            _ => format!("War #{}", wid),
        };
        let start_s = sd.map(crate::dates::days_to_date).unwrap_or_else(|| "?".into());
        let meta = match ed {
            Some(e) => format!("{} – {}", start_s, crate::dates::days_to_date(e)),
            None => format!("since {}", start_s),
        };
        let involves_player = sides
            .map(|s| s.iter().any(|c| player_ids.contains(c)))
            .unwrap_or(false);
        entries.push(SearchEntry {
            kind: "war",
            entity_id: wid,
            norm: normalize_text(&rendered),
            name: rendered,
            meta,
            weight: (!involves_player, -sd.unwrap_or(0)),
        });
    }

    // Systems
    let mut sys_names: FxHashMap<i64, String> = FxHashMap::default();
    let mut s_stmt = conn
        .prepare_cached("SELECT system_id, name, country_id FROM system")
        .map_err(|e| e.to_string())?;
    let s_rows = s_stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                r.get::<_, Option<i64>>(2)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    for row in s_rows {
        let (sid, sname, cid) = row.map_err(|e| e.to_string())?;
        let rendered = state.loc.render_name(&sname);
        sys_names.insert(sid, rendered.clone());
        if rendered.is_empty() {
            continue;
        }
        let owner = owner_name(cid);
        let meta = owner
            .map(String::from)
            .unwrap_or_else(|| if cid.is_none() { "Unowned".into() } else { "System".into() });
        let not_player = cid.map(|id| !player_ids.contains(&id)).unwrap_or(true);
        entries.push(SearchEntry {
            kind: "system",
            entity_id: sid,
            norm: normalize_text(&rendered),
            name: rendered,
            meta,
            weight: (not_player, if owner.is_none() { 1 } else { 0 }),
        });
    }

    // Planets (excluding stars)
    let mut p_stmt = conn
        .prepare_cached("SELECT planet_id, planet_name, planet_class, system_id, colonized_date FROM planet")
        .map_err(|e| e.to_string())?;
    let p_rows = p_stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<i64>>(3)?,
                !matches!(r.get_ref(4)?, rusqlite::types::ValueRef::Null),
            ))
        })
        .map_err(|e| e.to_string())?;
    for row in p_rows {
        let (pid, pname, pclass, sid, is_colonized) = row.map_err(|e| e.to_string())?;
        if let Some(ref pc) = pclass {
            if pc.ends_with("_star") || pc == "pc_black_hole" || pc == "pc_pulsar" {
                continue;
            }
        }
        let rendered = state.loc.render_name(&pname);
        if rendered.is_empty() {
            continue;
        }
        let kind_s = pclass
            .as_deref()
            .map(|pc| state.loc.lookup_id_name(pc, "pc", ""))
            .unwrap_or_else(|| "Destroyed".into());
        let meta = match sid.and_then(|id| sys_names.get(&id)) {
            Some(sn) => format!("{} · {}", kind_s, sn),
            None => kind_s,
        };
        entries.push(SearchEntry {
            kind: "planet",
            entity_id: pid,
            norm: normalize_text(&rendered),
            name: rendered,
            meta,
            weight: (!is_colonized, 0),
        });
    }

    Ok(entries)
}

fn get_or_build_index(conn: &Connection, game_id: &str, state: &AppState) -> Result<Arc<Vec<SearchEntry>>, String> {
    let key = index_key(conn, state);
    if let Some(cached) = state.search_cache.get(game_id, &key) {
        return Ok(cached);
    }
    let built = Arc::new(build_index(conn, state)?);
    state.search_cache.put(game_id.to_string(), key, Arc::clone(&built));
    Ok(built)
}

pub async fn ledger_search(
    State(state): State<Arc<AppState>>,
    Path(prefix): Path<String>,
    Query(q): Query<SearchQuery>,
) -> Response {
    let raw_query: String = q.q.unwrap_or_default().chars().take(MAX_QUERY_LEN).collect();
    let expanded_kind = q
        .kind
        .filter(|k| KINDS.iter().any(|(known, _)| known == k));
    let warm = q.warm.is_some();

    let state_bg = Arc::clone(&state);
    let res = tokio::task::spawn_blocking(move || -> Result<String, String> {
        let query_trimmed = !raw_query.trim().is_empty();
        let mut groups_out: Vec<minijinja::Value> = Vec::new();
        if let Some(game_id) = state_bg.game_index.resolve_known(&prefix) {
            let conn = state_bg
                .db_pool
                .checkout(&game_id)
                .map_err(|e| format!("db open error: {}", e))?;
            if query_trimmed {
                let entries = get_or_build_index(&conn, &game_id, &state_bg)?;
                let q_norm = normalize_text(&raw_query.split_whitespace().collect::<Vec<_>>().join(" "));
                let tokens: Vec<&str> = q_norm.split(' ').filter(|s| !s.is_empty()).collect();
                if !tokens.is_empty() {
                    let mut by_kind: FxHashMap<&'static str, Vec<(u8, &SearchEntry)>> =
                        FxHashMap::default();
                    for entry in entries.iter() {
                        if let Some(ref ek) = expanded_kind {
                            if entry.kind != ek {
                                continue;
                            }
                        }
                        if !entry.norm.contains(tokens[0]) {
                            continue;
                        }
                        if let Some(rank) = match_rank(&entry.norm, &q_norm, &tokens) {
                            by_kind.entry(entry.kind).or_default().push((rank, entry));
                        }
                    }
                    let limit = if expanded_kind.is_some() {
                        PER_KIND_EXPANDED
                    } else {
                        PER_KIND
                    };
                    let mut groups_ranked = Vec::new();
                    for (idx, &(k, label)) in KINDS.iter().enumerate() {
                        let Some(mut hits) = by_kind.remove(k) else {
                            continue;
                        };
                        hits.sort_by(|a, b| {
                            a.0.cmp(&b.0)
                                .then_with(|| a.1.weight.cmp(&b.1.weight))
                                .then_with(|| a.1.name.len().cmp(&b.1.name.len()))
                                .then_with(|| a.1.norm.cmp(&b.1.norm))
                        });
                        let total = hits.len();
                        let best_rank = hits[0].0;
                        let enc_g = urlencoding::encode(&game_id);
                        let hit_views: Vec<minijinja::Value> = hits
                            .into_iter()
                            .take(limit)
                            .map(|(_, e)| {
                                let (b, m, a) = highlight_parts(&e.name, &raw_query);
                                minijinja::context! {
                                    url => format!("/history/{}?{}={}", enc_g, e.kind, e.entity_id),
                                    before => b,
                                    matched => m,
                                    after => a,
                                    meta => e.meta,
                                }
                            })
                            .collect();
                        let noun = match k {
                            "country" => if total == 1 { "empire" } else { "empires" },
                            "leader" => if total == 1 { "leader" } else { "leaders" },
                            "war" => if total == 1 { "war" } else { "wars" },
                            "system" => if total == 1 { "system" } else { "systems" },
                            _ => if total == 1 { "planet" } else { "planets" },
                        };
                        groups_ranked.push((
                            best_rank,
                            idx,
                            minijinja::context! {
                                kind => k,
                                label => label,
                                total => total,
                                show_all => format!("Show all {} {}", total, noun),
                                hits => hit_views,
                            },
                        ));
                    }
                    groups_ranked.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
                    groups_out = groups_ranked.into_iter().map(|(_, _, v)| v).collect();
                }
            } else if warm {
                let _ = get_or_build_index(&conn, &game_id, &state_bg)?;
            }
        }
        state_bg.render_template(
            "_search_results.html",
            minijinja::context! {
                query => raw_query,
                query_trimmed => query_trimmed,
                expanded => expanded_kind.is_some(),
                groups => groups_out,
            },
        )
    })
    .await;

    match res {
        Ok(Ok(html)) => html_response(html),
        Ok(Err(e)) => internal_error(e),
        Err(e) => internal_error(e),
    }
}
