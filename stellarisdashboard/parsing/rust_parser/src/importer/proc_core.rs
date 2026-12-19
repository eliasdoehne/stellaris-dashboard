//! Processors 1–20: Core galaxy, systems, countries, economy, species, planets, leaders,
//! sectors/colonies, rulers, council, government, policies, factions, and diplomacy events.

use std::collections::BTreeMap;

use rusqlite::Result as SqlResult;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::importer::clausewitz_json::*;
use crate::importer::extract_full::*;
use crate::importer::sink::{BudgetItemRow, CountryDataRow, DbSink, HistoricalEventRow};
use crate::importer::state::*;

pub const NO_GAME_ID: i64 = 4_294_967_295;

#[inline]
pub fn as_game_id(v: Option<i64>) -> Option<i64> {
    v.filter(|&x| x >= 0 && x != NO_GAME_ID)
}

#[inline]
pub fn get_or_add_desc(
    state: &mut CampaignState,
    sink: &mut dyn DbSink,
    text: &str,
) -> SqlResult<i64> {
    if let Some(&id) = state.descriptions.get(text) {
        return Ok(id);
    }
    state.ids.shared_description += 1;
    let id = state.ids.shared_description;
    sink.insert_shared_description(id, text)?;
    state.descriptions.insert(text.to_string(), id);
    Ok(id)
}

/// Emits a historical event, applying `drop_special_country_events` identically to `datamodel.py`.
/// Returns `Some(event_id)` if inserted, or `None` if dropped.
#[inline]
pub fn emit_event(
    state: &mut CampaignState,
    sink: &mut dyn DbSink,
    country_is_real: Option<bool>,
    mut row: HistoricalEventRow<'_>,
) -> SqlResult<Option<i64>> {
    if is_skipped_special_country_event(row.event_type) {
        if country_is_real == Some(false) {
            return Ok(None);
        }
    }
    state.ids.historical_event += 1;
    let id = state.ids.historical_event;
    row.id = id;
    sink.insert_historical_event(&row)?;
    Ok(Some(id))
}

#[inline]
pub fn resolve_colony_to_planet_id(save: &SaveData<'_>, colony_id: i64) -> Option<i64> {
    if !save.has_colony_table {
        return Some(colony_id);
    }
    let col = save.colonies.get(&colony_id)?;
    match col.carrier_type {
        "planet" => col.carrier_ref,
        "ship" => Some(-1 - colony_id),
        _ => None,
    }
}

/// Ephemeral per-save data passed between processors (mirroring `all_dependencies` in `timeline.py`).
pub struct SaveContext<'a> {
    pub today: i64,
    pub game_id: i64,
    pub gamestate_id: i64,
    pub player_country_id: Option<i64>,
    pub other_players: FxHashSet<i64>,
    /// in-game country_id -> &CountryRec (for O(1) lookup)
    pub country_rec_map: FxHashMap<i64, &'a CountryRec<'a>>,
    /// Countries present in THIS save, sorted by in-game ID
    pub country_ids_sorted: Vec<i64>,
    /// Countries newly created in THIS save
    pub founded_countries: FxHashSet<i64>,
    /// fleet_ingame_id -> owner_country_ingame_id
    pub fleet_owner: FxHashMap<i64, i64>,
    /// owner_country_ingame_id -> controlled system count
    pub controlled_systems: FxHashMap<i64, Vec<i64>>,
    /// country_ingame_id -> (target_ingame_id -> diplo_flags_u16)
    pub diplo: FxHashMap<i64, FxHashMap<i64, u16>>,
    /// truce_id -> set of country_ingame_ids
    pub truce_countries: FxHashMap<i64, Vec<i64>>,
    /// country_ingame_id -> country_data_db_id for THIS save
    pub country_data_ids: FxHashMap<i64, i64>,
    /// country_ingame_id -> player_diplo_mask (bits 0..12 including sensor link & market access)
    pub country_diplo_mask: FxHashMap<i64, u16>,
    /// dissolved federation_db_id -> end_date_days (today - 1) for closing open presidencies
    pub dissolved_fed_ends: FxHashMap<i64, i64>,
    /// country_ingame_id -> ruler_leader_db_id
    pub rulers: FxHashMap<i64, i64>,
    /// species_ingame_id -> is_robot
    pub robot_species: FxHashSet<i64>,
    /// active federation ingame_ids in THIS save
    pub save_feds: Vec<i64>,
    /// active war ingame_ids in THIS save
    pub active_wars: FxHashSet<i64>,
    /// fleet_ingame_id -> &FleetRec
    pub fleet_map: FxHashMap<i64, &'a FleetRec<'a>>,
    /// system_ingame_id -> &SystemRec
    pub system_map: FxHashMap<i64, &'a SystemRec<'a>>,
}

fn utc_now_sqlite_str() -> String {
    let dur = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = dur.as_secs() as i64;
    let micros = dur.subsec_micros();
    let days = secs.div_euclid(86_400);
    let sod = secs.rem_euclid(86_400);
    let h = sod / 3600;
    let m = (sod % 3600) / 60;
    let s = sod % 60;
    // Howard Hinnant's civil_from_days algorithm (exact Gregorian calendar)
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if mo <= 2 { y + 1 } else { y };
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:06}", y, mo, d, h, m, s, micros)
}

