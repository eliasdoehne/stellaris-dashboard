//! Persistent in-memory campaign state (`CampaignState`) across saves.
//!
//! It holds what the processors would otherwise query from the database for each save: the known
//! entities, open events, shared descriptions and the next primary keys.

use pyo3::FromPyObject;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::importer::clausewitz_json::fleet_composition_hull_idx;
use crate::importer::disclosure::IntelLevels;
use crate::importer::extract_full::PlanetPlace;

#[derive(Default)]
pub struct IdGen {
    pub game: i64,
    pub gamestate: i64,
    pub shared_description: i64,
    pub system: i64,
    pub hyperlane: i64,
    pub bypass: i64,
    pub nebula: i64,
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
    pub system_object: i64,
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
    pub spy_network: i64,
    pub espionage_asset: i64,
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

#[derive(Clone, Debug)]
pub struct CountryState {
    pub db_id: i64,
    pub ingame_id: i64,
    pub is_player: bool,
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
            .is_some_and(|ct| meta.real_country_types.contains(ct))
    }

    #[inline]
    pub fn is_crisis(&self, meta: &GameInfoMetadata) -> bool {
        self.country_type
            .as_deref()
            .is_some_and(|ct| meta.crisis_country_types.contains(ct))
    }
}

#[derive(Clone, Debug)]
pub struct PlanetState {
    pub db_id: i64,
    pub system_db_id: Option<i64>,
    pub name_raw_hash: u64,
    pub name_json: String,
    pub planet_class: Option<String>,
    pub place: PlanetPlace,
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

/// What is stored about a starbase, station or megastructure. Another row begins when any of it changes.
#[derive(Clone, Debug, PartialEq)]
pub struct SystemObject {
    pub system_db_id: i64,
    pub planet_db_id: Option<i64>,
    pub country_db_id: Option<i64>,
    pub description_id: i64,
    pub x: f64,
    pub y: f64,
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

#[derive(Clone, Debug)]
pub struct GovState {
    pub db_id: i64,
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

#[derive(Clone, Debug)]
pub struct FederationState {
    pub db_id: i64,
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

#[derive(Clone, Debug, Default, PartialEq)]
pub struct StorylineStateRec {
    pub db_id: i64,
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

/// A spy network that is in use.
#[derive(Clone, Debug)]
pub struct SpyNetworkState {
    pub db_id: i64,
    pub event_id: Option<i64>,
    pub leader_db_id: Option<i64>,
    pub progress: f64,
    pub start_date_days: i64,
}

/// An asset that is not lost.
#[derive(Clone, Debug)]
pub struct EspionageAssetState {
    pub db_id: i64,
    pub event_id: Option<i64>,
    pub operation_db_id: Option<i64>,
    pub start_date_days: i64,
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

#[derive(Clone, Debug)]
pub struct WarState {
    pub db_id: i64,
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

/// What the importer needs to know from the game files and the settings.
/// Read from the attributes of a Python `game_info.ImporterMetadata`, which documents the sources.
#[derive(Clone, Debug, Default, FromPyObject)]
pub struct GameInfoMetadata {
    /// Archaeological site type -> number of stages
    pub dig_site_stages: FxHashMap<String, i64>,
    /// Espionage operation type -> number of chapters
    pub operation_chapters: FxHashMap<String, i64>,
    pub hidden_situations: FxHashSet<String>,
    pub colonizable_planet_classes: FxHashSet<String>,
    pub real_country_types: FxHashSet<String>,
    pub crisis_country_types: FxHashSet<String>,
    pub end_game_crisis_types: FxHashSet<String>,
    /// Megastructure stage -> (canonical final stage, whether it is finished)
    pub megastructure_stages: FxHashMap<String, (String, bool)>,
    /// Hull index (0..6) of designable military ship sizes that `fleet_composition_hull_idx` does not know
    pub ship_size_hulls: FxHashMap<String, usize>,
    pub science_ship_sizes: FxHashSet<String>,
    /// Selects the player's country in multiplayer games
    pub mp_username: Option<String>,
}

impl GameInfoMetadata {
    #[inline]
    pub fn megastructure_stage<'a>(&'a self, ms_type: &str) -> Option<(&'a str, bool)> {
        self.megastructure_stages
            .get(ms_type)
            .map(|(final_stage, finished)| (final_stage.as_str(), *finished))
    }

