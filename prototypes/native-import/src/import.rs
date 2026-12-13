//! A native import of one slice of the timeline: the rows that timeline.py's CountryProcessor
//! and CountryDataProcessor write (country, country_data, budget_item, shared_description),
//! plus the in-memory results of the processors they depend on (fleet owners, system owners,
//! diplomacy, sensor links). Each function names the Python code it reproduces.

use std::collections::{HashMap, HashSet};

use rusqlite::{params, Connection, OptionalExtension, Transaction};

use crate::parser::Value;
use crate::value::{dump_json, get_int, int_entries, Map, PyLike};

const ATTITUDES: &[&str] = &[
    "is_player", "unknown", "neutral", "wary", "receptive", "cordial", "friendly", "protective",
    "unfriendly", "rival", "hostile", "domineering", "threatened", "overlord", "loyal", "disloyal",
    "dismissive", "patronizing", "angry", "arrogant", "imperious", "belligerent", "custodial",
    "enigmatic", "berserk", "other",
];

const NON_OWNING_STARBASE_LEVEL_PREFIXES: &[&str] = &["starbase_level_waystation"];
const SECONDARY_STARBASE_LEVEL_PREFIXES: &[&str] =
    &["starbase_level_deep_space_citadel", "starbase_level_orbital_ring"];

/// datamodel.date_to_days
pub fn date_to_days(date: &str) -> i64 {
    let mut it = date.split('.').map(|p| p.parse::<i64>().unwrap_or(0));
    let (y, m, d) = (it.next().unwrap_or(0), it.next().unwrap_or(1), it.next().unwrap_or(1));
    (y - 2200) * 360 + (m - 1) * 30 + d - 1
}

/// Country.is_real_country
fn is_real_country(country_type: Option<&str>) -> bool {
    matches!(country_type, Some("default" | "fallen_empire" | "awakened_fallen_empire"))
}

struct CountryRow {
    db_id: i64,
    is_player: bool,
    country_type: Option<String>,
    first_player_contact_date: Option<i64>,
}

/// Rows that persist between the saves of a game, as the Python import reads them back.
pub struct GameCache {
    game_id: i64,
    countries: HashMap<i64, CountryRow>,
    descriptions: HashMap<String, i64>,
}

pub fn open_game(conn: &Connection, game_name: &str, gs: &Map) -> rusqlite::Result<GameCache> {
    // TimelineExtractor._get_or_add_game_to_db
    let existing: Option<i64> = conn
        .query_row("SELECT game_id FROM game WHERE game_name = ?1", [game_name], |r| r.get(0))
        .optional()?;
    let now = "2026-01-01 00:00:00.000000"; // db_last_updated; not compared
    let game_id = match existing {
        Some(id) => {
            conn.execute("UPDATE game SET db_last_updated = ?1 WHERE game_id = ?2", params![now, id])?;
            id
        }
        None => {
            let player = find_player_country(gs);
            let player_country_name = match player {
                Some(p) => dump_json(gs["country"].map().and_then(|m| get_int(m, p)).and_then(|c| c.get("name")).unwrap()),
                None => "Observer Mode".to_string(),
            };
            let galaxy = &gs["galaxy"];
            let g = |k: &str| galaxy.get(k).and_then(|v| v.str()).unwrap_or("Unknown").to_string();
            conn.execute(
                "INSERT INTO game (game_name, player_country_name, db_galaxy_template, db_galaxy_shape, db_difficulty, db_last_updated) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![game_name, player_country_name, g("template"), g("shape"), g("difficulty"), now],
            )?;
            conn.last_insert_rowid()
        }
    };
    let mut countries = HashMap::new();
    let mut stmt = conn.prepare(
        "SELECT country_id, country_id_in_game, is_player, country_type, first_player_contact_date FROM country WHERE game_id = ?1",
    )?;
    for row in stmt.query_map([game_id], |r| {
        Ok((
            r.get::<_, i64>(1)?,
            CountryRow { db_id: r.get(0)?, is_player: r.get(2)?, country_type: r.get(3)?, first_player_contact_date: r.get(4)? },
        ))
    })? {
        let (id, c) = row?;
        countries.insert(id, c);
    }
    let mut descriptions = HashMap::new();
    let mut stmt = conn.prepare("SELECT description_id, text FROM shared_description")?;
    for row in stmt.query_map([], |r| Ok((r.get::<_, String>(1)?, r.get::<_, i64>(0)?)))? {
        let (text, id) = row?;
        descriptions.entry(text).or_insert(id);
    }
    Ok(GameCache { game_id, countries, descriptions })
}

