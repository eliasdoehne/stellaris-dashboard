//! Evolved Schema v2 SQLite sink (`V2SqliteSink`).
//!
//! Stores 100% of the exact same campaign data as Compat v1, using `STRICT`, `WITHOUT ROWID`
//! clustered time-series tables, sparse `budget_entry` (skipping zero values), bitpacked flags,
//! packed ship arrays, integer enum IDs, and 9 composite indexes instead of 70 single-column ones.

use rusqlite::{params, Connection, Result as SqlResult};

use crate::clausewitz_json::{attitude_id, event_type_to_id};
use crate::sink::{BudgetItemRow, CountryDataRow, DbSink, HistoricalEventRow};

pub struct V2SqliteSink<'a> {
    conn: &'a Connection,
}

impl<'a> V2SqliteSink<'a> {
    pub fn new(conn: &'a Connection) -> Self {
        Self { conn }
    }
}

#[inline]
fn pack_ships(sh: [i64; 7]) -> [u8; 28] {
    let mut out = [0u8; 28];
    for (i, &v) in sh.iter().enumerate() {
        let bytes = (v as u32).to_le_bytes();
        out[i * 4..i * 4 + 4].copy_from_slice(&bytes);
    }
    out
}

#[inline]
fn storyline_type_id(s: &str) -> i64 {
    match s {
        "first_contact" => 1,
        "situation" => 2,
        "dig_site" => 3,
        "astral_rift" => 4,
        _ => 0,
    }
}

#[inline]
fn storyline_state_id(s: &str) -> i64 {
    match s {
        "active" => 1,
        "paused" => 2,
        "completed" => 3,
        "failed" => 4,
        "abandoned" => 5,
        _ => 0,
    }
}

#[inline]
fn war_outcome_id(s: &str) -> i64 {
    match s {
        "in_progress" => 0,
        "truce" => 1,
        "resolution_unknown" => 2,
        "attacker_victory" => 3,
        "defender_victory" => 4,
        _ => 2,
    }
}

#[inline]
fn combat_type_id(s: &str) -> i64 {
    match s {
        "ships" => 0,
        "armies" => 1,
        _ => 2,
    }
}

