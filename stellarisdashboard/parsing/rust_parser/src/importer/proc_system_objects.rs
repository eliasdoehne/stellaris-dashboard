//! Starbases, stations and megastructures, with the time during which each of them was as described.

use rusqlite::{Connection, Result as SqlResult};
use rustc_hash::FxHashMap;

use crate::importer::extract_full::SaveData;
use crate::importer::proc_core::{get_or_add_desc, sorted_keys, SaveContext};
use crate::importer::sql::{insert, update};
use crate::importer::state::{CampaignState, SystemObject};

const STARBASE: &str = "starbase";
const STATION: &str = "station";
const MEGASTRUCTURE: &str = "megastructure";
pub const KINDS: [&str; 3] = [STARBASE, STATION, MEGASTRUCTURE];

pub fn proc_system_objects(
    state: &mut CampaignState,
    save: &SaveData<'_>,
    ctx: &SaveContext<'_>,
    db: &Connection,
) -> SqlResult<()> {
    if state.prev_date > Some(ctx.today) {
        return Ok(()); // an older save says nothing about the open rows
    }
    let current = collect_objects(state, save, ctx, db)?;

    for key in sorted_keys(&state.system_objects) {
        if current.get(&key) != Some(&state.system_objects[&key].1) {
            let (row_id, _) = state.system_objects.remove(&key).unwrap();
            update!(db, system_object where system_object_id = row_id, { end_date_days: ctx.today })?;
        }
    }
    for key in sorted_keys(&current) {
        if state.system_objects.contains_key(&key) {
            continue;
        }
        let object = current[&key].clone();
        state.ids.system_object += 1;
        let row_id = state.ids.system_object;
        insert!(db, system_object {
            system_object_id: row_id,
            system_id: object.system_db_id,
            planet_id: object.planet_db_id,
            country_id: object.country_db_id,
            kind: key.0,
            object_id_in_game: key.1,
            description_id: object.description_id,
            coordinate_x: object.x,
            coordinate_y: object.y,
            // those of the first save are older than it
            start_date_days: state.prev_date.and(Some(ctx.today)),
        })?;
        state.system_objects.insert(key, (row_id, object));
    }
    Ok(())
}

/// The objects of the save, by kind and in-game ID.
fn collect_objects(
    state: &mut CampaignState,
    save: &SaveData<'_>,
    ctx: &SaveContext<'_>,
    db: &Connection,
) -> SqlResult<FxHashMap<(&'static str, i64), SystemObject>> {
    let mut objects = FxHashMap::default();
    let owner_of_fleet = |state: &CampaignState, fleet: Option<i64>| {
        let country = ctx.fleet_owner.get(&fleet?)?;
        Some(state.countries.get(country)?.db_id)
    };

    for id in sorted_keys(&save.starbases) {
        let starbase = &save.starbases[&id];
        // arkships move, and are among the planets as colonies
        if starbase.level.is_empty() || starbase.level.contains("arkship") {
            continue;
        }
        let Some(ship) = starbase.station.and_then(|ship| save.ships.get(&ship)) else {
            continue;
        };
        let Some(system_db_id) = ship.coord_origin.and_then(|s| state.systems.get(&s)).map(|s| s.db_id) else {
            continue;
        };
        let description = [
            starbase.level,
            starbase.focus,
            &starbase.modules.join(","),
            &starbase.buildings.join(","),
        ]
        .join("|");
        let object = SystemObject {
            system_db_id,
            planet_db_id: None,
            country_db_id: owner_of_fleet(state, ship.fleet),
            description_id: get_or_add_desc(state, db, &description)?,
            x: ship.x,
            y: ship.y,
        };
        objects.insert((STARBASE, id), object);
    }

    for planet_id in sorted_keys(&save.planets) {
        let planet = &save.planets[&planet_id];
        let Some(fleet_id) = planet.station_fleet else {
            continue;
        };
        let ship_size = ctx
            .fleet_map
            .get(&fleet_id)
            .and_then(|fleet| save.ships.get(fleet.ships.first()?))
            .and_then(|ship| save.ship_designs.get(&ship.design_id?)?.first());
        let (Some(ship_size), Some(planet_state)) = (ship_size, state.planets.get(&planet_id)) else {
            continue;
        };
        let (planet_db_id, Some(system_db_id)) = (planet_state.db_id, planet_state.system_db_id) else {
            continue;
        };
        let object = SystemObject {
            system_db_id,
            planet_db_id: Some(planet_db_id),
            country_db_id: owner_of_fleet(state, Some(fleet_id)),
            description_id: get_or_add_desc(state, db, ship_size)?,
            x: planet.place.x,
            y: planet.place.y,
        };
        objects.insert((STATION, fleet_id), object);
    }

    for id in sorted_keys(&save.megastructures) {
        let structure = &save.megastructures[&id];
        let Some(system) = structure.coord_origin.and_then(|s| state.systems.get(&s)) else {
            continue;
        };
        let object = SystemObject {
            system_db_id: system.db_id,
            planet_db_id: structure.planet.and_then(|p| state.planets.get(&p)).map(|p| p.db_id),
            country_db_id: structure.owner.and_then(|c| state.countries.get(&c)).map(|c| c.db_id),
            description_id: get_or_add_desc(state, db, structure.mtype)?,
            x: structure.x,
            y: structure.y,
        };
        objects.insert((MEGASTRUCTURE, id), object);
    }
    Ok(objects)
}