/// TimelineExtractor._find_player_country (single player; multiplayer names are not handled)
/// and _identify_player_country.
fn find_player_country(gs: &Map) -> Option<i64> {
    let players = gs.get("player")?;
    let first = match players {
        Value::List(l) if l.len() == 1 => &l[0],
        _ => return None,
    };
    let id = first.get("country")?.int()?;
    let country = gs.get("country").and_then(|c| c.map()).and_then(|m| get_int(m, id))?;
    country.map().map(|_| id)
}

pub fn import_gamestate(tx: &Transaction, cache: &mut GameCache, gs: &Map) -> rusqlite::Result<()> {
    let date = date_to_days(gs["date"].str().unwrap());
    let player = find_player_country(gs);
    tx.execute("INSERT INTO gamestate (game_id, date) VALUES (?1, ?2)", params![cache.game_id, date])?;
    let gamestate_id = tx.last_insert_rowid();

    let country_map = gs["country"].map().unwrap();
    let countries = import_countries(tx, cache, country_map, player)?;
    let fleet_owners = fleet_owners(country_map, &countries);
    let systems_per_owner = systems_per_owner(gs, &fleet_owners, &countries);
    let diplomacy = diplomacy(country_map, &countries);
    let sensor_links = sensor_links(gs, &countries);

    import_country_data(
        tx, cache, country_map, &countries, player, date, gamestate_id,
        &diplomacy, &sensor_links, &systems_per_owner,
    )
}

/// CountryProcessor: returns the in-game ids of the countries imported in this save.
fn import_countries(tx: &Transaction, cache: &mut GameCache, country_map: &Map, player: Option<i64>) -> rusqlite::Result<Vec<i64>> {
    let mut ids = Vec::new();
    let mut insert = tx.prepare_cached(
        "INSERT INTO country (game_id, is_player, is_other_player, country_name, country_id_in_game, first_player_contact_date, country_type, primary_color, secondary_color, origin) VALUES (?1, ?2, 0, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
    )?;
    let mut update = tx.prepare_cached(
        "UPDATE country SET country_name = ?1, country_type = ?2, primary_color = ?3, secondary_color = ?4, origin = ?5 WHERE country_id = ?6 AND NOT (country_name IS ?1 AND country_type IS ?2 AND primary_color IS ?3 AND secondary_color IS ?4 AND origin IS ?5)",
    )?;
    for (id, c) in int_entries(country_map) {
        let Value::Map(_) = c else { continue };
        let country_type = c.get("type").and_then(|v| v.str());
        let name = dump_json(c.get("name").unwrap_or(&Value::Str("no name")));
        let colors: Vec<&str> = c
            .get("flag").and_then(|f| f.get("colors")).and_then(|v| v.list())
            .map(|l| l.iter().filter_map(|v| v.str()).collect())
            .unwrap_or_default();
        let primary = colors.first().copied().unwrap_or("black");
        let secondary = colors.get(1).copied().unwrap_or(primary);
        let origin = c.get("government").and_then(|g| g.get("origin")).and_then(|v| v.str());
        match cache.countries.get_mut(&id) {
            None => {
                let is_player = Some(id) == player;
                let first_contact = if is_player { Some(0) } else { None };
                insert.execute(params![cache.game_id, is_player, name, id, first_contact, country_type, primary, secondary, origin])?;
                cache.countries.insert(id, CountryRow {
                    db_id: tx.last_insert_rowid(),
                    is_player,
                    country_type: country_type.map(str::to_string),
                    first_player_contact_date: first_contact,
                });
            }
            Some(row) => {
                update.execute(params![name, country_type, primary, secondary, origin, row.db_id])?;
                row.country_type = country_type.map(str::to_string);
            }
        }
        ids.push(id);
    }
    Ok(ids)
}

