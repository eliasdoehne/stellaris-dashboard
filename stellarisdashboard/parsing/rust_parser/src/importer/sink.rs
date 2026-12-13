//! Zero-cost generic `DbSink` abstraction decoupling the 45-processor timeline engine from the
//! storage backend.
//!
//! Allows the exact same processor logic to drive:
//! 1. `CompatSqliteSink`: 100% existing 43-table SQLAlchemy-compatible SQLite schema
//! 2. `V2SqliteSink`: Evolved `STRICT` + `WITHOUT ROWID` + sparse-budget SQLite schema
//! 3. `NullSink`: Pure in-memory benchmark measuring processor/diff cost with zero SQLite I/O

use rusqlite::Result as SqlResult;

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

#[allow(dead_code)]
pub struct BudgetItemRow {
    pub id: i64,
    pub country_id: i64,
    pub date: i64,
    pub country_data_id: i64,
    pub desc_id: i64,
    pub vals: [f64; 21],
    // order: energy, minerals, food, alloys, consumer_goods, trade,
    //        volatile_motes, exotic_gases, rare_crystals, living_metal, zro, dark_matter,
    //        nanites, minor_artifacts, astral_threads, biomass,
    //        physics_research, society_research, engineering_research, unity, influence
}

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

pub trait DbSink {
    fn insert_game(
        &mut self,
        id: i64,
        name: &str,
        player_name: &str,
        template: &str,
        shape: &str,
        difficulty: &str,
        updated: &str,
    ) -> SqlResult<()>;
    fn update_game_updated(&mut self, id: i64, updated: &str) -> SqlResult<()>;
    fn insert_gamestate(&mut self, id: i64, game_id: i64, date: i64) -> SqlResult<()>;
    fn insert_shared_description(&mut self, id: i64, text: &str) -> SqlResult<()>;

    fn insert_system(
        &mut self,
        id: i64,
        game_id: i64,
        ingame_id: i64,
        name: &str,
        star_class: &str,
        x: f64,
        y: f64,
    ) -> SqlResult<()>;
    fn update_system_name(&mut self, id: i64, name: &str) -> SqlResult<()>;
    fn update_system_country(&mut self, id: i64, country_id: Option<i64>) -> SqlResult<()>;
    fn insert_hyperlane(&mut self, id: i64, s1: i64, s2: i64) -> SqlResult<()>;

    fn delete_all_bypasses(&mut self) -> SqlResult<()>;
    fn insert_bypass(
        &mut self,
        id: i64,
        system_id: i64,
        desc_id: i64,
        network_id: i64,
        is_active: bool,
    ) -> SqlResult<()>;

    #[allow(clippy::too_many_arguments)]
    fn insert_country(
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
    ) -> SqlResult<()>;
    #[allow(clippy::too_many_arguments)]
    fn update_country_basics(
        &mut self,
        id: i64,
        name: &str,
        ctype: Option<&str>,
        pcolor: &str,
        scolor: &str,
        origin: Option<&str>,
    ) -> SqlResult<()>;
    fn update_country_contact(&mut self, id: i64, date: i64) -> SqlResult<()>;
    fn update_country_capital(&mut self, id: i64, planet_id: Option<i64>) -> SqlResult<()>;
    fn update_country_ruler(&mut self, id: i64, ruler_id: Option<i64>) -> SqlResult<()>;
    fn update_country_pre_ftl(&mut self, id: i64, age: &str) -> SqlResult<()>;
    fn update_country_crisis_level(&mut self, id: i64, level: i64) -> SqlResult<()>;

    fn insert_system_ownership(
        &mut self,
        id: i64,
        system_id: i64,
        owner_id: i64,
        start: i64,
        end: i64,
    ) -> SqlResult<()>;
    fn update_system_ownership_end(&mut self, id: i64, system_id: i64, start: i64, end: i64) -> SqlResult<()>;

