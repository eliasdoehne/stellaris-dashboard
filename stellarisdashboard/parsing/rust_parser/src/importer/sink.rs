//! Writes importer rows into the game database (tables of `schema.rs`) with cached prepared statements.

use rusqlite::{params, Connection, Result as SqlResult};

use crate::importer::extract_full::*;

pub struct CountryDataRow<'a> {
    pub id: i64,
    pub country_id: i64,
    pub gamestate_id: i64,
    pub date: i64,
    pub victory_rank: i64,
    pub victory_score: f64,
    pub economy_power: f64,
    pub tech_power: f64,
    pub military_power: f64,
    pub fleet_size: f64,
    pub empire_size: f64,
    pub empire_cohesion: f64,
    pub tech_count: i64,
    pub owned_planets: i64,
    pub controlled_systems: i64,
    pub net_energy: f64,
    pub net_minerals: f64,
    pub net_alloys: f64,
    pub net_consumer_goods: f64,
    pub net_food: f64,
    pub net_unity: f64,
    pub net_influence: f64,
    pub net_physics_research: f64,
    pub net_society_research: f64,
    pub net_engineering_research: f64,
    pub net_trade: f64,
    pub net_biomass: f64,
    pub ships: [i64; 7],
    pub attitude: &'a str,
    pub player_diplo_mask: u16, // bits 0..10 diplo, bit 11 sensor_link, bit 12 market_access
}

pub struct BudgetItemRow {
    pub id: i64,
    pub country_data_id: i64,
    pub desc_id: i64,
    pub vals: [f64; 21],
    // order: energy, minerals, food, alloys, consumer_goods, trade,
    //        volatile_motes, exotic_gases, rare_crystals, living_metal, zro, dark_matter,
    //        nanites, minor_artifacts, astral_threads, biomass,
    //        physics_research, society_research, engineering_research, unity, influence
}

#[derive(Default)]
pub struct HistoricalEventRow<'a> {
    pub id: i64,
    pub event_type: &'a str,
    pub start_date_days: i64,
    pub end_date_days: Option<i64>,
    pub is_known: bool,
    pub country_id: Option<i64>,
    pub leader_id: Option<i64>,
    pub war_id: Option<i64>,
    pub combat_id: Option<i64>,
    pub system_id: Option<i64>,
    pub planet_id: Option<i64>,
    pub faction_id: Option<i64>,
    pub description_id: Option<i64>,
    pub target_country_id: Option<i64>,
    pub fleet_id: Option<i64>,
    pub federation_id: Option<i64>,
    pub storyline_id: Option<i64>,
    pub stage_index: Option<i64>,
}

pub struct SqliteSink<'a> {
    conn: &'a Connection,
}

impl<'a> SqliteSink<'a> {
    pub fn new(conn: &'a Connection) -> Self {
        Self { conn }
    }

