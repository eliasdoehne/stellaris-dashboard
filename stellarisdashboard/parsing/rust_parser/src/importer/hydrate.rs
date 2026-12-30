//! Hydrates `CampaignState` from an existing SQLite database (created either by
//! Python SQLAlchemy ORM or by this native Rust importer) so incremental live saves and
//! resumed bulk imports produce identical results with zero per-save SELECT queries.

use std::collections::BTreeMap;

use rusqlite::{Connection, Result as SqlResult};
use rustc_hash::FxHashMap;

use crate::importer::extract_full::*;
use crate::importer::proc_system_objects;
use crate::importer::state::*;

fn max_id(conn: &Connection, table: &str, col: &str) -> SqlResult<i64> {
    let sql = format!("SELECT COALESCE(MAX({}), 0) FROM {}", col, table);
    conn.query_row(&sql, [], |r| r.get(0))
}

fn static_storyline_state(s: &str) -> &'static str {
    match s {
        "active" => "active",
        "paused" => "paused",
        "completed" => "completed",
        "abandoned" => "abandoned",
        "ended" => "ended",
        _ => "active",
    }
}

fn static_war_outcome(s: &str) -> &'static str {
    match s {
        "in_progress" => "in_progress",
        "truce" => "truce",
        "attacker_victory" => "attacker_victory",
        "defender_victory" => "defender_victory",
        "status_quo" => "status_quo",
        "resolution_unknown" => "resolution_unknown",
        _ => "resolution_unknown",
    }
}

fn static_combat_type(s: &str) -> &'static str {
    match s {
        "ships" => "ships",
        "armies" => "armies",
        _ => "ships",
    }
}

fn static_diplo_event_type(s: &str) -> Option<&'static str> {
    Some(match s {
        "sent_rivalry" => "sent_rivalry",
        "received_rivalry" => "received_rivalry",
        "closed_borders" => "closed_borders",
        "received_closed_borders" => "received_closed_borders",
        "defensive_pact" => "defensive_pact",
        "formed_federation" => "formed_federation",
        "non_aggression_pact" => "non_aggression_pact",
        "first_contact" => "first_contact",
        "commercial_pact" => "commercial_pact",
        "research_agreement" => "research_agreement",
        "migration_treaty" => "migration_treaty",
        "embassy" => "embassy",
        _ => return None,
    })
}

fn static_envoy_event_type(s: &str) -> Option<&'static str> {
    Some(match s {
        "envoy_improving_relations" => "envoy_improving_relations",
        "envoy_harming_relations" => "envoy_harming_relations",
        "envoy_community" => "envoy_community",
        "envoy_federation" => "envoy_federation",
        _ => return None,
    })
}

fn static_governing_event_type(s: &str) -> Option<&'static str> {
    Some(match s {
        "governed_sector" => "governed_sector",
        "governed_planet" => "governed_planet",
        _ => return None,
    })
}