    fn insert_country_data(&mut self, row: &CountryDataRow<'_>) -> SqlResult<()>;
    fn update_country_data_ships(
        &mut self,
        country_data_id: i64,
        country_id: i64,
        date: i64,
        ships: [i64; 7],
    ) -> SqlResult<()>;
    fn insert_budget_item(&mut self, row: &BudgetItemRow) -> SqlResult<()>;

    fn upsert_diplomatic_relation(
        &mut self,
        id: i64,
        is_new: bool,
        country_id: i64,
        target_country_id: i64,
        flags: u16,
    ) -> SqlResult<()>;

    #[allow(clippy::too_many_arguments)]
    fn insert_galactic_market(
        &mut self,
        id: i64,
        gamestate_id: i64,
        date: i64,
        resource_idx: i64,
        avail: i64,
        fluct: f64,
        bought: f64,
        sold: f64,
    ) -> SqlResult<()>;
    fn insert_internal_market(
        &mut self,
        id: i64,
        country_data_id: i64,
        country_id: i64,
        date: i64,
        desc_id: i64,
        fluct: f64,
    ) -> SqlResult<()>;

    fn insert_species(
        &mut self,
        id: i64,
        game_id: i64,
        ingame_id: i64,
        home_planet_id: i64,
        name: &str,
        class: &str,
        parent_id: i64,
    ) -> SqlResult<()>;
    fn insert_species_trait(&mut self, id: i64, species_id: i64, desc_id: i64) -> SqlResult<()>;

    fn insert_planet(
        &mut self,
        id: i64,
        ingame_id: i64,
        system_id: Option<i64>,
        name: &str,
        class: Option<&str>,
        colonized: Option<i64>,
    ) -> SqlResult<()>;
    fn update_planet_system(&mut self, id: i64, system_id: i64) -> SqlResult<()>;
    fn update_planet_hashes(
        &mut self,
        id: i64,
        dh: Option<i64>,
        deph: Option<i64>,
        bh: Option<i64>,
        mh: Option<i64>,
    ) -> SqlResult<()>;
    fn update_planet_colonized(&mut self, id: i64, date: i64) -> SqlResult<()>;
    fn update_planet_name_class(&mut self, id: i64, name: &str, class: Option<&str>) -> SqlResult<()>;

    fn insert_planet_countable(&mut self, kind: u8, id: i64, planet_id: i64, desc_id: i64, count: i64) -> SqlResult<()>;
    fn update_planet_countable(&mut self, kind: u8, id: i64, planet_id: i64, desc_id: i64, count: i64) -> SqlResult<()>;
    fn insert_planet_modifier(&mut self, id: i64, planet_id: i64, desc_id: i64, expiry: Option<i64>) -> SqlResult<()>;
    fn update_planet_modifier(&mut self, id: i64, planet_id: i64, desc_id: i64, expiry: Option<i64>) -> SqlResult<()>;
    fn delete_planet_modifier(&mut self, id: i64, planet_id: i64, desc_id: i64) -> SqlResult<()>;

    fn insert_fleet(&mut self, id: i64, ingame_id: i64, is_civ: bool, name: &str) -> SqlResult<()>;
    fn update_fleet_name(&mut self, id: i64, name: &str) -> SqlResult<()>;

    #[allow(clippy::too_many_arguments)]
    fn insert_leader(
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
    ) -> SqlResult<()>;
    #[allow(clippy::too_many_arguments)]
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
    ) -> SqlResult<()>;
    fn update_leader_inactive(&mut self, id: i64, last_date: i64) -> SqlResult<()>;
    fn update_leader_fleet(&mut self, id: i64, fleet_id: Option<i64>) -> SqlResult<()>;

    fn insert_tradition(&mut self, id: i64, country_id: i64, desc_id: i64) -> SqlResult<()>;
    fn insert_ascension_perk(&mut self, id: i64, country_id: i64, desc_id: i64) -> SqlResult<()>;
    fn insert_council_agenda(&mut self, id: i64, country_id: i64, start: i64, name_id: i64) -> SqlResult<()>;
    fn resolve_council_agenda(
        &mut self,
        id: i64,
        launch: Option<i64>,
        cooldown: Option<i64>,
    ) -> SqlResult<()>;