    pub fn insert_game(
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
            "INSERT INTO game (game_id, game_name, player_country_name, db_galaxy_template, db_galaxy_shape, db_difficulty, db_last_updated) VALUES (?1,?2,?3,?4,?5,?6,?7)",
        )?;
        s.execute(params![id, name, player_name, template, shape, difficulty, updated])?;
        Ok(())
    }

    pub fn update_game_updated(&mut self, id: i64, updated: &str) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("UPDATE game SET db_last_updated=?2 WHERE game_id=?1")?;
        s.execute(params![id, updated])?;
        Ok(())
    }

    pub fn insert_gamestate(&mut self, id: i64, game_id: i64, date: i64) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("INSERT INTO gamestate (gamestate_id, game_id, date) VALUES (?1,?2,?3)")?;
        s.execute(params![id, game_id, date])?;
        Ok(())
    }

    pub fn insert_shared_description(&mut self, id: i64, text: &str) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("INSERT INTO shared_description (description_id, text) VALUES (?1,?2)")?;
        s.execute(params![id, text])?;
        Ok(())
    }

    pub fn insert_system(
        &mut self,
        id: i64,
        game_id: i64,
        ingame_id: i64,
        name: &str,
        star_class: &str,
        x: f64,
        y: f64,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT INTO system (system_id, game_id, country_id, name, system_id_in_game, star_class, coordinate_x, coordinate_y) VALUES (?1,?2,NULL,?3,?4,?5,?6,?7)",
        )?;
        s.execute(params![id, game_id, name, ingame_id, star_class, x, y])?;
        Ok(())
    }

    pub fn update_system_name(&mut self, id: i64, name: &str) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("UPDATE system SET name=?2 WHERE system_id=?1")?;
        s.execute(params![id, name])?;
        Ok(())
    }

    pub fn update_system_country(&mut self, id: i64, country_id: Option<i64>) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("UPDATE system SET country_id=?2 WHERE system_id=?1")?;
        s.execute(params![id, country_id])?;
        Ok(())
    }

    pub fn insert_hyperlane(&mut self, id: i64, s1: i64, s2: i64) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT INTO hyperlane (hyperlane_id, system_one_id, system_two_id) VALUES (?1,?2,?3)",
        )?;
        s.execute(params![id, s1, s2])?;
        Ok(())
    }

    pub fn delete_all_bypasses(&mut self) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached("DELETE FROM bypass")?;
        s.execute([])?;
        Ok(())
    }

    pub fn insert_bypass(
        &mut self,
        id: i64,
        system_id: i64,
        desc_id: i64,
        network_id: i64,
        is_active: bool,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT INTO bypass (bypass_id, system_id, bypass_type_description_id, network_id, is_active) VALUES (?1,?2,?3,?4,?5)",
        )?;
        s.execute(params![id, system_id, desc_id, network_id, is_active as i64])?;
        Ok(())
    }

    pub fn insert_country(
        &mut self,
        id: i64,
        game_id: i64,
        ingame_id: i64,
        is_player: bool,
        is_other_player: bool,
        name: &str,
        first_contact: Option<i64>,
        ctype: Option<&str>,
        pcolor: &str,
        scolor: &str,
        origin: Option<&str>,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT INTO country (country_id, game_id, capital_planet_id, ruler_id, is_player, is_other_player, country_name, country_id_in_game, first_player_contact_date, country_type, primary_color, secondary_color, origin, pre_ftl_age, crisis_level) VALUES (?1,?2,NULL,NULL,?3,?4,?5,?6,?7,?8,?9,?10,?11,NULL,NULL)",
        )?;
        s.execute(params![
            id,
            game_id,
            is_player as i64,
            is_other_player as i64,
            name,
            ingame_id,
            first_contact,
            ctype,
            pcolor,
            scolor,
            origin
        ])?;
        Ok(())
    }

    pub fn update_country_basics(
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

    pub fn update_country_contact(&mut self, id: i64, date: i64) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("UPDATE country SET first_player_contact_date=?2 WHERE country_id=?1")?;
        s.execute(params![id, date])?;
        Ok(())
    }

    pub fn update_country_capital(&mut self, id: i64, planet_id: Option<i64>) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("UPDATE country SET capital_planet_id=?2 WHERE country_id=?1")?;
        s.execute(params![id, planet_id])?;
        Ok(())
    }

    pub fn update_country_ruler(&mut self, id: i64, ruler_id: Option<i64>) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("UPDATE country SET ruler_id=?2 WHERE country_id=?1")?;
        s.execute(params![id, ruler_id])?;
        Ok(())
    }

    pub fn update_country_pre_ftl(&mut self, id: i64, age: &str) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("UPDATE country SET pre_ftl_age=?2 WHERE country_id=?1")?;
        s.execute(params![id, age])?;
        Ok(())
    }

    pub fn update_country_crisis_level(&mut self, id: i64, level: i64) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("UPDATE country SET crisis_level=?2 WHERE country_id=?1")?;
        s.execute(params![id, level])?;
        Ok(())
    }

    pub fn insert_system_ownership(
        &mut self,
        id: i64,
        system_id: i64,
        owner_id: i64,
        start: i64,
        end: i64,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT INTO system_ownership (system_ownership_id, system_id, owner_country_id, start_date_days, end_date_days) VALUES (?1,?2,?3,?4,?5)",
        )?;
        s.execute(params![id, system_id, owner_id, start, end])?;
        Ok(())
    }

    pub fn update_system_ownership_end(&mut self, id: i64, _system_id: i64, _start: i64, end: i64) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "UPDATE system_ownership SET end_date_days=?2 WHERE system_ownership_id=?1",
        )?;
        s.execute(params![id, end])?;
        Ok(())
    }

    pub fn insert_country_data(&mut self, r: &CountryDataRow<'_>) -> SqlResult<()> {
        let m = r.player_diplo_mask;
        let mut s = self.conn.prepare_cached(
            "INSERT INTO country_data (country_data_id, country_id, game_state_id, date, victory_rank, victory_score, economy_power, tech_power, military_power, fleet_size, empire_size, empire_cohesion, tech_count, exploration_progress, owned_planets, controlled_systems, net_energy, net_minerals, net_alloys, net_consumer_goods, net_food, net_unity, net_influence, net_physics_research, net_society_research, net_engineering_research, net_trade, net_biomass, ship_count_frigate, ship_count_corvette, ship_count_destroyer, ship_count_cruiser, ship_count_battleship, ship_count_titan, ship_count_colossus, attitude_towards_player, has_embassy_with_player, has_research_agreement_with_player, has_sensor_link_with_player, has_rivalry_with_player, has_defensive_pact_with_player, has_migration_treaty_with_player, has_federation_with_player, has_non_aggression_pact_with_player, has_closed_borders_with_player, has_communications_with_player, has_commercial_pact_with_player, is_player_neighbor, has_galactic_market_access) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,NULL,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24,?25,?26,?27,?28,?29,?30,?31,?32,?33,?34,?35,?36,?37,?38,?39,?40,?41,?42,?43,?44,?45,?46,?47,?48)",
        )?;
        s.execute(params![
            r.id,
            r.country_id,
            r.gamestate_id,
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
            r.ships[0],
            r.ships[1],
            r.ships[2],
            r.ships[3],
            r.ships[4],
            r.ships[5],
            r.ships[6],
            r.attitude,
            ((m & DIPLO_EMBASSY) != 0) as i64,
            ((m & DIPLO_RESEARCH) != 0) as i64,
            ((m & (1 << 11)) != 0) as i64,
            ((m & DIPLO_RIVALRY) != 0) as i64,
            ((m & DIPLO_DEFENSIVE_PACT) != 0) as i64,
            ((m & DIPLO_MIGRATION) != 0) as i64,
            ((m & DIPLO_FEDERATION) != 0) as i64,
            ((m & DIPLO_NON_AGGRESSION) != 0) as i64,
            ((m & DIPLO_CLOSED_BORDERS) != 0) as i64,
            ((m & DIPLO_COMMUNICATIONS) != 0) as i64,
            ((m & DIPLO_COMMERCIAL) != 0) as i64,
            ((m & DIPLO_NEIGHBOR) != 0) as i64,
            ((m & (1 << 12)) != 0) as i64,
        ])?;
        Ok(())
    }

    pub fn update_country_data_ships(
        &mut self,
        country_data_id: i64,
        _country_id: i64,
        _date: i64,
        sh: [i64; 7],
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "UPDATE country_data SET ship_count_frigate=?2, ship_count_corvette=?3, ship_count_destroyer=?4, ship_count_cruiser=?5, ship_count_battleship=?6, ship_count_titan=?7, ship_count_colossus=?8 WHERE country_data_id=?1",
        )?;
        s.execute(params![country_data_id, sh[0], sh[1], sh[2], sh[3], sh[4], sh[5], sh[6]])?;
        Ok(())
    }

    pub fn insert_budget_item(&mut self, r: &BudgetItemRow) -> SqlResult<()> {
        let v = &r.vals;
        let mut s = self.conn.prepare_cached(
            "INSERT INTO budget_item (budget_item_id, country_data_id, budget_item_description_id, net_energy, net_minerals, net_food, net_alloys, net_consumer_goods, net_trade, net_volatile_motes, net_exotic_gases, net_rare_crystals, net_living_metal, net_zro, net_dark_matter, net_nanites, net_minor_artifacts, net_astral_threads, net_biomass, net_physics_research, net_society_research, net_engineering_research, net_unity, net_influence) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24)",
        )?;
        s.execute(params![
            r.id, r.country_data_id, r.desc_id,
            v[0], v[1], v[2], v[3], v[4], v[5], v[6], v[7], v[8], v[9],
            v[10], v[11], v[12], v[13], v[14], v[15], v[16], v[17], v[18], v[19], v[20]
        ])?;
        Ok(())
    }

    pub fn upsert_diplomatic_relation(
        &mut self,
        id: i64,
        is_new: bool,
        country_id: i64,
        target_country_id: i64,
        f: u16,
    ) -> SqlResult<()> {
        if is_new {
            let mut s = self.conn.prepare_cached(
                "INSERT INTO diplomatic_relation (diplo_relation_id, country_id, target_country_id, rivalry, defensive_pact, federation, non_aggression_pact, closed_borders, communations, migration_treaty, commercial_pact, neighbor, research_agreement, embassy) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
            )?;
            s.execute(params![
                id,
                country_id,
                target_country_id,
                ((f & DIPLO_RIVALRY) != 0) as i64,
                ((f & DIPLO_DEFENSIVE_PACT) != 0) as i64,
                ((f & DIPLO_FEDERATION) != 0) as i64,
                ((f & DIPLO_NON_AGGRESSION) != 0) as i64,
                ((f & DIPLO_CLOSED_BORDERS) != 0) as i64,
                ((f & DIPLO_COMMUNICATIONS) != 0) as i64,
                ((f & DIPLO_MIGRATION) != 0) as i64,
                ((f & DIPLO_COMMERCIAL) != 0) as i64,
                ((f & DIPLO_NEIGHBOR) != 0) as i64,
                ((f & DIPLO_RESEARCH) != 0) as i64,
                ((f & DIPLO_EMBASSY) != 0) as i64,
            ])?;
        } else {
            let mut s = self.conn.prepare_cached(
                "UPDATE diplomatic_relation SET rivalry=?2, defensive_pact=?3, federation=?4, non_aggression_pact=?5, closed_borders=?6, communations=?7, migration_treaty=?8, commercial_pact=?9, neighbor=?10, research_agreement=?11, embassy=?12 WHERE diplo_relation_id=?1",
            )?;
            s.execute(params![
                id,
                ((f & DIPLO_RIVALRY) != 0) as i64,
                ((f & DIPLO_DEFENSIVE_PACT) != 0) as i64,
                ((f & DIPLO_FEDERATION) != 0) as i64,
                ((f & DIPLO_NON_AGGRESSION) != 0) as i64,
                ((f & DIPLO_CLOSED_BORDERS) != 0) as i64,
                ((f & DIPLO_COMMUNICATIONS) != 0) as i64,
                ((f & DIPLO_MIGRATION) != 0) as i64,
                ((f & DIPLO_COMMERCIAL) != 0) as i64,
                ((f & DIPLO_NEIGHBOR) != 0) as i64,
                ((f & DIPLO_RESEARCH) != 0) as i64,
                ((f & DIPLO_EMBASSY) != 0) as i64,
            ])?;
        }
        Ok(())
    }

    pub fn insert_galactic_market(
        &mut self,
        id: i64,
        gamestate_id: i64,
        _date: i64,
        resource_idx: i64,
        avail: i64,
        fluct: f64,
        bought: f64,
        sold: f64,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT INTO galactic_market_resource (galactic_market_resource_id, game_state_id, country_data_id, resource_index, availability, fluctuation, resources_bought, resources_sold) VALUES (?1,?2,NULL,?3,?4,?5,?6,?7)",
        )?;
        s.execute(params![id, gamestate_id, resource_idx, avail, fluct, bought, sold])?;
        Ok(())
    }

    pub fn insert_internal_market(
        &mut self,
        id: i64,
        country_data_id: i64,
        _country_id: i64,
        _date: i64,
        desc_id: i64,
        fluct: f64,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT INTO internal_market_resource (internal_market_resource_id, country_data_id, resource_name_id, fluctuation) VALUES (?1,?2,?3,?4)",
        )?;
        s.execute(params![id, country_data_id, desc_id, fluct])?;
        Ok(())
    }

    pub fn insert_species(
        &mut self,
        id: i64,
        game_id: i64,
        ingame_id: i64,
        home_planet_id: i64,
        name: &str,
        class: &str,
        parent_id: i64,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT INTO species (species_id, game_id, species_id_in_game, home_planet_id, species_name, species_class, parent_species_id_in_game) VALUES (?1,?2,?3,?4,?5,?6,?7)",
        )?;
        s.execute(params![id, game_id, ingame_id, home_planet_id, name, class, parent_id])?;
        Ok(())
    }

    pub fn insert_species_trait(&mut self, id: i64, species_id: i64, desc_id: i64) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT INTO species_trait (trait_id, description_id, species_id) VALUES (?1,?2,?3)",
        )?;
        s.execute(params![id, desc_id, species_id])?;
        Ok(())
    }

    pub fn insert_planet(
        &mut self,
        id: i64,
        ingame_id: i64,
        system_id: Option<i64>,
        name: &str,
        class: Option<&str>,
        colonized: Option<i64>,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT INTO planet (planet_id, planet_name, planet_class, planet_id_in_game, system_id, colonized_date, districts_hash, deposits_hash, buildings_hash, modifiers_hash) VALUES (?1,?2,?3,?4,?5,?6,NULL,NULL,NULL,NULL)",
        )?;
        s.execute(params![id, name, class, ingame_id, system_id, colonized])?;
        Ok(())
    }

    pub fn update_planet_system(&mut self, id: i64, system_id: i64) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("UPDATE planet SET system_id=?2 WHERE planet_id=?1")?;
        s.execute(params![id, system_id])?;
        Ok(())
    }

    pub fn update_planet_hashes(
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

    pub fn update_planet_colonized(&mut self, id: i64, date: i64) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("UPDATE planet SET colonized_date=?2 WHERE planet_id=?1")?;
        s.execute(params![id, date])?;
        Ok(())
    }

    pub fn update_planet_name_class(&mut self, id: i64, name: &str, class: Option<&str>) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("UPDATE planet SET planet_name=?2, planet_class=?3 WHERE planet_id=?1")?;
        s.execute(params![id, name, class])?;
        Ok(())
    }

    pub fn insert_planet_countable(&mut self, kind: u8, id: i64, planet_id: i64, desc_id: i64, count: i64) -> SqlResult<()> {
        let sql = match kind {
            0 => "INSERT INTO planet_deposit (deposit_id, planet_id, description_id, count) VALUES (?1,?2,?3,?4)",
            1 => "INSERT INTO planet_district (district_id, planet_id, description_id, count) VALUES (?1,?2,?3,?4)",
            _ => "INSERT INTO planet_building (building_id, planet_id, description_id, count) VALUES (?1,?2,?3,?4)",
        };
        let mut s = self.conn.prepare_cached(sql)?;
        s.execute(params![id, planet_id, desc_id, count])?;
        Ok(())
    }

    pub fn update_planet_countable(&mut self, kind: u8, id: i64, _planet_id: i64, _desc_id: i64, count: i64) -> SqlResult<()> {
        let sql = match kind {
            0 => "UPDATE planet_deposit SET count=?2 WHERE deposit_id=?1",
            1 => "UPDATE planet_district SET count=?2 WHERE district_id=?1",
            _ => "UPDATE planet_building SET count=?2 WHERE building_id=?1",
        };
        let mut s = self.conn.prepare_cached(sql)?;
        s.execute(params![id, count])?;
        Ok(())
    }

    pub fn insert_planet_modifier(&mut self, id: i64, planet_id: i64, desc_id: i64, expiry: Option<i64>) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT INTO planet_modifier (modifier_id, planet_id, description_id, expiry_date) VALUES (?1,?2,?3,?4)",
        )?;
        s.execute(params![id, planet_id, desc_id, expiry])?;
        Ok(())
    }

    pub fn update_planet_modifier(&mut self, id: i64, _planet_id: i64, _desc_id: i64, expiry: Option<i64>) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("UPDATE planet_modifier SET expiry_date=?2 WHERE modifier_id=?1")?;
        s.execute(params![id, expiry])?;
        Ok(())
    }

    pub fn delete_planet_modifier(&mut self, id: i64, _planet_id: i64, _desc_id: i64) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("DELETE FROM planet_modifier WHERE modifier_id=?1")?;
        s.execute(params![id])?;
        Ok(())
    }

    pub fn insert_fleet(&mut self, id: i64, ingame_id: i64, is_civ: bool, name: &str) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT INTO fleet (fleet_id, fleet_id_in_game, is_civilian_fleet, name) VALUES (?1,?2,?3,?4)",
        )?;
        s.execute(params![id, ingame_id, is_civ as i64, name])?;
        Ok(())
    }

    pub fn update_fleet_name(&mut self, id: i64, name: &str) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("UPDATE fleet SET name=?2 WHERE fleet_id=?1")?;
        s.execute(params![id, name])?;
        Ok(())
    }

    pub fn insert_leader(
        &mut self,
        id: i64,
        game_id: i64,
        country_id: Option<i64>,
        ingame_id: i64,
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
            "INSERT INTO leader (leader_id, game_id, country_id, leader_id_in_game, first_name, second_name, creator_id, planet_id, ethic, job, species_id, leader_class, gender, last_level, subclass, leader_traits, date_hired, date_born, last_date, is_active, fleet_id) VALUES (?1,?2,?3,?4,?5,'',?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,NULL,1,NULL)",
        )?;
        s.execute(params![
            id, game_id, country_id, ingame_id, first_name, creator_id, planet_id, ethic, job,
            species_id, leader_class, gender, last_level, subclass, traits, date_hired, date_born
        ])?;
        Ok(())
    }

    pub fn update_leader_attrs(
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
            "UPDATE leader SET country_id=?2, first_name=?3, ethic=?4, species_id=?5, leader_class=?6, gender=?7, last_level=?8, subclass=?9, leader_traits=?10 WHERE leader_id=?1",
        )?;
        s.execute(params![
            id, country_id, first_name, ethic, species_id, leader_class, gender, last_level, subclass, traits
        ])?;
        Ok(())
    }

    pub fn update_leader_inactive(&mut self, id: i64, last_date: i64) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("UPDATE leader SET is_active=0, last_date=?2 WHERE leader_id=?1")?;
        s.execute(params![id, last_date])?;
        Ok(())
    }

    pub fn update_leader_fleet(&mut self, id: i64, fleet_id: Option<i64>) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("UPDATE leader SET fleet_id=?2 WHERE leader_id=?1")?;
        s.execute(params![id, fleet_id])?;
        Ok(())
    }

    pub fn insert_tradition(&mut self, id: i64, country_id: i64, desc_id: i64) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT INTO tradition (tradition_id, country_id, tradition_name_id) VALUES (?1,?2,?3)",
        )?;
        s.execute(params![id, country_id, desc_id])?;
        Ok(())
    }

    pub fn insert_ascension_perk(&mut self, id: i64, country_id: i64, desc_id: i64) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT INTO ascension_perk (tradition_id, country_id, perk_name_id) VALUES (?1,?2,?3)",
        )?;
        s.execute(params![id, country_id, desc_id])?;
        Ok(())
    }

    pub fn insert_council_agenda(&mut self, id: i64, country_id: i64, start: i64, name_id: i64) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT INTO council_agenda (agenda_id, country_id, start_date, launch_date, cooldown_date, is_resolved, name_id) VALUES (?1,?2,?3,NULL,NULL,0,?4)",
        )?;
        s.execute(params![id, country_id, start, name_id])?;
        Ok(())
    }

    pub fn resolve_council_agenda(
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

    pub fn insert_government(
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
        let mut s = self.conn.prepare_cached(
            "INSERT INTO government (gov_id, country_id, start_date_days, end_date_days, gov_name, gov_type, personality, authority, ethics_1, ethics_2, ethics_3, ethics_4, ethics_5, civic_1, civic_2, civic_3, civic_4, civic_5, civic_6, civic_7, civic_8) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21)",
        )?;
        s.execute(params![
            id,
            country_id,
            start,
            end,
            name,
            gov_type,
            personality,
            authority,
            ethics.first().map(|s| s.as_str()),
            ethics.get(1).map(|s| s.as_str()),
            ethics.get(2).map(|s| s.as_str()),
            ethics.get(3).map(|s| s.as_str()),
            ethics.get(4).map(|s| s.as_str()),
            civics.first().map(|s| s.as_str()),
            civics.get(1).map(|s| s.as_str()),
            civics.get(2).map(|s| s.as_str()),
            civics.get(3).map(|s| s.as_str()),
            civics.get(4).map(|s| s.as_str()),
            civics.get(5).map(|s| s.as_str()),
            civics.get(6).map(|s| s.as_str()),
            civics.get(7).map(|s| s.as_str()),
        ])?;
        Ok(())
    }

    pub fn update_government_end(&mut self, id: i64, end: i64) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("UPDATE government SET end_date_days=?2 WHERE gov_id=?1")?;
        s.execute(params![id, end])?;
        Ok(())
    }

    pub fn insert_policy(
        &mut self,
        id: i64,
        country_id: i64,
        date: i64,
        name_id: i64,
        selected_id: i64,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT INTO policy (policy_id, country_id, policy_date, is_active, policy_name_id, selected_id) VALUES (?1,?2,?3,1,?4,?5)",
        )?;
        s.execute(params![id, country_id, date, name_id, selected_id])?;
        Ok(())
    }

    pub fn deactivate_policy(&mut self, id: i64) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("UPDATE policy SET is_active=0 WHERE policy_id=?1")?;
        s.execute(params![id])?;
        Ok(())
    }

    pub fn insert_faction(
        &mut self,
        id: i64,
        country_id: i64,
        name: &str,
        ingame_id: i64,
        type_desc_id: i64,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT INTO political_faction (faction_id, country_id, faction_name, faction_id_in_game, faction_type_description_id) VALUES (?1,?2,?3,?4,?5)",
        )?;
        s.execute(params![id, country_id, name, ingame_id, type_desc_id])?;
        Ok(())
    }

    pub fn insert_federation(&mut self, id: i64, ingame_id: i64, name: &str, start: i64) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT INTO federation (federation_id, federation_id_in_game, name, start_date_days, end_date_days, federation_type, level) VALUES (?1,?2,?3,?4,NULL,NULL,NULL)",
        )?;
        s.execute(params![id, ingame_id, name, start])?;
        Ok(())
    }

    pub fn update_federation(
        &mut self,
        id: i64,
        name: &str,
        end: Option<i64>,
        fed_type: Option<&str>,
        level: Option<i64>,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "UPDATE federation SET name=?2, end_date_days=?3, federation_type=?4, level=?5 WHERE federation_id=?1",
        )?;
        s.execute(params![id, name, end, fed_type, level])?;
        Ok(())
    }

    pub fn insert_federation_membership(
        &mut self,
        id: i64,
        fed_id: i64,
        country_id: i64,
        is_assoc: bool,
        start: i64,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT INTO federation_membership (federation_membership_id, federation_id, country_id, is_associate, start_date_days, end_date_days) VALUES (?1,?2,?3,?4,?5,NULL)",
        )?;
        s.execute(params![id, fed_id, country_id, is_assoc as i64, start])?;
        Ok(())
    }

    pub fn close_federation_membership(
        &mut self,
        id: i64,
        _fed_id: i64,
        _country_id: i64,
        _start: i64,
        end: i64,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "UPDATE federation_membership SET end_date_days=?2 WHERE federation_membership_id=?1",
        )?;
        s.execute(params![id, end])?;
        Ok(())
    }

    pub fn insert_technology(&mut self, id: i64, country_id: i64, desc_id: i64, completed: bool) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT INTO technology (technology_id, country_id, technology_name_id, is_completed) VALUES (?1,?2,?3,?4)",
        )?;
        s.execute(params![id, country_id, desc_id, completed as i64])?;
        Ok(())
    }

    pub fn complete_technology(&mut self, id: i64, _country_id: i64, _desc_id: i64) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("UPDATE technology SET is_completed=1 WHERE technology_id=?1")?;
        s.execute(params![id])?;
        Ok(())
    }

    pub fn insert_storyline(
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
            "INSERT INTO storyline (storyline_id, storyline_type, storyline_id_in_game, title, state, outcome, start_date_days, end_date_days, progress, progress_per_month, country_id, target_country_id, leader_id, system_id, planet_id) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)",
        )?;
        s.execute(params![
            id, stype, ingame_id, title, state, outcome, start, end, progress, ppm,
            country_id, target_country_id, leader_id, system_id, planet_id
        ])?;
        Ok(())
    }

    pub fn update_storyline(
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
            "UPDATE storyline SET state=?2, outcome=?3, start_date_days=?4, end_date_days=?5, progress=?6, progress_per_month=?7, country_id=?8, leader_id=?9, system_id=?10 WHERE storyline_id=?1",
        )?;
        s.execute(params![id, state, outcome, start, end, progress, ppm, country_id, leader_id, system_id])?;
        Ok(())
    }

    pub fn insert_war(
        &mut self,
        id: i64,
        game_id: i64,
        ingame_id: i64,
        name: Option<&str>,
        start: i64,
        end: i64,
        awe: f64,
        dwe: f64,
        outcome: &str,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT INTO war (war_id, game_id, war_id_in_game, name, start_date_days, end_date_days, attacker_war_exhaustion, defender_war_exhaustion, outcome) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
        )?;
        s.execute(params![id, game_id, ingame_id, name, start, end, awe, dwe, outcome])?;
        Ok(())
    }

    pub fn update_war(
        &mut self,
        id: i64,
        name: Option<&str>,
        end: i64,
        awe: f64,
        dwe: f64,
        outcome: &str,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "UPDATE war SET name=COALESCE(?2, name), end_date_days=?3, attacker_war_exhaustion=?4, defender_war_exhaustion=?5, outcome=?6 WHERE war_id=?1",
        )?;
        s.execute(params![id, name, end, awe, dwe, outcome])?;
        Ok(())
    }

    pub fn insert_war_participant(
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
            "INSERT INTO war_participant (warparticipant_id, war_id, country_id, caller_country_id, is_attacker, war_goal, call_type) VALUES (?1,?2,?3,?4,?5,?6,?7)",
        )?;
        s.execute(params![id, war_id, country_id, caller_id, is_attacker as i64, war_goal, call_type])?;
        Ok(())
    }

    pub fn update_war_participant_goal(&mut self, id: i64, war_goal: &str) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "UPDATE war_participant SET war_goal=?2 WHERE warparticipant_id=?1",
        )?;
        s.execute(params![id, war_goal])?;
        Ok(())
    }

    pub fn insert_combat(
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
            "INSERT INTO combat (combat_id, system_id, planet_id, war_id, date, attacker_victory, attacker_war_exhaustion, defender_war_exhaustion, combat_type) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
        )?;
        s.execute(params![
            id, system_id, planet_id, war_id, date, attacker_victory as i64, awe, dwe, combat_type
        ])?;
        Ok(())
    }

    pub fn insert_combat_participant(
        &mut self,
        id: i64,
        combat_id: i64,
        wp_id: i64,
        is_attacker: bool,
    ) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT INTO combat_participant (combat_participant_id, combat_id, war_participant_id, is_attacker) VALUES (?1,?2,?3,?4)",
        )?;
        s.execute(params![id, combat_id, wp_id, is_attacker as i64])?;
        Ok(())
    }

    pub fn insert_historical_event(&mut self, r: &HistoricalEventRow<'_>) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "INSERT INTO historical_event (historical_event_id, event_type, start_date_days, event_is_known_to_player, country_id, leader_id, war_id, combat_id, system_id, planet_id, faction_id, description_id, target_country_id, fleet_id, federation_id, end_date_days, storyline_id, stage_index) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18)",
        )?;
        s.execute(params![
            r.id, r.event_type, r.start_date_days, r.is_known as i64,
            r.country_id, r.leader_id, r.war_id, r.combat_id, r.system_id,
            r.planet_id, r.faction_id, r.description_id, r.target_country_id,
            r.fleet_id, r.federation_id, r.end_date_days, r.storyline_id, r.stage_index
        ])?;
        Ok(())
    }

    pub fn update_event_end(&mut self, id: i64, end: i64) -> SqlResult<()> {
        let mut s = self
            .conn
            .prepare_cached("UPDATE historical_event SET end_date_days=?2 WHERE historical_event_id=?1")?;
        s.execute(params![id, end])?;
        Ok(())
    }

    pub fn update_event_known(&mut self, id: i64, is_known: bool) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "UPDATE historical_event SET event_is_known_to_player=?2 WHERE historical_event_id=?1",
        )?;
        s.execute(params![id, is_known as i64])?;
        Ok(())
    }

    pub fn update_event_end_and_known(&mut self, id: i64, end: i64, is_known: bool) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "UPDATE historical_event SET end_date_days=?2, event_is_known_to_player=?3 WHERE historical_event_id=?1",
        )?;
        s.execute(params![id, end, is_known as i64])?;
        Ok(())
    }

    pub fn update_event_target(&mut self, id: i64, target_country_id: i64) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "UPDATE historical_event SET target_country_id=?2 WHERE historical_event_id=?1",
        )?;
        s.execute(params![id, target_country_id])?;
        Ok(())
    }

    pub fn update_event_leader(&mut self, id: i64, leader_id: i64) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "UPDATE historical_event SET leader_id=?2 WHERE historical_event_id=?1",
        )?;
        s.execute(params![id, leader_id])?;
        Ok(())
    }

    pub fn update_event_end_and_desc(&mut self, id: i64, end: i64, desc_id: i64) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "UPDATE historical_event SET end_date_days=?2, description_id=?3 WHERE historical_event_id=?1",
        )?;
        s.execute(params![id, end, desc_id])?;
        Ok(())
    }

    pub fn update_event_storyline(&mut self, id: i64, storyline_id: i64, stage_index: Option<i64>) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "UPDATE historical_event SET storyline_id=?2, stage_index=?3 WHERE historical_event_id=?1",
        )?;
        s.execute(params![id, storyline_id, stage_index])?;
        Ok(())
    }

    pub fn update_event_fc(&mut self, id: i64, end: Option<i64>, desc_id: i64, leader_id: Option<i64>) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "UPDATE historical_event SET end_date_days=?2, description_id=?3, leader_id=COALESCE(leader_id, ?4) WHERE historical_event_id=?1",
        )?;
        s.execute(params![id, end, desc_id, leader_id])?;
        Ok(())
    }

    pub fn update_event_end_and_planet(&mut self, id: i64, end: i64, planet_id: Option<i64>, system_id: Option<i64>) -> SqlResult<()> {
        let mut s = self.conn.prepare_cached(
            "UPDATE historical_event SET end_date_days=?2, planet_id=COALESCE(planet_id, ?3), system_id=COALESCE(system_id, ?4) WHERE historical_event_id=?1",
        )?;
        s.execute(params![id, end, planet_id, system_id])?;
        Ok(())
    }

    pub fn insert_planetstats(
        &mut self,
        id: i64,
        country_data_id: i64,
        _country_id: i64,
        _date: i64,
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
            "INSERT INTO planetstats (planet_stats_id, countrydata_id, planet_id, pop_count, happiness, power, crime, migration, free_amenities, free_housing, stability) VALUES (?1,?2,?3,?4,?5,?6,?7,NULL,?8,?9,?10)",
        )?;
        s.execute(params![
            id, country_data_id, planet_id, pop_count, happiness, power, crime,
            free_amenities, free_housing, stability
        ])?;
        Ok(())
    }

    pub fn insert_popstats(
        &mut self,
        dim: u8,
        id: i64,
        country_data_id: i64,
        _country_id: i64,
        _date: i64,
        key_id: i64,
        pop_count: i64,
        happiness: f64,
        power: f64,
        crime: f64,
        extra1: f64,
        extra2: f64,
    ) -> SqlResult<()> {
        match dim {
            0 => {
                let mut s = self.conn.prepare_cached(
                    "INSERT INTO popstats_species (pop_stats_species_id, country_data_id, species_id, pop_count, happiness, power, crime) VALUES (?1,?2,?3,?4,?5,?6,?7)",
                )?;
                s.execute(params![id, country_data_id, key_id, pop_count, happiness, power, crime])?;
            }
            1 => {
                let mut s = self.conn.prepare_cached(
                    "INSERT INTO popstats_faction (pop_stats_faction_id, country_data_id, faction_id, pop_count, happiness, power, crime, faction_approval, support) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                )?;
                s.execute(params![id, country_data_id, key_id, pop_count, happiness, power, crime, extra1, extra2])?;
            }
            2 => {
                let mut s = self.conn.prepare_cached(
                    "INSERT INTO popstats_job (pop_stats_job_id, country_data_id, job_description_id, pop_count, happiness, power, crime) VALUES (?1,?2,?3,?4,?5,?6,?7)",
                )?;
                s.execute(params![id, country_data_id, key_id, pop_count, happiness, power, crime])?;
            }
            3 => {
                let mut s = self.conn.prepare_cached(
                    "INSERT INTO popstats_stratum (pop_stats_stratum_id, country_data_id, stratum_description_id, pop_count, happiness, power, crime) VALUES (?1,?2,?3,?4,?5,?6,?7)",
                )?;
                s.execute(params![id, country_data_id, key_id, pop_count, happiness, power, crime])?;
            }
            _ => {
                let mut s = self.conn.prepare_cached(
                    "INSERT INTO popstats_ethos (pop_stats_stratum_id, country_data_id, ethos_description_id, pop_count, happiness, power, crime) VALUES (?1,?2,?3,?4,?5,?6,?7)",
                )?;
                s.execute(params![id, country_data_id, key_id, pop_count, happiness, power, crime])?;
            }
        }
        Ok(())
    }
}
