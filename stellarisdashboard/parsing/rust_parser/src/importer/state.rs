//! Persistent in-memory campaign state (`CampaignState`) across saves.
//!
//! Eliminates 100% of per-save SQL `SELECT` scans during multi-save campaign imports by keeping
//! dense `FxHashMap` entity indices, open historical spans, deduplicated `shared_description`
//! string IDs, and monotonic primary-key allocators in Rust RAM (~3–8 MiB total for an entire
//! endgame galaxy!).

use rustc_hash::{FxHashMap, FxHashSet};

#[derive(Default)]
pub struct IdGen {
    pub game: i64,
    pub gamestate: i64,
    pub shared_description: i64,
    pub system: i64,
    pub hyperlane: i64,
    pub bypass: i64,
    pub country: i64,
    pub system_ownership: i64,
    pub country_data: i64,
    pub budget_item: i64,
    pub diplomatic_relation: i64,
    pub galactic_market_resource: i64,
    pub internal_market_resource: i64,
    pub species: i64,
    pub species_trait: i64,
    pub planet: i64,
    pub planet_building: i64,
    pub planet_deposit: i64,
    pub planet_district: i64,
    pub planet_modifier: i64,
    pub fleet: i64,
    pub leader: i64,
    pub tradition: i64,
    pub ascension_perk: i64,
    pub council_agenda: i64,
    pub government: i64,
    pub policy: i64,
    pub political_faction: i64,
    pub federation: i64,
    pub federation_membership: i64,
    pub technology: i64,
    pub storyline: i64,
    pub war: i64,
    pub war_participant: i64,
    pub combat: i64,
    pub combat_participant: i64,
    pub historical_event: i64,
    pub planetstats: i64,
    pub popstats_ethos: i64,
    pub popstats_faction: i64,
    pub popstats_job: i64,
    pub popstats_species: i64,
    pub popstats_stratum: i64,
}

#[derive(Clone, Debug)]
pub struct SystemState {
    pub db_id: i64,
    pub name_raw_hash: u64,
    pub name_json: String,
    pub owner_country_db_id: Option<i64>,
    pub owner_country_ingame_id: Option<i64>,
    /// Latest SystemOwnership row: (ownership_db_id, owner_country_db_id, start_date_days, end_date_days)
    pub latest_ownership: Option<(i64, i64, i64, i64)>,
    /// Latest open/uncredited lost_system event for crisis conquest crediting: (event_id, prev_owner_db_id, start_date_days)
    pub last_uncredited_lost_event: Option<(i64, i64, i64)>,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct CountryState {
    pub db_id: i64,
    pub ingame_id: i64,
    pub is_player: bool,
    pub is_other_player: bool,
    pub name_raw_hash: u64,
    pub country_name: String,
    pub country_type: Option<String>,
    pub primary_color: String,
    pub secondary_color: String,
    pub origin: Option<String>,
    pub pre_ftl_age: Option<String>,
    pub crisis_level: Option<i64>,
    pub first_player_contact_date: Option<i64>,
    pub capital_planet_db_id: Option<i64>,
    pub ruler_db_id: Option<i64>,
    pub last_attitude: &'static str,
    pub last_seen_date: i64,
}

impl CountryState {
    #[inline]
    pub fn has_met_player(&self) -> bool {
        self.is_player || self.first_player_contact_date.is_some()
    }

    #[inline]
    pub fn is_real(&self, meta: &GameInfoMetadata) -> bool {
        self.country_type
            .as_deref()
            .map(|ct| meta.is_real_country(ct))
            .unwrap_or(false)
    }