pub fn run_all_processors(
    state: &mut CampaignState,
    save: &SaveData<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<bool> {
    let today = match date_to_days(save.date) {
        Some(d) => d,
        None => return Ok(false),
    };
    if state.seen_dates.contains(&today) {
        return Ok(false);
    }

    // Build fast O(1) lookup maps for this save
    let mut country_rec_map: FxHashMap<i64, &CountryRec<'_>> =
        FxHashMap::with_capacity_and_hasher(save.countries.len(), Default::default());
    let mut country_ids_sorted: Vec<i64> = Vec::with_capacity(save.countries.len());
    for c in &save.countries {
        country_rec_map.insert(c.id, c);
        country_ids_sorted.push(c.id);
    }
    country_ids_sorted.sort_unstable();

    let mut system_map: FxHashMap<i64, &SystemRec<'_>> =
        FxHashMap::with_capacity_and_hasher(save.systems.len(), Default::default());
    for s in &save.systems {
        system_map.insert(s.id, s);
    }

    let mut fleet_map: FxHashMap<i64, &FleetRec<'_>> =
        FxHashMap::with_capacity_and_hasher(save.fleets.len(), Default::default());
    for f in &save.fleets {
        fleet_map.insert(f.id, f);
    }

    // Identify player country
    let mut other_players = FxHashSet::default();
    let mp_user = state
        .game_meta
        .mp_username
        .as_deref()
        .filter(|s| !s.is_empty());
    let player_country_id = if save.players.len() == 1 {
        let cid = save.players[0].1;
        if country_rec_map.contains_key(&cid) {
            Some(cid)
        } else {
            None
        }
    } else if save.players.len() > 1 {
        let mut pc = None;
        if let Some(target_user) = mp_user {
            for &(name, cid) in &save.players {
                if name == target_user {
                    if country_rec_map.contains_key(&cid) {
                        pc = Some(cid);
                    }
                } else {
                    other_players.insert(cid);
                }
            }
        } else {
            for &(_, cid) in &save.players {
                if pc.is_none() && country_rec_map.contains_key(&cid) {
                    pc = Some(cid);
                } else {
                    other_players.insert(cid);
                }
            }
        }
        pc
    } else {
        None
    };

    // Game & GameState rows
    let now_owned = utc_now_sqlite_str();
    let now_str = now_owned.as_str();
    let game_id = match state.game_id {
        Some(gid) => {
            sink.update_game_updated(gid, now_str)?;
            gid
        }
        None => {
            state.ids.game += 1;
            let gid = state.ids.game;
            let player_name = if let Some(pcid) = player_country_id {
                country_rec_map
                    .get(&pcid)
                    .map(|c| clausewitz_slice_to_py_json(c.name_raw, "no name"))
                    .unwrap_or_else(|| "Player Not Found".to_string())
            } else if other_players.is_empty() {
                "Observer Mode".to_string()
            } else {
                "Player Not Found".to_string()
            };
            let tmpl = if save.galaxy_template.is_empty() {
                "Unknown"
            } else {
                save.galaxy_template
            };
            let shape = if save.galaxy_shape.is_empty() {
                "Unknown"
            } else {
                save.galaxy_shape
            };
            let diff = if save.galaxy_difficulty.is_empty() {
                "Unknown"
            } else {
                save.galaxy_difficulty
            };
            sink.insert_game(gid, &state.game_name, &player_name, tmpl, shape, diff, now_str)?;
            state.game_id = Some(gid);
            gid
        }
    };

    state.ids.gamestate += 1;
    let gamestate_id = state.ids.gamestate;
    sink.insert_gamestate(gamestate_id, game_id, today)?;
    state.seen_dates.insert(today);

    let mut ctx = SaveContext {
        today,
        game_id,
        gamestate_id,
        player_country_id,
        other_players,
        country_rec_map,
        country_ids_sorted,
        founded_countries: FxHashSet::default(),
        fleet_owner: FxHashMap::default(),
        controlled_systems: FxHashMap::default(),
        diplo: FxHashMap::default(),
        truce_countries: FxHashMap::default(),
        country_data_ids: FxHashMap::default(),
        country_diplo_mask: FxHashMap::default(),
        dissolved_fed_ends: FxHashMap::default(),
        rulers: FxHashMap::default(),
        robot_species: FxHashSet::default(),
        save_feds: Vec::new(),
        active_wars: FxHashSet::default(),
        fleet_map,
        system_map,
    };

    // Execute all 45 processors in exact dependency order!
    proc_systems(state, save, &ctx, sink)?;
    proc_bypasses(state, save, &ctx, sink)?;
    proc_countries(state, save, &mut ctx, sink)?;
    proc_fleet_ownership(save, &mut ctx);
    proc_system_ownership(state, save, &mut ctx, sink)?;
    proc_diplomacy_dict(save, &mut ctx);
    proc_diplomatic_relations(state, &ctx, sink)?;
    let sensor_links = proc_sensor_links(save);
    proc_country_data(state, save, &mut ctx, &sensor_links, sink)?;
    proc_galactic_market(state, save, &ctx, sink)?;
    proc_internal_market(state, save, &ctx, sink)?;
    proc_species(state, save, &mut ctx, sink)?;
    proc_planets(state, save, &ctx, sink)?;
    proc_leaders(state, save, &ctx, sink)?;
    proc_sectors_colonies(state, save, &ctx, sink)?;
    proc_planet_updates(state, save, &ctx, sink)?;
    proc_ruler(state, save, &mut ctx, sink)?;
    proc_council(state, save, &ctx, sink)?;
    proc_government(state, save, &ctx, sink)?;
    proc_policy(state, save, &ctx, sink)?;
    proc_faction(state, save, &ctx, sink)?;
    crate::importer::proc_events::proc_first_contact(state, save, &ctx, sink)?;
    proc_diplomacy_updates(state, &ctx, sink)?;
    crate::importer::proc_events::proc_federations(state, save, &mut ctx, sink)?;
    crate::importer::proc_events::proc_galactic_community(state, save, &ctx, sink)?;
    crate::importer::proc_events::proc_federation_progress(state, save, &ctx, sink)?;
    crate::importer::proc_events::proc_crisis_progress(state, save, &ctx, sink)?;
    crate::importer::proc_events::proc_scientist(state, save, &ctx, sink)?;
    crate::importer::proc_events::proc_envoy(state, save, &ctx, sink)?;
    crate::importer::proc_events::proc_fleet_info(state, save, &ctx, sink)?;
    crate::importer::proc_events::proc_anomalies(state, save, &ctx, sink)?;
    crate::importer::proc_events::proc_archaeology(state, save, &ctx, sink)?;
    crate::importer::proc_events::proc_astral_rifts(state, save, &ctx, sink)?;
    crate::importer::proc_events::proc_situations(state, save, &ctx, sink)?;
    crate::importer::proc_events::proc_special_projects(state, save, &ctx, sink)?;
    crate::importer::proc_events::proc_relics(state, save, &ctx, sink)?;
    crate::importer::proc_events::proc_leviathans(state, save, &ctx, sink)?;
    crate::importer::proc_events::proc_megastructures(state, save, &ctx, sink)?;
    crate::importer::proc_events::proc_espionage(state, save, &ctx, sink)?;
    crate::importer::proc_events::proc_galaxy_events(state, save, &ctx, sink)?;
    crate::importer::proc_events::proc_wars(state, save, &mut ctx, sink)?;
    crate::importer::proc_events::proc_truces(state, save, &ctx, sink)?;
    crate::importer::proc_events::proc_country_destroyed(state, save, &ctx, sink)?;
    crate::importer::proc_events::proc_subjects(state, save, &ctx, sink)?;
    crate::importer::proc_events::proc_pop_stats(state, save, &ctx, sink)?;

    state.prev_date = Some(today);
    state.prev_save_country_ingame_ids = ctx.country_ids_sorted;
    Ok(true)
}

// ===========================================================================
// 1. SystemProcessor
// ===========================================================================
fn proc_systems(
    state: &mut CampaignState,
    save: &SaveData<'_>,
    ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    let mut sys_ids: Vec<i64> = save.systems.iter().map(|s| s.id).collect();
    sys_ids.sort_unstable();

    for sid in sys_ids {
        let srec = ctx.system_map[&sid];
        let raw_h = hash_bytes(srec.name_raw.as_bytes());
        if let Some(existing) = state.systems.get_mut(&sid) {
            if existing.name_raw_hash != raw_h {
                let name_json = clausewitz_slice_to_py_json(srec.name_raw, "");
                existing.name_raw_hash = raw_h;
                if existing.name_json != name_json {
                    existing.name_json = name_json.clone();
                    sink.update_system_name(existing.db_id, &name_json)?;
                }
            }
        } else {
            let name_json = clausewitz_slice_to_py_json(srec.name_raw, "");
            state.ids.system += 1;
            let db_id = state.ids.system;
            sink.insert_system(db_id, ctx.game_id, sid, &name_json, srec.star_class, srec.x, srec.y)?;
            for &neighbor_id in &srec.hyperlanes {
                if neighbor_id == sid {
                    continue;
                }
                if let Some(nb) = state.systems.get(&neighbor_id) {
                    state.ids.hyperlane += 1;
                    sink.insert_hyperlane(state.ids.hyperlane, db_id, nb.db_id)?;
                }
            }
            state.systems.insert(
                sid,
                SystemState {
                    db_id,
                    name_json,
                    name_raw_hash: raw_h,
                    owner_country_db_id: None,
                    owner_country_ingame_id: None,
                    latest_ownership: None,
                    last_uncredited_lost_event: None,
                },
            );
        }
    }
    Ok(())
}

// ===========================================================================
// 2. BypassProcessor
// ===========================================================================
fn proc_bypasses(
    state: &mut CampaignState,
    save: &SaveData<'_>,
    _ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    if save.bypasses.is_empty() {
        return Ok(());
    }
    sink.delete_all_bypasses()?;
    for srec in &save.systems {
        if srec.bypasses.is_empty() {
            continue;
        }
        let Some(sys_state) = state.systems.get(&srec.id) else {
            continue;
        };
        let sys_db_id = sys_state.db_id;
        for &bid in &srec.bypasses {
            let Some(brec) = save.bypasses.get(&bid) else {
                continue;
            };
            let network_id = match brec.btype {
                "lgate" => stable_digest_strs(&["lgate"]),
                "gateway" | "wormhole" => {
                    let mut ids = brec.connections.clone();
                    ids.push(bid);
                    stable_digest_ints(&ids)
                }
                _ => continue,
            };
            let desc_id = get_or_add_desc(state, sink, brec.btype)?;
            state.ids.bypass += 1;
            sink.insert_bypass(state.ids.bypass, sys_db_id, desc_id, network_id, brec.active)?;
        }
    }
    Ok(())
}

// ===========================================================================
// 3. CountryProcessor
// ===========================================================================
fn proc_countries(
    state: &mut CampaignState,
    _save: &SaveData<'_>,
    ctx: &mut SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    for &cid in &ctx.country_ids_sorted {
        let crec = ctx.country_rec_map[&cid];
        let raw_h = hash_bytes(crec.name_raw.as_bytes());
        let pcolor = crec.flag_colors.first().copied().unwrap_or("black");
        let scolor = crec.flag_colors.get(1).copied().unwrap_or(pcolor);

        if let Some(cs) = state.countries.get_mut(&cid) {
            cs.last_seen_date = ctx.today;
            let name_changed = if cs.name_raw_hash != raw_h {
                let new_name = clausewitz_slice_to_py_json(crec.name_raw, "no name");
                cs.name_raw_hash = raw_h;
                if cs.country_name != new_name {
                    cs.country_name = new_name;
                    true
                } else {
                    false
                }
            } else {
                false
            };
            if name_changed
                || cs.country_type.as_deref() != crec.ctype
                || cs.primary_color != pcolor
                || cs.secondary_color != scolor
                || cs.origin.as_deref() != crec.origin
            {
                cs.country_type = crec.ctype.map(str::to_string);
                cs.primary_color = pcolor.to_string();
                cs.secondary_color = scolor.to_string();
                cs.origin = crec.origin.map(str::to_string);
                sink.update_country_basics(
                    cs.db_id,
                    &cs.country_name,
                    crec.ctype,
                    pcolor,
                    scolor,
                    crec.origin,
                )?;
            }
        } else {
            let name_json = clausewitz_slice_to_py_json(crec.name_raw, "no name");
            state.ids.country += 1;
            let db_id = state.ids.country;
            let is_player = ctx.player_country_id == Some(cid);
            let is_other_player = ctx.other_players.contains(&cid);
            let first_contact = if is_player { Some(0) } else { None };
            sink.insert_country(
                db_id,
                ctx.game_id,
                cid,
                is_player,
                is_other_player,
                &name_json,
                first_contact,
                crec.ctype,
                pcolor,
                scolor,
                crec.origin,
            )?;
            state.countries.insert(
                cid,
                CountryState {
                    db_id,
                    ingame_id: cid,
                    is_player,
                    is_other_player,
                    country_name: name_json,
                    name_raw_hash: raw_h,
                    country_type: crec.ctype.map(str::to_string),
                    primary_color: pcolor.to_string(),
                    secondary_color: scolor.to_string(),
                    origin: crec.origin.map(str::to_string),
                    pre_ftl_age: None,
                    crisis_level: None,
                    first_player_contact_date: first_contact,
                    capital_planet_db_id: None,
                    ruler_db_id: None,
                    last_attitude: if is_player { "is_player" } else { "unknown" },
                    last_seen_date: ctx.today,
                },
            );
            ctx.founded_countries.insert(cid);
        }
    }
    Ok(())
}

// ===========================================================================
// 4. FleetOwnershipProcessor
// ===========================================================================
fn proc_fleet_ownership(save: &SaveData<'_>, ctx: &mut SaveContext<'_>) {
    for c in &save.countries {
        for &fid in &c.owned_fleets {
            ctx.fleet_owner.insert(fid, c.id);
        }
    }
}

// ===========================================================================
// 5. SystemOwnershipProcessor
// ===========================================================================
fn choose_system_owner(starbases: &[(&str, Option<i64>)], prev_owner: Option<i64>) -> Option<i64> {
    let mut main_owners = Vec::new();
    let mut all_owners = Vec::new();
    for &(level, owner) in starbases {
        let Some(oid) = owner else { continue };
        if level.starts_with("starbase_level_waystation") {
            continue;
        }
        all_owners.push(oid);
        if !level.starts_with("starbase_level_deep_space_citadel")
            && !level.starts_with("starbase_level_orbital_ring")
        {
            main_owners.push(oid);
        }
    }
    let owners = if !main_owners.is_empty() {
        &main_owners
    } else {
        &all_owners
    };
    if owners.is_empty() {
        return None;
    }
    let first = owners[0];
    if owners.iter().any(|&o| o != first) {
        for &o in owners {
            if Some(o) != prev_owner {
                return Some(o);
            }
        }
    }
    Some(first)
}

fn proc_system_ownership(
    state: &mut CampaignState,
    save: &SaveData<'_>,
    ctx: &mut SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    if save.starbases.is_empty() {
        return Ok(());
    }

    // Crisis fleets by system_id
    let mut crisis_fleet_systems: FxHashMap<i64, i64> = FxHashMap::default();
    for (&fid, &cid) in &ctx.fleet_owner {
        let is_crisis = state.countries.get(&cid).map(|c| c.is_crisis(&state.game_meta)).unwrap_or(false);
        if !is_crisis {
            continue;
        }
        if let Some(frec) = ctx.fleet_map.get(&fid) {
            if frec.military_power > 0.0 {
                if let Some(sys_id) = frec.coord_origin {
                    crisis_fleet_systems.entry(sys_id).or_insert(cid);
                }
            }
        }
    }

    let mut sys_ids: Vec<i64> = save.systems.iter().map(|s| s.id).collect();
    sys_ids.sort_unstable();
    let mut starbase_systems: FxHashSet<i64> = FxHashSet::default();

    for sid in sys_ids {
        if !state.systems.contains_key(&sid) {
            continue;
        }
        let srec = ctx.system_map[&sid];
        let mut sbs: Vec<(&str, Option<i64>)> = Vec::with_capacity(srec.starbases.len());
        for &sbid in &srec.starbases {
            let Some(sb) = save.starbases.get(&sbid) else {
                continue;
            };
            let owner = sb
                .station
                .and_then(|sh_id| save.ships.get(&sh_id))
                .and_then(|sh| sh.fleet)
                .and_then(|fl_id| ctx.fleet_owner.get(&fl_id).copied())
                .filter(|cid| state.countries.contains_key(cid));
            sbs.push((sb.level, owner));
        }
        let Some(owner_cid) = choose_system_owner(&sbs, srec.previous_owner) else {
            continue;
        };
        starbase_systems.insert(sid);
        ctx.controlled_systems.entry(owner_cid).or_default().push(sid);

        let cur_owner_db = state.systems[&sid].owner_country_db_id;
        let new_owner_db = state.countries[&owner_cid].db_id;
        if cur_owner_db != Some(new_owner_db) {
            update_system_owner(state, ctx, sink, sid, Some(owner_cid), None)?;
        }
    }

    // Systems that lost their starbase
    let all_known_sids: Vec<i64> = state.systems.keys().copied().collect();
    for sid in all_known_sids {
        if starbase_systems.contains(&sid) {
            continue;
        }
        if state.systems[&sid].owner_country_db_id.is_some() {
            let destroyed_by = crisis_fleet_systems.get(&sid).copied();
            update_system_owner(state, ctx, sink, sid, None, destroyed_by)?;
        }
    }
    Ok(())
}

fn update_system_owner(
    state: &mut CampaignState,
    ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
    sys_ingame_id: i64,
    new_owner_cid: Option<i64>,
    destroyed_by_cid: Option<i64>,
) -> SqlResult<()> {
    let sys_db_id = state.systems[&sys_ingame_id].db_id;
    let prev_owner_db = state.systems[&sys_ingame_id].owner_country_db_id;
    let prev_owner_ingame = state.systems[&sys_ingame_id].owner_country_ingame_id;
    let latest_own = state.systems[&sys_ingame_id].latest_ownership;
    let last_uncredited = state.systems[&sys_ingame_id].last_uncredited_lost_event;

    let new_owner_db = new_owner_cid.map(|c| state.countries[&c].db_id);
    let new_owner_is_crisis = new_owner_cid
        .map(|c| state.countries[&c].is_crisis(&state.game_meta))
        .unwrap_or(false);
    let new_owner_is_founded = new_owner_cid
        .map(|c| ctx.founded_countries.contains(&c))
        .unwrap_or(false);

    let mut event_type: Option<&'static str> = if new_owner_db.is_none() {
        None
    } else if prev_owner_db.is_none() {
        Some("expanded_to_system")
    } else if new_owner_is_founded && !new_owner_is_crisis {
        Some("founded_with_system")
    } else {
        Some("conquered_system")
    };

    let had_owner = prev_owner_db.is_some();
    {
        let s = state.systems.get_mut(&sys_ingame_id).unwrap();
        s.owner_country_db_id = new_owner_db;
        s.owner_country_ingame_id = new_owner_cid;
    }
    sink.update_system_country(sys_db_id, new_owner_db)?;

    let mut target_country_db: Option<i64> = None;
    let mut target_has_met = false;

    if let Some((own_id, own_country_db, own_start, own_end)) = latest_own {
        if had_owner {
            let new_end = ctx.today - 1;
            sink.update_system_ownership_end(own_id, sys_db_id, own_start, new_end)?;
            state.systems.get_mut(&sys_ingame_id).unwrap().latest_ownership =
                Some((own_id, own_country_db, own_start, new_end));

            target_country_db = Some(own_country_db);
            let prev_met = prev_owner_ingame
                .and_then(|c| state.countries.get(&c))
                .map(|c| c.has_met_player())
                .unwrap_or(false);
            let prev_real = prev_owner_ingame
                .and_then(|c| state.countries.get(&c))
                .map(|c| c.is_real(&state.game_meta));
            target_has_met = prev_met;

            let taken_by_cid = new_owner_cid.or(destroyed_by_cid);
            let taken_by_db = taken_by_cid.map(|c| state.countries[&c].db_id);
            let taken_met = taken_by_cid
                .and_then(|c| state.countries.get(&c))
                .map(|c| c.has_met_player())
                .unwrap_or(false);

            let ev_id = emit_event(
                state,
                sink,
                prev_real,
                HistoricalEventRow {
                    id: 0,
                    event_type: "lost_system",
                    start_date_days: ctx.today,
                    end_date_days: None,
                    is_known: prev_met || taken_met,
                    country_id: Some(own_country_db),
                    target_country_id: taken_by_db,
                    system_id: Some(sys_db_id),
                    leader_id: None,
                    war_id: None,
                    combat_id: None,
                    planet_id: None,
                    faction_id: None,
                    description_id: None,
                    fleet_id: None,
                    federation_id: None,
                    storyline_id: None,
                    stage_index: None,
                },
            )?;
            if taken_by_db.is_none() {
                if let Some(eid) = ev_id {
                    state
                        .systems
                        .get_mut(&sys_ingame_id)
                        .unwrap()
                        .last_uncredited_lost_event = Some((eid, own_country_db, ctx.today));
                }
            }
        } else if new_owner_is_crisis && Some(own_country_db) != new_owner_db {
            // Crisis claim window = 2 * 360 days
            if ctx.today - own_end <= 720 {
                if let Some((lost_eid, lost_owner_db, lost_start)) = last_uncredited {
                    if lost_owner_db == own_country_db && lost_start > own_end {
                        sink.update_event_target(lost_eid, new_owner_db.unwrap())?;
                        state
                            .systems
                            .get_mut(&sys_ingame_id)
                            .unwrap()
                            .last_uncredited_lost_event = None;
                    }
                }
                target_country_db = Some(own_country_db);
                event_type = Some("conquered_system");
            }
        }
    }

    if let (Some(ncid), Some(ndb)) = (new_owner_cid, new_owner_db) {
        state.ids.system_ownership += 1;
        let own_id = state.ids.system_ownership;
        sink.insert_system_ownership(own_id, sys_db_id, ndb, ctx.today, ctx.today + 1)?;
        state.systems.get_mut(&sys_ingame_id).unwrap().latest_ownership =
            Some((own_id, ndb, ctx.today, ctx.today + 1));

        let new_met = state.countries[&ncid].has_met_player();
        let new_real = state.countries[&ncid].is_real(&state.game_meta);
        if let Some(et) = event_type {
            emit_event(
                state,
                sink,
                Some(new_real),
                HistoricalEventRow {
                    id: 0,
                    event_type: et,
                    start_date_days: ctx.today,
                    end_date_days: None,
                    is_known: new_met || target_has_met,
                    country_id: Some(ndb),
                    target_country_id: target_country_db,
                    system_id: Some(sys_db_id),
                    leader_id: None,
                    war_id: None,
                    combat_id: None,
                    planet_id: None,
                    faction_id: None,
                    description_id: None,
                    fleet_id: None,
                    federation_id: None,
                    storyline_id: None,
                    stage_index: None,
                },
            )?;
        }
    }
    Ok(())
}