/// FleetOwnershipProcessor: fleet id -> owner's in-game id.
fn fleet_owners(country_map: &Map, countries: &[i64]) -> HashMap<i64, i64> {
    let mut owners = HashMap::new();
    for &id in countries {
        let c = get_int(country_map, id).unwrap();
        let Some(fleets) = c.get("fleets_manager").and_then(|f| f.get("owned_fleets")).and_then(|v| v.list()) else { continue };
        for f in fleets {
            if let Some(fleet) = f.get("fleet").and_then(|v| v.int()) {
                owners.insert(fleet, id);
            }
        }
    }
    owners
}

/// timeline.choose_system_owner
fn choose_system_owner(starbases: &[(&str, Option<i64>)], previous_owner: Option<i64>) -> Option<i64> {
    let candidates: Vec<(&str, i64)> = starbases
        .iter()
        .filter_map(|(level, owner)| owner.map(|o| (*level, o)))
        .filter(|(level, _)| !NON_OWNING_STARBASE_LEVEL_PREFIXES.iter().any(|p| level.starts_with(p)))
        .collect();
    let main: Vec<i64> = candidates
        .iter()
        .filter(|(level, _)| !SECONDARY_STARBASE_LEVEL_PREFIXES.iter().any(|p| level.starts_with(p)))
        .map(|(_, o)| *o)
        .collect();
    let owners = if main.is_empty() { candidates.iter().map(|(_, o)| *o).collect() } else { main };
    if owners.is_empty() {
        return None;
    }
    let distinct: HashSet<i64> = owners.iter().copied().collect();
    if distinct.len() > 1 {
        if let Some(o) = owners.iter().find(|o| Some(**o) != previous_owner) {
            return Some(*o);
        }
    }
    Some(owners[0])
}

/// SystemOwnershipProcessor's data(): number of systems per owner (the ownership history it
/// also writes belongs to another slice).
fn systems_per_owner(gs: &Map, fleet_owners: &HashMap<i64, i64>, _countries: &[i64]) -> HashMap<i64, usize> {
    let mut result = HashMap::new();
    let Some(starbases) = gs.get("starbase_mgr").and_then(|s| s.get("starbases")).and_then(|v| v.map()) else { return result };
    let ships = gs["ships"].map().unwrap();
    let ship_fleet: HashMap<i64, i64> = int_entries(ships)
        .into_iter()
        .filter_map(|(id, s)| s.get("fleet").and_then(|v| v.int()).map(|f| (id, f)))
        .collect();
    for (_, system) in int_entries(gs["galactic_object"].map().unwrap()) {
        if system.map().is_none() {
            continue;
        }
        let mut system_starbases = Vec::new();
        for sb_id in system.get("starbases").and_then(|v| v.list()).map(|l| l.as_slice()).unwrap_or(&[]) {
            let Some(sb) = sb_id.int().and_then(|i| get_int(starbases, i)) else { continue };
            if sb.map().is_none() {
                continue;
            }
            let owner = sb
                .get("station").and_then(|v| v.int())
                .and_then(|ship| ship_fleet.get(&ship))
                .and_then(|fleet| fleet_owners.get(fleet))
                .copied();
            // str(starbase_dict.get("level", ""))
            let level = sb.get("level").and_then(|v| v.str()).unwrap_or("");
            system_starbases.push((level, owner));
        }
        let previous = system.get("previous_owner").and_then(|v| v.int());
        if let Some(owner) = choose_system_owner(&system_starbases, previous) {
            *result.entry(owner).or_insert(0) += 1;
        }
    }
    result
}