    #[inline]
    pub fn is_crisis(&self, meta: &GameInfoMetadata) -> bool {
        self.country_type
            .as_deref()
            .map(|ct| meta.is_crisis_country(ct))
            .unwrap_or(false)
    }
}

#[derive(Clone, Debug)]
pub struct PlanetState {
    pub db_id: i64,
    pub system_db_id: Option<i64>,
    pub name_raw_hash: u64,
    pub name_json: String,
    pub planet_class: Option<String>,
    pub colonized_date: Option<i64>,
    pub deposits_sig: u64,
    pub districts_hash: Option<i64>,
    pub deposits_hash: Option<i64>,
    pub buildings_hash: Option<i64>,
    pub modifiers_hash: Option<i64>,
    /// Existing child rows keyed by desc_id -> (row_id, count_or_expiry)
    pub districts: FxHashMap<i64, (i64, i64)>,
    pub buildings: FxHashMap<i64, (i64, i64)>,
    pub deposits: FxHashMap<i64, (i64, i64)>,
    pub modifiers: FxHashMap<i64, (i64, Option<i64>)>,
}

#[derive(Clone, Debug)]
pub struct LeaderState {
    pub db_id: i64,
    pub country_db_id: Option<i64>,
    pub country_ingame_id: Option<i64>,
    pub species_db_id: Option<i64>,
    pub fleet_db_id: Option<i64>,
    pub name_raw_hash: u64,
    pub first_name: String,
    pub leader_class: String,
    pub gender: String,
    pub ethic: String,
    pub subclass: String,
    pub traits: String,
    pub last_level: i64,
    pub is_active: bool,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct GovState {
    pub db_id: i64,
    pub start_date_days: i64,
    pub gov_name: String,
    pub gov_type: String,
    pub authority: String,
    pub ethics: Vec<String>,
    pub civics: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct ActivePolicyState {
    pub db_id: i64,
    pub selected_text: String,
}

#[derive(Clone, Debug)]
pub struct UnresolvedAgendaState {
    pub db_id: i64,
    pub name_text: String,
    pub prep_event_id: Option<i64>,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct FederationState {
    pub db_id: i64,
    pub ingame_id: i64,
    pub name: String,
    pub start_date_days: i64,
    pub end_date_days: Option<i64>,
    pub fed_type: Option<String>,
    pub level: Option<i64>,
    /// country_ingame_id -> (membership_db_id, country_db_id, is_associate, start_date_days)
    pub open_memberships: FxHashMap<i64, (i64, i64, bool, i64)>,
}

#[derive(Clone, Debug)]
pub struct OpenFedPresident {
    pub event_id: i64,
    pub country_db_id: i64,
    pub start_date_days: i64,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct StorylineStateRec {
    pub db_id: i64,
    pub title: Option<String>,
    pub state: &'static str,
    pub outcome: Option<String>,
    pub start_date_days: i64,
    pub end_date_days: Option<i64>,
    pub progress: Option<f64>,
    pub progress_per_month: Option<f64>,
    pub country_db_id: Option<i64>,
    pub target_country_db_id: Option<i64>,
    pub leader_db_id: Option<i64>,
    pub system_db_id: Option<i64>,
    pub planet_db_id: Option<i64>,
    pub span_event_id: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct WarParticipantState {
    pub db_id: i64,
    pub country_db_id: i64,
    pub country_ingame_id: i64,
    pub is_attacker: bool,
    pub call_type: String,
    pub war_goal: Option<String>,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub struct WarState {
    pub db_id: i64,
    pub ingame_id: i64,
    pub start_date_days: i64,
    pub end_date_days: i64,
    pub awe: f64,
    pub dwe: f64,
    pub outcome: &'static str,
    pub participants: Vec<WarParticipantState>,
    /// Deduplication set for battles in this war
    pub seen_combats: FxHashSet<(i64, Option<i64>, &'static str, bool, u64, u64)>,
    pub peace_events_recorded: FxHashSet<i64>,
}

#[derive(Clone, Debug)]
pub struct OpenAnomaly {
    pub event_id: i64,
    pub country_db_id: i64,
    pub leader_db_id: Option<i64>,
    pub leader_country_db_id: Option<i64>,
    pub planet_db_id: i64,
    pub system_db_id: Option<i64>,
    pub desc_id: i64,
}

#[derive(Clone, Debug)]
pub struct OpenFirstContactEvent {
    pub event_id: i64,
    pub end_date_days: Option<i64>,
    pub status: String,
    pub leader_db_id: Option<i64>,
    pub storyline_db_id: Option<i64>,
}

#[derive(Clone, Debug, Default)]
pub struct GameInfoMetadata {
    /// Archaeological site type -> total stage count (from Stellaris common/archaeological_site_types).
    pub dig_site_stages: FxHashMap<String, i64>,
    /// Situation types with `show_in_outliner = no` (from Stellaris common/situations).
    pub hidden_situations: FxHashSet<String>,
    /// Planet classes with `colonizable = yes` (from Stellaris common/planet_classes).
    pub colonizable_planet_classes: FxHashSet<String>,
    /// Country types with `counts_for_victory = yes` (from Stellaris common/country_types).
    pub real_country_types: FxHashSet<String>,
    /// Crisis country types (from `is_crisis_faction` scripted trigger + `end_game_crisis = yes`).
    pub crisis_country_types: FxHashSet<String>,
    /// Endgame crisis country types (`end_game_crisis = yes` from Stellaris common/country_types).
    pub end_game_crisis_types: FxHashSet<String>,
    /// Major megastructure stage -> (canonical_final_stage, is_finished) (from common/megastructures).
    pub megastructure_stages: FxHashMap<String, (String, bool)>,
    /// Fallback hull index (0..6) for designable military ship sizes (from common/ship_sizes).
    pub ship_size_hulls: FxHashMap<String, usize>,
    /// Ship sizes with `class = shipclass_science_ship` (from common/ship_sizes).
    pub science_ship_sizes: FxHashSet<String>,
    /// Optional multiplayer username (`config.CONFIG.mp_username`) to select the player's country.
    pub mp_username: Option<String>,
}

impl GameInfoMetadata {
    #[inline]
    pub fn is_hidden_situation(&self, s: &str) -> bool {
        if !self.hidden_situations.is_empty() {
            self.hidden_situations.contains(s)
        } else {
            crate::importer::clausewitz_json::is_hidden_situation(s)
        }
    }

    #[inline]
    pub fn is_colonizable_planet(&self, pc: &str) -> bool {
        if !self.colonizable_planet_classes.is_empty() {
            self.colonizable_planet_classes.contains(pc)
        } else {
            crate::importer::clausewitz_json::is_colonizable_planet(pc)
        }
    }

    #[inline]
    pub fn is_real_country(&self, ct: &str) -> bool {
        if !self.real_country_types.is_empty() {
            self.real_country_types.contains(ct)
        } else {
            crate::importer::clausewitz_json::is_real_country(ct)
        }
    }

    #[inline]
    pub fn is_crisis_country(&self, ct: &str) -> bool {
        if !self.crisis_country_types.is_empty() {
            self.crisis_country_types.contains(ct)
        } else {
            crate::importer::clausewitz_json::is_crisis_country(ct)
        }
    }

    #[inline]
    pub fn is_end_game_crisis(&self, ct: &str) -> bool {
        if !self.end_game_crisis_types.is_empty() {
            self.end_game_crisis_types.contains(ct)
        } else {
            crate::importer::clausewitz_json::is_end_game_crisis_country(ct)
        }
    }

    #[inline]
    pub fn megastructure_stage<'a>(&'a self, ms_type: &str) -> Option<(&'a str, bool)> {
        if !self.megastructure_stages.is_empty() {
            self.megastructure_stages
                .get(ms_type)
                .map(|(final_k, finished)| (final_k.as_str(), *finished))
        } else {
            crate::importer::clausewitz_json::megastructure_stage(ms_type)
        }
    }

    #[inline]
    pub fn fleet_composition_hull_idx(&self, ship_size: &str) -> Option<usize> {
        crate::importer::clausewitz_json::fleet_composition_hull_idx(ship_size)
            .or_else(|| self.ship_size_hulls.get(ship_size).copied())
    }

    #[inline]
    pub fn is_science_ship(&self, ship_size: &str) -> bool {
        if !self.science_ship_sizes.is_empty() {
            self.science_ship_sizes.contains(ship_size)
        } else {
            ship_size == "science"
        }
    }
}

/// Complete persistent state for a campaign across any number of saves.
pub struct CampaignState {
    pub ids: IdGen,
    pub game_id: Option<i64>,
    pub game_name: String,
    pub game_meta: GameInfoMetadata,
    pub seen_dates: FxHashSet<i64>,
    pub prev_date: Option<i64>,
    pub prev_save_country_ingame_ids: Vec<i64>,
    pub rng_state: u64,

    // Shared descriptions intern pool
    pub descriptions: FxHashMap<String, i64>,

    // Core entities
    pub systems: FxHashMap<i64, SystemState>,
    pub countries: FxHashMap<i64, CountryState>,
    pub species: FxHashMap<i64, i64>, // ingame_id -> db_id
    pub planets: FxHashMap<i64, PlanetState>,
    pub leaders: FxHashMap<i64, LeaderState>,
    pub fleets: FxHashMap<i64, (i64, String, bool)>, // ingame_id -> (db_id, name_json, is_civ)

    // Diplomatic relations: (owner_ingame, target_ingame) -> (row_db_id, active_flags_u16)
    pub diplo_relations: FxHashMap<(i64, i64), (i64, u16)>,
    // Latest diplomatic historical event per (event_type_str, country_db_id, target_country_db_id) -> event_id
    pub diplo_events: FxHashMap<(&'static str, i64, i64), i64>,

    // Traditions / Ascension perks / Edicts / Techs
    pub country_traditions: FxHashMap<i64, FxHashSet<String>>,
    pub country_ascension_perks: FxHashMap<i64, FxHashSet<String>>,
    pub seen_edicts: FxHashSet<(i64, i64, Option<i64>)>, // (country_db_id, desc_id, expiry_date)
    /// (country_db_id, tech_name) -> (tech_db_id, is_completed, event_id_opt)
    pub country_techs: FxHashMap<(i64, String), (i64, bool, Option<i64>)>,

    // Ruler / Council / Government / Policy / Factions
    /// (country_db_id, leader_db_id) -> latest ruled_empire event_id
    pub ruler_events: FxHashMap<(i64, i64), i64>,
    /// (country_db_id, desc_id) -> (event_id, leader_db_id)
    pub open_councilor_events: FxHashMap<(i64, i64), (i64, i64)>,
    pub unresolved_agendas: FxHashMap<i64, UnresolvedAgendaState>,
    pub latest_governments: FxHashMap<i64, GovState>,
    pub active_policies: FxHashMap<(i64, String), ActivePolicyState>,
    /// (faction_ingame_id, country_db_id) -> faction_db_id
    pub factions: FxHashMap<(i64, i64), i64>,
    /// real faction_ingame_id (>= 0) -> faction_db_id (global across countries, matching Python)
    pub real_factions: FxHashMap<i64, i64>,
    /// (country_db_id, leader_db_id, faction_db_id) -> event_id
    pub faction_leader_events: FxHashMap<(i64, i64, i64), i64>,

    // Colony / Terraform / Governor events
    pub colonization_events: FxHashMap<i64, i64>, // planet_db_id -> event_id
    pub terraforming_events: FxHashMap<(i64, Option<i64>, i64), (i64, i64)>, // (desc_id, sys_db_id, planet_db_id) -> (event_id, end_date)
    pub governing_events: FxHashMap<(&'static str, i64, Option<i64>), (i64, i64, i64, bool)>, // (etype, planet_db_id, desc_id) -> (event_id, leader_db_id, end_date, has_planet)

    // Federations & Galactic Community
    pub active_federations: FxHashMap<i64, FederationState>,
    pub open_fed_presidents: FxHashMap<i64, OpenFedPresident>, // fed_db_id -> open event
    /// (is_council: bool, country_db_id) -> (event_id, is_joined)
    pub open_galcom_membership: FxHashMap<(bool, i64), (i64, bool)>,
    pub known_resolutions: FxHashSet<(String, i64)>,
    /// (event_id, country_db_id, role_str, start_date_days)
    pub open_custodian: Option<(i64, i64, String, i64)>,

    // Envoy & Fleet commands
    /// leader_db_id -> (event_id, event_type, target_country_db_id, start_date_days)
    pub open_envoy_events: FxHashMap<i64, (i64, &'static str, Option<i64>, i64)>,
    /// leader_db_id -> (event_id, fleet_db_id)
    pub latest_fleet_cmd_events: FxHashMap<i64, (i64, i64)>,

    // Anomalies & Storylines (Dig Sites, Astral Rifts, First Contacts, Situations)
    pub open_anomalies: FxHashMap<i64, OpenAnomaly>, // planet_ingame_id -> open event
    pub dig_site_storylines: FxHashMap<i64, StorylineStateRec>,
    pub known_dig_chapters: FxHashMap<(i64, i64), (i64, Option<i64>, Option<i64>)>, // (planet_ingame, chapter) -> (event_id, storyline_id, stage_idx)
    pub rift_storylines: FxHashMap<i64, StorylineStateRec>,
    pub known_rift_steps: FxHashMap<(i64, String, i64), (i64, Option<i64>, Option<i64>)>,
    pub fc_storylines: FxHashMap<i64, StorylineStateRec>,
    pub fc_events: FxHashMap<(i64, i64, i64), OpenFirstContactEvent>, // (owner_ingame, target_ingame, start_day)
    pub fc_pairs: FxHashSet<(i64, i64)>, // (country_db_id, target_country_db_id)
    pub known_fc_stages: FxHashSet<(i64, i64)>, // (storyline_db_id, stage_index)
    pub open_situations: FxHashMap<i64, StorylineStateRec>,
    pub known_situation_stages: FxHashSet<(i64, i64)>,

    // Special projects, Espionage, Relics, Megastructures, Leviathans, Galaxy events, Destroyed, Subjects
    /// (country_ingame_id, project_key) -> Vec<event_id> (oldest first)
    pub open_special_projects: FxHashMap<(i64, String), Vec<i64>>,
    /// op_id -> (event_id, start_date_days, leader_db_id, closed)
    pub espionage_running: FxHashMap<i64, (i64, i64, Option<i64>, bool)>,
    pub espionage_completed: FxHashSet<(i64, i64, String, i64)>,
    pub known_relics: FxHashSet<(i64, String)>,
    /// ms_id -> (event_id, family, start_date_days, finished)
    pub megastructures: FxHashMap<i64, (i64, String, i64, bool)>,
    pub known_leviathans: FxHashSet<(i64, i64)>,
    pub known_galaxy_keys: FxHashSet<String>,
    pub known_galaxy_pairs: FxHashSet<(String, i64)>,
    pub destroyed_countries: FxHashSet<i64>, // country_db_id
    /// subject_ingame_id -> (event_id, overlord_db_id, start_date_days)
    pub open_subjects: FxHashMap<i64, (i64, i64, i64)>,

    // Wars
    pub wars: FxHashMap<i64, WarState>, // war_ingame_id -> latest WarState
}

impl CampaignState {
    pub fn new(game_name: String) -> Self {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for &b in game_name.as_bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        Self {
            ids: IdGen::default(),
            game_id: None,
            game_name,
            game_meta: GameInfoMetadata::default(),
            seen_dates: FxHashSet::default(),
            prev_date: None,
            prev_save_country_ingame_ids: Vec::new(),
            rng_state: h | 1,
            descriptions: FxHashMap::default(),
            systems: FxHashMap::default(),
            countries: FxHashMap::default(),
            species: FxHashMap::default(),
            planets: FxHashMap::default(),
            leaders: FxHashMap::default(),
            fleets: FxHashMap::default(),
            diplo_relations: FxHashMap::default(),
            diplo_events: FxHashMap::default(),
            country_traditions: FxHashMap::default(),
            country_ascension_perks: FxHashMap::default(),
            seen_edicts: FxHashSet::default(),
            country_techs: FxHashMap::default(),
            ruler_events: FxHashMap::default(),
            open_councilor_events: FxHashMap::default(),
            unresolved_agendas: FxHashMap::default(),
            latest_governments: FxHashMap::default(),
            active_policies: FxHashMap::default(),
            factions: FxHashMap::default(),
            real_factions: FxHashMap::default(),
            faction_leader_events: FxHashMap::default(),
            colonization_events: FxHashMap::default(),
            terraforming_events: FxHashMap::default(),
            governing_events: FxHashMap::default(),
            active_federations: FxHashMap::default(),
            open_fed_presidents: FxHashMap::default(),
            open_galcom_membership: FxHashMap::default(),
            known_resolutions: FxHashSet::default(),
            open_custodian: None,
            open_envoy_events: FxHashMap::default(),
            latest_fleet_cmd_events: FxHashMap::default(),
            open_anomalies: FxHashMap::default(),
            dig_site_storylines: FxHashMap::default(),
            known_dig_chapters: FxHashMap::default(),
            rift_storylines: FxHashMap::default(),
            known_rift_steps: FxHashMap::default(),
            fc_storylines: FxHashMap::default(),
            fc_events: FxHashMap::default(),
            fc_pairs: FxHashSet::default(),
            known_fc_stages: FxHashSet::default(),
            open_situations: FxHashMap::default(),
            known_situation_stages: FxHashSet::default(),
            open_special_projects: FxHashMap::default(),
            espionage_running: FxHashMap::default(),
            espionage_completed: FxHashSet::default(),
            known_relics: FxHashSet::default(),
            megastructures: FxHashMap::default(),
            known_leviathans: FxHashSet::default(),
            known_galaxy_keys: FxHashSet::default(),
            known_galaxy_pairs: FxHashSet::default(),
            destroyed_countries: FxHashSet::default(),
            open_subjects: FxHashMap::default(),
            wars: FxHashMap::default(),
        }
    }

    /// Deterministic fast PRNG in [-15, 15] for leader birth-date jitter.
    #[inline]
    pub fn next_birth_jitter(&mut self) -> i64 {
        let mut x = self.rng_state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng_state = x;
        (x % 31) as i64 - 15
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_game_meta_empty_falls_back_to_vanilla() {
        let meta = GameInfoMetadata::default();
        assert!(meta.is_colonizable_planet("pc_continental"));
        assert!(meta.is_colonizable_planet("pc_volcanic"));
        assert!(!meta.is_colonizable_planet("pc_barren"));
        assert!(meta.is_real_country("default"));
        assert!(!meta.is_real_country("primitive"));
        assert!(meta.is_crisis_country("swarm"));
        assert!(meta.is_crisis_country("gray_goo"));
        assert!(meta.is_end_game_crisis("swarm"));
        assert!(!meta.is_end_game_crisis("gray_goo"));
        assert!(meta.is_hidden_situation("pre_ftl_tech_progress_situation"));
        assert_eq!(
            meta.megastructure_stage("dyson_sphere_0"),
            Some(("dyson_sphere_5", false))
        );
        assert_eq!(
            meta.megastructure_stage("dyson_sphere_5"),
            Some(("dyson_sphere_5", true))
        );
        assert_eq!(meta.fleet_composition_hull_idx("frigate"), Some(0));
        assert_eq!(meta.fleet_composition_hull_idx("corvette"), Some(1));
        assert!(meta.is_science_ship("science"));
        assert!(!meta.is_science_ship("explorer_vessel"));
    }

    #[test]
    fn test_game_meta_dynamic_overrides_and_fallbacks() {
        let mut meta = GameInfoMetadata::default();
        meta.colonizable_planet_classes
            .insert("pc_mod_paradise".to_string());
        meta.real_country_types.insert("mod_empire".to_string());
        meta.crisis_country_types.insert("mod_crisis".to_string());
        meta.end_game_crisis_types
            .insert("mod_endgame_crisis".to_string());
        meta.hidden_situations.insert("mod_hidden_sit".to_string());
        meta.megastructure_stages.insert(
            "giga_birch_0".to_string(),
            ("giga_birch_3".to_string(), false),
        );
        meta.megastructure_stages.insert(
            "giga_birch_3".to_string(),
            ("giga_birch_3".to_string(), true),
        );
        // Frigate is 1 in slot-size fallback, but canonical hull mapping must still return 0.
        meta.ship_size_hulls.insert("frigate".to_string(), 1);
        meta.ship_size_hulls
            .insert("nsc_dreadnought".to_string(), 5);
        meta.science_ship_sizes.insert("explorer_vessel".to_string());

        assert!(meta.is_colonizable_planet("pc_mod_paradise"));
        assert!(!meta.is_colonizable_planet("pc_continental"));
        assert!(meta.is_real_country("mod_empire"));
        assert!(!meta.is_real_country("default"));
        assert!(meta.is_crisis_country("mod_crisis"));
        assert!(meta.is_end_game_crisis("mod_endgame_crisis"));
        assert!(meta.is_hidden_situation("mod_hidden_sit"));
        assert!(!meta.is_hidden_situation("pre_ftl_tech_progress_situation"));
        assert_eq!(
            meta.megastructure_stage("giga_birch_0"),
            Some(("giga_birch_3", false))
        );
        assert_eq!(
            meta.megastructure_stage("giga_birch_3"),
            Some(("giga_birch_3", true))
        );
        assert_eq!(meta.fleet_composition_hull_idx("frigate"), Some(0));
        assert_eq!(meta.fleet_composition_hull_idx("nsc_dreadnought"), Some(5));
        assert!(meta.is_science_ship("explorer_vessel"));
        assert!(!meta.is_science_ship("science"));
    }
}