// ===========================================================================
// 6. DiplomacyDictProcessor
// ===========================================================================
fn proc_diplomacy_dict(save: &SaveData<'_>, ctx: &mut SaveContext<'_>) {
    for c in &save.countries {
        let entry = ctx.diplo.entry(c.id).or_default();
        for r in &c.relations {
            if r.flags != 0 {
                *entry.entry(r.target_country).or_insert(0) |= r.flags;
            }
            if let Some(tid) = r.truce_id {
                let v = ctx.truce_countries.entry(tid).or_default();
                if !v.contains(&c.id) {
                    v.push(c.id);
                }
                if !v.contains(&r.target_country) {
                    v.push(r.target_country);
                }
            }
        }
    }
}

// ===========================================================================
// 7. DiplomaticRelationsProcessor
// ===========================================================================
fn proc_diplomatic_relations(
    state: &mut CampaignState,
    ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    for &c1 in &ctx.country_ids_sorted {
        let Some(cs1) = state.countries.get(&c1) else {
            continue;
        };
        if !cs1.is_real(&state.game_meta) {
            continue;
        }
        let c1_db = cs1.db_id;
        let Some(targets) = ctx.diplo.get(&c1) else {
            continue;
        };
        for (&c2, &flags) in targets {
            if c2 == c1 || flags == 0 || state.diplo_relations.contains_key(&(c1, c2)) {
                continue;
            }
            let Some(cs2) = state.countries.get(&c2) else {
                continue;
            };
            if !cs2.is_real(&state.game_meta) {
                continue;
            }
            let c2_db = cs2.db_id;
            state.ids.diplomatic_relation += 1;
            let row_id = state.ids.diplomatic_relation;
            sink.upsert_diplomatic_relation(row_id, true, c1_db, c2_db, 0)?;
            state.diplo_relations.insert((c1, c2), (row_id, 0));
        }
    }
    Ok(())
}

// ===========================================================================
// 8. SensorLinkProcessor
// ===========================================================================
fn proc_sensor_links(save: &SaveData<'_>) -> FxHashMap<i64, FxHashSet<i64>> {
    let mut links: FxHashMap<i64, FxHashSet<i64>> = FxHashMap::default();
    for td in &save.trade_deals {
        if let (Some(c1), Some(c2)) = (td.first_country, td.second_country) {
            if td.second_sensor_link {
                links.entry(c1).or_default().insert(c2);
            }
        }
    }
    links
}

// ===========================================================================
// 9. CountryDataProcessor (+ BudgetItem)
// ===========================================================================
fn proc_country_data(
    state: &mut CampaignState,
    _save: &SaveData<'_>,
    ctx: &mut SaveContext<'_>,
    sensor_links: &FxHashMap<i64, FxHashSet<i64>>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    let player_links = ctx
        .player_country_id
        .and_then(|pid| sensor_links.get(&pid));

    for &cid in &ctx.country_ids_sorted {
        let crec = ctx.country_rec_map[&cid];
        let cs_db_id = state.countries[&cid].db_id;
        let is_player = state.countries[&cid].is_player;
        let is_real = state.countries[&cid].is_real(&state.game_meta);

        let has_sensor = is_player || player_links.map(|s| s.contains(&cid)).unwrap_or(false);
        let attitude: &'static str = if is_player {
            "is_player"
        } else if let Some(pid) = ctx.player_country_id {
            crec.ai_attitudes
                .iter()
                .find(|&&(t, _)| t == pid)
                .map(|&(_, a)| normalize_attitude(a))
                .unwrap_or("unknown")
        } else {
            "unknown"
        };
        state.countries.get_mut(&cid).unwrap().last_attitude = attitude;

        let diplo_towards_player: u16 = ctx
            .player_country_id
            .and_then(|pid| ctx.diplo.get(&cid)?.get(&pid).copied())
            .unwrap_or(0);
        let mut mask = diplo_towards_player;
        if has_sensor {
            mask |= 1 << 11;
        }
        if crec.has_market_access {
            mask |= 1 << 12;
        }
        ctx.country_diplo_mask.insert(cid, mask);

        // Accumulate budget totals and collect BudgetItem rows
        let mut net = [0.0f64; 12]; // energy, minerals, alloys, cg, food, unity, inf, phys, soc, eng, trade, biomass
        let mut budget_rows: Vec<(i64, [f64; 21])> = Vec::with_capacity(crec.budget_balance.len());
        for (cat, items) in &crec.budget_balance {
            if *cat == "none" || items.is_empty() {
                continue;
            }
            let mut vals = [0.0f64; 21];
            let mut has_sr_lm = false;
            let mut has_sr_zro = false;
            let mut has_sr_dm = false;
            for &(res, v) in items {
                match res {
                    "energy" => vals[0] = v,
                    "minerals" => vals[1] = v,
                    "food" => vals[2] = v,
                    "alloys" => vals[3] = v,
                    "consumer_goods" => vals[4] = v,
                    "trade" => vals[5] = v,
                    "volatile_motes" => vals[6] = v,
                    "exotic_gases" => vals[7] = v,
                    "rare_crystals" => vals[8] = v,
                    "sr_living_metal" => {
                        vals[9] = v;
                        has_sr_lm = true;
                    }
                    "living_metal" => {
                        if !has_sr_lm {
                            vals[9] = v;
                        }
                    }
                    "sr_zro" => {
                        vals[10] = v;
                        has_sr_zro = true;
                    }
                    "zro" => {
                        if !has_sr_zro {
                            vals[10] = v;
                        }
                    }
                    "sr_dark_matter" => {
                        vals[11] = v;
                        has_sr_dm = true;
                    }
                    "dark_matter" => {
                        if !has_sr_dm {
                            vals[11] = v;
                        }
                    }
                    "nanites" => vals[12] = v,
                    "minor_artifacts" => vals[13] = v,
                    "astral_threads" => vals[14] = v,
                    "biomass" => vals[15] = v,
                    "physics_research" => vals[16] = v,
                    "society_research" => vals[17] = v,
                    "engineering_research" => vals[18] = v,
                    "unity" => vals[19] = v,
                    "influence" => vals[20] = v,
                    _ => {}
                }
            }
            net[0] += vals[0];
            net[1] += vals[1];
            net[2] += vals[3];
            net[3] += vals[4];
            net[4] += vals[2];
            net[5] += vals[19];
            net[6] += vals[20];
            net[7] += vals[16];
            net[8] += vals[17];
            net[9] += vals[18];
            net[10] += vals[5];
            net[11] += vals[15];

            if is_real {
                let desc_id = get_or_add_desc(state, sink, cat)?;
                budget_rows.push((desc_id, vals));
            }
        }

        state.ids.country_data += 1;
        let cd_id = state.ids.country_data;
        ctx.country_data_ids.insert(cid, cd_id);

        let controlled = ctx
            .controlled_systems
            .get(&cid)
            .map(|v| v.len() as i64)
            .unwrap_or(0);

        sink.insert_country_data(&CountryDataRow {
            id: cd_id,
            country_id: cs_db_id,
            gamestate_id: ctx.gamestate_id,
            date: ctx.today,
            victory_rank: crec.victory_rank,
            victory_score: crec.victory_score,
            economy_power: crec.economy_power,
            tech_power: crec.tech_power,
            military_power: crec.military_power,
            fleet_size: crec.fleet_size,
            empire_size: crec.empire_size,
            empire_cohesion: crec.empire_cohesion,
            tech_count: crec.tech_completed.len() as i64,
            owned_planets: crec.owned_planets.len() as i64,
            controlled_systems: controlled,
            net_energy: net[0],
            net_minerals: net[1],
            net_alloys: net[2],
            net_consumer_goods: net[3],
            net_food: net[4],
            net_unity: net[5],
            net_influence: net[6],
            net_physics_research: net[7],
            net_society_research: net[8],
            net_engineering_research: net[9],
            net_trade: net[10],
            net_biomass: net[11],
            ships: [0; 7],
            attitude,
            player_diplo_mask: mask,
        })?;

        for (desc_id, vals) in budget_rows {
            state.ids.budget_item += 1;
            sink.insert_budget_item(&BudgetItemRow {
                id: state.ids.budget_item,
                country_id: cs_db_id,
                date: ctx.today,
                country_data_id: cd_id,
                desc_id,
                vals,
            })?;
        }

        if state.countries[&cid].first_player_contact_date.is_none()
            && (diplo_towards_player & DIPLO_COMMUNICATIONS) != 0
        {
            state.countries.get_mut(&cid).unwrap().first_player_contact_date = Some(ctx.today);
            sink.update_country_contact(cs_db_id, ctx.today)?;
        }
    }
    Ok(())
}

// ===========================================================================
// 10 & 11. GalacticMarketProcessor & InternalMarketProcessor
// ===========================================================================
fn proc_galactic_market(
    state: &mut CampaignState,
    save: &SaveData<'_>,
    ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    let m = &save.market;
    if !m.present
        || m.galactic_resources.is_empty()
        || m.fluctuations.is_empty()
        || m.bought_by_country.is_empty()
        || m.sold_by_country.is_empty()
    {
        return Ok(());
    }
    let n = m.galactic_resources.len().min(m.fluctuations.len());
    for i in 0..n {
        let bought: f64 = m
            .bought_by_country
            .iter()
            .filter_map(|r| r.get(i))
            .sum();
        let sold: f64 = m.sold_by_country.iter().filter_map(|r| r.get(i)).sum();
        state.ids.galactic_market_resource += 1;
        sink.insert_galactic_market(
            state.ids.galactic_market_resource,
            ctx.gamestate_id,
            ctx.today,
            i as i64,
            m.galactic_resources[i],
            m.fluctuations[i],
            bought,
            sold,
        )?;
    }
    Ok(())
}

fn proc_internal_market(
    state: &mut CampaignState,
    save: &SaveData<'_>,
    ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    let m = &save.market;
    let Some(pid) = ctx.player_country_id else {
        return Ok(());
    };
    if m.internal_countries.is_empty()
        || m.internal_resources.is_empty()
        || !m.internal_countries.contains(&pid)
    {
        return Ok(());
    }
    for (&cid, res_list) in m
        .internal_countries
        .iter()
        .zip(m.internal_resources.iter())
    {
        let Some(&cd_id) = ctx.country_data_ids.get(&cid) else {
            continue;
        };
        let Some(cs) = state.countries.get(&cid) else {
            continue;
        };
        if !cs.is_real(&state.game_meta) {
            continue;
        }
        let c_db_id = cs.db_id;
        for &(rname, fluct) in res_list {
            let desc_id = get_or_add_desc(state, sink, rname)?;
            state.ids.internal_market_resource += 1;
            sink.insert_internal_market(
                state.ids.internal_market_resource,
                cd_id,
                c_db_id,
                ctx.today,
                desc_id,
                fluct,
            )?;
        }
    }
    Ok(())
}

// ===========================================================================
// 12. SpeciesProcessor
// ===========================================================================
fn proc_species(
    state: &mut CampaignState,
    save: &SaveData<'_>,
    ctx: &mut SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    let mut sp_refs: Vec<&SpeciesRec<'_>> = save.species.iter().collect();
    sp_refs.sort_unstable_by_key(|s| s.id);
    for sp in sp_refs {
        if sp.class == Some("ROBOT") {
            ctx.robot_species.insert(sp.id);
        }
        if state.species.contains_key(&sp.id) {
            continue;
        }
        let name_json = clausewitz_slice_to_py_json(sp.name_raw, "Unnamed Species");
        let class = sp.class.unwrap_or("Unknown Class");
        state.ids.species += 1;
        let db_id = state.ids.species;
        sink.insert_species(
            db_id,
            ctx.game_id,
            sp.id,
            sp.home_planet,
            &name_json,
            class,
            sp.base,
        )?;
        for &tr in &sp.traits {
            let desc_id = get_or_add_desc(state, sink, tr)?;
            state.ids.species_trait += 1;
            sink.insert_species_trait(state.ids.species_trait, db_id, desc_id)?;
        }
        state.species.insert(sp.id, db_id);
    }
    Ok(())
}