    #[inline]
    pub fn hull_idx(&self, ship_size: &str) -> Option<usize> {
        fleet_composition_hull_idx(ship_size).or_else(|| self.ship_size_hulls.get(ship_size).copied())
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

    // Shared descriptions intern pool
    pub descriptions: FxHashMap<String, i64>,

    // Core entities
    pub systems: FxHashMap<i64, SystemState>,
    pub countries: FxHashMap<i64, CountryState>,
    /// The player's country, None in an observer game
    pub player_db_id: Option<i64>,
    /// country_db_id -> what the player knows of the country they have met, as of the last save
    pub intel: FxHashMap<i64, IntelLevels>,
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
    /// network_id -> network in use
    pub spy_networks: FxHashMap<i64, SpyNetworkState>,
    /// network_id -> when it was last in use
    pub faded_spy_networks: FxHashMap<i64, i64>,
    /// op_id -> storyline, also of the operations that are over
    pub operations: FxHashMap<i64, StorylineStateRec>,
    /// storyline_db_id -> number of finished chapters
    pub operation_chapters: FxHashMap<i64, i64>,
    pub espionage_assets: FxHashMap<i64, EspionageAssetState>,
    /// (target_country_db_id, desc_id, end_date)
    pub known_reports: FxHashSet<(i64, i64, i64)>,
    pub known_relics: FxHashSet<(i64, String)>,
    /// ms_id -> (event_id, family, start_date_days, finished)
    pub megastructures: FxHashMap<i64, (i64, String, i64, bool)>,
    pub known_leviathans: FxHashSet<(i64, i64)>,
    pub known_galaxy_keys: FxHashSet<String>,
    pub known_galaxy_pairs: FxHashSet<(String, i64)>,
    pub destroyed_countries: FxHashSet<i64>, // country_db_id
    /// subject_ingame_id -> (event_id, overlord_db_id, start_date_days)
    pub open_subjects: FxHashMap<i64, (i64, i64, i64)>,

    /// The open rows, by kind and in-game ID: (system_object_id, content)
    pub system_objects: FxHashMap<(&'static str, i64), (i64, SystemObject)>,

    // Wars
    pub wars: FxHashMap<i64, WarState>, // war_ingame_id -> latest WarState
}

impl CampaignState {
    pub fn new(game_name: String, game_meta: GameInfoMetadata) -> Self {
        Self {
            ids: IdGen::default(),
            game_id: None,
            game_name,
            game_meta,
            seen_dates: FxHashSet::default(),
            prev_date: None,
            prev_save_country_ingame_ids: Vec::new(),
            descriptions: FxHashMap::default(),
            systems: FxHashMap::default(),
            countries: FxHashMap::default(),
            player_db_id: None,
            intel: FxHashMap::default(),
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
            spy_networks: FxHashMap::default(),
            faded_spy_networks: FxHashMap::default(),
            operations: FxHashMap::default(),
            operation_chapters: FxHashMap::default(),
            espionage_assets: FxHashMap::default(),
            known_reports: FxHashSet::default(),
            known_relics: FxHashSet::default(),
            megastructures: FxHashMap::default(),
            known_leviathans: FxHashSet::default(),
            known_galaxy_keys: FxHashSet::default(),
            known_galaxy_pairs: FxHashSet::default(),
            destroyed_countries: FxHashSet::default(),
            open_subjects: FxHashMap::default(),
            system_objects: FxHashMap::default(),
            wars: FxHashMap::default(),
        }
    }
}