const DIPLOMACY_KEYS: &[(&str, &str, &str)] = &[
    // (country_data column, relation key equal to "yes")
    ("has_embassy_with_player", "embassies", "embassy"),
    ("has_research_agreement_with_player", "research_agreements", "research_agreement"),
    ("has_rivalry_with_player", "rivalries", "is_rival"),
    ("has_defensive_pact_with_player", "defensive_pacts", "defensive_pact"),
    ("has_migration_treaty_with_player", "migration_treaties", "migration_access"),
    ("has_federation_with_player", "federations", "alliance"),
    ("has_non_aggression_pact_with_player", "non_aggression_pacts", "non_aggression_pledge"),
    ("has_closed_borders_with_player", "closed_borders", "closed_borders"),
    ("has_communications_with_player", "communations", "communications"),
    ("has_commercial_pact_with_player", "commercial_pacts", "commercial_pact"),
    ("is_player_neighbor", "neighbors", "borders"),
];

/// DiplomacyDictProcessor: per country, per DIPLOMACY_KEYS entry, the target countries.
fn diplomacy(country_map: &Map, countries: &[i64]) -> HashMap<i64, Vec<HashSet<i64>>> {
    let mut result = HashMap::new();
    for &id in countries {
        let mut sets = vec![HashSet::new(); DIPLOMACY_KEYS.len()];
        let c = get_int(country_map, id).unwrap();
        if let Some(rm) = c.get("relations_manager").filter(|v| v.map().is_some()) {
            let relations: Vec<&Value> = match rm.get("relation") {
                Some(Value::List(l)) => l.iter().collect(),
                Some(v) => vec![v],
                None => vec![],
            };
            for r in relations {
                if r.map().is_none() {
                    continue;
                }
                if let Some(target) = r.get("country").and_then(|v| v.int()) {
                    for (i, (_, _, key)) in DIPLOMACY_KEYS.iter().enumerate() {
                        if r.get(key).and_then(|v| v.str()) == Some("yes") {
                            sets[i].insert(target);
                        }
                    }
                }
            }
        }
        result.insert(id, sets);
    }
    result
}

/// SensorLinkProcessor: country -> countries it has a sensor link with.
fn sensor_links(gs: &Map, countries: &[i64]) -> HashMap<i64, HashSet<i64>> {
    let mut links: HashMap<i64, HashSet<i64>> = countries.iter().map(|c| (*c, HashSet::new())).collect();
    let Some(deals) = gs.get("trade_deal").and_then(|v| v.map()) else { return links };
    for deal in deals.values() {
        let (Some(first), Some(second)) = (deal.get("first"), deal.get("second")) else { continue };
        let (Some(a), Some(b)) = (first.get("country").and_then(|v| v.int()), second.get("country").and_then(|v| v.int())) else { continue };
        if second.get("sensor_link").and_then(|v| v.str()) == Some("yes") {
            links.entry(a).or_default().insert(b);
        }
    }
    links
}

const RESOURCES: &[&str] = &[
    "energy", "minerals", "alloys", "consumer_goods", "food", "trade", "unity", "influence",
    "physics_research", "society_research", "engineering_research", "biomass",
];