// ===========================================================================
// 13. PlanetProcessor
// ===========================================================================
fn collect_planet_entities<'a>(
    save: &'a SaveData<'a>,
    pid: i64,
    prec: Option<&'a PlanetRec<'a>>,
    crec: Option<&'a ColonyRec<'a>>,
) -> (
    Vec<(&'a str, i64)>,
    Vec<(&'a str, i64)>,
    Vec<(&'a str, i64)>,
    Vec<(&'a str, Option<i64>)>,
) {
    // Districts: colony takes precedence if present (merged `{**colony, **planet}` where planet wins if non-empty,
    // actually in save_format.py `{**colony, **planet}` -> planet has no districts key in 4.4+, so colony.districts is used!)
    let district_ids: &[i64] = match (prec, crec) {
        (Some(p), _) if !p.districts.is_empty() => &p.districts,
        (_, Some(c)) => &c.districts,
        _ => &[],
    };
    let mut d_counts: BTreeMap<&'a str, i64> = BTreeMap::new();
    for &did in district_ids {
        if let Some(d) = save.districts.get(&did) {
            if !d.dtype.is_empty() && d.level > 0 {
                *d_counts.entry(d.dtype).or_insert(0) += d.level;
            }
        }
    }

    // Buildings: buildings_cache on planet or colony, else via zones
    let mut b_counts: BTreeMap<&'a str, i64> = BTreeMap::new();
    let cache: Option<&[i64]> = match (prec.and_then(|p| p.buildings_cache.as_deref()), crec.and_then(|c| c.buildings_cache.as_deref())) {
        (Some(v), _) => Some(v),
        (None, Some(v)) => Some(v),
        _ => None,
    };
    if let Some(bids) = cache {
        for &bid in bids {
            if let Some(&btype) = save.buildings.get(&bid) {
                *b_counts.entry(btype).or_insert(0) += 1;
            }
        }
    } else {
        for &did in district_ids {
            if let Some(d) = save.districts.get(&did) {
                for &zid in &d.zones {
                    if let Some(bids) = save.zones.get(&zid) {
                        for &bid in bids {
                            if let Some(&btype) = save.buildings.get(&bid) {
                                *b_counts.entry(btype).or_insert(0) += 1;
                            }
                        }
                    }
                }
            }
        }
    }

    // Deposits (only on real planets, not arkships)
    let mut dep_counts: BTreeMap<&'a str, i64> = BTreeMap::new();
    if pid >= 0 {
        if let Some(p) = prec {
            for &dep_id in &p.deposits {
                if let Some(&dtype) = save.deposits.get(&dep_id) {
                    *dep_counts.entry(dtype).or_insert(0) += 1;
                }
            }
        }
    }

    // Modifiers
    let mut mod_map: BTreeMap<&'a str, Option<i64>> = BTreeMap::new();
    if let Some(p) = prec {
        for &(m, d) in &p.timed_modifiers {
            mod_map.insert(m, d);
        }
        for &pm in &p.planet_modifiers {
            mod_map.insert(pm, None);
        }
    }

    (
        d_counts.into_iter().collect(),
        b_counts.into_iter().collect(),
        dep_counts.into_iter().collect(),
        mod_map.into_iter().collect(),
    )
}

fn proc_planets(
    state: &mut CampaignState,
    save: &SaveData<'_>,
    ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    let mut sys_ids: Vec<i64> = save.systems.iter().map(|s| s.id).collect();
    sys_ids.sort_unstable();

    // Collect (Option<system_ingame_id>, planet_ingame_id)
    let mut work: Vec<(Option<i64>, i64)> = Vec::with_capacity(save.planets.len());
    for sid in sys_ids {
        for &pid in &ctx.system_map[&sid].planets {
            work.push((Some(sid), pid));
        }
    }
    // Nomad arkship pseudo-planets
    if save.has_colony_table {
        let mut arkships: Vec<i64> = Vec::new();
        for c in &save.countries {
            for &col_id in &c.owned_planets {
                if let Some(col) = save.colonies.get(&col_id) {
                    if col.carrier_type == "ship" {
                        arkships.push(-1 - col_id);
                    }
                }
            }
        }
        arkships.sort_unstable();
        arkships.dedup();
        for apid in arkships {
            let col = &save.colonies[&(-1 - apid)];
            let sys_id = col
                .carrier_ref
                .and_then(|sh_id| save.ships.get(&sh_id))
                .and_then(|sh| sh.coord_origin)
                .filter(|sid| ctx.system_map.contains_key(sid));
            work.push((sys_id, apid));
        }
    }

    let mut updated_planets: FxHashSet<i64> = FxHashSet::default();
    let empty_hash = stable_digest_str_int(&[]);

    for (sys_id_opt, pid) in work {
        let (prec, crec, name_raw, pclass, col_date_str) = if pid < 0 {
            let Some(col) = save.colonies.get(&(-1 - pid)) else {
                continue;
            };
            let ship = col.carrier_ref.and_then(|sh_id| save.ships.get(&sh_id));
            let cd = ship.and_then(|sh| sh.colonize_date).or(col.colonize_date);
            let fleet_name = ship
                .and_then(|sh| sh.fleet)
                .and_then(|fid| ctx.fleet_map.get(&fid))
                .map(|f| f.name_raw)
                .unwrap_or("");
            (None, Some(col), fleet_name, Some("pc_ark"), cd)
        } else {
            let Some(p) = save.planets.get(&pid) else {
                continue;
            };
            let col = p.colony_id.and_then(|cid| save.colonies.get(&cid));
            let cd = p.colonize_date.or_else(|| col.and_then(|c| c.colonize_date));
            (Some(p), col, p.name_raw, p.planet_class, cd)
        };

        let sys_db_id = sys_id_opt.and_then(|sid| state.systems.get(&sid)).map(|s| s.db_id);

        if !state.planets.contains_key(&pid) {
            state.ids.planet += 1;
            let db_id = state.ids.planet;
            let name_json = clausewitz_slice_to_py_json(name_raw, "");
            let name_raw_hash = hash_bytes(name_raw.as_bytes());
            let col_days = col_date_str.and_then(date_to_days);
            sink.insert_planet(db_id, pid, sys_db_id, &name_json, pclass, col_days)?;
            state.planets.insert(
                pid,
                PlanetState {
                    db_id,
                    system_db_id: sys_db_id,
                    name_json,
                    name_raw_hash,
                    planet_class: pclass.map(str::to_string),
                    colonized_date: col_days,
                    districts_hash: None,
                    deposits_hash: None,
                    deposits_sig: 0,
                    buildings_hash: None,
                    modifiers_hash: None,
                    districts: FxHashMap::default(),
                    buildings: FxHashMap::default(),
                    deposits: FxHashMap::default(),
                    modifiers: FxHashMap::default(),
                },
            );
        } else if pid < 0 {
            if let Some(sdb) = sys_db_id {
                let ps = state.planets.get_mut(&pid).unwrap();
                if ps.system_db_id != Some(sdb) {
                    ps.system_db_id = Some(sdb);
                    sink.update_planet_system(ps.db_id, sdb)?;
                }
            }
        }

        if !updated_planets.insert(pid) {
            continue;
        }

        // Fast-path for unchanged uninhabited planets (~97% of galaxy!):
        // skip all 4 BTreeMap allocations & 4 CRC32 digests when deposit IDs are identical
        // and districts/buildings/modifiers are empty.
        let dep_sig = if pid >= 0 {
            prec.map(|p| hash_i64s(&p.deposits)).unwrap_or(0)
        } else {
            0
        };
        if let Some(p) = prec {
            if pid >= 0
                && crec.is_none()
                && p.districts.is_empty()
                && p.buildings_cache.is_none()
                && p.timed_modifiers.is_empty()
                && p.planet_modifiers.is_empty()
            {
                let ps = &state.planets[&pid];
                if ps.deposits_hash.is_some()
                    && ps.deposits_sig == dep_sig
                    && ps.districts_hash == Some(empty_hash)
                    && ps.buildings_hash == Some(empty_hash)
                    && ps.modifiers_hash == Some(empty_hash)
                {
                    continue;
                }
            }
        }

        let (districts, buildings, deposits, modifiers) =
            collect_planet_entities(save, pid, prec, crec);

        let dh = stable_digest_str_int(&districts);
        let bh = stable_digest_str_int(&buildings);
        let deph = stable_digest_str_int(&deposits);
        let mh = stable_digest_str_opt_int(&modifiers);

        let (p_db_id, d_chg, b_chg, dep_chg, m_chg) = {
            let ps = state.planets.get_mut(&pid).unwrap();
            let d_c = ps.districts_hash != Some(dh);
            let b_c = ps.buildings_hash != Some(bh);
            let dep_c = ps.deposits_hash != Some(deph);
            let m_c = ps.modifiers_hash != Some(mh);
            if d_c {
                ps.districts_hash = Some(dh);
            }
            if b_c {
                ps.buildings_hash = Some(bh);
            }
            if dep_c {
                ps.deposits_hash = Some(deph);
            }
            ps.deposits_sig = dep_sig;
            if m_c {
                ps.modifiers_hash = Some(mh);
            }
            (ps.db_id, d_c, b_c, dep_c, m_c)
        };

        if d_chg || b_chg || dep_chg || m_chg {
            sink.update_planet_hashes(p_db_id, Some(dh), Some(deph), Some(bh), Some(mh))?;
        }

        if d_chg {
            update_planet_countables(state, sink, pid, p_db_id, 1, &districts)?;
        }
        if b_chg {
            update_planet_countables(state, sink, pid, p_db_id, 2, &buildings)?;
        }
        if dep_chg {
            update_planet_countables(state, sink, pid, p_db_id, 0, &deposits)?;
        }
        if m_chg {
            update_planet_modifiers(state, sink, pid, p_db_id, &modifiers)?;
        }
    }
    Ok(())
}

fn update_planet_countables(
    state: &mut CampaignState,
    sink: &mut dyn DbSink,
    pid: i64,
    p_db_id: i64,
    kind: u8,
    items: &[(&str, i64)],
) -> SqlResult<()> {
    let mut desired: FxHashMap<i64, i64> = FxHashMap::default();
    for &(name, cnt) in items {
        let desc_id = get_or_add_desc(state, sink, name)?;
        desired.insert(desc_id, cnt);
    }

    let existing_keys: Vec<(i64, i64, i64)> = {
        let ps = &state.planets[&pid];
        let map = match kind {
            0 => &ps.deposits,
            1 => &ps.districts,
            _ => &ps.buildings,
        };
        map.iter().map(|(&d, &(rid, cnt))| (d, rid, cnt)).collect()
    };

    for (desc_id, row_id, old_cnt) in existing_keys {
        let new_cnt = desired.remove(&desc_id).unwrap_or(0);
        if new_cnt != old_cnt {
            sink.update_planet_countable(kind, row_id, p_db_id, desc_id, new_cnt)?;
            let ps = state.planets.get_mut(&pid).unwrap();
            let map = match kind {
                0 => &mut ps.deposits,
                1 => &mut ps.districts,
                _ => &mut ps.buildings,
            };
            map.insert(desc_id, (row_id, new_cnt));
        }
    }

    for (desc_id, cnt) in desired {
        let row_id = match kind {
            0 => {
                state.ids.planet_deposit += 1;
                state.ids.planet_deposit
            }
            1 => {
                state.ids.planet_district += 1;
                state.ids.planet_district
            }
            _ => {
                state.ids.planet_building += 1;
                state.ids.planet_building
            }
        };
        sink.insert_planet_countable(kind, row_id, p_db_id, desc_id, cnt)?;
        let ps = state.planets.get_mut(&pid).unwrap();
        let map = match kind {
            0 => &mut ps.deposits,
            1 => &mut ps.districts,
            _ => &mut ps.buildings,
        };
        map.insert(desc_id, (row_id, cnt));
    }
    Ok(())
}

fn update_planet_modifiers(
    state: &mut CampaignState,
    sink: &mut dyn DbSink,
    pid: i64,
    p_db_id: i64,
    items: &[(&str, Option<i64>)],
) -> SqlResult<()> {
    let mut desired: FxHashMap<i64, Option<i64>> = FxHashMap::default();
    for &(name, exp) in items {
        let desc_id = get_or_add_desc(state, sink, name)?;
        desired.insert(desc_id, exp);
    }

    let existing: Vec<(i64, i64, Option<i64>)> = state.planets[&pid]
        .modifiers
        .iter()
        .map(|(&d, &(rid, exp))| (d, rid, exp))
        .collect();

    for (desc_id, row_id, old_exp) in existing {
        match desired.remove(&desc_id) {
            None => {
                sink.delete_planet_modifier(row_id, p_db_id, desc_id)?;
                state.planets.get_mut(&pid).unwrap().modifiers.remove(&desc_id);
            }
            Some(new_exp) => {
                if new_exp != old_exp {
                    sink.update_planet_modifier(row_id, p_db_id, desc_id, new_exp)?;
                    state
                        .planets
                        .get_mut(&pid)
                        .unwrap()
                        .modifiers
                        .insert(desc_id, (row_id, new_exp));
                }
            }
        }
    }

    for (desc_id, exp) in desired {
        state.ids.planet_modifier += 1;
        let row_id = state.ids.planet_modifier;
        sink.insert_planet_modifier(row_id, p_db_id, desc_id, exp)?;
        state
            .planets
            .get_mut(&pid)
            .unwrap()
            .modifiers
            .insert(desc_id, (row_id, exp));
    }
    Ok(())
}

// ===========================================================================
// 14. LeaderProcessor
// ===========================================================================
fn split_leader_traits(traits: &[&str]) -> (String, String) {
    let mut subclass = "";
    for &t in traits {
        if t.starts_with("subclass") {
            subclass = t;
            break;
        }
    }
    let mut non_sub: Vec<&str> = traits
        .iter()
        .copied()
        .filter(|t| !t.starts_with("subclass"))
        .collect();
    non_sub.sort_unstable();
    (subclass.to_string(), non_sub.join("|"))
}

fn strip_trait_level(t: &str) -> &str {
    t.trim_end_matches(|c: char| c == '_' || c.is_ascii_digit())
}

fn gained_lost_traits<'a>(old_s: &'a str, new_s: &'a str) -> (Vec<&'a str>, Vec<&'a str>) {
    let old_set: FxHashSet<&str> = old_s.split('|').collect();
    let new_set: FxHashSet<&str> = new_s.split('|').collect();
    let gained: Vec<&str> = new_set.difference(&old_set).copied().collect();
    let lost: Vec<&str> = old_set
        .difference(&new_set)
        .copied()
        .filter(|&t| {
            let st = strip_trait_level(t);
            new_set.iter().all(|&nt| strip_trait_level(nt) != st)
        })
        .collect();
    (gained, lost)
}

fn proc_leaders(
    state: &mut CampaignState,
    save: &SaveData<'_>,
    ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    // Check known active leaders
    let active_ids: Vec<i64> = state
        .leaders
        .iter()
        .filter(|(_, l)| l.is_active)
        .map(|(&id, _)| id)
        .collect();

    for lid in active_ids {
        if let Some(lrec) = save.leaders.get(&lid) {
            let country_cid = lrec.country.filter(|c| state.countries.contains_key(c));
            update_leader_attrs(state, ctx, sink, lid, country_cid, lrec)?;
        } else {
            // Leader died / vanished
            let (l_db_id, c_db_id, c_cid) = {
                let l = state.leaders.get_mut(&lid).unwrap();
                l.is_active = false;
                (l.db_id, l.country_db_id, l.country_ingame_id)
            };
            sink.update_leader_inactive(l_db_id, ctx.today)?;
            let (c_real, known) = c_cid
                .and_then(|c| state.countries.get(&c))
                .map(|cs| (Some(cs.is_real(&state.game_meta)), attitude_reveals_economy(cs.last_attitude)))
                .unwrap_or((None, false));
            emit_event(
                state,
                sink,
                c_real,
                HistoricalEventRow {
                    id: 0,
                    event_type: "leader_died",
                    start_date_days: ctx.today,
                    end_date_days: None,
                    is_known: known,
                    country_id: c_db_id,
                    leader_id: Some(l_db_id),
                    war_id: None,
                    combat_id: None,
                    system_id: None,
                    planet_id: None,
                    faction_id: None,
                    description_id: None,
                    target_country_id: None,
                    fleet_id: None,
                    federation_id: None,
                    storyline_id: None,
                    stage_index: None,
                },
            )?;
        }
    }

    // Check new leaders owned by countries
    for &cid in &ctx.country_ids_sorted {
        let crec = ctx.country_rec_map[&cid];
        let c_db_id = state.countries[&cid].db_id;
        let c_is_player = state.countries[&cid].is_player;
        let c_is_real = state.countries[&cid].is_real(&state.game_meta);
        let c_att = state.countries[&cid].last_attitude;
        for &lid in &crec.owned_leaders {
            let Some(lrec) = save.leaders.get(&lid) else {
                continue;
            };
            if state.leaders.get(&lid).map(|l| l.is_active).unwrap_or(false) {
                continue;
            }
            if state.leaders.contains_key(&lid) {
                continue;
            }
            let d1 = lrec.date.and_then(date_to_days).unwrap_or(2_808_000);
            let d2 = lrec.start.and_then(date_to_days).unwrap_or(2_808_000);
            let d3 = lrec.date_added.and_then(date_to_days).unwrap_or(2_808_000);
            let date_hired = ctx.today.min(d1).min(d2).min(d3);
            let jitter = state.next_birth_jitter();
            let date_born = date_hired - (360.0 * lrec.age) as i64 + jitter;

            let (subclass, traits) = split_leader_traits(&lrec.traits);
            let ethic = lrec.ethic.unwrap_or("ethic_neutral");
            let lclass = lrec.class.unwrap_or("unknown class");
            let gender = lrec.gender.unwrap_or("other");
            let first_name = clausewitz_slice_to_py_json(lrec.full_names_raw, "Unknown Leader");
            let name_raw_hash = hash_bytes(lrec.full_names_raw.as_bytes());
            let planet_db = state.planets.get(&lrec.planet).map(|p| p.db_id);
            let creator_db = lrec
                .creator
                .and_then(|cc| state.countries.get(&cc))
                .map(|c| c.db_id);
            let species_db = state.species.get(&lrec.species).copied();
            let level = if lrec.level < 0 { 0 } else { lrec.level };

            state.ids.leader += 1;
            let db_id = state.ids.leader;
            sink.insert_leader(
                db_id,
                ctx.game_id,
                Some(c_db_id),
                lid,
                &first_name,
                creator_db,
                planet_db,
                ethic,
                lrec.job,
                species_db,
                lclass,
                gender,
                level,
                &subclass,
                &traits,
                date_hired,
                date_born,
            )?;
            state.leaders.insert(
                lid,
                LeaderState {
                    db_id,
                    country_db_id: Some(c_db_id),
                    country_ingame_id: Some(cid),
                    species_db_id: species_db,
                    fleet_db_id: None,
                    first_name,
                    name_raw_hash,
                    leader_class: lclass.to_string(),
                    gender: gender.to_string(),
                    ethic: ethic.to_string(),
                    subclass,
                    traits,
                    last_level: level,
                    is_active: true,
                },
            );

            emit_event(
                state,
                sink,
                Some(c_is_real),
                HistoricalEventRow {
                    id: 0,
                    event_type: "leader_recruited",
                    start_date_days: date_hired,
                    end_date_days: Some(ctx.today),
                    is_known: c_is_player || attitude_reveals_economy(c_att),
                    country_id: Some(c_db_id),
                    leader_id: Some(db_id),
                    war_id: None,
                    combat_id: None,
                    system_id: None,
                    planet_id: None,
                    faction_id: None,
                    description_id: None,
                    target_country_id: None,
                    fleet_id: None,
                    federation_id: None,
                    storyline_id: None,
                    stage_index: None,
                },
            )?;
        }
    }
    Ok(())
}

fn update_leader_attrs(
    state: &mut CampaignState,
    ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
    lid: i64,
    country_cid: Option<i64>,
    lrec: &LeaderRec<'_>,
) -> SqlResult<()> {
    let lclass = lrec.class.unwrap_or("unknown class");
    let gender = lrec.gender.unwrap_or("other");
    let raw_h = hash_bytes(lrec.full_names_raw.as_bytes());
    let level = lrec.level;
    let species_db = state.species.get(&lrec.species).copied();
    let (subclass, traits) = split_leader_traits(&lrec.traits);
    let ethic = lrec.ethic.unwrap_or("ethic_neutral");
    let new_c_db = country_cid.map(|c| state.countries[&c].db_id);

    let (name_changed, new_first_name) = {
        let l = &state.leaders[&lid];
        if l.name_raw_hash == raw_h {
            (false, None)
        } else {
            let fn_s = clausewitz_slice_to_py_json(lrec.full_names_raw, "Unknown Leader");
            let diff = l.first_name != fn_s;
            (diff, Some(fn_s))
        }
    };

    let changed = {
        let l = &state.leaders[&lid];
        name_changed
            || l.leader_class != lclass
            || l.subclass != subclass
            || l.gender != gender
            || l.species_db_id != species_db
            || l.traits != traits
            || l.country_db_id != new_c_db
            || l.ethic != ethic
    };
    if !changed {
        if new_first_name.is_some() {
            state.leaders.get_mut(&lid).unwrap().name_raw_hash = raw_h;
        }
        return Ok(());
    }
    let first_name = new_first_name.unwrap_or_else(|| state.leaders[&lid].first_name.clone());

    let (l_db_id, old_level, old_traits, old_c_db, old_c_cid, old_ethic) = {
        let l = &state.leaders[&lid];
        (
            l.db_id,
            l.last_level,
            l.traits.clone(),
            l.country_db_id,
            l.country_ingame_id,
            l.ethic.clone(),
        )
    };
    let (new_is_player, new_is_real, new_att) = country_cid
        .map(|c| {
            let cs = &state.countries[&c];
            (cs.is_player, Some(cs.is_real(&state.game_meta)), cs.last_attitude)
        })
        .unwrap_or((false, None, "unknown"));

    if old_level != level {
        let desc = get_or_add_desc(state, sink, &level.to_string())?;
        emit_event(
            state,
            sink,
            new_is_real,
            HistoricalEventRow {
                id: 0,
                event_type: "level_up",
                start_date_days: ctx.today,
                end_date_days: None,
                is_known: new_is_player,
                country_id: new_c_db,
                leader_id: Some(l_db_id),
                description_id: Some(desc),
                war_id: None,
                combat_id: None,
                system_id: None,
                planet_id: None,
                faction_id: None,
                target_country_id: None,
                fleet_id: None,
                federation_id: None,
                storyline_id: None,
                stage_index: None,
            },
        )?;
    }

    if old_traits != traits {
        let (gained, lost) = gained_lost_traits(&old_traits, &traits);
        for tr in lost {
            let desc = get_or_add_desc(state, sink, tr)?;
            emit_event(
                state,
                sink,
                new_is_real,
                HistoricalEventRow {
                    id: 0,
                    event_type: "lost_trait",
                    start_date_days: ctx.today,
                    end_date_days: None,
                    is_known: new_is_player,
                    country_id: new_c_db,
                    leader_id: Some(l_db_id),
                    description_id: Some(desc),
                    war_id: None,
                    combat_id: None,
                    system_id: None,
                    planet_id: None,
                    faction_id: None,
                    target_country_id: None,
                    fleet_id: None,
                    federation_id: None,
                    storyline_id: None,
                    stage_index: None,
                },
            )?;
        }
        for tr in gained {
            let desc = get_or_add_desc(state, sink, tr)?;
            emit_event(
                state,
                sink,
                new_is_real,
                HistoricalEventRow {
                    id: 0,
                    event_type: "gained_trait",
                    start_date_days: ctx.today,
                    end_date_days: None,
                    is_known: new_is_player,
                    country_id: new_c_db,
                    leader_id: Some(l_db_id),
                    description_id: Some(desc),
                    war_id: None,
                    combat_id: None,
                    system_id: None,
                    planet_id: None,
                    faction_id: None,
                    target_country_id: None,
                    fleet_id: None,
                    federation_id: None,
                    storyline_id: None,
                    stage_index: None,
                },
            )?;
        }
    }

    if old_c_db != new_c_db {
        if let Some(oc_db) = old_c_db {
            let (oc_real, oc_known) = old_c_cid
                .and_then(|c| state.countries.get(&c))
                .map(|cs| {
                    (
                        Some(cs.is_real(&state.game_meta)),
                        cs.is_player || attitude_reveals_economy(cs.last_attitude),
                    )
                })
                .unwrap_or((None, false));
            emit_event(
                state,
                sink,
                oc_real,
                HistoricalEventRow {
                    id: 0,
                    event_type: "leader_left_country",
                    start_date_days: ctx.today,
                    end_date_days: None,
                    is_known: oc_known,
                    country_id: Some(oc_db),
                    leader_id: Some(l_db_id),
                    war_id: None,
                    combat_id: None,
                    system_id: None,
                    planet_id: None,
                    faction_id: None,
                    description_id: None,
                    target_country_id: None,
                    fleet_id: None,
                    federation_id: None,
                    storyline_id: None,
                    stage_index: None,
                },
            )?;
        }
        if new_c_db.is_some() {
            emit_event(
                state,
                sink,
                new_is_real,
                HistoricalEventRow {
                    id: 0,
                    event_type: "leader_recruited",
                    start_date_days: ctx.today,
                    end_date_days: Some(ctx.today),
                    is_known: new_is_player || attitude_reveals_economy(new_att),
                    country_id: new_c_db,
                    leader_id: Some(l_db_id),
                    war_id: None,
                    combat_id: None,
                    system_id: None,
                    planet_id: None,
                    faction_id: None,
                    description_id: None,
                    target_country_id: None,
                    fleet_id: None,
                    federation_id: None,
                    storyline_id: None,
                    stage_index: None,
                },
            )?;
        }
    }

    if old_ethic != ethic {
        let desc = get_or_add_desc(state, sink, ethic)?;
        emit_event(
            state,
            sink,
            new_is_real,
            HistoricalEventRow {
                id: 0,
                event_type: "leader_changed_ethic",
                start_date_days: ctx.today,
                end_date_days: None,
                is_known: new_is_player,
                country_id: new_c_db,
                leader_id: Some(l_db_id),
                description_id: Some(desc),
                war_id: None,
                combat_id: None,
                system_id: None,
                planet_id: None,
                faction_id: None,
                target_country_id: None,
                fleet_id: None,
                federation_id: None,
                storyline_id: None,
                stage_index: None,
            },
        )?;
    }

    sink.update_leader_attrs(
        l_db_id,
        new_c_db,
        &first_name,
        ethic,
        species_db,
        lclass,
        gender,
        level,
        &subclass,
        &traits,
    )?;
    let l = state.leaders.get_mut(&lid).unwrap();
    l.last_level = level;
    l.first_name = first_name;
    l.name_raw_hash = raw_h;
    l.leader_class = lclass.to_string();
    l.subclass = subclass;
    l.gender = gender.to_string();
    l.species_db_id = species_db;
    l.traits = traits;
    l.ethic = ethic.to_string();
    l.country_db_id = new_c_db;
    l.country_ingame_id = country_cid;
    Ok(())
}

// ===========================================================================
// 15 & 16. SectorColonyEventProcessor & PlanetUpdateProcessor
// ===========================================================================
fn proc_sectors_colonies(
    state: &mut CampaignState,
    save: &SaveData<'_>,
    ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    if save.sectors.is_empty() {
        return Ok(());
    }
    for &cid in &ctx.country_ids_sorted {
        let crec = ctx.country_rec_map[&cid];
        if crec.owned_sectors.is_empty() {
            continue;
        }
        let mut unprocessed: FxHashSet<i64> = ctx
            .controlled_systems
            .get(&cid)
            .map(|v| v.iter().copied().collect())
            .unwrap_or_default();

        for &sec_id in &crec.owned_sectors {
            let Some(sec) = save.sectors.get(&sec_id) else {
                continue;
            };
            let sec_name = clausewitz_slice_to_py_json(sec.name_raw, "Unnamed");
            let sec_desc = get_or_add_desc(state, sink, &sec_name)?;
            let sec_cap_pid = sec
                .local_capital
                .and_then(|c| resolve_colony_to_planet_id(save, c));
            let sec_cap_db = sec_cap_pid.and_then(|p| state.planets.get(&p)).map(|p| p.db_id);
            let sec_gov_db = sec_cap_pid
                .and_then(|p| {
                    let pr = save.planets.get(&p);
                    let col = pr.and_then(|x| x.colony_id).and_then(|c| save.colonies.get(&c));
                    pr.and_then(|x| x.governor).or_else(|| col.and_then(|c| c.governor))
                })
                .and_then(|lid| state.leaders.get(&lid).filter(|l| l.is_active))
                .map(|l| l.db_id);

            for &sid in &sec.systems {
                process_sector_system(state, save, ctx, sink, cid, sid, sec_gov_db, sec_cap_db, Some(sec_desc))?;
                unprocessed.remove(&sid);
            }
        }
        for sid in unprocessed {
            process_sector_system(state, save, ctx, sink, cid, sid, None, None, None)?;
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn process_sector_system(
    state: &mut CampaignState,
    save: &SaveData<'_>,
    ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
    cid: i64,
    sid: i64,
    sector_gov_db: Option<i64>,
    sector_cap_db: Option<i64>,
    sector_desc: Option<i64>,
) -> SqlResult<()> {
    let Some(sys_st) = state.systems.get(&sid) else {
        return Ok(());
    };
    let sys_db = sys_st.db_id;
    let Some(srec) = ctx.system_map.get(&sid) else {
        return Ok(());
    };
    let c_db = state.countries[&cid].db_id;
    let c_met = state.countries[&cid].has_met_player();
    let c_real = state.countries[&cid].is_real(&state.game_meta);
    let c_att = state.countries[&cid].last_attitude;

    for &pid in &srec.planets {
        let Some(prec) = save.planets.get(&pid) else {
            continue;
        };
        if !state.planets.contains_key(&pid) {
            continue;
        }
        let col = prec.colony_id.and_then(|c| save.colonies.get(&c));
        let p_db = state.planets[&pid].db_id;
        let p_sys_db = state.planets[&pid].system_db_id;
        let pclass = prec.planet_class.unwrap_or("");
        let col_date = prec.colonize_date.or_else(|| col.and_then(|c| c.colonize_date));
        let is_under_col =
            prec.is_under_colonization || col.map(|c| c.is_under_colonization).unwrap_or(false);
        let is_colonizable = state.game_meta.is_colonizable_planet(pclass) || col_date.is_some();
        let is_destroyed = is_destroyed_planet(pclass);
        let is_terraformable = is_colonizable
            || prec
                .timed_modifiers
                .iter()
                .any(|(m, _)| *m == "terraforming_candidate")
            || prec
                .planet_modifiers
                .iter()
                .any(|m| *m == "terraforming_candidate");

        let planet_gov_db = prec
            .governor
            .or_else(|| col.and_then(|c| c.governor))
            .and_then(|lid| state.leaders.get(&lid).filter(|l| l.is_active))
            .map(|l| l.db_id);
        let governor = planet_gov_db.or(sector_gov_db);

        // Colonization event
        if is_colonizable && (is_under_col || col_date.is_some()) {
            let completed = !is_under_col && col_date.is_some();
            let end_days = col_date
                .filter(|&s| s != "none")
                .and_then(date_to_days)
                .unwrap_or(ctx.today);
            if state.planets[&pid].colonized_date.is_none() {
                if completed {
                    state.planets.get_mut(&pid).unwrap().colonized_date = Some(end_days);
                    sink.update_planet_colonized(p_db, end_days)?;
                }
                if let Some(&ev_id) = state.colonization_events.get(&p_db) {
                    sink.update_event_end(ev_id, end_days)?;
                } else if let Some(ev_id) = emit_event(
                    state,
                    sink,
                    Some(c_real),
                    HistoricalEventRow {
                        id: 0,
                        event_type: "colonization",
                        start_date_days: ctx.today.min(end_days),
                        end_date_days: Some(end_days),
                        is_known: c_met,
                        country_id: Some(c_db),
                        leader_id: governor,
                        planet_id: Some(p_db),
                        system_id: Some(sys_db),
                        war_id: None,
                        combat_id: None,
                        faction_id: None,
                        description_id: None,
                        target_country_id: None,
                        fleet_id: None,
                        federation_id: None,
                        storyline_id: None,
                        stage_index: None,
                    },
                )? {
                    state.colonization_events.insert(p_db, ev_id);
                }
            }
        }

        // Terraforming event
        if is_terraformable {
            if let Some(target_pc) = prec.terraform_target_class {
                let text = format!("{},{}", pclass, target_pc);
                let desc_id = get_or_add_desc(state, sink, &text)?;
                let key = (desc_id, Some(sys_db), p_db);
                if let Some(&(ev_id, prev_end)) = state.terraforming_events.get(&key) {
                    if prev_end >= ctx.today - 5 * 360 {
                        let new_end = ctx.today - 1;
                        sink.update_event_end(ev_id, new_end)?;
                        state.terraforming_events.insert(key, (ev_id, new_end));
                    } else if let Some(eid) = emit_event(
                        state,
                        sink,
                        Some(c_real),
                        HistoricalEventRow {
                            id: 0,
                            event_type: "terraforming",
                            start_date_days: ctx.today,
                            end_date_days: Some(ctx.today),
                            is_known: c_met,
                            country_id: Some(c_db),
                            system_id: p_sys_db,
                            planet_id: Some(p_db),
                            leader_id: governor,
                            description_id: Some(desc_id),
                            war_id: None,
                            combat_id: None,
                            faction_id: None,
                            target_country_id: None,
                            fleet_id: None,
                            federation_id: None,
                            storyline_id: None,
                            stage_index: None,
                        },
                    )? {
                        state.terraforming_events.insert(key, (eid, ctx.today));
                    }
                } else if let Some(eid) = emit_event(
                    state,
                    sink,
                    Some(c_real),
                    HistoricalEventRow {
                        id: 0,
                        event_type: "terraforming",
                        start_date_days: ctx.today,
                        end_date_days: Some(ctx.today),
                        is_known: c_met,
                        country_id: Some(c_db),
                        system_id: p_sys_db,
                        planet_id: Some(p_db),
                        leader_id: governor,
                        description_id: Some(desc_id),
                        war_id: None,
                        combat_id: None,
                        faction_id: None,
                        target_country_id: None,
                        fleet_id: None,
                        federation_id: None,
                        storyline_id: None,
                        stage_index: None,
                    },
                )? {
                    state.terraforming_events.insert(key, (eid, ctx.today));
                }
            }
        }

        // Planet destroyed
        if is_destroyed && state.planets[&pid].planet_class.as_deref() != Some(pclass) {
            emit_event(
                state,
                sink,
                Some(c_real),
                HistoricalEventRow {
                    id: 0,
                    event_type: "planet_destroyed",
                    start_date_days: ctx.today,
                    end_date_days: None,
                    is_known: c_met,
                    country_id: Some(c_db),
                    planet_id: Some(p_db),
                    system_id: Some(sys_db),
                    leader_id: None,
                    war_id: None,
                    combat_id: None,
                    faction_id: None,
                    description_id: None,
                    target_country_id: None,
                    fleet_id: None,
                    federation_id: None,
                    storyline_id: None,
                    stage_index: None,
                },
            )?;
        }

        // Governor event
        if let Some(pgov) = planet_gov_db {
            let etype = if sector_cap_db == Some(p_db) {
                "governed_sector"
            } else {
                "governed_planet"
            };
            let gkey = (etype, p_db, sector_desc);
            if let Some(&(ev_id, prev_ldr, prev_end, _)) = state.governing_events.get(&gkey) {
                if prev_ldr == pgov && prev_end > ctx.today - 5 * 360 {
                    let new_end = ctx.today - 1;
                    sink.update_event_end_and_planet(
                        ev_id,
                        new_end,
                        Some(p_db),
                        p_sys_db,
                    )?;
                    state
                        .governing_events
                        .insert(gkey, (ev_id, pgov, new_end, true));
                    continue;
                }
            }
            if let Some(eid) = emit_event(
                state,
                sink,
                Some(c_real),
                HistoricalEventRow {
                    id: 0,
                    event_type: etype,
                    start_date_days: ctx.today,
                    end_date_days: Some(ctx.today),
                    is_known: attitude_reveals_economy(c_att),
                    country_id: Some(c_db),
                    leader_id: Some(pgov),
                    description_id: sector_desc,
                    planet_id: Some(p_db),
                    system_id: p_sys_db,
                    war_id: None,
                    combat_id: None,
                    faction_id: None,
                    target_country_id: None,
                    fleet_id: None,
                    federation_id: None,
                    storyline_id: None,
                    stage_index: None,
                },
            )? {
                state
                    .governing_events
                    .insert(gkey, (eid, pgov, ctx.today, true));
            }
        }
    }
    Ok(())
}

fn proc_planet_updates(
    state: &mut CampaignState,
    save: &SaveData<'_>,
    ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    let pids: Vec<i64> = state.planets.keys().copied().collect();
    for pid in pids {
        let ps = state.planets.get_mut(&pid).unwrap();
        let mut chg = false;
        if pid < 0 {
            if let Some(col) = save.colonies.get(&(-1 - pid)) {
                let fleet_name = col
                    .carrier_ref
                    .and_then(|sh_id| save.ships.get(&sh_id))
                    .and_then(|sh| sh.fleet)
                    .and_then(|fid| ctx.fleet_map.get(&fid))
                    .map(|f| f.name_raw)
                    .unwrap_or("");
                if !fleet_name.is_empty() {
                    let raw_h = hash_bytes(fleet_name.as_bytes());
                    if ps.name_raw_hash != raw_h {
                        ps.name_raw_hash = raw_h;
                        let nn = clausewitz_slice_to_py_json(fleet_name, "");
                        if ps.name_json != nn {
                            ps.name_json = nn;
                            chg = true;
                        }
                    }
                }
            }
            if chg {
                sink.update_planet_name_class(ps.db_id, &ps.name_json, ps.planet_class.as_deref())?;
            }
            continue;
        }
        if let Some(prec) = save.planets.get(&pid) {
            if !prec.name_raw.is_empty() {
                let raw_h = hash_bytes(prec.name_raw.as_bytes());
                if ps.name_raw_hash != raw_h {
                    ps.name_raw_hash = raw_h;
                    let nn = clausewitz_slice_to_py_json(prec.name_raw, "");
                    if ps.name_json != nn {
                        ps.name_json = nn;
                        chg = true;
                    }
                }
            }
            if ps.planet_class.as_deref() != prec.planet_class {
                ps.planet_class = prec.planet_class.map(str::to_string);
                chg = true;
            }
        } else if !save.none_planets.contains(&pid) && ps.planet_class.is_some() {
            ps.planet_class = None;
            chg = true;
        }
        if chg {
            sink.update_planet_name_class(ps.db_id, &ps.name_json, ps.planet_class.as_deref())?;
        }
    }
    Ok(())
}

// ===========================================================================
// 17. RulerEventProcessor
// ===========================================================================
fn proc_ruler(
    state: &mut CampaignState,
    save: &SaveData<'_>,
    ctx: &mut SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    for &cid in &ctx.country_ids_sorted {
        let crec = ctx.country_rec_map[&cid];
        let c_db = state.countries[&cid].db_id;
        let c_met = state.countries[&cid].has_met_player();
        let c_real = state.countries[&cid].is_real(&state.game_meta);
        let c_att = state.countries[&cid].last_attitude;

        let ruler_db = crec
            .ruler
            .and_then(|lid| state.leaders.get(&lid))
            .map(|l| l.db_id);

        // Capital update (independent of whether a ruler is currently assigned)
        let cap_db = crec
            .capital
            .and_then(|c| resolve_colony_to_planet_id(save, c))
            .and_then(|pid| state.planets.get(&pid))
            .map(|p| (p.db_id, p.system_db_id));
        let prev_cap = state.countries[&cid].capital_planet_db_id;
        let new_cap_id = cap_db.map(|x| x.0);
        if new_cap_id != prev_cap {
            state.countries.get_mut(&cid).unwrap().capital_planet_db_id = new_cap_id;
            sink.update_country_capital(c_db, new_cap_id)?;
            if let (Some((nc_id, nc_sys)), Some(_)) = (cap_db, prev_cap) {
                emit_event(
                    state,
                    sink,
                    Some(c_real),
                    HistoricalEventRow {
                        id: 0,
                        event_type: "capital_relocation",
                        start_date_days: ctx.today,
                        end_date_days: None,
                        is_known: c_met,
                        country_id: Some(c_db),
                        leader_id: ruler_db,
                        planet_id: Some(nc_id),
                        system_id: nc_sys,
                        war_id: None,
                        combat_id: None,
                        faction_id: None,
                        description_id: None,
                        target_country_id: None,
                        fleet_id: None,
                        federation_id: None,
                        storyline_id: None,
                        stage_index: None,
                    },
                )?;
            }
        }

        if let Some(rdb) = ruler_db {
            ctx.rulers.insert(cid, rdb);

            // Ruler change
            let prev_ruler = state.countries[&cid].ruler_db_id;
            if Some(rdb) != prev_ruler {
                state.countries.get_mut(&cid).unwrap().ruler_db_id = Some(rdb);
                sink.update_country_ruler(c_db, Some(rdb))?;
                if let Some(pr) = prev_ruler {
                    if let Some(&prev_ev) = state.ruler_events.get(&(c_db, pr)) {
                        sink.update_event_end_and_known(prev_ev, ctx.today - 1, c_met)?;
                    }
                }
                if let Some(ev_id) = emit_event(
                    state,
                    sink,
                    Some(c_real),
                    HistoricalEventRow {
                        id: 0,
                        event_type: "ruled_empire",
                        start_date_days: ctx.today,
                        end_date_days: None,
                        is_known: c_met,
                        country_id: Some(c_db),
                        leader_id: Some(rdb),
                        planet_id: None, // matches Python `_history_add_or_update_capital` returning None!
                        system_id: None,
                        war_id: None,
                        combat_id: None,
                        faction_id: None,
                        description_id: None,
                        target_country_id: None,
                        fleet_id: None,
                        federation_id: None,
                        storyline_id: None,
                        stage_index: None,
                    },
                )? {
                    state.ruler_events.insert((c_db, rdb), ev_id);
                }
            }
        }

        // Traditions
        for &tr in &crec.traditions {
            let already = state
                .country_traditions
                .get(&c_db)
                .map(|s| s.contains(tr))
                .unwrap_or(false);
            if !already {
                let desc = get_or_add_desc(state, sink, tr)?;
                state.ids.tradition += 1;
                sink.insert_tradition(state.ids.tradition, c_db, desc)?;
                state
                    .country_traditions
                    .entry(c_db)
                    .or_default()
                    .insert(tr.to_string());
                emit_event(
                    state,
                    sink,
                    Some(c_real),
                    HistoricalEventRow {
                        id: 0,
                        event_type: "tradition",
                        start_date_days: ctx.today,
                        end_date_days: None,
                        is_known: attitude_reveals_economy(c_att),
                        country_id: Some(c_db),
                        leader_id: ruler_db,
                        description_id: Some(desc),
                        war_id: None,
                        combat_id: None,
                        system_id: None,
                        planet_id: None,
                        faction_id: None,
                        target_country_id: None,
                        fleet_id: None,
                        federation_id: None,
                        storyline_id: None,
                        stage_index: None,
                    },
                )?;
            }
        }

        // Ascension perks
        for &ap in &crec.ascension_perks {
            let already = state
                .country_ascension_perks
                .get(&c_db)
                .map(|s| s.contains(ap))
                .unwrap_or(false);
            if !already {
                let desc = get_or_add_desc(state, sink, ap)?;
                state.ids.ascension_perk += 1;
                sink.insert_ascension_perk(state.ids.ascension_perk, c_db, desc)?;
                state
                    .country_ascension_perks
                    .entry(c_db)
                    .or_default()
                    .insert(ap.to_string());
                emit_event(
                    state,
                    sink,
                    Some(c_real),
                    HistoricalEventRow {
                        id: 0,
                        event_type: "ascension_perk",
                        start_date_days: ctx.today,
                        end_date_days: None,
                        is_known: c_met,
                        country_id: Some(c_db),
                        leader_id: ruler_db,
                        description_id: Some(desc),
                        war_id: None,
                        combat_id: None,
                        system_id: None,
                        planet_id: None,
                        faction_id: None,
                        target_country_id: None,
                        fleet_id: None,
                        federation_id: None,
                        storyline_id: None,
                        stage_index: None,
                    },
                )?;
            }
        }

        // Edicts
        for ed in &crec.edicts {
            let expiry = match ed.date {
                None | Some("1.01.01") => None,
                Some(_) if ed.perpetual => None,
                Some(d) => date_to_days(d),
            };
            let desc = get_or_add_desc(state, sink, ed.edict)?;
            let key = (c_db, desc, expiry);
            if !state.seen_edicts.contains(&key) {
                state.seen_edicts.insert(key);
                emit_event(
                    state,
                    sink,
                    Some(c_real),
                    HistoricalEventRow {
                        id: 0,
                        event_type: "edict",
                        start_date_days: ctx.today,
                        end_date_days: expiry,
                        is_known: attitude_reveals_economy(c_att),
                        country_id: Some(c_db),
                        leader_id: ruler_db,
                        description_id: Some(desc),
                        war_id: None,
                        combat_id: None,
                        system_id: None,
                        planet_id: None,
                        faction_id: None,
                        target_country_id: None,
                        fleet_id: None,
                        federation_id: None,
                        storyline_id: None,
                        stage_index: None,
                    },
                )?;
            }
        }
    }
    Ok(())
}

// ===========================================================================
// 18. CouncilProcessor
// ===========================================================================
fn proc_council(
    state: &mut CampaignState,
    save: &SaveData<'_>,
    ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    if !save.council_positions.is_empty() {
        let mut active: FxHashSet<(i64, i64, i64)> = FxHashSet::default();
        let mut cps: Vec<&CouncilPosRec<'_>> = save.council_positions.iter().collect();
        cps.sort_unstable_by_key(|c| c.id);

        for cp in cps {
            let (Some(cid), Some(lid)) = (cp.country, cp.leader) else {
                continue;
            };
            let (Some(cs), Some(ls)) = (state.countries.get(&cid), state.leaders.get(&lid)) else {
                continue;
            };
            let c_db = cs.db_id;
            let c_met = cs.has_met_player();
            let c_real = cs.is_real(&state.game_meta);
            let l_db = ls.db_id;
            let desc = get_or_add_desc(state, sink, cp.ptype)?;
            active.insert((c_db, l_db, desc));

            let mut add_new = true;
            if let Some(&(prev_ev, prev_ldr)) = state.open_councilor_events.get(&(c_db, desc)) {
                if prev_ldr != l_db {
                    sink.update_event_end_and_known(prev_ev, ctx.today - 1, c_met)?;
                } else {
                    sink.update_event_known(prev_ev, c_met)?;
                    add_new = false;
                }
            }
            if add_new {
                if let Some(eid) = emit_event(
                    state,
                    sink,
                    Some(c_real),
                    HistoricalEventRow {
                        id: 0,
                        event_type: "councilor",
                        start_date_days: ctx.today,
                        end_date_days: None,
                        is_known: c_met,
                        country_id: Some(c_db),
                        leader_id: Some(l_db),
                        description_id: Some(desc),
                        war_id: None,
                        combat_id: None,
                        system_id: None,
                        planet_id: None,
                        faction_id: None,
                        target_country_id: None,
                        fleet_id: None,
                        federation_id: None,
                        storyline_id: None,
                        stage_index: None,
                    },
                )? {
                    state.open_councilor_events.insert((c_db, desc), (eid, l_db));
                }
            }
        }

        // Close open councilor events no longer active
        let to_close: Vec<((i64, i64), i64)> = state
            .open_councilor_events
            .iter()
            .filter(|&(&(c_db, desc), &(_, l_db))| !active.contains(&(c_db, l_db, desc)))
            .map(|(&k, &(eid, _))| (k, eid))
            .collect();
        for (k, eid) in to_close {
            sink.update_event_end(eid, ctx.today - 1)?;
            state.open_councilor_events.remove(&k);
        }
    }

    // Council agendas
    for &cid in &ctx.country_ids_sorted {
        let crec = ctx.country_rec_map[&cid];
        let c_db = state.countries[&cid].db_id;
        let c_met = state.countries[&cid].has_met_player();
        let c_real = state.countries[&cid].is_real(&state.game_meta);
        let ruler_db = ctx.rulers.get(&cid).copied();
        let in_prog = crec.council_agenda;

        if let Some(unres) = state.unresolved_agendas.get(&c_db).cloned() {
            // Python `for a in gov_dict.get("council_agenda_cooldowns", [])` only yields dict items
            // when `council_agenda_cooldowns` is a list (repeated >= 2 times), not a single dict.
            let cd_match = if crec.council_agenda_cooldowns.len() >= 2 {
                crec.council_agenda_cooldowns
                    .iter()
                    .find(|&&(k, _)| k == unres.name_text)
                    .copied()
            } else {
                None
            };
            if let Some((_, cd_start)) = cd_match {
                let cd_days = date_to_days(cd_start);
                sink.resolve_council_agenda(unres.db_id, Some(ctx.today), cd_days)?;
                if let Some(pe) = unres.prep_event_id {
                    sink.update_event_end(pe, ctx.today)?;
                }
                let desc = get_or_add_desc(state, sink, &unres.name_text)?;
                emit_event(
                    state,
                    sink,
                    Some(c_real),
                    HistoricalEventRow {
                        id: 0,
                        event_type: "agenda_launch",
                        start_date_days: ctx.today,
                        end_date_days: None,
                        is_known: c_met,
                        country_id: Some(c_db),
                        leader_id: ruler_db,
                        description_id: Some(desc),
                        war_id: None,
                        combat_id: None,
                        system_id: None,
                        planet_id: None,
                        faction_id: None,
                        target_country_id: None,
                        fleet_id: None,
                        federation_id: None,
                        storyline_id: None,
                        stage_index: None,
                    },
                )?;
                state.unresolved_agendas.remove(&c_db);
            } else if Some(unres.name_text.as_str()) != in_prog {
                sink.resolve_council_agenda(unres.db_id, None, None)?;
                if let Some(pe) = unres.prep_event_id {
                    sink.update_event_end(pe, ctx.today)?;
                }
                state.unresolved_agendas.remove(&c_db);
                if let Some(ag) = in_prog {
                    start_agenda(state, ctx, sink, c_db, c_met, c_real, ruler_db, ag)?;
                }
            }
        } else if let Some(ag) = in_prog {
            start_agenda(state, ctx, sink, c_db, c_met, c_real, ruler_db, ag)?;
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn start_agenda(
    state: &mut CampaignState,
    ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
    c_db: i64,
    c_met: bool,
    c_real: bool,
    ruler_db: Option<i64>,
    ag: &str,
) -> SqlResult<()> {
    let desc = get_or_add_desc(state, sink, ag)?;
    state.ids.council_agenda += 1;
    let ag_id = state.ids.council_agenda;
    sink.insert_council_agenda(ag_id, c_db, ctx.today, desc)?;
    let prep_ev = emit_event(
        state,
        sink,
        Some(c_real),
        HistoricalEventRow {
            id: 0,
            event_type: "agenda_preparation",
            start_date_days: ctx.today,
            end_date_days: None,
            is_known: c_met,
            country_id: Some(c_db),
            leader_id: ruler_db,
            description_id: Some(desc),
            war_id: None,
            combat_id: None,
            system_id: None,
            planet_id: None,
            faction_id: None,
            target_country_id: None,
            fleet_id: None,
            federation_id: None,
            storyline_id: None,
            stage_index: None,
        },
    )?;
    state.unresolved_agendas.insert(
        c_db,
        UnresolvedAgendaState {
            db_id: ag_id,
            name_text: ag.to_string(),
            prep_event_id: prep_ev,
        },
    );
    Ok(())
}

// ===========================================================================
// 19. GovernmentProcessor
// ===========================================================================
fn proc_government(
    state: &mut CampaignState,
    _save: &SaveData<'_>,
    ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    for &cid in &ctx.country_ids_sorted {
        let crec = ctx.country_rec_map[&cid];
        let c_db = state.countries[&cid].db_id;
        let c_met = state.countries[&cid].has_met_player();
        let c_real = state.countries[&cid].is_real(&state.game_meta);
        let c_type = state.countries[&cid].country_type.clone();
        let ruler_db = ctx.rulers.get(&cid).copied();

        // Pre-FTL age change
        let mut age_changed = false;
        if c_type.as_deref() == Some("primitive") {
            if let Some(age) = crec.pre_ftl_age {
                let prev_age = state.countries[&cid].pre_ftl_age.clone();
                if prev_age.as_deref() != Some(age) {
                    state.countries.get_mut(&cid).unwrap().pre_ftl_age = Some(age.to_string());
                    sink.update_country_pre_ftl(c_db, age)?;
                    if let Some(pa) = prev_age {
                        let desc = get_or_add_desc(state, sink, &format!("{}|{}", pa, age))?;
                        emit_event(
                            state,
                            sink,
                            Some(c_real),
                            HistoricalEventRow {
                                id: 0,
                                event_type: "pre_ftl_age_change",
                                start_date_days: ctx.today,
                                end_date_days: Some(ctx.today),
                                is_known: c_met,
                                country_id: Some(c_db),
                                description_id: Some(desc),
                                leader_id: None,
                                war_id: None,
                                combat_id: None,
                                system_id: None,
                                planet_id: None,
                                faction_id: None,
                                target_country_id: None,
                                fleet_id: None,
                                federation_id: None,
                                storyline_id: None,
                                stage_index: None,
                            },
                        )?;
                        age_changed = true;
                    }
                }
            }
        }

        let gov_name = if crec.name_raw.is_empty() {
            "Unnamed Country".to_string()
        } else {
            state.countries[&cid].country_name.clone()
        };
        let mut ethics: Vec<String> = crec.ethos.iter().map(|s| s.to_string()).collect();
        ethics.sort_unstable();
        ethics.dedup();
        ethics.truncate(5);
        let mut civics: Vec<String> = crec.civics.iter().map(|s| s.to_string()).collect();
        civics.sort_unstable();
        civics.dedup();
        civics.truncate(8);
        let authority = crec.authority.unwrap_or("other");
        let gov_type = crec.gov_type.unwrap_or("other");
        let personality = crec.personality.unwrap_or("unknown_personality");

        let mut gov_reformed = false;
        let mut renamed = false;
        let mut prev_name = String::new();

        if let Some(prev) = state.latest_governments.get(&c_db) {
            sink.update_government_end(prev.db_id, ctx.today - 1)?;
            gov_reformed = prev.ethics != ethics
                || prev.civics != civics
                || prev.authority != authority
                || prev.gov_type != gov_type;
            renamed = prev.gov_name != gov_name;
            if !gov_reformed && !renamed {
                continue;
            }
            prev_name = prev.gov_name.clone();
        }

        state.ids.government += 1;
        let gov_id = state.ids.government;
        sink.insert_government(
            gov_id,
            c_db,
            ctx.today - 1,
            ctx.today + 1,
            &gov_name,
            gov_type,
            personality,
            authority,
            &ethics,
            &civics,
        )?;
        state.latest_governments.insert(
            c_db,
            GovState {
                db_id: gov_id,
                start_date_days: ctx.today - 1,
                gov_name: gov_name.clone(),
                gov_type: gov_type.to_string(),
                authority: authority.to_string(),
                ethics,
                civics,
            },
        );

        if gov_reformed && !age_changed {
            emit_event(
                state,
                sink,
                Some(c_real),
                HistoricalEventRow {
                    id: 0,
                    event_type: "government_reform",
                    start_date_days: ctx.today,
                    end_date_days: Some(ctx.today),
                    is_known: c_met,
                    country_id: Some(c_db),
                    leader_id: ruler_db,
                    war_id: None,
                    combat_id: None,
                    system_id: None,
                    planet_id: None,
                    faction_id: None,
                    description_id: None,
                    target_country_id: None,
                    fleet_id: None,
                    federation_id: None,
                    storyline_id: None,
                    stage_index: None,
                },
            )?;
        }
        if renamed && !age_changed {
            let desc = get_or_add_desc(state, sink, &format!("{}\n{}", prev_name, gov_name))?;
            emit_event(
                state,
                sink,
                Some(c_real),
                HistoricalEventRow {
                    id: 0,
                    event_type: "empire_renamed",
                    start_date_days: ctx.today,
                    end_date_days: Some(ctx.today),
                    is_known: c_met,
                    country_id: Some(c_db),
                    leader_id: ruler_db,
                    description_id: Some(desc),
                    war_id: None,
                    combat_id: None,
                    system_id: None,
                    planet_id: None,
                    faction_id: None,
                    target_country_id: None,
                    fleet_id: None,
                    federation_id: None,
                    storyline_id: None,
                    stage_index: None,
                },
            )?;
        }
    }
    Ok(())
}

// ===========================================================================
// 20. PolicyProcessor
// ===========================================================================
fn proc_policy(
    state: &mut CampaignState,
    _save: &SaveData<'_>,
    ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    for &cid in &ctx.country_ids_sorted {
        let cs = &state.countries[&cid];
        if !cs.is_real(&state.game_meta) {
            continue;
        }
        let c_db = cs.db_id;
        let c_met = cs.has_met_player();
        let ruler_db = ctx.rulers.get(&cid).copied();
        let crec = ctx.country_rec_map[&cid];

        for pol in &crec.active_policies {
            let pdate = pol.date.and_then(date_to_days).unwrap_or(ctx.today);
            let pkey = (c_db, pol.policy.to_string());
            let (add_new, etype, edesc) = if let Some(prev) = state.active_policies.get(&pkey) {
                if prev.selected_text != pol.selected {
                    let prev_id = prev.db_id;
                    let prev_sel = prev.selected_text.clone();
                    sink.deactivate_policy(prev_id)?;
                    (
                        true,
                        Some("changed_policy"),
                        Some(format!("{}|{}|{}", pol.policy, prev_sel, pol.selected)),
                    )
                } else {
                    (false, None, None)
                }
            } else {
                (
                    true,
                    Some("new_policy"),
                    Some(format!("{}|{}", pol.policy, pol.selected)),
                )
            };

            if add_new {
                let pname_id = get_or_add_desc(state, sink, pol.policy)?;
                let sel_id = get_or_add_desc(state, sink, pol.selected)?;
                state.ids.policy += 1;
                let pid = state.ids.policy;
                sink.insert_policy(pid, c_db, pdate, pname_id, sel_id)?;
                state.active_policies.insert(
                    pkey,
                    ActivePolicyState {
                        db_id: pid,
                        selected_text: pol.selected.to_string(),
                    },
                );
            }
            if let (Some(et), Some(ed)) = (etype, edesc) {
                let desc = get_or_add_desc(state, sink, &ed)?;
                emit_event(
                    state,
                    sink,
                    Some(true),
                    HistoricalEventRow {
                        id: 0,
                        event_type: et,
                        start_date_days: pdate,
                        end_date_days: None,
                        is_known: c_met,
                        country_id: Some(c_db),
                        leader_id: ruler_db,
                        description_id: Some(desc),
                        war_id: None,
                        combat_id: None,
                        system_id: None,
                        planet_id: None,
                        faction_id: None,
                        target_country_id: None,
                        fleet_id: None,
                        federation_id: None,
                        storyline_id: None,
                        stage_index: None,
                    },
                )?;
            }
        }
    }
    Ok(())
}

// ===========================================================================
// 21. FactionProcessor
// ===========================================================================
const PSEUDO_FACTIONS: [(&str, i64, &str); 4] = [
    ("No faction", -1, "no ethics"),
    ("No faction (enslaved)", -2, "no ethics (enslaved)"),
    ("No faction (purge)", -3, "no ethics (purge)"),
    ("No faction (non-sentient robot)", -4, "no ethics (robot)"),
];

fn proc_faction(
    state: &mut CampaignState,
    save: &SaveData<'_>,
    ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    let mut facs: Vec<&PopFactionRec<'_>> = save.pop_factions.iter().collect();
    facs.sort_unstable_by_key(|f| f.id);

    for f in facs {
        let Some(cid) = f.country else { continue };
        let Some(cs) = state.countries.get(&cid) else {
            continue;
        };
        let c_db = cs.db_id;
        let c_met = cs.has_met_player();
        let c_real = cs.is_real(&state.game_meta);

        let f_db = if let Some(&existing) = state.factions.get(&(f.id, c_db)) {
            existing
        } else {
            let fname = clausewitz_slice_to_py_json(f.name_raw, "Unnamed faction");
            let tdesc = get_or_add_desc(state, sink, f.ftype.unwrap_or(""))?;
            state.ids.political_faction += 1;
            let fid = state.ids.political_faction;
            sink.insert_faction(fid, c_db, &fname, f.id, tdesc)?;
            state.factions.insert((f.id, c_db), fid);
            if f.id >= 0 {
                state.real_factions.insert(f.id, fid);
            }
            emit_event(
                state,
                sink,
                Some(c_real),
                HistoricalEventRow {
                    id: 0,
                    event_type: "new_faction",
                    start_date_days: ctx.today,
                    end_date_days: Some(ctx.today),
                    is_known: c_met,
                    country_id: Some(c_db),
                    faction_id: Some(fid),
                    leader_id: None,
                    war_id: None,
                    combat_id: None,
                    system_id: None,
                    planet_id: None,
                    description_id: None,
                    target_country_id: None,
                    fleet_id: None,
                    federation_id: None,
                    storyline_id: None,
                    stage_index: None,
                },
            )?;
            fid
        };

        if let Some(lid) = f.leader {
            if let Some(ls) = state.leaders.get(&lid) {
                let l_db = ls.db_id;
                let key = (c_db, l_db, f_db);
                if let Some(&ev_id) = state.faction_leader_events.get(&key) {
                    sink.update_event_end_and_known(ev_id, ctx.today - 1, c_met)?;
                } else if let Some(eid) = emit_event(
                    state,
                    sink,
                    Some(c_real),
                    HistoricalEventRow {
                        id: 0,
                        event_type: "faction_leader",
                        start_date_days: ctx.today,
                        end_date_days: Some(ctx.today),
                        is_known: c_met,
                        country_id: Some(c_db),
                        leader_id: Some(l_db),
                        faction_id: Some(f_db),
                        war_id: None,
                        combat_id: None,
                        system_id: None,
                        planet_id: None,
                        description_id: None,
                        target_country_id: None,
                        fleet_id: None,
                        federation_id: None,
                        storyline_id: None,
                        stage_index: None,
                    },
                )? {
                    state.faction_leader_events.insert(key, eid);
                }
            }
        }
    }

    // Ensure 4 pseudo-factions per country
    for &cid in &ctx.country_ids_sorted {
        let c_db = state.countries[&cid].db_id;
        for &(fname, fid_in, ftype) in &PSEUDO_FACTIONS {
            if !state.factions.contains_key(&(fid_in, c_db)) {
                let tdesc = get_or_add_desc(state, sink, ftype)?;
                state.ids.political_faction += 1;
                let fid = state.ids.political_faction;
                sink.insert_faction(fid, c_db, fname, fid_in, tdesc)?;
                state.factions.insert((fid_in, c_db), fid);
            }
        }
    }
    Ok(())
}

// ===========================================================================
// 22. DiplomacyUpdatesProcessor
// ===========================================================================
const DIPLO_EVENT_SPEC: [(&str, Option<&str>, u16); 10] = [
    ("sent_rivalry", Some("received_rivalry"), DIPLO_RIVALRY),
    ("closed_borders", Some("received_closed_borders"), DIPLO_CLOSED_BORDERS),
    ("defensive_pact", None, DIPLO_DEFENSIVE_PACT),
    ("formed_federation", None, DIPLO_FEDERATION),
    ("non_aggression_pact", None, DIPLO_NON_AGGRESSION),
    ("first_contact", None, DIPLO_COMMUNICATIONS),
    ("commercial_pact", None, DIPLO_COMMERCIAL),
    ("research_agreement", None, DIPLO_RESEARCH),
    ("migration_treaty", None, DIPLO_MIGRATION),
    ("embassy", None, DIPLO_EMBASSY),
];

fn proc_diplomacy_updates(
    state: &mut CampaignState,
    ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    // Collect existing pairs for real countries in this save
    let pairs: Vec<(i64, i64, i64, u16)> = state
        .diplo_relations
        .iter()
        .filter_map(|(&(c1, c2), &(row_id, prev_flags))| {
            let cs1 = state.countries.get(&c1)?;
            let cs2 = state.countries.get(&c2)?;
            if !cs1.is_real(&state.game_meta)
                || !cs2.is_real(&state.game_meta)
                || !ctx.country_rec_map.contains_key(&c1)
                || !ctx.country_rec_map.contains_key(&c2)
            {
                return None;
            }
            Some((c1, c2, row_id, prev_flags))
        })
        .collect();

    for (c1, c2, row_id, prev_flags) in pairs {
        let now_flags = ctx
            .diplo
            .get(&c1)
            .and_then(|m| m.get(&c2).copied())
            .unwrap_or(0);
        // Only compare the 10 tracked diplo bits (neighbor doesn't emit events, but keep bit in DB!)
        let tracked_mask = DIPLO_RIVALRY
            | DIPLO_CLOSED_BORDERS
            | DIPLO_DEFENSIVE_PACT
            | DIPLO_FEDERATION
            | DIPLO_NON_AGGRESSION
            | DIPLO_COMMUNICATIONS
            | DIPLO_COMMERCIAL
            | DIPLO_RESEARCH
            | DIPLO_MIGRATION
            | DIPLO_EMBASSY;
        let diff = (prev_flags ^ now_flags) & tracked_mask;
        if diff == 0 {
            continue;
        }
        let new_stored_flags = (prev_flags & !tracked_mask) | (now_flags & tracked_mask);
        let c1_db = state.countries[&c1].db_id;
        let c2_db = state.countries[&c2].db_id;
        let is_known =
            state.countries[&c1].has_met_player() && state.countries[&c2].has_met_player();

        sink.upsert_diplomatic_relation(row_id, false, c1_db, c2_db, new_stored_flags)?;
        state
            .diplo_relations
            .insert((c1, c2), (row_id, new_stored_flags));

        let r1 = ctx.rulers.get(&c1).copied();
        let r2 = ctx.rulers.get(&c2).copied();

        for &(et, rev_et, bit) in &DIPLO_EVENT_SPEC {
            if (diff & bit) == 0 {
                continue;
            }
            let is_now_active = (now_flags & bit) != 0;
            let covered_by_fc = et == "first_contact"
                && (state.fc_pairs.contains(&(c1_db, c2_db))
                    || state.fc_pairs.contains(&(c2_db, c1_db)));

            if is_now_active {
                if covered_by_fc || et == "formed_federation" {
                    continue;
                }
                if let Some(eid) = emit_event(
                    state,
                    sink,
                    Some(true),
                    HistoricalEventRow {
                        id: 0,
                        event_type: et,
                        start_date_days: ctx.today,
                        end_date_days: None,
                        is_known,
                        country_id: Some(c1_db),
                        target_country_id: Some(c2_db),
                        leader_id: r1,
                        war_id: None,
                        combat_id: None,
                        system_id: None,
                        planet_id: None,
                        faction_id: None,
                        description_id: None,
                        fleet_id: None,
                        federation_id: None,
                        storyline_id: None,
                        stage_index: None,
                    },
                )? {
                    state.diplo_events.insert((et, c1_db, c2_db), eid);
                }
                if let Some(ret) = rev_et {
                    if let Some(eid) = emit_event(
                        state,
                        sink,
                        Some(true),
                        HistoricalEventRow {
                            id: 0,
                            event_type: ret,
                            start_date_days: ctx.today,
                            end_date_days: None,
                            is_known,
                            country_id: Some(c2_db),
                            target_country_id: Some(c1_db),
                            leader_id: r2,
                            war_id: None,
                            combat_id: None,
                            system_id: None,
                            planet_id: None,
                            faction_id: None,
                            description_id: None,
                            fleet_id: None,
                            federation_id: None,
                            storyline_id: None,
                            stage_index: None,
                        },
                    )? {
                        state.diplo_events.insert((ret, c2_db, c1_db), eid);
                    }
                }
            } else {
                if let Some(&eid) = state.diplo_events.get(&(et, c1_db, c2_db)) {
                    sink.update_event_end_and_known(eid, ctx.today - 1, is_known)?;
                }
                if let Some(ret) = rev_et {
                    if let Some(&eid) = state.diplo_events.get(&(ret, c2_db, c1_db)) {
                        sink.update_event_end_and_known(eid, ctx.today - 1, is_known)?;
                    }
                }
            }
        }
    }
    Ok(())
}