impl<'a> DbSink for V2SqliteSink<'a> {
    fn insert_game(
        &mut self,
        id: i64,
        name: &str,
        player_name: &str,
        template: &str,
        shape: &str,
        difficulty: &str,
        updated: &str,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT INTO game (game_id, game_name, player_country_name, galaxy_template, galaxy_shape, difficulty, last_updated) VALUES (?1,?2,?3,?4,?5,?6,?7)",
        )?;
        s.execute(params![id, name, player_name, template, shape, difficulty, updated])?;
        Ok(())
    }

    fn update_game_updated(&mut self, id: i64, updated: &str) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("UPDATE game SET last_updated=?2 WHERE game_id=?1")?;
        s.execute(params![id, updated])?;
        Ok(())
    }

    fn insert_gamestate(&mut self, _id: i64, _game_id: i64, date: i64) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("INSERT OR IGNORE INTO gamestate (date) VALUES (?1)")?;
        s.execute(params![date])?;
        Ok(())
    }

    fn insert_shared_description(&mut self, id: i64, text: &str) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("INSERT INTO str_pool (id, text) VALUES (?1,?2)")?;
        s.execute(params![id, text])?;
        Ok(())
    }

    fn insert_system(
        &mut self,
        id: i64,
        _game_id: i64,
        _ingame_id: i64,
        name: &str,
        star_class: &str,
        x: f64,
        y: f64,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT INTO system (system_id, country_id, name, star_class, x, y) VALUES (?1,NULL,?2,?3,?4,?5)",
        )?;
        s.execute(params![id, name, star_class, x, y])?;
        Ok(())
    }

    fn update_system_name(&mut self, id: i64, name: &str) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("UPDATE system SET name=?2 WHERE system_id=?1")?;
        s.execute(params![id, name])?;
        Ok(())
    }

    fn update_system_country(&mut self, id: i64, country_id: Option<i64>) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("UPDATE system SET country_id=?2 WHERE system_id=?1")?;
        s.execute(params![id, country_id])?;
        Ok(())
    }

    fn insert_hyperlane(&mut self, _id: i64, s1: i64, s2: i64) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT OR IGNORE INTO hyperlane (system_one_id, system_two_id) VALUES (?1,?2)",
        )?;
        s.execute(params![s1, s2])?;
        Ok(())
    }

    fn delete_all_bypasses(&mut self) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached("DELETE FROM bypass")?;
        s.execute([])?;
        Ok(())
    }

    fn insert_bypass(
        &mut self,
        _id: i64,
        system_id: i64,
        desc_id: i64,
        network_id: i64,
        is_active: bool,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT OR REPLACE INTO bypass (system_id, network_id, type_id, is_active) VALUES (?1,?2,?3,?4)",
        )?;
        s.execute(params![system_id, network_id, desc_id, is_active as i64])?;
        Ok(())
    }

    fn insert_country(
        &mut self,
        id: i64,
        _game_id: i64,
        _ingame_id: i64,
        is_player: bool,
        is_other_player: bool,
        name: &str,
        first_contact: Option<i64>,
        ctype: Option<&str>,
        pcolor: &str,
        scolor: &str,
        origin: Option<&str>,
    ) -> SqlResult<()> {
        let flags = (is_player as i64) | ((is_other_player as i64) << 1);
        let mut s = self.conn.prepare_cached(
            "INSERT INTO country (country_id, capital_planet_id, ruler_id, flags, country_name, first_player_contact_date, country_type, primary_color, secondary_color, origin, pre_ftl_age, crisis_level) VALUES (?1,NULL,NULL,?2,?3,?4,?5,?6,?7,?8,NULL,NULL)",
        )?;
        s.execute(params![id, flags, name, first_contact, ctype, pcolor, scolor, origin])?;
        Ok(())
    }

    fn update_country_basics(
        &mut self,
        id: i64,
        name: &str,
        ctype: Option<&str>,
        pcolor: &str,
        scolor: &str,
        origin: Option<&str>,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "UPDATE country SET country_name=?2, country_type=?3, primary_color=?4, secondary_color=?5, origin=?6 WHERE country_id=?1",
        )?;
        s.execute(params![id, name, ctype, pcolor, scolor, origin])?;
        Ok(())
    }

    fn update_country_contact(&mut self, id: i64, date: i64) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("UPDATE country SET first_player_contact_date=?2 WHERE country_id=?1")?;
        s.execute(params![id, date])?;
        Ok(())
    }

    fn update_country_capital(&mut self, id: i64, planet_id: Option<i64>) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("UPDATE country SET capital_planet_id=?2 WHERE country_id=?1")?;
        s.execute(params![id, planet_id])?;
        Ok(())
    }

    fn update_country_ruler(&mut self, id: i64, ruler_id: Option<i64>) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("UPDATE country SET ruler_id=?2 WHERE country_id=?1")?;
        s.execute(params![id, ruler_id])?;
        Ok(())
    }

    fn update_country_pre_ftl(&mut self, id: i64, age: &str) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("UPDATE country SET pre_ftl_age=?2 WHERE country_id=?1")?;
        s.execute(params![id, age])?;
        Ok(())
    }

    fn update_country_crisis_level(&mut self, id: i64, level: i64) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("UPDATE country SET crisis_level=?2 WHERE country_id=?1")?;
        s.execute(params![id, level])?;
        Ok(())
    }

    fn insert_system_ownership(
        &mut self,
        _id: i64,
        system_id: i64,
        owner_id: i64,
        start: i64,
        end: i64,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT OR REPLACE INTO system_ownership (system_id, start_date, end_date, owner_country_id) VALUES (?1,?2,?3,?4)",
        )?;
        s.execute(params![system_id, start, end, owner_id])?;
        Ok(())
    }

    fn update_system_ownership_end(&mut self, _id: i64, system_id: i64, start: i64, end: i64) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "UPDATE system_ownership SET end_date=?3 WHERE system_id=?1 AND start_date=?2",
        )?;
        s.execute(params![system_id, start, end])?;
        Ok(())
    }

    fn insert_country_data(&mut self, r: &CountryDataRow<'_>) -> SqlResult<()> {
        let ships_blob = pack_ships(r.ships);
        let mut s = self.conn.prepare_cached(
            "INSERT INTO country_data (country_id, date, victory_rank, victory_score, economy_power, tech_power, military_power, fleet_size, empire_size, empire_cohesion, tech_count, owned_planets, controlled_systems, net_energy, net_minerals, net_alloys, net_consumer_goods, net_food, net_unity, net_influence, net_physics_research, net_society_research, net_engineering_research, net_trade, net_biomass, ships_packed, attitude_id, player_diplo_mask) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24,?25,?26,?27,?28)",
        )?;
        s.execute(params![
            r.country_id,
            r.date,
            r.victory_rank,
            r.victory_score,
            r.economy_power,
            r.tech_power,
            r.military_power,
            r.fleet_size,
            r.empire_size,
            r.empire_cohesion,
            r.tech_count,
            r.owned_planets,
            r.controlled_systems,
            r.net_energy,
            r.net_minerals,
            r.net_alloys,
            r.net_consumer_goods,
            r.net_food,
            r.net_unity,
            r.net_influence,
            r.net_physics_research,
            r.net_society_research,
            r.net_engineering_research,
            r.net_trade,
            r.net_biomass,
            &ships_blob[..],
            attitude_id(r.attitude),
            r.player_diplo_mask as i64,
        ])?;
        Ok(())
    }

    fn update_country_data_ships(
        &mut self,
        _country_data_id: i64,
        country_id: i64,
        date: i64,
        ships: [i64; 7],
    ) -> SqlResult<()> {
        let ships_blob = pack_ships(ships);
        let mut s = self.conn.prepare_cached(
            "UPDATE country_data SET ships_packed=?3 WHERE country_id=?1 AND date=?2",
        )?;
        s.execute(params![country_id, date, &ships_blob[..]])?;
        Ok(())
    }

    fn insert_budget_item(&mut self, r: &BudgetItemRow) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT OR REPLACE INTO budget_entry (country_id, date, cat_id, res_id, val) VALUES (?1,?2,?3,?4,?5)",
        )?;
        for (res_id, &val) in r.vals.iter().enumerate() {
            if val != 0.0 {
                s.execute(params![r.country_id, r.date, r.desc_id, res_id as i64, val])?;
            }
        }
        Ok(())
    }

    fn upsert_diplomatic_relation(
        &mut self,
        _id: i64,
        _is_new: bool,
        country_id: i64,
        target_country_id: i64,
        flags: u16,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT OR REPLACE INTO diplomatic_relation (country_id, target_country_id, flags_mask) VALUES (?1,?2,?3)",
        )?;
        s.execute(params![country_id, target_country_id, flags as i64])?;
        Ok(())
    }

    fn insert_galactic_market(
        &mut self,
        _id: i64,
        _gamestate_id: i64,
        date: i64,
        resource_idx: i64,
        avail: i64,
        fluct: f64,
        bought: f64,
        sold: f64,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT INTO galactic_market_resource (date, resource_index, availability, fluctuation, bought, sold) VALUES (?1,?2,?3,?4,?5,?6)",
        )?;
        s.execute(params![date, resource_idx, avail, fluct, bought, sold])?;
        Ok(())
    }

    fn insert_internal_market(
        &mut self,
        _id: i64,
        _country_data_id: i64,
        country_id: i64,
        date: i64,
        desc_id: i64,
        fluct: f64,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT OR REPLACE INTO internal_market_resource (country_id, date, resource_id, fluctuation) VALUES (?1,?2,?3,?4)",
        )?;
        s.execute(params![country_id, date, desc_id, fluct])?;
        Ok(())
    }

    fn insert_species(
        &mut self,
        id: i64,
        _game_id: i64,
        _ingame_id: i64,
        home_planet_id: i64,
        name: &str,
        class: &str,
        parent_id: i64,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT INTO species (species_id, home_planet_id, parent_species_id, name, species_class) VALUES (?1,?2,?3,?4,?5)",
        )?;
        s.execute(params![id, home_planet_id, parent_id, name, class])?;
        Ok(())
    }

    fn insert_species_trait(&mut self, _id: i64, species_id: i64, desc_id: i64) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT OR IGNORE INTO species_trait (species_id, trait_id) VALUES (?1,?2)",
        )?;
        s.execute(params![species_id, desc_id])?;
        Ok(())
    }

    fn insert_planet(
        &mut self,
        id: i64,
        _ingame_id: i64,
        system_id: Option<i64>,
        name: &str,
        class: Option<&str>,
        colonized: Option<i64>,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT INTO planet (planet_id, system_id, name, planet_class, colonized_date, districts_hash, deposits_hash, buildings_hash, modifiers_hash) VALUES (?1,?2,?3,?4,?5,NULL,NULL,NULL,NULL)",
        )?;
        s.execute(params![id, system_id, name, class, colonized])?;
        Ok(())
    }

    fn update_planet_system(&mut self, id: i64, system_id: i64) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("UPDATE planet SET system_id=?2 WHERE planet_id=?1")?;
        s.execute(params![id, system_id])?;
        Ok(())
    }

    fn update_planet_hashes(
        &mut self,
        id: i64,
        dh: Option<i64>,
        deph: Option<i64>,
        bh: Option<i64>,
        mh: Option<i64>,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "UPDATE planet SET districts_hash=?2, deposits_hash=?3, buildings_hash=?4, modifiers_hash=?5 WHERE planet_id=?1",
        )?;
        s.execute(params![id, dh, deph, bh, mh])?;
        Ok(())
    }

    fn update_planet_colonized(&mut self, id: i64, date: i64) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("UPDATE planet SET colonized_date=?2 WHERE planet_id=?1")?;
        s.execute(params![id, date])?;
        Ok(())
    }

    fn update_planet_name_class(&mut self, id: i64, name: &str, class: Option<&str>) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("UPDATE planet SET name=?2, planet_class=?3 WHERE planet_id=?1")?;
        s.execute(params![id, name, class])?;
        Ok(())
    }

    fn insert_planet_countable(&mut self, kind: u8, _id: i64, planet_id: i64, desc_id: i64, count: i64) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT OR REPLACE INTO planet_entity (planet_id, kind, desc_id, val) VALUES (?1,?2,?3,?4)",
        )?;
        s.execute(params![planet_id, kind as i64, desc_id, count])?;
        Ok(())
    }

    fn update_planet_countable(&mut self, kind: u8, _id: i64, planet_id: i64, desc_id: i64, count: i64) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "UPDATE planet_entity SET val=?4 WHERE planet_id=?1 AND kind=?2 AND desc_id=?3",
        )?;
        s.execute(params![planet_id, kind as i64, desc_id, count])?;
        Ok(())
    }

    fn insert_planet_modifier(&mut self, _id: i64, planet_id: i64, desc_id: i64, expiry: Option<i64>) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT OR REPLACE INTO planet_entity (planet_id, kind, desc_id, val) VALUES (?1,3,?2,?3)",
        )?;
        s.execute(params![planet_id, desc_id, expiry])?;
        Ok(())
    }

    fn update_planet_modifier(&mut self, _id: i64, planet_id: i64, desc_id: i64, expiry: Option<i64>) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "UPDATE planet_entity SET val=?3 WHERE planet_id=?1 AND kind=3 AND desc_id=?2",
        )?;
        s.execute(params![planet_id, desc_id, expiry])?;
        Ok(())
    }

    fn delete_planet_modifier(&mut self, _id: i64, planet_id: i64, desc_id: i64) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "DELETE FROM planet_entity WHERE planet_id=?1 AND kind=3 AND desc_id=?2",
        )?;
        s.execute(params![planet_id, desc_id])?;
        Ok(())
    }

    fn insert_fleet(&mut self, id: i64, _ingame_id: i64, is_civ: bool, name: &str) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT INTO fleet (fleet_id, is_civilian, name) VALUES (?1,?2,?3)",
        )?;
        s.execute(params![id, is_civ as i64, name])?;
        Ok(())
    }

    fn update_fleet_name(&mut self, id: i64, name: &str) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("UPDATE fleet SET name=?2 WHERE fleet_id=?1")?;
        s.execute(params![id, name])?;
        Ok(())
    }

    fn insert_leader(
        &mut self,
        id: i64,
        _game_id: i64,
        country_id: Option<i64>,
        _ingame_id: i64,
        first_name: &str,
        creator_id: Option<i64>,
        planet_id: Option<i64>,
        ethic: &str,
        job: Option<&str>,
        species_id: Option<i64>,
        leader_class: &str,
        gender: &str,
        last_level: i64,
        subclass: &str,
        traits: &str,
        date_hired: i64,
        date_born: i64,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT INTO leader (leader_id, country_id, creator_id, planet_id, species_id, fleet_id, first_name, leader_class, gender, ethic, job, subclass, traits, last_level, date_hired, date_born, last_date, is_active) VALUES (?1,?2,?3,?4,?5,NULL,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,NULL,1)",
        )?;
        s.execute(params![
            id, country_id, creator_id, planet_id, species_id, first_name, leader_class,
            gender, ethic, job, subclass, traits, last_level, date_hired, date_born
        ])?;
        Ok(())
    }

    fn update_leader_attrs(
        &mut self,
        id: i64,
        country_id: Option<i64>,
        first_name: &str,
        ethic: &str,
        species_id: Option<i64>,
        leader_class: &str,
        gender: &str,
        last_level: i64,
        subclass: &str,
        traits: &str,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "UPDATE leader SET country_id=?2, first_name=?3, ethic=?4, species_id=?5, leader_class=?6, gender=?7, last_level=?8, subclass=?9, traits=?10 WHERE leader_id=?1",
        )?;
        s.execute(params![
            id, country_id, first_name, ethic, species_id, leader_class, gender, last_level, subclass, traits
        ])?;
        Ok(())
    }

    fn update_leader_inactive(&mut self, id: i64, last_date: i64) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("UPDATE leader SET is_active=0, last_date=?2 WHERE leader_id=?1")?;
        s.execute(params![id, last_date])?;
        Ok(())
    }

    fn update_leader_fleet(&mut self, id: i64, fleet_id: Option<i64>) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("UPDATE leader SET fleet_id=?2 WHERE leader_id=?1")?;
        s.execute(params![id, fleet_id])?;
        Ok(())
    }

    fn insert_tradition(&mut self, _id: i64, country_id: i64, desc_id: i64) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT OR IGNORE INTO country_unlock (country_id, kind, name_id, status) VALUES (?1,0,?2,1)",
        )?;
        s.execute(params![country_id, desc_id])?;
        Ok(())
    }

    fn insert_ascension_perk(&mut self, _id: i64, country_id: i64, desc_id: i64) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT OR IGNORE INTO country_unlock (country_id, kind, name_id, status) VALUES (?1,1,?2,1)",
        )?;
        s.execute(params![country_id, desc_id])?;
        Ok(())
    }

    fn insert_council_agenda(&mut self, id: i64, country_id: i64, start: i64, name_id: i64) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT INTO council_agenda (agenda_id, country_id, name_id, start_date, launch_date, cooldown_date, is_resolved) VALUES (?1,?2,?3,?4,NULL,NULL,0)",
        )?;
        s.execute(params![id, country_id, name_id, start])?;
        Ok(())
    }

    fn resolve_council_agenda(
        &mut self,
        id: i64,
        launch: Option<i64>,
        cooldown: Option<i64>,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "UPDATE council_agenda SET is_resolved=1, launch_date=?2, cooldown_date=?3 WHERE agenda_id=?1",
        )?;
        s.execute(params![id, launch, cooldown])?;
        Ok(())
    }

    fn insert_government(
        &mut self,
        id: i64,
        country_id: i64,
        start: i64,
        end: i64,
        name: &str,
        gov_type: &str,
        personality: &str,
        authority: &str,
        ethics: &[String],
        civics: &[String],
    ) -> SqlResult<()> {
        let ethics_s = ethics.join("|");
        let civics_s = civics.join("|");
        let mut s = self.conn.prepare_cached(
            "INSERT INTO government (gov_id, country_id, start_date, end_date, gov_name, gov_type, personality, authority, ethics, civics) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
        )?;
        s.execute(params![id, country_id, start, end, name, gov_type, personality, authority, ethics_s, civics_s])?;
        Ok(())
    }

    fn update_government_end(&mut self, id: i64, end: i64) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("UPDATE government SET end_date=?2 WHERE gov_id=?1")?;
        s.execute(params![id, end])?;
        Ok(())
    }

    fn insert_policy(
        &mut self,
        id: i64,
        country_id: i64,
        date: i64,
        name_id: i64,
        selected_id: i64,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT INTO policy (policy_id, country_id, policy_name_id, selected_id, policy_date, is_active) VALUES (?1,?2,?3,?4,?5,1)",
        )?;
        s.execute(params![id, country_id, name_id, selected_id, date])?;
        Ok(())
    }

    fn deactivate_policy(&mut self, id: i64) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("UPDATE policy SET is_active=0 WHERE policy_id=?1")?;
        s.execute(params![id])?;
        Ok(())
    }

    fn insert_faction(
        &mut self,
        id: i64,
        country_id: i64,
        name: &str,
        ingame_id: i64,
        type_desc_id: i64,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT INTO political_faction (faction_id, country_id, faction_id_in_game, faction_name, type_id) VALUES (?1,?2,?3,?4,?5)",
        )?;
        s.execute(params![id, country_id, ingame_id, name, type_desc_id])?;
        Ok(())
    }

    fn insert_federation(&mut self, id: i64, ingame_id: i64, name: &str, start: i64) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT INTO federation (federation_id, federation_id_in_game, name, start_date, end_date, federation_type, level) VALUES (?1,?2,?3,?4,NULL,NULL,NULL)",
        )?;
        s.execute(params![id, ingame_id, name, start])?;
        Ok(())
    }

    fn update_federation(
        &mut self,
        id: i64,
        name: &str,
        end: Option<i64>,
        fed_type: Option<&str>,
        level: Option<i64>,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "UPDATE federation SET name=?2, end_date=?3, federation_type=?4, level=?5 WHERE federation_id=?1",
        )?;
        s.execute(params![id, name, end, fed_type, level])?;
        Ok(())
    }

    fn insert_federation_membership(
        &mut self,
        _id: i64,
        fed_id: i64,
        country_id: i64,
        is_assoc: bool,
        start: i64,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT OR REPLACE INTO federation_membership (federation_id, country_id, start_date, end_date, is_associate) VALUES (?1,?2,?3,NULL,?4)",
        )?;
        s.execute(params![fed_id, country_id, start, is_assoc as i64])?;
        Ok(())
    }

    fn close_federation_membership(
        &mut self,
        _id: i64,
        fed_id: i64,
        country_id: i64,
        start: i64,
        end: i64,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "UPDATE federation_membership SET end_date=?4 WHERE federation_id=?1 AND country_id=?2 AND start_date=?3",
        )?;
        s.execute(params![fed_id, country_id, start, end])?;
        Ok(())
    }

    fn insert_technology(&mut self, _id: i64, country_id: i64, desc_id: i64, completed: bool) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT OR REPLACE INTO country_unlock (country_id, kind, name_id, status) VALUES (?1,2,?2,?3)",
        )?;
        s.execute(params![country_id, desc_id, completed as i64])?;
        Ok(())
    }

    fn complete_technology(&mut self, _id: i64, country_id: i64, desc_id: i64) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "UPDATE country_unlock SET status=1 WHERE country_id=?1 AND kind=2 AND name_id=?2",
        )?;
        s.execute(params![country_id, desc_id])?;
        Ok(())
    }

    fn insert_storyline(
        &mut self,
        id: i64,
        stype: &str,
        ingame_id: i64,
        title: Option<&str>,
        state: &str,
        outcome: Option<&str>,
        start: i64,
        end: Option<i64>,
        progress: Option<f64>,
        ppm: Option<f64>,
        country_id: Option<i64>,
        target_country_id: Option<i64>,
        leader_id: Option<i64>,
        system_id: Option<i64>,
        planet_id: Option<i64>,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT INTO storyline (storyline_id, storyline_type, storyline_id_in_game, title, state, outcome, start_date, end_date, progress, progress_per_month, country_id, target_country_id, leader_id, system_id, planet_id) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)",
        )?;
        s.execute(params![
            id, storyline_type_id(stype), ingame_id, title, storyline_state_id(state), outcome,
            start, end, progress, ppm, country_id, target_country_id, leader_id, system_id, planet_id
        ])?;
        Ok(())
    }

    fn update_storyline(
        &mut self,
        id: i64,
        state: &str,
        outcome: Option<&str>,
        start: i64,
        end: Option<i64>,
        progress: Option<f64>,
        ppm: Option<f64>,
        country_id: Option<i64>,
        leader_id: Option<i64>,
        system_id: Option<i64>,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "UPDATE storyline SET state=?2, outcome=?3, start_date=?4, end_date=?5, progress=?6, progress_per_month=?7, country_id=?8, leader_id=?9, system_id=?10 WHERE storyline_id=?1",
        )?;
        s.execute(params![
            id, storyline_state_id(state), outcome, start, end, progress, ppm, country_id, leader_id, system_id
        ])?;
        Ok(())
    }

    fn insert_war(
        &mut self,
        id: i64,
        _game_id: i64,
        ingame_id: i64,
        name: Option<&str>,
        start: i64,
        end: i64,
        awe: f64,
        dwe: f64,
        outcome: &str,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT INTO war (war_id, war_id_in_game, name, start_date, end_date, attacker_we, defender_we, outcome) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
        )?;
        s.execute(params![id, ingame_id, name, start, end, awe, dwe, war_outcome_id(outcome)])?;
        Ok(())
    }

    fn update_war(
        &mut self,
        id: i64,
        name: Option<&str>,
        end: i64,
        awe: f64,
        dwe: f64,
        outcome: &str,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "UPDATE war SET name=COALESCE(?2, name), end_date=?3, attacker_we=?4, defender_we=?5, outcome=?6 WHERE war_id=?1",
        )?;
        s.execute(params![id, name, end, awe, dwe, war_outcome_id(outcome)])?;
        Ok(())
    }

    fn insert_war_participant(
        &mut self,
        id: i64,
        war_id: i64,
        country_id: i64,
        caller_id: Option<i64>,
        is_attacker: bool,
        war_goal: Option<&str>,
        call_type: &str,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT INTO war_participant (war_participant_id, war_id, country_id, caller_country_id, is_attacker, war_goal, call_type) VALUES (?1,?2,?3,?4,?5,?6,?7)",
        )?;
        s.execute(params![id, war_id, country_id, caller_id, is_attacker as i64, war_goal, call_type])?;
        Ok(())
    }

    fn update_war_participant_goal(&mut self, id: i64, war_goal: &str) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "UPDATE war_participant SET war_goal=?2 WHERE war_participant_id=?1",
        )?;
        s.execute(params![id, war_goal])?;
        Ok(())
    }

    fn insert_combat(
        &mut self,
        id: i64,
        system_id: i64,
        planet_id: Option<i64>,
        war_id: i64,
        date: i64,
        attacker_victory: bool,
        awe: f64,
        dwe: f64,
        combat_type: &str,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT INTO combat (combat_id, war_id, system_id, planet_id, date, attacker_victory, attacker_we, defender_we, combat_type) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
        )?;
        s.execute(params![
            id, war_id, system_id, planet_id, date, attacker_victory as i64, awe, dwe, combat_type_id(combat_type)
        ])?;
        Ok(())
    }

    fn insert_combat_participant(
        &mut self,
        _id: i64,
        combat_id: i64,
        wp_id: i64,
        is_attacker: bool,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT OR IGNORE INTO combat_participant (combat_id, war_participant_id, is_attacker) VALUES (?1,?2,?3)",
        )?;
        s.execute(params![combat_id, wp_id, is_attacker as i64])?;
        Ok(())
    }

    fn insert_historical_event(&mut self, r: &HistoricalEventRow<'_>) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT INTO historical_event (event_id, event_type_id, start_date, end_date, is_known, country_id, target_country_id, leader_id, war_id, combat_id, system_id, planet_id, faction_id, fleet_id, federation_id, storyline_id, stage_index, desc_id) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18)",
        )?;
        s.execute(params![
            r.id, event_type_to_id(r.event_type), r.start_date_days, r.end_date_days,
            r.is_known as i64, r.country_id, r.target_country_id, r.leader_id,
            r.war_id, r.combat_id, r.system_id, r.planet_id, r.faction_id,
            r.fleet_id, r.federation_id, r.storyline_id, r.stage_index, r.description_id
        ])?;
        Ok(())
    }

    fn update_event_end(&mut self, id: i64, end: i64) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("UPDATE historical_event SET end_date=?2 WHERE event_id=?1")?;
        s.execute(params![id, end])?;
        Ok(())
    }

    fn update_event_end_and_known(&mut self, id: i64, end: i64, is_known: bool) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "UPDATE historical_event SET end_date=?2, is_known=?3 WHERE event_id=?1",
        )?;
        s.execute(params![id, end, is_known as i64])?;
        Ok(())
    }

    fn update_event_target(&mut self, id: i64, target_country_id: i64) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "UPDATE historical_event SET target_country_id=?2 WHERE event_id=?1",
        )?;
        s.execute(params![id, target_country_id])?;
        Ok(())
    }

    fn update_event_leader(&mut self, id: i64, leader_id: i64) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "UPDATE historical_event SET leader_id=?2 WHERE event_id=?1",
        )?;
        s.execute(params![id, leader_id])?;
        Ok(())
    }

    fn update_event_end_and_desc(&mut self, id: i64, end: i64, desc_id: i64) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "UPDATE historical_event SET end_date=?2, desc_id=?3 WHERE event_id=?1",
        )?;
        s.execute(params![id, end, desc_id])?;
        Ok(())
    }

    fn update_event_storyline(&mut self, id: i64, storyline_id: i64, stage_index: Option<i64>) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "UPDATE historical_event SET storyline_id=?2, stage_index=?3 WHERE event_id=?1",
        )?;
        s.execute(params![id, storyline_id, stage_index])?;
        Ok(())
    }

    fn update_event_fc(&mut self, id: i64, end: Option<i64>, desc_id: i64, leader_id: Option<i64>) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "UPDATE historical_event SET end_date=?2, desc_id=?3, leader_id=COALESCE(leader_id, ?4) WHERE event_id=?1",
        )?;
        s.execute(params![id, end, desc_id, leader_id])?;
        Ok(())
    }

    fn update_event_known_and_planet(&mut self, id: i64, end: i64, is_known: bool, planet_id: Option<i64>, system_id: Option<i64>) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "UPDATE historical_event SET end_date=?2, is_known=?3, planet_id=COALESCE(planet_id, ?4), system_id=COALESCE(system_id, ?5) WHERE event_id=?1",
        )?;
        s.execute(params![id, end, is_known as i64, planet_id, system_id])?;
        Ok(())
    }

    fn insert_planetstats(
        &mut self,
        _id: i64,
        _country_data_id: i64,
        country_id: i64,
        date: i64,
        planet_id: i64,
        pop_count: i64,
        happiness: f64,
        power: f64,
        crime: f64,
        free_amenities: f64,
        free_housing: f64,
        stability: f64,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT OR REPLACE INTO planetstats (country_id, date, planet_id, pop_count, happiness, power, crime, free_amenities, free_housing, stability) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
        )?;
        s.execute(params![
            country_id, date, planet_id, pop_count, happiness, power, crime,
            free_amenities, free_housing, stability
        ])?;
        Ok(())
    }

    fn insert_popstats(
        &mut self,
        dim: u8,
        _id: i64,
        _country_data_id: i64,
        country_id: i64,
        date: i64,
        key_id: i64,
        pop_count: i64,
        happiness: f64,
        power: f64,
        crime: f64,
        extra1: f64,
        extra2: f64,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT OR REPLACE INTO popstats_agg (country_id, date, dim, key_id, pop_count, happiness, power, crime, extra1, extra2) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
        )?;
        let (e1, e2) = if dim == 1 {
            (Some(extra1), Some(extra2))
        } else {
            (None, None)
        };
        s.execute(params![country_id, date, dim as i64, key_id, pop_count, happiness, power, crime, e1, e2])?;
        Ok(())
    }
}