/// CountryDataProcessor
#[allow(clippy::too_many_arguments)]
fn import_country_data(
    tx: &Transaction,
    cache: &mut GameCache,
    country_map: &Map,
    countries: &[i64],
    player: Option<i64>,
    date: i64,
    gamestate_id: i64,
    diplomacy: &HashMap<i64, Vec<HashSet<i64>>>,
    sensor_links: &HashMap<i64, HashSet<i64>>,
    systems_per_owner: &HashMap<i64, usize>,
) -> rusqlite::Result<()> {
    let mut insert_cd = tx.prepare_cached(
        "INSERT INTO country_data (country_id, game_state_id, date, victory_rank, victory_score, economy_power, tech_power, military_power, fleet_size, empire_size, empire_cohesion, tech_count, owned_planets, controlled_systems, net_energy, net_minerals, net_alloys, net_consumer_goods, net_food, net_unity, net_influence, net_physics_research, net_society_research, net_engineering_research, net_trade, net_biomass, ship_count_frigate, ship_count_corvette, ship_count_destroyer, ship_count_cruiser, ship_count_battleship, ship_count_titan, ship_count_colossus, attitude_towards_player, has_embassy_with_player, has_research_agreement_with_player, has_sensor_link_with_player, has_rivalry_with_player, has_defensive_pact_with_player, has_migration_treaty_with_player, has_federation_with_player, has_non_aggression_pact_with_player, has_closed_borders_with_player, has_communications_with_player, has_commercial_pact_with_player, is_player_neighbor, has_galactic_market_access) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, 0, 0, 0, 0, 0, 0, 0, ?27, ?28, ?29, ?30, ?31, ?32, ?33, ?34, ?35, ?36, ?37, ?38, ?39, ?40)",
    )?;
    let mut insert_budget = tx.prepare_cached(
        "INSERT INTO budget_item (country_data_id, budget_item_description_id, net_energy, net_minerals, net_food, net_alloys, net_consumer_goods, net_trade, net_volatile_motes, net_exotic_gases, net_rare_crystals, net_living_metal, net_zro, net_dark_matter, net_nanites, net_minor_artifacts, net_astral_threads, net_biomass, net_physics_research, net_society_research, net_engineering_research, net_unity, net_influence) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23)",
    )?;
    let mut insert_description = tx.prepare_cached("INSERT INTO shared_description (text) VALUES (?1)")?;
    let mut set_first_contact = tx.prepare_cached("UPDATE country SET first_player_contact_date = ?1 WHERE country_id = ?2")?;

    for &id in countries {
        let c = get_int(country_map, id).unwrap();
        let row = &cache.countries[&id];
        let num = |k: &str| c.get(k).and_then(|v| v.number()).unwrap_or(0.0);
        let has_sensor_link = row.is_player
            || player.and_then(|p| sensor_links.get(&p)).map(|s| s.contains(&id)).unwrap_or(false);
        let attitude = if row.is_player { "is_player" } else { attitude_towards(c, player) };
        let market_access = c.get("flags").map(|f| f.py_contains_str("has_market_access")).unwrap_or(false);
        let diplo: Vec<bool> = diplomacy[&id].iter().map(|s| player.map(|p| s.contains(&p)).unwrap_or(false)).collect();
        let tech_count = c.get("tech_status").and_then(|t| t.get("technology")).map(|v| v.py_len()).unwrap_or(0);
        let owned_planets = c.get("owned_planets").map(|v| v.py_len()).unwrap_or(0);
        let controlled = systems_per_owner.get(&id).copied().unwrap_or(0);

        // _extract_country_economy: totals and (real countries only) one budget item per line
        let mut totals = [0.0f64; 12];
        let mut items: Vec<(&str, [f64; 12], &Value)> = Vec::new();
        if let Some(Value::Map(budget)) = c.get("budget").and_then(|b| b.get("current_month")).and_then(|m| m.get("balance")) {
            for (name, values) in budget.iter() {
                if *name == "none" || !values.py_truthy() {
                    continue;
                }
                let mut res = [0.0f64; 12];
                for (i, r) in RESOURCES.iter().enumerate() {
                    if let Some(v) = values.get(r) {
                        // _check_returned_number
                        res[i] = match v {
                            Value::Int(_) | Value::Float(_) => v.number().unwrap(),
                            Value::List(l) => l.first().and_then(|x| x.number()).unwrap_or(0.0),
                            _ => 0.0,
                        };
                    }
                }
                for i in 0..12 {
                    totals[i] += res[i];
                }
                items.push((name, res, values));
            }
        }
        let r = |name: &str, a: &[f64; 12]| a[RESOURCES.iter().position(|x| *x == name).unwrap()];
        insert_cd.execute(params![
            row.db_id, gamestate_id, date,
            c.get("victory_rank").and_then(|v| v.number()).map(|x| x as i64).unwrap_or(0),
            num("victory_score"), num("economy_power"), num("tech_power"), num("military_power"),
            num("fleet_size"), num("empire_size"), num("empire_cohesion"),
            tech_count as i64, owned_planets as i64, controlled as i64,
            r("energy", &totals), r("minerals", &totals), r("alloys", &totals), r("consumer_goods", &totals),
            r("food", &totals), r("unity", &totals), r("influence", &totals), r("physics_research", &totals),
            r("society_research", &totals), r("engineering_research", &totals), r("trade", &totals), r("biomass", &totals),
            attitude, diplo[0], diplo[1], has_sensor_link, diplo[2], diplo[3], diplo[4], diplo[5], diplo[6],
            diplo[7], diplo[8], diplo[9], diplo[10], market_access,
        ])?;
        let country_data_id = tx.last_insert_rowid();

        if is_real_country(row.country_type.as_deref()) {
            for (name, res, values) in &items {
                let description_id = match cache.descriptions.get(*name) {
                    Some(id) => *id,
                    None => {
                        insert_description.execute([name])?;
                        let id = tx.last_insert_rowid();
                        cache.descriptions.insert(name.to_string(), id);
                        id
                    }
                };
                let extra = |k: &str| values.get(k).and_then(|v| v.number()).unwrap_or(0.0);
                // save_format.get_budget_value: strategic resources may carry an "sr_" prefix
                let sr = |k: &str| values.get(&format!("sr_{k}")).or_else(|| values.get(k)).and_then(|v| v.number()).unwrap_or(0.0);
                insert_budget.execute(params![
                    country_data_id, description_id,
                    r("energy", res), r("minerals", res), r("food", res), r("alloys", res), r("consumer_goods", res), r("trade", res),
                    extra("volatile_motes"), extra("exotic_gases"), extra("rare_crystals"),
                    sr("living_metal"), sr("zro"), sr("dark_matter"),
                    extra("nanites"), extra("minor_artifacts"), extra("astral_threads"), extra("biomass"),
                    r("physics_research", res), r("society_research", res), r("engineering_research", res),
                    r("unity", res), r("influence", res),
                ])?;
            }
        }

        let row = cache.countries.get_mut(&id).unwrap();
        if row.first_player_contact_date.is_none() && diplo[8] {
            set_first_contact.execute(params![date, row.db_id])?;
            row.first_player_contact_date = Some(date);
        }
    }
    Ok(())
}

/// CountryDataProcessor._extract_ai_attitude_towards_player
fn attitude_towards<'a>(c: &Value<'a>, player: Option<i64>) -> &'static str {
    let Some(ai) = c.get("ai").filter(|v| v.map().is_some()) else { return "unknown" };
    let mut found: Option<&str> = None;
    if let Some(attitudes) = ai.get("attitude") {
        let items: Vec<&Value> = match attitudes {
            Value::List(l) => l.iter().collect(),
            Value::Map(_) => vec![], // iterating a dict yields its keys, never dicts
            _ => vec![],
        };
        for a in items {
            if a.map().is_none() {
                continue;
            }
            if player.is_some() && a.get("country").and_then(|v| v.int()) == player {
                found = a.get("attitude").and_then(|v| v.str());
                break;
            }
        }
    }
    found.and_then(|f| ATTITUDES.iter().find(|x| **x == f).copied()).unwrap_or("unknown")
}