/// Populate `CampaignState` completely from an existing SQLite database.
/// If the database has no `game` row yet, returns a fresh `CampaignState`.
pub fn hydrate_from_db(
    conn: &Connection,
    game_name: &str,
    game_meta: GameInfoMetadata,
) -> SqlResult<CampaignState> {
    let mut state = CampaignState::new(game_name.to_string(), game_meta);

    // 1. Check for existing Game row
    let game_id: Option<i64> = {
        let mut st = conn.prepare("SELECT game_id FROM game ORDER BY game_id ASC LIMIT 1")?;
        let mut rows = st.query([])?;
        if let Some(r) = rows.next()? {
            Some(r.get(0)?)
        } else {
            None
        }
    };

    // Hydrate max IDs across all 44 tables
    state.ids = IdGen {
        game: max_id(conn, "game", "game_id")?,
        gamestate: max_id(conn, "gamestate", "gamestate_id")?,
        shared_description: max_id(conn, "shared_description", "description_id")?,
        system: max_id(conn, "system", "system_id")?,
        hyperlane: max_id(conn, "hyperlane", "hyperlane_id")?,
        bypass: max_id(conn, "bypass", "bypass_id")?,
        nebula: max_id(conn, "nebula", "nebula_id")?,
        country: max_id(conn, "country", "country_id")?,
        system_ownership: max_id(conn, "system_ownership", "system_ownership_id")?,
        country_data: max_id(conn, "country_data", "country_data_id")?,
        budget_item: max_id(conn, "budget_item", "budget_item_id")?,
        diplomatic_relation: max_id(conn, "diplomatic_relation", "diplo_relation_id")?,
        galactic_market_resource: max_id(
            conn,
            "galactic_market_resource",
            "galactic_market_resource_id",
        )?,
        internal_market_resource: max_id(
            conn,
            "internal_market_resource",
            "internal_market_resource_id",
        )?,
        species: max_id(conn, "species", "species_id")?,
        species_trait: max_id(conn, "species_trait", "trait_id")?,
        planet: max_id(conn, "planet", "planet_id")?,
        planet_building: max_id(conn, "planet_building", "building_id")?,
        planet_deposit: max_id(conn, "planet_deposit", "deposit_id")?,
        planet_district: max_id(conn, "planet_district", "district_id")?,
        planet_modifier: max_id(conn, "planet_modifier", "modifier_id")?,
        system_object: max_id(conn, "system_object", "system_object_id")?,
        fleet: max_id(conn, "fleet", "fleet_id")?,
        leader: max_id(conn, "leader", "leader_id")?,
        tradition: max_id(conn, "tradition", "tradition_id")?,
        ascension_perk: max_id(conn, "ascension_perk", "tradition_id")?,
        council_agenda: max_id(conn, "council_agenda", "agenda_id")?,
        government: max_id(conn, "government", "gov_id")?,
        policy: max_id(conn, "policy", "policy_id")?,
        political_faction: max_id(conn, "political_faction", "faction_id")?,
        federation: max_id(conn, "federation", "federation_id")?,
        federation_membership: max_id(
            conn,
            "federation_membership",
            "federation_membership_id",
        )?,
        technology: max_id(conn, "technology", "technology_id")?,
        storyline: max_id(conn, "storyline", "storyline_id")?,
        spy_network: max_id(conn, "spy_network", "spy_network_id")?,
        espionage_asset: max_id(conn, "espionage_asset", "espionage_asset_id")?,
        war: max_id(conn, "war", "war_id")?,
        war_participant: max_id(conn, "war_participant", "warparticipant_id")?,
        combat: max_id(conn, "combat", "combat_id")?,
        combat_participant: max_id(conn, "combat_participant", "combat_participant_id")?,
        historical_event: max_id(conn, "historical_event", "historical_event_id")?,
        planetstats: max_id(conn, "planetstats", "planet_stats_id")?,
        popstats_ethos: max_id(conn, "popstats_ethos", "pop_stats_stratum_id")?,
        popstats_faction: max_id(conn, "popstats_faction", "pop_stats_faction_id")?,
        popstats_job: max_id(conn, "popstats_job", "pop_stats_job_id")?,
        popstats_species: max_id(conn, "popstats_species", "pop_stats_species_id")?,
        popstats_stratum: max_id(conn, "popstats_stratum", "pop_stats_stratum_id")?,
    };

    if game_id.is_none() {
        return Ok(state);
    }
    state.game_id = game_id;

    // 2. Gamestates (seen dates + prev_date)
    let mut max_date: Option<i64> = None;
    {
        let mut st = conn.prepare("SELECT date FROM gamestate ORDER BY date ASC")?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let d: i64 = r.get(0)?;
            state.seen_dates.insert(d);
            max_date = Some(d);
        }
    }
    state.prev_date = max_date;

    // 3. Shared descriptions (both text -> id and id -> text reverse map for hydration)
    let mut desc_id_to_text: FxHashMap<i64, String> = FxHashMap::default();
    {
        let mut st = conn.prepare("SELECT description_id, text FROM shared_description")?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let id: i64 = r.get(0)?;
            let text: String = r.get::<_, Option<String>>(1)?.unwrap_or_default();
            state.descriptions.insert(text.clone(), id);
            desc_id_to_text.insert(id, text);
        }
    }

    // 4. Countries + reverse map db_id -> ingame_id
    let mut country_db_to_ingame: FxHashMap<i64, i64> = FxHashMap::default();
    {
        let mut st = conn.prepare(
            "SELECT country_id, country_id_in_game, is_player, country_name, \
                    country_type, primary_color, secondary_color, origin, pre_ftl_age, \
                    crisis_level, first_player_contact_date, capital_planet_id, ruler_id \
             FROM country",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let db_id: i64 = r.get(0)?;
            let ingame_id: i64 = r.get(1)?;
            let is_player: bool = r.get::<_, Option<bool>>(2)?.unwrap_or(false);
            let country_name: String = r.get::<_, Option<String>>(3)?.unwrap_or_default();
            let country_type: Option<String> = r.get(4)?;
            let primary_color: String = r.get::<_, Option<String>>(5)?.unwrap_or_else(|| "black".into());
            let secondary_color: String = r.get::<_, Option<String>>(6)?.unwrap_or_else(|| "black".into());
            let origin: Option<String> = r.get(7)?;
            let pre_ftl_age: Option<String> = r.get(8)?;
            let crisis_level: Option<i64> = r.get(9)?;
            let first_player_contact_date: Option<i64> = r.get(10)?;
            let capital_planet_db_id: Option<i64> = r.get(11)?;
            let ruler_db_id: Option<i64> = r.get(12)?;

            country_db_to_ingame.insert(db_id, ingame_id);
            state.countries.insert(
                ingame_id,
                CountryState {
                    db_id,
                    ingame_id,
                    is_player,
                    name_raw_hash: 0,
                    country_name,
                    country_type,
                    primary_color,
                    secondary_color,
                    origin,
                    pre_ftl_age,
                    crisis_level,
                    first_player_contact_date,
                    capital_planet_db_id,
                    ruler_db_id,
                    last_seen_date: 0,
                },
            );
        }
    }

    // Populate last_seen_date, intel, and prev_save_country_ingame_ids from country_data
    {
        let mut st = conn.prepare(
            "SELECT country_id, date, government_intel, diplomacy_intel, economy_intel, technology_intel, \
                    military_intel FROM country_data ORDER BY date ASC",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let c_db: i64 = r.get(0)?;
            let d: i64 = r.get(1)?;
            if let Some(&cid) = country_db_to_ingame.get(&c_db) {
                if let Some(cs) = state.countries.get_mut(&cid) {
                    cs.last_seen_date = d;
                    state.intel.insert(c_db, [r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?]);
                }
                if Some(d) == max_date {
                    state.prev_save_country_ingame_ids.push(cid);
                }
            }
        }
        state.prev_save_country_ingame_ids.sort_unstable();
        state.prev_save_country_ingame_ids.dedup();
    }

    // 5. Systems + latest system_ownership + reverse map db_id -> ingame_id
    let mut sys_db_to_ingame: FxHashMap<i64, i64> = FxHashMap::default();
    {
        let mut st = conn.prepare(
            "SELECT system_id, system_id_in_game, name, country_id FROM system",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let db_id: i64 = r.get(0)?;
            let ingame_id: i64 = r.get(1)?;
            let name_json: String = r.get::<_, Option<String>>(2)?.unwrap_or_default();
            let owner_db: Option<i64> = r.get(3)?;
            let owner_ingame = owner_db.and_then(|d| country_db_to_ingame.get(&d).copied());
            sys_db_to_ingame.insert(db_id, ingame_id);
            state.systems.insert(
                ingame_id,
                SystemState {
                    db_id,
                    name_raw_hash: 0,
                    name_json,
                    owner_country_db_id: owner_db,
                    owner_country_ingame_id: owner_ingame,
                    latest_ownership: None,
                    last_uncredited_lost_event: None,
                },
            );
        }
    }
    {
        let mut st = conn.prepare(
            "SELECT system_ownership_id, system_id, owner_country_id, start_date_days, end_date_days \
             FROM system_ownership ORDER BY start_date_days ASC, system_ownership_id ASC",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let own_id: i64 = r.get(0)?;
            let sys_db: i64 = r.get(1)?;
            let owner_db: i64 = r.get(2)?;
            let sday: i64 = r.get(3)?;
            let eday: i64 = r.get(4)?;
            if let Some(&sid) = sys_db_to_ingame.get(&sys_db) {
                if let Some(ss) = state.systems.get_mut(&sid) {
                    ss.latest_ownership = Some((own_id, owner_db, sday, eday));
                }
            }
        }
    }

    // 6. Species
    {
        let mut st = conn.prepare("SELECT species_id, species_id_in_game FROM species")?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let db_id: i64 = r.get(0)?;
            let ingame_id: i64 = r.get(1)?;
            state.species.insert(ingame_id, db_id);
        }
    }

    // 7. Planets + child tables (districts, buildings, deposits, modifiers)
    let mut planet_db_to_ingame: FxHashMap<i64, i64> = FxHashMap::default();
    {
        let mut st = conn.prepare(
            "SELECT planet_id, planet_id_in_game, system_id, planet_name, planet_class, \
                    colonized_date, districts_hash, deposits_hash, buildings_hash, modifiers_hash, \
                    planet_size, orbit, coordinate_x, coordinate_y, moon_of \
             FROM planet",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let db_id: i64 = r.get(0)?;
            let ingame_id: i64 = r.get(1)?;
            let sys_db: Option<i64> = r.get(2)?;
            let name_json: String = r.get::<_, Option<String>>(3)?.unwrap_or_default();
            let planet_class: Option<String> = r.get(4)?;
            let colonized_date: Option<i64> = r.get(5)?;
            let districts_hash: Option<i64> = r.get(6)?;
            let deposits_hash: Option<i64> = r.get(7)?;
            let buildings_hash: Option<i64> = r.get(8)?;
            let modifiers_hash: Option<i64> = r.get(9)?;
            let place = PlanetPlace {
                size: r.get(10)?,
                orbit: r.get(11)?,
                x: r.get(12)?,
                y: r.get(13)?,
                moon_of: r.get(14)?,
            };
            planet_db_to_ingame.insert(db_id, ingame_id);
            state.planets.insert(
                ingame_id,
                PlanetState {
                    db_id,
                    system_db_id: sys_db,
                    name_raw_hash: 0,
                    name_json,
                    planet_class,
                    place,
                    colonized_date,
                    deposits_sig: 0,
                    districts_hash,
                    deposits_hash,
                    buildings_hash,
                    modifiers_hash,
                    districts: FxHashMap::default(),
                    buildings: FxHashMap::default(),
                    deposits: FxHashMap::default(),
                    modifiers: FxHashMap::default(),
                },
            );
        }
    }
    for kind in proc_system_objects::KINDS {
        let mut st = conn.prepare(
            "SELECT object_id_in_game, system_object_id, system_id, planet_id, country_id, description_id, \
                    coordinate_x, coordinate_y \
             FROM system_object WHERE kind = ? AND end_date_days IS NULL",
        )?;
        let mut rows = st.query([kind])?;
        while let Some(r) = rows.next()? {
            let object = SystemObject {
                system_db_id: r.get(2)?,
                planet_db_id: r.get(3)?,
                country_db_id: r.get(4)?,
                description_id: r.get(5)?,
                x: r.get(6)?,
                y: r.get(7)?,
            };
            state.system_objects.insert((kind, r.get(0)?), (r.get(1)?, object));
        }
    }
    for (kind, sql) in [
        (0u8, "SELECT deposit_id, planet_id, description_id, count FROM planet_deposit"),
        (1u8, "SELECT district_id, planet_id, description_id, count FROM planet_district"),
        (2u8, "SELECT building_id, planet_id, description_id, count FROM planet_building"),
    ] {
        let mut st = conn.prepare(sql)?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let rid: i64 = r.get(0)?;
            let p_db: i64 = r.get(1)?;
            let desc_id: i64 = r.get(2)?;
            let cnt: i64 = r.get::<_, Option<i64>>(3)?.unwrap_or(0);
            if let Some(&pid) = planet_db_to_ingame.get(&p_db) {
                if let Some(ps) = state.planets.get_mut(&pid) {
                    let map = match kind {
                        0 => &mut ps.deposits,
                        1 => &mut ps.districts,
                        _ => &mut ps.buildings,
                    };
                    map.insert(desc_id, (rid, cnt));
                }
            }
        }
    }
    {
        let mut st = conn.prepare(
            "SELECT modifier_id, planet_id, description_id, expiry_date FROM planet_modifier",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let rid: i64 = r.get(0)?;
            let p_db: i64 = r.get(1)?;
            let desc_id: i64 = r.get(2)?;
            let exp: Option<i64> = r.get(3)?;
            if let Some(&pid) = planet_db_to_ingame.get(&p_db) {
                if let Some(ps) = state.planets.get_mut(&pid) {
                    ps.modifiers.insert(desc_id, (rid, exp));
                }
            }
        }
    }

    // 8. Fleets
    {
        let mut st = conn.prepare(
            "SELECT fleet_id, fleet_id_in_game, name, is_civilian_fleet FROM fleet",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let db_id: i64 = r.get(0)?;
            let ingame_id: i64 = r.get(1)?;
            let name: String = r.get::<_, Option<String>>(2)?.unwrap_or_default();
            let is_civ: bool = r.get::<_, Option<bool>>(3)?.unwrap_or(false);
            state.fleets.insert(ingame_id, (db_id, name, is_civ));
        }
    }

    // 9. Leaders
    {
        let mut st = conn.prepare(
            "SELECT leader_id, leader_id_in_game, country_id, species_id, fleet_id, \
                    first_name, leader_class, gender, ethic, subclass, leader_traits, \
                    last_level, is_active \
             FROM leader",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let db_id: i64 = r.get(0)?;
            let ingame_id: i64 = r.get(1)?;
            let c_db: Option<i64> = r.get(2)?;
            let c_in = c_db.and_then(|d| country_db_to_ingame.get(&d).copied());
            let species_db: Option<i64> = r.get(3)?;
            let fleet_db: Option<i64> = r.get(4)?;
            let first_name: String = r.get::<_, Option<String>>(5)?.unwrap_or_default();
            let leader_class: String = r.get::<_, Option<String>>(6)?.unwrap_or_default();
            let gender: String = r.get::<_, Option<String>>(7)?.unwrap_or_default();
            let ethic: String = r.get::<_, Option<String>>(8)?.unwrap_or_default();
            let subclass: String = r.get::<_, Option<String>>(9)?.unwrap_or_default();
            let traits: String = r.get::<_, Option<String>>(10)?.unwrap_or_default();
            let last_level: i64 = r.get::<_, Option<i64>>(11)?.unwrap_or(0);
            let is_active: bool = r.get::<_, Option<bool>>(12)?.unwrap_or(false);
            state.leaders.insert(
                ingame_id,
                LeaderState {
                    db_id,
                    country_db_id: c_db,
                    country_ingame_id: c_in,
                    species_db_id: species_db,
                    fleet_db_id: fleet_db,
                    name_raw_hash: 0,
                    first_name,
                    leader_class,
                    gender,
                    ethic,
                    subclass,
                    traits,
                    last_level,
                    is_active,
                },
            );
        }
    }

    // 10. Diplomatic relations
    {
        let mut st = conn.prepare(
            "SELECT diplo_relation_id, country_id, target_country_id, \
                    rivalry, defensive_pact, federation, non_aggression_pact, \
                    closed_borders, communications, migration_treaty, commercial_pact, \
                    neighbor, research_agreement, embassy \
             FROM diplomatic_relation",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let row_id: i64 = r.get(0)?;
            let c1_db: i64 = r.get(1)?;
            let c2_db: i64 = r.get(2)?;
            let (Some(&c1), Some(&c2)) = (
                country_db_to_ingame.get(&c1_db),
                country_db_to_ingame.get(&c2_db),
            ) else {
                continue;
            };
            let mut flags = 0u16;
            if r.get::<_, Option<bool>>(3)?.unwrap_or(false) { flags |= DIPLO_RIVALRY; }
            if r.get::<_, Option<bool>>(4)?.unwrap_or(false) { flags |= DIPLO_DEFENSIVE_PACT; }
            if r.get::<_, Option<bool>>(5)?.unwrap_or(false) { flags |= DIPLO_FEDERATION; }
            if r.get::<_, Option<bool>>(6)?.unwrap_or(false) { flags |= DIPLO_NON_AGGRESSION; }
            if r.get::<_, Option<bool>>(7)?.unwrap_or(false) { flags |= DIPLO_CLOSED_BORDERS; }
            if r.get::<_, Option<bool>>(8)?.unwrap_or(false) { flags |= DIPLO_COMMUNICATIONS; }
            if r.get::<_, Option<bool>>(9)?.unwrap_or(false) { flags |= DIPLO_MIGRATION; }
            if r.get::<_, Option<bool>>(10)?.unwrap_or(false) { flags |= DIPLO_COMMERCIAL; }
            if r.get::<_, Option<bool>>(11)?.unwrap_or(false) { flags |= DIPLO_NEIGHBOR; }
            if r.get::<_, Option<bool>>(12)?.unwrap_or(false) { flags |= DIPLO_RESEARCH; }
            if r.get::<_, Option<bool>>(13)?.unwrap_or(false) { flags |= DIPLO_EMBASSY; }
            state.diplo_relations.insert((c1, c2), (row_id, flags));
        }
    }

    // 11. Traditions, Ascension Perks, Technologies
    {
        let mut st = conn.prepare("SELECT country_id, tradition_name_id FROM tradition")?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let c_db: i64 = r.get(0)?;
            let d_id: i64 = r.get(1)?;
            if let Some(txt) = desc_id_to_text.get(&d_id) {
                state.country_traditions.entry(c_db).or_default().insert(txt.clone());
            }
        }
    }
    {
        let mut st = conn.prepare("SELECT country_id, perk_name_id FROM ascension_perk")?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let c_db: i64 = r.get(0)?;
            let d_id: i64 = r.get(1)?;
            if let Some(txt) = desc_id_to_text.get(&d_id) {
                state.country_ascension_perks.entry(c_db).or_default().insert(txt.clone());
            }
        }
    }
    {
        let mut st = conn.prepare(
            "SELECT technology_id, country_id, technology_name_id, is_completed FROM technology",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let tid: i64 = r.get(0)?;
            let c_db: i64 = r.get(1)?;
            let d_id: i64 = r.get(2)?;
            let done: bool = r.get::<_, Option<bool>>(3)?.unwrap_or(false);
            if let Some(txt) = desc_id_to_text.get(&d_id) {
                state.country_techs.insert((c_db, txt.clone()), (tid, done, None));
            }
        }
    }

    // 12. Governments, Policies, Council Agendas, Factions
    {
        let mut st = conn.prepare(
            "SELECT gov_id, country_id, gov_name, gov_type, authority, \
                    ethics_1, ethics_2, ethics_3, ethics_4, ethics_5, \
                    civic_1, civic_2, civic_3, civic_4, civic_5, civic_6, civic_7, civic_8 \
             FROM government ORDER BY start_date_days ASC, gov_id ASC",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let db_id: i64 = r.get(0)?;
            let c_db: i64 = r.get(1)?;
            let gov_name: String = r.get::<_, Option<String>>(2)?.unwrap_or_default();
            let gov_type: String = r.get::<_, Option<String>>(3)?.unwrap_or_default();
            let authority: String = r.get::<_, Option<String>>(4)?.unwrap_or_default();
            let mut ethics = Vec::new();
            for col in 5..10 {
                if let Some(e) = r.get::<_, Option<String>>(col)? {
                    if !e.is_empty() {
                        ethics.push(e);
                    }
                }
            }
            ethics.sort_unstable();
            ethics.dedup();
            let mut civics = Vec::new();
            for col in 10..18 {
                if let Some(c) = r.get::<_, Option<String>>(col)? {
                    if !c.is_empty() {
                        civics.push(c);
                    }
                }
            }
            civics.sort_unstable();
            civics.dedup();
            state.latest_governments.insert(
                c_db,
                GovState {
                    db_id,
                    gov_name,
                    gov_type,
                    authority,
                    ethics,
                    civics,
                },
            );
        }
    }
    {
        let mut st = conn.prepare(
            "SELECT policy_id, country_id, policy_name_id, selected_id \
             FROM policy WHERE is_active = 1",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let pid: i64 = r.get(0)?;
            let c_db: i64 = r.get(1)?;
            let pname_id: i64 = r.get(2)?;
            let sel_id: i64 = r.get(3)?;
            if let (Some(pname), Some(sel)) =
                (desc_id_to_text.get(&pname_id), desc_id_to_text.get(&sel_id))
            {
                state.active_policies.insert(
                    (c_db, pname.clone()),
                    ActivePolicyState {
                        db_id: pid,
                        selected_text: sel.clone(),
                    },
                );
            }
        }
    }
    {
        let mut st = conn.prepare(
            "SELECT agenda_id, country_id, name_id FROM council_agenda WHERE is_resolved = 0",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let aid: i64 = r.get(0)?;
            let c_db: i64 = r.get(1)?;
            let name_id: i64 = r.get(2)?;
            if let Some(txt) = desc_id_to_text.get(&name_id) {
                state.unresolved_agendas.insert(
                    c_db,
                    UnresolvedAgendaState {
                        db_id: aid,
                        name_text: txt.clone(),
                        prep_event_id: None,
                    },
                );
            }
        }
    }
    {
        let mut st = conn.prepare(
            "SELECT faction_id, country_id, faction_id_in_game FROM political_faction",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let fid_db: i64 = r.get(0)?;
            let c_db: i64 = r.get(1)?;
            let fid_in: i64 = r.get(2)?;
            state.factions.insert((fid_in, c_db), fid_db);
            if fid_in >= 0 {
                state.real_factions.insert(fid_in, fid_db);
            }
        }
    }

    // 13. Federations & Open Memberships
    let mut fed_db_to_ingame: FxHashMap<i64, i64> = FxHashMap::default();
    {
        let mut st = conn.prepare(
            "SELECT federation_id, federation_id_in_game, name, start_date_days, end_date_days, \
                    federation_type, level \
             FROM federation WHERE end_date_days IS NULL",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let db_id: i64 = r.get(0)?;
            let ingame_id: i64 = r.get(1)?;
            let name: String = r.get::<_, Option<String>>(2)?.unwrap_or_default();
            let sday: i64 = r.get(3)?;
            let eday: Option<i64> = r.get(4)?;
            let ftype: Option<String> = r.get(5)?;
            let level: Option<i64> = r.get(6)?;
            fed_db_to_ingame.insert(db_id, ingame_id);
            state.active_federations.insert(
                ingame_id,
                FederationState {
                    db_id,
                    name,
                    start_date_days: sday,
                    end_date_days: eday,
                    fed_type: ftype,
                    level,
                    open_memberships: FxHashMap::default(),
                },
            );
        }
    }
    {
        let mut st = conn.prepare(
            "SELECT federation_membership_id, federation_id, country_id, is_associate, start_date_days \
             FROM federation_membership WHERE end_date_days IS NULL",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let mid: i64 = r.get(0)?;
            let f_db: i64 = r.get(1)?;
            let c_db: i64 = r.get(2)?;
            let is_assoc: bool = r.get(3)?;
            let sday: i64 = r.get(4)?;
            if let (Some(&fid), Some(&cid)) = (
                fed_db_to_ingame.get(&f_db),
                country_db_to_ingame.get(&c_db),
            ) {
                if let Some(fs) = state.active_federations.get_mut(&fid) {
                    fs.open_memberships.insert(cid, (mid, c_db, is_assoc, sday));
                }
            }
        }
    }

    // 14. Storylines (dig_site, astral_rift, first_contact, situation, espionage_operation)
    let mut op_db_to_ingame: FxHashMap<i64, i64> = FxHashMap::default();
    let mut sit_db_to_ingame: FxHashMap<i64, i64> = FxHashMap::default();
    {
        let mut st = conn.prepare(
            "SELECT storyline_id, storyline_type, storyline_id_in_game, state, outcome, \
                    start_date_days, end_date_days, progress, progress_per_month, \
                    country_id, target_country_id, leader_id, system_id, planet_id \
             FROM storyline ORDER BY storyline_id ASC",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let db_id: i64 = r.get(0)?;
            let stype: String = r.get(1)?;
            let ingame_id: i64 = r.get(2)?;
            let sstate_s: String = r.get(3)?;
            let outcome: Option<String> = r.get(4)?;
            let sday: i64 = r.get(5)?;
            let eday: Option<i64> = r.get(6)?;
            let progress: Option<f64> = r.get(7)?;
            let ppm: Option<f64> = r.get(8)?;
            let c_db: Option<i64> = r.get(9)?;
            let tc_db: Option<i64> = r.get(10)?;
            let l_db: Option<i64> = r.get(11)?;
            let s_db: Option<i64> = r.get(12)?;
            let p_db: Option<i64> = r.get(13)?;

            let rec = StorylineStateRec {
                db_id,
                state: static_storyline_state(&sstate_s),
                outcome,
                start_date_days: sday,
                end_date_days: eday,
                progress,
                progress_per_month: ppm,
                country_db_id: c_db,
                target_country_db_id: tc_db,
                leader_db_id: l_db,
                system_db_id: s_db,
                planet_db_id: p_db,
                span_event_id: None,
            };
            match stype.as_str() {
                "dig_site" => {
                    state.dig_site_storylines.insert(ingame_id, rec);
                }
                "astral_rift" => {
                    state.rift_storylines.insert(ingame_id, rec);
                }
                "first_contact" => {
                    state.fc_storylines.insert(ingame_id, rec);
                }
                "situation" => {
                    if eday.is_none() {
                        sit_db_to_ingame.insert(db_id, ingame_id);
                        state.open_situations.insert(ingame_id, rec);
                    }
                }
                "espionage_operation" => {
                    op_db_to_ingame.insert(db_id, ingame_id);
                    state.operations.insert(ingame_id, rec);
                }
                _ => {}
            }
        }
    }

    // Spy networks and assets, their events follow below
    let mut open_networks: FxHashMap<(i64, i64), i64> = FxHashMap::default(); // countries -> ingame_id
    {
        let mut st = conn.prepare(
            "SELECT spy_network_id, spy_network_id_in_game, country_id, target_country_id, leader_id, progress, \
                    start_date_days, end_date_days \
             FROM spy_network ORDER BY spy_network_id ASC",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let ingame_id: i64 = r.get(1)?;
            if let Some(end) = r.get(7)? {
                state.faded_spy_networks.insert(ingame_id, end);
                continue;
            }
            open_networks.insert((r.get(2)?, r.get(3)?), ingame_id);
            state.spy_networks.insert(
                ingame_id,
                SpyNetworkState {
                    db_id: r.get(0)?,
                    event_id: None,
                    leader_db_id: r.get(4)?,
                    progress: r.get(5)?,
                    start_date_days: r.get(6)?,
                },
            );
        }
    }
    let mut open_assets: BTreeMap<i64, i64> = BTreeMap::new(); // db_id -> ingame_id
    {
        let mut st = conn.prepare(
            "SELECT espionage_asset_id, espionage_asset_id_in_game, operation_id, start_date_days \
             FROM espionage_asset WHERE end_date_days IS NULL",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            open_assets.insert(r.get(0)?, r.get(1)?);
            state.espionage_assets.insert(
                r.get(1)?,
                EspionageAssetState {
                    db_id: r.get(0)?,
                    event_id: None,
                    operation_db_id: r.get(2)?,
                    start_date_days: r.get(3)?,
                },
            );
        }
    }
    // Every asset has an event, and both are created in the same order.
    {
        let mut st = conn.prepare(
            "SELECT historical_event_id FROM historical_event WHERE event_type = 'espionage_asset' \
             AND end_date_days IS NULL ORDER BY historical_event_id ASC",
        )?;
        let mut rows = st.query([])?;
        let mut assets = open_assets.values();
        while let (Some(r), Some(id)) = (rows.next()?, assets.next()) {
            if let Some(asset) = state.espionage_assets.get_mut(id) {
                asset.event_id = Some(r.get(0)?);
            }
        }
    }

    // 15. Wars, WarParticipants, Combats
    let mut war_db_to_ingame: FxHashMap<i64, i64> = FxHashMap::default();
    {
        let mut st = conn.prepare(
            "SELECT war_id, war_id_in_game, end_date_days, \
                    attacker_war_exhaustion, defender_war_exhaustion, outcome \
             FROM war ORDER BY war_id ASC",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let db_id: i64 = r.get(0)?;
            let wid: i64 = r.get(1)?;
            let eday: i64 = r.get(2)?;
            let awe: f64 = r.get(3)?;
            let dwe: f64 = r.get(4)?;
            let outcome_s: String = r.get(5)?;
            war_db_to_ingame.insert(db_id, wid);
            state.wars.insert(
                wid,
                WarState {
                    db_id,
                    end_date_days: eday,
                    awe,
                    dwe,
                    outcome: static_war_outcome(&outcome_s),
                    participants: Vec::new(),
                    seen_combats: Default::default(),
                    peace_events_recorded: Default::default(),
                },
            );
        }
    }
    {
        let mut st = conn.prepare(
            "SELECT warparticipant_id, war_id, country_id, is_attacker, war_goal, call_type \
             FROM war_participant ORDER BY warparticipant_id ASC",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let wp_id: i64 = r.get(0)?;
            let w_db: i64 = r.get(1)?;
            let c_db: i64 = r.get(2)?;
            let is_atk: bool = r.get::<_, Option<bool>>(3)?.unwrap_or(false);
            let war_goal: Option<String> = r.get(4)?;
            let call_type: String = r.get::<_, Option<String>>(5)?.unwrap_or_default();
            if let (Some(&wid), Some(&cid)) = (
                war_db_to_ingame.get(&w_db),
                country_db_to_ingame.get(&c_db),
            ) {
                if let Some(ws) = state.wars.get_mut(&wid) {
                    ws.participants.push(WarParticipantState {
                        db_id: wp_id,
                        country_db_id: c_db,
                        country_ingame_id: cid,
                        is_attacker: is_atk,
                        call_type,
                        war_goal,
                    });
                }
            }
        }
    }
    {
        let mut st = conn.prepare(
            "SELECT war_id, system_id, planet_id, combat_type, attacker_victory, \
                    attacker_war_exhaustion, defender_war_exhaustion \
             FROM combat",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let w_db: i64 = r.get(0)?;
            let s_db: i64 = r.get(1)?;
            let p_db: Option<i64> = r.get(2)?;
            let ctype_s: String = r.get(3)?;
            let atk_win: bool = r.get::<_, Option<bool>>(4)?.unwrap_or(false);
            let awe: f64 = r.get(5)?;
            let dwe: f64 = r.get(6)?;
            if let Some(&wid) = war_db_to_ingame.get(&w_db) {
                if let Some(ws) = state.wars.get_mut(&wid) {
                    let ctype = static_combat_type(&ctype_s);
                    let key = (s_db, p_db, ctype, atk_win, awe.to_bits(), dwe.to_bits());
                    ws.seen_combats.insert(key);
                }
            }
        }
    }

    // 16. Single linear pass over `historical_event` to hydrate all event-based spans & dedup sets!
    {
        let mut st = conn.prepare(
            "SELECT historical_event_id, event_type, start_date_days, end_date_days, \
                    country_id, target_country_id, leader_id, war_id, system_id, planet_id, \
                    faction_id, description_id, fleet_id, federation_id, storyline_id, stage_index \
             FROM historical_event ORDER BY start_date_days ASC, historical_event_id ASC",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let eid: i64 = r.get(0)?;
            let etype: String = r.get(1)?;
            let sday: i64 = r.get(2)?;
            let eday: Option<i64> = r.get(3)?;
            let c_db: Option<i64> = r.get(4)?;
            let tc_db: Option<i64> = r.get(5)?;
            let l_db: Option<i64> = r.get(6)?;
            let w_db: Option<i64> = r.get(7)?;
            let s_db: Option<i64> = r.get(8)?;
            let p_db: Option<i64> = r.get(9)?;
            let f_db: Option<i64> = r.get(10)?;
            let d_id: Option<i64> = r.get(11)?;
            let fl_db: Option<i64> = r.get(12)?;
            let fed_db: Option<i64> = r.get(13)?;
            let sl_db: Option<i64> = r.get(14)?;
            let stage_idx: Option<i64> = r.get(15)?;
            let desc_text = d_id.and_then(|d| desc_id_to_text.get(&d).map(String::as_str));

            if let Some(dt) = static_diplo_event_type(&etype) {
                if let (Some(c), Some(tc)) = (c_db, tc_db) {
                    state.diplo_events.insert((dt, c, tc), eid);
                }
                continue;
            }

            if let Some(et) = static_envoy_event_type(&etype) {
                if eday.is_none() {
                    if let Some(l) = l_db {
                        state.open_envoy_events.insert(l, (eid, et, tc_db, sday));
                    }
                }
                continue;
            }

            if let Some(gt) = static_governing_event_type(&etype) {
                if let Some(p) = p_db {
                    if let (Some(l), Some(e)) = (l_db, eday) {
                        state.governing_events.insert((gt, p, d_id), (eid, l, e, true));
                    }
                }
                continue;
            }

            match etype.as_str() {
                "lost_system" => {
                    if tc_db.is_none() {
                        if let (Some(sd), Some(cd)) = (s_db, c_db) {
                            if let Some(&sid) = sys_db_to_ingame.get(&sd) {
                                if let Some(ss) = state.systems.get_mut(&sid) {
                                    ss.last_uncredited_lost_event = Some((eid, cd, sday));
                                }
                            }
                        }
                    }
                }
                "edict" => {
                    if let (Some(c), Some(d)) = (c_db, d_id) {
                        state.seen_edicts.insert((c, d, eday));
                    }
                }
                "researched_technology" => {
                    if eday.is_none() {
                        if let (Some(c), Some(txt)) = (c_db, desc_text) {
                            if let Some(entry) = state.country_techs.get_mut(&(c, txt.to_string())) {
                                entry.2 = Some(eid);
                            }
                        }
                    }
                }
                "ruled_empire" => {
                    if let (Some(c), Some(l)) = (c_db, l_db) {
                        state.ruler_events.insert((c, l), eid);
                    }
                }
                "councilor" => {
                    if eday.is_none() {
                        if let (Some(c), Some(d), Some(l)) = (c_db, d_id, l_db) {
                            state.open_councilor_events.insert((c, d), (eid, l));
                        }
                    }
                }
                "agenda_preparation" => {
                    if let Some(c) = c_db {
                        if let Some(ag) = state.unresolved_agendas.get_mut(&c) {
                            ag.prep_event_id = Some(eid);
                        }
                    }
                }
                "faction_leader" => {
                    if let (Some(c), Some(l), Some(f)) = (c_db, l_db, f_db) {
                        state.faction_leader_events.insert((c, l, f), eid);
                    }
                }
                "colonization" => {
                    if let Some(p) = p_db {
                        state.colonization_events.insert(p, eid);
                    }
                }
                "terraforming" => {
                    if let (Some(d), Some(p), Some(e)) = (d_id, p_db, eday) {
                        state.terraforming_events.insert((d, s_db, p), (eid, e));
                    }
                }
                "federation_president" => {
                    if eday.is_none() {
                        if let (Some(fdb), Some(c)) = (fed_db, c_db) {
                            state.open_fed_presidents.insert(
                                fdb,
                                OpenFedPresident {
                                    event_id: eid,
                                    country_db_id: c,
                                    start_date_days: sday,
                                },
                            );
                        }
                    }
                }
                "joined_galactic_community" | "left_galactic_community" => {
                    if let Some(c) = c_db {
                        state
                            .open_galcom_membership
                            .insert((false, c), (eid, etype == "joined_galactic_community"));
                    }
                }
                "joined_galactic_council" | "left_galactic_council" => {
                    if let Some(c) = c_db {
                        state
                            .open_galcom_membership
                            .insert((true, c), (eid, etype == "joined_galactic_council"));
                    }
                }
                "galactic_resolution_passed" => {
                    if let Some(txt) = desc_text {
                        state.known_resolutions.insert((txt.to_string(), sday));
                    }
                }
                "galactic_custodian" => {
                    if eday.is_none() {
                        if let (Some(c), Some(txt)) = (c_db, desc_text) {
                            state.open_custodian = Some((eid, c, txt.to_string(), sday));
                        }
                    }
                }
                "fleet_command" => {
                    if let (Some(l), Some(fl)) = (l_db, fl_db) {
                        state.latest_fleet_cmd_events.insert(l, (eid, fl));
                    }
                }
                "discovered_anomaly" => {
                    if eday.is_none() {
                        if let (Some(c), Some(p), Some(d)) = (c_db, p_db, d_id) {
                            if let Some(&pid) = planet_db_to_ingame.get(&p) {
                                let l_c_db = l_db.and_then(|ldb| {
                                    state
                                        .leaders
                                        .values()
                                        .find(|l| l.db_id == ldb)
                                        .and_then(|l| l.country_db_id)
                                });
                                state.open_anomalies.insert(
                                    pid,
                                    OpenAnomaly {
                                        event_id: eid,
                                        country_db_id: c,
                                        leader_db_id: l_db,
                                        leader_country_db_id: l_c_db,
                                        planet_db_id: p,
                                        system_db_id: s_db,
                                        desc_id: d,
                                    },
                                );
                            }
                        }
                    }
                }
                "excavated_dig_site" => {
                    if let Some(p) = p_db {
                        if let Some(&pid) = planet_db_to_ingame.get(&p) {
                            let chap = stage_idx.or_else(|| {
                                desc_text
                                    .and_then(|t| t.rsplit_once('|'))
                                    .and_then(|(_, ch)| ch.parse::<i64>().ok())
                            });
                            if let Some(ch) = chap {
                                state.known_dig_chapters.insert((pid, ch), (eid, sl_db, stage_idx));
                            }
                        }
                    }
                }
                "explored_astral_rift" => {
                    if let (Some(sd), Some(txt)) = (s_db, desc_text) {
                        if let Some(&sid) = sys_db_to_ingame.get(&sd) {
                            let ev_str = txt
                                .split_once('|')
                                .map(|(_, ev)| ev)
                                .unwrap_or(txt);
                            state.known_rift_steps.insert(
                                (sid, ev_str.to_string(), sday),
                                (eid, sl_db, stage_idx),
                            );
                        }
                    }
                }
                "first_contact_process" => {
                    if let (Some(c), Some(tc)) = (c_db, tc_db) {
                        state.fc_pairs.insert((c, tc));
                        if let (Some(&oid), Some(&tid)) = (
                            country_db_to_ingame.get(&c),
                            country_db_to_ingame.get(&tc),
                        ) {
                            state.fc_events.insert(
                                (oid, tid, sday),
                                OpenFirstContactEvent {
                                    event_id: eid,
                                    end_date_days: eday,
                                    status: desc_text.unwrap_or("").to_string(),
                                    leader_db_id: l_db,
                                    storyline_db_id: sl_db,
                                },
                            );
                        }
                    }
                }
                "first_contact_stage" => {
                    if let (Some(sl), Some(idx)) = (sl_db, stage_idx) {
                        state.known_fc_stages.insert((sl, idx));
                    }
                }
                "situation" => {
                    if eday.is_none() {
                        if let Some(sl) = sl_db {
                            if let Some(&sit_id) = sit_db_to_ingame.get(&sl) {
                                if let Some(srec) = state.open_situations.get_mut(&sit_id) {
                                    srec.span_event_id = Some(eid);
                                }
                            }
                        }
                    }
                }
                "situation_stage" => {
                    if let (Some(sl), Some(idx)) = (sl_db, stage_idx) {
                        state.known_situation_stages.insert((sl, idx));
                    }
                }
                "special_project" => {
                    if eday.is_none() {
                        if let (Some(c), Some(txt)) = (c_db, desc_text) {
                            if let Some(&cid) = country_db_to_ingame.get(&c) {
                                state
                                    .open_special_projects
                                    .entry((cid, txt.to_string()))
                                    .or_default()
                                    .push(eid);
                            }
                        }
                    }
                }
                "espionage_operation" => {
                    let operation = sl_db
                        .and_then(|sl| op_db_to_ingame.get(&sl))
                        .and_then(|id| state.operations.get_mut(id));
                    if let Some(operation) = operation {
                        operation.span_event_id = Some(eid);
                    }
                }
                "espionage_operation_chapter" => {
                    if let (Some(sl), Some(idx)) = (sl_db, stage_idx) {
                        let last = state.operation_chapters.entry(sl).or_default();
                        *last = idx.max(*last);
                    }
                }
                "spy_network" => {
                    if let (Some(c), Some(tc), None) = (c_db, tc_db, eday) {
                        let network = open_networks.get(&(c, tc)).and_then(|id| state.spy_networks.get_mut(id));
                        if let Some(network) = network {
                            network.event_id = Some(eid);
                        }
                    }
                }
                "intel_report" => {
                    if let (Some(tc), Some(d), Some(e)) = (tc_db, d_id, eday) {
                        state.known_reports.insert((tc, d, e));
                    }
                }
                "acquired_relic" => {
                    if let (Some(c), Some(txt)) = (c_db, desc_text) {
                        if let Some(&cid) = country_db_to_ingame.get(&c) {
                            state.known_relics.insert((cid, txt.to_string()));
                        }
                    }
                }
                "megastructure_construction" => {
                    if let Some(txt) = desc_text {
                        if let Some((fam, msid_s)) = txt.rsplit_once('|') {
                            if let Ok(msid) = msid_s.parse::<i64>() {
                                state.megastructures.insert(
                                    msid,
                                    (eid, fam.to_string(), sday, eday.is_some()),
                                );
                            }
                        }
                    }
                }
                "destroyed_leviathan" => {
                    if let Some(c) = c_db {
                        if let Some(&cid) = country_db_to_ingame.get(&c) {
                            state.known_leviathans.insert((cid, sday));
                        }
                    }
                }
                "galactic_crisis" => {
                    if let (Some(c), Some(txt)) = (c_db, desc_text) {
                        state.known_galaxy_keys.insert(txt.to_string());
                        if let Some(&cid) = country_db_to_ingame.get(&c) {
                            state.known_galaxy_pairs.insert((txt.to_string(), cid));
                        }
                    }
                }
                "country_destroyed" => {
                    if let Some(c) = c_db {
                        state.destroyed_countries.insert(c);
                    }
                }
                "became_subject" => {
                    if eday.is_none() {
                        if let (Some(c), Some(ov)) = (c_db, tc_db) {
                            if let Some(&sub_id) = country_db_to_ingame.get(&c) {
                                state.open_subjects.insert(sub_id, (eid, ov, sday));
                            }
                        }
                    }
                }
                "peace" => {
                    if let (Some(w), Some(c)) = (w_db, c_db) {
                        if let Some(&wid) = war_db_to_ingame.get(&w) {
                            if let Some(ws) = state.wars.get_mut(&wid) {
                                ws.peace_events_recorded.insert(c);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    Ok(state)
}