    #[allow(clippy::too_many_arguments)]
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
    ) -> SqlResult<()>;
    fn update_government_end(&mut self, id: i64, end: i64) -> SqlResult<()>;

    fn insert_policy(
        &mut self,
        id: i64,
        country_id: i64,
        date: i64,
        name_id: i64,
        selected_id: i64,
    ) -> SqlResult<()>;
    fn deactivate_policy(&mut self, id: i64) -> SqlResult<()>;

    fn insert_faction(
        &mut self,
        id: i64,
        country_id: i64,
        name: &str,
        ingame_id: i64,
        type_desc_id: i64,
    ) -> SqlResult<()>;

    fn insert_federation(&mut self, id: i64, ingame_id: i64, name: &str, start: i64) -> SqlResult<()>;
    fn update_federation(
        &mut self,
        id: i64,
        name: &str,
        end: Option<i64>,
        fed_type: Option<&str>,
        level: Option<i64>,
    ) -> SqlResult<()>;
    fn insert_federation_membership(
        &mut self,
        id: i64,
        fed_id: i64,
        country_id: i64,
        is_assoc: bool,
        start: i64,
    ) -> SqlResult<()>;
    fn close_federation_membership(
        &mut self,
        id: i64,
        fed_id: i64,
        country_id: i64,
        start: i64,
        end: i64,
    ) -> SqlResult<()>;

    fn insert_technology(&mut self, id: i64, country_id: i64, desc_id: i64, completed: bool) -> SqlResult<()>;
    fn complete_technology(&mut self, id: i64, country_id: i64, desc_id: i64) -> SqlResult<()>;

    #[allow(clippy::too_many_arguments)]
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
    ) -> SqlResult<()>;
    #[allow(clippy::too_many_arguments)]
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
    ) -> SqlResult<()>;

    #[allow(clippy::too_many_arguments)]
    fn insert_war(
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
    ) -> SqlResult<()>;
    fn update_war(
        &mut self,
        id: i64,
        name: Option<&str>,
        end: i64,
        awe: f64,
        dwe: f64,
        outcome: &str,
    ) -> SqlResult<()>;
    #[allow(clippy::too_many_arguments)]
    fn insert_war_participant(
        &mut self,
        id: i64,
        war_id: i64,
        country_id: i64,
        caller_id: Option<i64>,
        is_attacker: bool,
        war_goal: Option<&str>,
        call_type: &str,
    ) -> SqlResult<()>;
    fn update_war_participant_goal(&mut self, id: i64, war_goal: &str) -> SqlResult<()>;
    #[allow(clippy::too_many_arguments)]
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
    ) -> SqlResult<()>;
    fn insert_combat_participant(
        &mut self,
        id: i64,
        combat_id: i64,
        wp_id: i64,
        is_attacker: bool,
    ) -> SqlResult<()>;

    fn insert_historical_event(&mut self, row: &HistoricalEventRow<'_>) -> SqlResult<()>;
    fn update_event_end(&mut self, id: i64, end: i64) -> SqlResult<()>;
    fn update_event_known(&mut self, id: i64, is_known: bool) -> SqlResult<()>;
    fn update_event_end_and_known(&mut self, id: i64, end: i64, is_known: bool) -> SqlResult<()>;
    fn update_event_target(&mut self, id: i64, target_country_id: i64) -> SqlResult<()>;
    fn update_event_leader(&mut self, id: i64, leader_id: i64) -> SqlResult<()>;
    fn update_event_end_and_desc(&mut self, id: i64, end: i64, desc_id: i64) -> SqlResult<()>;
    fn update_event_storyline(&mut self, id: i64, storyline_id: i64, stage_index: Option<i64>) -> SqlResult<()>;
    fn update_event_fc(&mut self, id: i64, end: Option<i64>, desc_id: i64, leader_id: Option<i64>) -> SqlResult<()>;
    fn update_event_end_and_planet(&mut self, id: i64, end: i64, planet_id: Option<i64>, system_id: Option<i64>) -> SqlResult<()>;

    #[allow(clippy::too_many_arguments)]
    fn insert_planetstats(
        &mut self,
        id: i64,
        country_data_id: i64,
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
    ) -> SqlResult<()>;
    #[allow(clippy::too_many_arguments)]
    fn insert_popstats(
        &mut self,
        dim: u8, // 0=species, 1=faction, 2=job, 3=stratum, 4=ethos
        id: i64,
        country_data_id: i64,
        country_id: i64,
        date: i64,
        key_id: i64,
        pop_count: i64,
        happiness: f64,
        power: f64,
        crime: f64,
        extra1: f64,
        extra2: f64,
    ) -> SqlResult<()>;
}

/// Zero-I/O sink for isolating pure Rust state/diff CPU time from SQLite write cost.
#[allow(dead_code)]
pub struct NullSink {
    pub rows_emitted: u64,
}

#[allow(dead_code)]
impl NullSink {
    pub fn new() -> Self {
        Self { rows_emitted: 0 }
    }
}

impl DbSink for NullSink {
    fn insert_game(&mut self, _: i64, _: &str, _: &str, _: &str, _: &str, _: &str, _: &str) -> SqlResult<()> { self.rows_emitted += 1; Ok(()) }
    fn update_game_updated(&mut self, _: i64, _: &str) -> SqlResult<()> { Ok(()) }
    fn insert_gamestate(&mut self, _: i64, _: i64, _: i64) -> SqlResult<()> { self.rows_emitted += 1; Ok(()) }
    fn insert_shared_description(&mut self, _: i64, _: &str) -> SqlResult<()> { self.rows_emitted += 1; Ok(()) }
    fn insert_system(&mut self, _: i64, _: i64, _: i64, _: &str, _: &str, _: f64, _: f64) -> SqlResult<()> { self.rows_emitted += 1; Ok(()) }
    fn update_system_name(&mut self, _: i64, _: &str) -> SqlResult<()> { Ok(()) }
    fn update_system_country(&mut self, _: i64, _: Option<i64>) -> SqlResult<()> { Ok(()) }
    fn insert_hyperlane(&mut self, _: i64, _: i64, _: i64) -> SqlResult<()> { self.rows_emitted += 1; Ok(()) }
    fn delete_all_bypasses(&mut self) -> SqlResult<()> { Ok(()) }
    fn insert_bypass(&mut self, _: i64, _: i64, _: i64, _: i64, _: bool) -> SqlResult<()> { self.rows_emitted += 1; Ok(()) }
    fn insert_country(&mut self, _: i64, _: i64, _: i64, _: bool, _: bool, _: &str, _: Option<i64>, _: Option<&str>, _: &str, _: &str, _: Option<&str>) -> SqlResult<()> { self.rows_emitted += 1; Ok(()) }
    fn update_country_basics(&mut self, _: i64, _: &str, _: Option<&str>, _: &str, _: &str, _: Option<&str>) -> SqlResult<()> { Ok(()) }
    fn update_country_contact(&mut self, _: i64, _: i64) -> SqlResult<()> { Ok(()) }
    fn update_country_capital(&mut self, _: i64, _: Option<i64>) -> SqlResult<()> { Ok(()) }
    fn update_country_ruler(&mut self, _: i64, _: Option<i64>) -> SqlResult<()> { Ok(()) }
    fn update_country_pre_ftl(&mut self, _: i64, _: &str) -> SqlResult<()> { Ok(()) }
    fn update_country_crisis_level(&mut self, _: i64, _: i64) -> SqlResult<()> { Ok(()) }
    fn insert_system_ownership(&mut self, _: i64, _: i64, _: i64, _: i64, _: i64) -> SqlResult<()> { self.rows_emitted += 1; Ok(()) }
    fn update_system_ownership_end(&mut self, _: i64, _: i64, _: i64, _: i64) -> SqlResult<()> { Ok(()) }
    fn insert_country_data(&mut self, _: &CountryDataRow<'_>) -> SqlResult<()> { self.rows_emitted += 1; Ok(()) }
    fn update_country_data_ships(&mut self, _: i64, _: i64, _: i64, _: [i64; 7]) -> SqlResult<()> { Ok(()) }
    fn insert_budget_item(&mut self, _: &BudgetItemRow) -> SqlResult<()> { self.rows_emitted += 1; Ok(()) }
    fn upsert_diplomatic_relation(&mut self, _: i64, is_new: bool, _: i64, _: i64, _: u16) -> SqlResult<()> { if is_new { self.rows_emitted += 1; } Ok(()) }
    fn insert_galactic_market(&mut self, _: i64, _: i64, _: i64, _: i64, _: i64, _: f64, _: f64, _: f64) -> SqlResult<()> { self.rows_emitted += 1; Ok(()) }
    fn insert_internal_market(&mut self, _: i64, _: i64, _: i64, _: i64, _: i64, _: f64) -> SqlResult<()> { self.rows_emitted += 1; Ok(()) }
    fn insert_species(&mut self, _: i64, _: i64, _: i64, _: i64, _: &str, _: &str, _: i64) -> SqlResult<()> { self.rows_emitted += 1; Ok(()) }
    fn insert_species_trait(&mut self, _: i64, _: i64, _: i64) -> SqlResult<()> { self.rows_emitted += 1; Ok(()) }
    fn insert_planet(&mut self, _: i64, _: i64, _: Option<i64>, _: &str, _: Option<&str>, _: Option<i64>) -> SqlResult<()> { self.rows_emitted += 1; Ok(()) }
    fn update_planet_system(&mut self, _: i64, _: i64) -> SqlResult<()> { Ok(()) }
    fn update_planet_hashes(&mut self, _: i64, _: Option<i64>, _: Option<i64>, _: Option<i64>, _: Option<i64>) -> SqlResult<()> { Ok(()) }
    fn update_planet_colonized(&mut self, _: i64, _: i64) -> SqlResult<()> { Ok(()) }
    fn update_planet_name_class(&mut self, _: i64, _: &str, _: Option<&str>) -> SqlResult<()> { Ok(()) }
    fn insert_planet_countable(&mut self, _: u8, _: i64, _: i64, _: i64, _: i64) -> SqlResult<()> { self.rows_emitted += 1; Ok(()) }
    fn update_planet_countable(&mut self, _: u8, _: i64, _: i64, _: i64, _: i64) -> SqlResult<()> { Ok(()) }
    fn insert_planet_modifier(&mut self, _: i64, _: i64, _: i64, _: Option<i64>) -> SqlResult<()> { self.rows_emitted += 1; Ok(()) }
    fn update_planet_modifier(&mut self, _: i64, _: i64, _: i64, _: Option<i64>) -> SqlResult<()> { Ok(()) }
    fn delete_planet_modifier(&mut self, _: i64, _: i64, _: i64) -> SqlResult<()> { Ok(()) }
    fn insert_fleet(&mut self, _: i64, _: i64, _: bool, _: &str) -> SqlResult<()> { self.rows_emitted += 1; Ok(()) }
    fn update_fleet_name(&mut self, _: i64, _: &str) -> SqlResult<()> { Ok(()) }
    fn insert_leader(&mut self, _: i64, _: i64, _: Option<i64>, _: i64, _: &str, _: Option<i64>, _: Option<i64>, _: &str, _: Option<&str>, _: Option<i64>, _: &str, _: &str, _: i64, _: &str, _: &str, _: i64, _: i64) -> SqlResult<()> { self.rows_emitted += 1; Ok(()) }
    fn update_leader_attrs(&mut self, _: i64, _: Option<i64>, _: &str, _: &str, _: Option<i64>, _: &str, _: &str, _: i64, _: &str, _: &str) -> SqlResult<()> { Ok(()) }
    fn update_leader_inactive(&mut self, _: i64, _: i64) -> SqlResult<()> { Ok(()) }
    fn update_leader_fleet(&mut self, _: i64, _: Option<i64>) -> SqlResult<()> { Ok(()) }
    fn insert_tradition(&mut self, _: i64, _: i64, _: i64) -> SqlResult<()> { self.rows_emitted += 1; Ok(()) }
    fn insert_ascension_perk(&mut self, _: i64, _: i64, _: i64) -> SqlResult<()> { self.rows_emitted += 1; Ok(()) }
    fn insert_council_agenda(&mut self, _: i64, _: i64, _: i64, _: i64) -> SqlResult<()> { self.rows_emitted += 1; Ok(()) }
    fn resolve_council_agenda(&mut self, _: i64, _: Option<i64>, _: Option<i64>) -> SqlResult<()> { Ok(()) }
    fn insert_government(&mut self, _: i64, _: i64, _: i64, _: i64, _: &str, _: &str, _: &str, _: &str, _: &[String], _: &[String]) -> SqlResult<()> { self.rows_emitted += 1; Ok(()) }
    fn update_government_end(&mut self, _: i64, _: i64) -> SqlResult<()> { Ok(()) }
    fn insert_policy(&mut self, _: i64, _: i64, _: i64, _: i64, _: i64) -> SqlResult<()> { self.rows_emitted += 1; Ok(()) }
    fn deactivate_policy(&mut self, _: i64) -> SqlResult<()> { Ok(()) }
    fn insert_faction(&mut self, _: i64, _: i64, _: &str, _: i64, _: i64) -> SqlResult<()> { self.rows_emitted += 1; Ok(()) }
    fn insert_federation(&mut self, _: i64, _: i64, _: &str, _: i64) -> SqlResult<()> { self.rows_emitted += 1; Ok(()) }
    fn update_federation(&mut self, _: i64, _: &str, _: Option<i64>, _: Option<&str>, _: Option<i64>) -> SqlResult<()> { Ok(()) }
    fn insert_federation_membership(&mut self, _: i64, _: i64, _: i64, _: bool, _: i64) -> SqlResult<()> { self.rows_emitted += 1; Ok(()) }
    fn close_federation_membership(&mut self, _: i64, _: i64, _: i64, _: i64, _: i64) -> SqlResult<()> { Ok(()) }
    fn insert_technology(&mut self, _: i64, _: i64, _: i64, _: bool) -> SqlResult<()> { self.rows_emitted += 1; Ok(()) }
    fn complete_technology(&mut self, _: i64, _: i64, _: i64) -> SqlResult<()> { Ok(()) }
    fn insert_storyline(&mut self, _: i64, _: &str, _: i64, _: Option<&str>, _: &str, _: Option<&str>, _: i64, _: Option<i64>, _: Option<f64>, _: Option<f64>, _: Option<i64>, _: Option<i64>, _: Option<i64>, _: Option<i64>, _: Option<i64>) -> SqlResult<()> { self.rows_emitted += 1; Ok(()) }
    fn update_storyline(&mut self, _: i64, _: &str, _: Option<&str>, _: i64, _: Option<i64>, _: Option<f64>, _: Option<f64>, _: Option<i64>, _: Option<i64>, _: Option<i64>) -> SqlResult<()> { Ok(()) }
    fn insert_war(&mut self, _: i64, _: i64, _: i64, _: Option<&str>, _: i64, _: i64, _: f64, _: f64, _: &str) -> SqlResult<()> { self.rows_emitted += 1; Ok(()) }
    fn update_war(&mut self, _: i64, _: Option<&str>, _: i64, _: f64, _: f64, _: &str) -> SqlResult<()> { Ok(()) }
    fn insert_war_participant(&mut self, _: i64, _: i64, _: i64, _: Option<i64>, _: bool, _: Option<&str>, _: &str) -> SqlResult<()> { self.rows_emitted += 1; Ok(()) }
    fn update_war_participant_goal(&mut self, _: i64, _: &str) -> SqlResult<()> { Ok(()) }
    fn insert_combat(&mut self, _: i64, _: i64, _: Option<i64>, _: i64, _: i64, _: bool, _: f64, _: f64, _: &str) -> SqlResult<()> { self.rows_emitted += 1; Ok(()) }
    fn insert_combat_participant(&mut self, _: i64, _: i64, _: i64, _: bool) -> SqlResult<()> { self.rows_emitted += 1; Ok(()) }
    fn insert_historical_event(&mut self, _: &HistoricalEventRow<'_>) -> SqlResult<()> { self.rows_emitted += 1; Ok(()) }
    fn update_event_end(&mut self, _: i64, _: i64) -> SqlResult<()> { Ok(()) }
    fn update_event_known(&mut self, _: i64, _: bool) -> SqlResult<()> { Ok(()) }
    fn update_event_end_and_known(&mut self, _: i64, _: i64, _: bool) -> SqlResult<()> { Ok(()) }
    fn update_event_target(&mut self, _: i64, _: i64) -> SqlResult<()> { Ok(()) }
    fn update_event_leader(&mut self, _: i64, _: i64) -> SqlResult<()> { Ok(()) }
    fn update_event_end_and_desc(&mut self, _: i64, _: i64, _: i64) -> SqlResult<()> { Ok(()) }
    fn update_event_storyline(&mut self, _: i64, _: i64, _: Option<i64>) -> SqlResult<()> { Ok(()) }
    fn update_event_fc(&mut self, _: i64, _: Option<i64>, _: i64, _: Option<i64>) -> SqlResult<()> { Ok(()) }
    fn update_event_end_and_planet(&mut self, _: i64, _: i64, _: Option<i64>, _: Option<i64>) -> SqlResult<()> { Ok(()) }
    fn insert_planetstats(&mut self, _: i64, _: i64, _: i64, _: i64, _: i64, _: i64, _: f64, _: f64, _: f64, _: f64, _: f64, _: f64) -> SqlResult<()> { self.rows_emitted += 1; Ok(()) }
    fn insert_popstats(&mut self, _: u8, _: i64, _: i64, _: i64, _: i64, _: i64, _: i64, _: f64, _: f64, _: f64, _: f64, _: f64) -> SqlResult<()> { self.rows_emitted += 1; Ok(()) }
}
