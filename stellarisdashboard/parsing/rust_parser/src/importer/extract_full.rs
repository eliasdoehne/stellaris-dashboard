//! Reads a save into typed records, in one pass over the text and without an intermediate tree.
//!
//! The records borrow from the text of the save and cover all fields that the processors read.

use crate::scalar::{parse_f64_ascii, parse_i64_ascii};
use crate::simd_scan::{scan_quoted_end, scan_unquoted_end, skip_balanced_braces, skip_ws};
use crate::zip_io::{read_zip_entry, PaddedBytes};
use rustc_hash::{FxHashMap, FxHashSet};

// ===========================================================================
// Zero-Copy Typed Save Data Model (100% of all 44 tables / 46 processors)
// ===========================================================================

#[derive(Debug, Default)]
pub struct SaveData<'a> {
    pub date: &'a str,
    pub galaxy_template: &'a str,
    pub galaxy_shape: &'a str,
    pub galaxy_difficulty: &'a str,
    pub players: Vec<(&'a str, i64)>,
    pub global_flags: Vec<(&'a str, Option<i64>)>,

    pub systems: Vec<SystemRec<'a>>,
    pub bypasses: FxHashMap<i64, BypassRec<'a>>,
    pub nebulae: Vec<NebulaRec<'a>>,
    pub countries: Vec<CountryRec<'a>>,
    pub starbases: FxHashMap<i64, StarbaseRec<'a>>,
    pub ships: FxHashMap<i64, ShipRec<'a>>,
    pub ship_designs: FxHashMap<i64, Vec<&'a str>>,
    pub fleets: Vec<FleetRec<'a>>,
    pub trade_deals: Vec<TradeDealRec<'a>>,
    pub market: MarketRec<'a>,
    pub species: Vec<SpeciesRec<'a>>,
    pub planets: FxHashMap<i64, PlanetRec<'a>>,
    /// Planet IDs present in `planets.planet` with a non-block value (e.g. `5689=none`).
    pub none_planets: FxHashSet<i64>,
    pub colonies: FxHashMap<i64, ColonyRec<'a>>,
    pub has_colony_table: bool,
    pub districts: FxHashMap<i64, DistrictRec<'a>>,
    pub zones: FxHashMap<i64, Vec<i64>>,
    pub buildings: FxHashMap<i64, &'a str>,
    pub deposits: FxHashMap<i64, &'a str>,
    pub sectors: FxHashMap<i64, SectorRec<'a>>,
    pub leaders: FxHashMap<i64, LeaderRec<'a>>,
    pub council_positions: Vec<CouncilPosRec<'a>>,
    pub pop_factions: Vec<PopFactionRec<'a>>,
    pub federations: Vec<FederationRec<'a>>,
    pub galactic_community: GalacticCommunityRec<'a>,
    pub resolutions: Vec<ResolutionRec<'a>>,
    pub arch_sites: Vec<ArchSiteRec<'a>>,
    pub astral_rifts: Vec<AstralRiftRec<'a>>,
    pub first_contacts: Vec<FirstContactRec<'a>>,
    pub situations: Vec<SituationRec<'a>>,
    pub espionage_ops: Vec<EspionageOpRec<'a>>,
    pub spy_networks: FxHashMap<i64, SpyNetworkRec<'a>>,
    pub espionage_assets: FxHashMap<i64, EspionageAssetRec<'a>>,
    pub megastructures: FxHashMap<i64, MegastructureRec<'a>>,
    pub agreements: Vec<AgreementRec<'a>>,
    pub wars: Vec<WarRec<'a>>,
    pub truces: FxHashMap<i64, TruceRec<'a>>,
    pub pop_jobs: Vec<PopJobRec<'a>>,
    pub pop_groups: Vec<PopGroupRec<'a>>,
}

#[derive(Debug, Default)]
pub struct SystemRec<'a> {
    pub id: i64,
    pub name_raw: &'a str,
    pub star_class: &'a str,
    pub x: f64,
    pub y: f64,
    pub hyperlanes: Vec<i64>,
    pub starbases: Vec<i64>,
    pub planets: Vec<i64>,
    pub bypasses: Vec<i64>,
    pub previous_owner: Option<i64>,
}

#[derive(Debug, Default)]
pub struct NebulaRec<'a> {
    pub name_raw: &'a str,
    pub x: f64,
    pub y: f64,
    pub radius: f64,
}

#[derive(Debug, Default)]
pub struct BypassRec<'a> {
    pub btype: &'a str,
    pub active: bool,
    pub connections: Vec<i64>,
}

#[derive(Debug, Default)]
pub struct CountryRec<'a> {
    pub id: i64,
    pub ctype: Option<&'a str>,
    pub name_raw: &'a str,
    pub flag_colors: Vec<&'a str>,
    pub origin: Option<&'a str>,
    pub pre_ftl_age: Option<&'a str>,
    pub authority: Option<&'a str>,
    pub gov_type: Option<&'a str>,
    pub civics: Vec<&'a str>,
    pub council_agenda: Option<&'a str>,
    pub council_agenda_cooldowns: Vec<(&'a str, &'a str)>,
    pub personality: Option<&'a str>,
    pub ethos: Vec<&'a str>,
    pub ruler: Option<i64>,
    pub capital: Option<i64>,
    pub overlord: Option<i64>,
    pub subject_date: Option<&'a str>,
    pub last_changed_country_type: Option<&'a str>,
    pub owned_planets: Vec<i64>,
    pub owned_leaders: Vec<i64>,
    pub owned_fleets: Vec<i64>,
    pub owned_sectors: Vec<i64>,
    pub traditions: Vec<&'a str>,
    pub ascension_perks: Vec<&'a str>,
    pub edicts: Vec<EdictRec<'a>>,
    pub active_policies: Vec<PolicyRec<'a>>,
    pub tech_completed: Vec<(&'a str, i64)>,
    pub tech_queues: Vec<TechQueueRec<'a>>,
    pub victory_rank: i64,
    pub victory_score: f64,
    pub economy_power: f64,
    pub tech_power: f64,
    pub military_power: f64,
    pub fleet_size: f64,
    pub empire_size: f64,
    pub empire_cohesion: f64,
    pub ai_attitudes: Vec<(i64, &'a str)>,
    pub budget_balance: Vec<(&'a str, Vec<(&'a str, f64)>)>,
    pub relations: Vec<RelationRec>,
    pub has_market_access: bool,
    pub flags: Vec<(&'a str, Option<i64>)>,
    pub crisis_levels: Option<Vec<&'a str>>,
    pub relics: Vec<&'a str>,
    pub special_projects: Vec<&'a str>,
    pub last_completed_special_project: Option<&'a str>,
    pub timeline_events: Vec<TimelineEventRec<'a>>,
    /// Only read for the countries of players
    pub intel: Vec<IntelRec<'a>>,
}

/// What a country knows of another one.
#[derive(Debug, Default)]
pub struct IntelRec<'a> {
    pub country: i64,
    pub intel: f64,
    pub reports: Vec<IntelReportRec<'a>>,
}

#[derive(Debug, Default)]
pub struct IntelReportRec<'a> {
    pub category: &'a str,
    pub level: i64,
    pub end_date: &'a str,
}

#[derive(Debug, Default)]
pub struct EdictRec<'a> {
    pub edict: &'a str,
    pub date: Option<&'a str>,
    pub perpetual: bool,
}

#[derive(Debug, Default)]
pub struct PolicyRec<'a> {
    pub policy: &'a str,
    pub selected: &'a str,
    pub date: Option<&'a str>,
}

#[derive(Debug, Default)]
pub struct TechQueueRec<'a> {
    pub technology: &'a str,
    pub level: i64,
    pub date: Option<&'a str>,
}

#[derive(Debug, Default)]
pub struct TimelineEventRec<'a> {
    pub definition: &'a str,
    pub date: &'a str,
    pub data: Vec<i64>,
}

#[derive(Debug, Default)]
pub struct RelationRec {
    pub target_country: i64,
    pub flags: u16, // bitmask of the 11 diplo predicates
    pub truce_id: Option<i64>,
}

pub const DIPLO_RIVALRY: u16 = 1 << 0;
pub const DIPLO_DEFENSIVE_PACT: u16 = 1 << 1;
pub const DIPLO_FEDERATION: u16 = 1 << 2;
pub const DIPLO_NON_AGGRESSION: u16 = 1 << 3;
pub const DIPLO_CLOSED_BORDERS: u16 = 1 << 4;
pub const DIPLO_COMMUNICATIONS: u16 = 1 << 5;
pub const DIPLO_MIGRATION: u16 = 1 << 6;
pub const DIPLO_COMMERCIAL: u16 = 1 << 7;
pub const DIPLO_NEIGHBOR: u16 = 1 << 8;
pub const DIPLO_RESEARCH: u16 = 1 << 9;
pub const DIPLO_EMBASSY: u16 = 1 << 10;

#[derive(Debug, Default)]
pub struct StarbaseRec<'a> {
    pub station: Option<i64>,
    pub level: &'a str,
    pub focus: &'a str,
    pub modules: Vec<&'a str>,
    pub buildings: Vec<&'a str>,
}

#[derive(Debug, Default)]
pub struct ShipRec<'a> {
    pub fleet: Option<i64>,
    pub leader: Option<i64>,
    pub design_id: Option<i64>,
    pub growth_stage: i32,
    pub coord_origin: Option<i64>,
    pub x: f64,
    pub y: f64,
    pub colonize_date: Option<&'a str>,
}

#[derive(Debug, Default)]
pub struct FleetRec<'a> {
    pub id: i64,
    pub name_raw: &'a str,
    pub ships: Vec<i64>,
    pub military_power: f64,
    pub coord_origin: Option<i64>,
    pub anomaly_order_planets: Vec<i64>,
}

#[derive(Debug, Default)]
pub struct TradeDealRec<'a> {
    pub date: &'a str,
    pub length: i64,
    pub first_country: Option<i64>,
    pub second_country: Option<i64>,
    pub second_sensor_link: bool,
}

#[derive(Debug, Default)]
pub struct MarketRec<'a> {
    pub present: bool,
    pub galactic_resources: Vec<i64>,
    pub fluctuations: Vec<f64>,
    pub bought_by_country: Vec<Vec<f64>>,
    pub sold_by_country: Vec<Vec<f64>>,
    pub internal_countries: Vec<i64>,
    pub internal_resources: Vec<Vec<(&'a str, f64)>>,
}

#[derive(Debug, Default)]
pub struct SpeciesRec<'a> {
    pub id: i64,
    pub name_raw: &'a str,
    pub class: Option<&'a str>,
    pub base: i64,
    pub home_planet: i64,
    pub traits: Vec<&'a str>,
}

/// Where a planet or star is in its system, and how large it is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PlanetPlace {
    pub size: Option<i64>,
    /// Radius of the orbit around the star or, for a moon, around its planet.
    pub orbit: f64,
    /// Relative to the centre of the system.
    pub x: f64,
    pub y: f64,
    pub moon_of: Option<i64>,
}

#[derive(Debug, Default)]
pub struct PlanetRec<'a> {
    pub name_raw: &'a str,
    pub planet_class: Option<&'a str>,
    pub place: PlanetPlace,
    /// The fleet of the mining, research or observation station.
    pub station_fleet: Option<i64>,
    pub colony_id: Option<i64>,
    pub colonize_date: Option<&'a str>,
    pub is_under_colonization: bool,
    pub governor: Option<i64>,
    pub districts: Vec<i64>,
    pub buildings_cache: Option<Vec<i64>>,
    pub deposits: Vec<i64>,
    pub timed_modifiers: Vec<(&'a str, Option<i64>)>,
    pub planet_modifiers: Vec<&'a str>,
    pub terraform_target_class: Option<&'a str>,
    pub anomaly: Option<&'a str>,
    pub surveyed_by: Option<i64>,
    pub free_amenities: f64,
    pub free_housing: f64,
    pub stability: f64,
}

#[derive(Debug, Default)]
pub struct ColonyRec<'a> {
    pub carrier_type: &'a str,
    pub carrier_ref: Option<i64>,
    pub colonize_date: Option<&'a str>,
    pub is_under_colonization: bool,
    pub governor: Option<i64>,
    pub districts: Vec<i64>,
    pub buildings_cache: Option<Vec<i64>>,
    pub free_amenities: f64,
    pub free_housing: f64,
    pub stability: f64,
}

#[derive(Debug, Default)]
pub struct DistrictRec<'a> {
    pub dtype: &'a str,
    pub level: i64,
    pub zones: Vec<i64>,
}

#[derive(Debug, Default)]
pub struct SectorRec<'a> {
    pub name_raw: &'a str,
    pub local_capital: Option<i64>,
    pub systems: Vec<i64>,
}

#[derive(Debug, Default)]
pub struct LeaderRec<'a> {
    pub full_names_raw: &'a str,
    pub class: Option<&'a str>,
    pub gender: Option<&'a str>,
    pub level: i64,
    pub species: i64,
    pub traits: Vec<&'a str>,
    pub ethic: Option<&'a str>,
    pub job: Option<&'a str>,
    pub planet: i64,
    pub creator: Option<i64>,
    pub country: Option<i64>,
    pub age: f64,
    pub date: Option<&'a str>,
    pub start: Option<&'a str>,
    pub date_added: Option<&'a str>,
    pub location_assignment: Option<&'a str>,
    pub location_id: Option<i64>,
}

#[derive(Debug, Default)]
pub struct CouncilPosRec<'a> {
    pub id: i64,
    pub country: Option<i64>,
    pub leader: Option<i64>,
    pub ptype: &'a str,
}

#[derive(Debug, Default)]
pub struct PopFactionRec<'a> {
    pub id: i64,
    pub country: Option<i64>,
    pub name_raw: &'a str,
    pub ftype: Option<&'a str>,
    pub leader: Option<i64>,
    pub approval: f64,
    pub support: f64,
}

#[derive(Debug, Default)]
pub struct FederationRec<'a> {
    pub id: i64,
    pub name_raw: &'a str,
    pub start_date: Option<&'a str>,
    pub leader: Option<i64>,
    pub members: Vec<i64>,
    pub associates: Vec<i64>,
    pub has_progression: bool,
    pub fed_type: Option<&'a str>,
    pub level: Option<i64>,
    pub last_succession_date: Option<&'a str>,
}

#[derive(Debug, Default)]
pub struct GalacticCommunityRec<'a> {
    pub present: bool,
    pub community_formed: Option<&'a str>,
    pub council_established: Option<&'a str>,
    pub leader: Option<i64>,
    pub members: Vec<i64>,
    pub council: Vec<i64>,
}

#[derive(Debug, Default)]
pub struct ResolutionRec<'a> {
    pub rtype: &'a str,
    pub pass_date: &'a str,
    pub country: Option<i64>,
    pub target: Option<i64>,
}

#[derive(Debug, Default)]
pub struct ArchSiteRec<'a> {
    pub id: i64,
    pub stype: &'a str,
    pub location_id: Option<i64>,
    pub excavator_fleet: Option<i64>,
    pub completed: Vec<(Option<i64>, Option<&'a str>)>,
}

#[derive(Debug, Default)]
pub struct AstralRiftRec<'a> {
    pub id: i64,
    pub rtype: &'a str,
    pub explorer: Option<i64>,
    pub coord_origin: Option<i64>,
    pub leader: Option<i64>,
    pub status: &'a str,
    pub completed: Vec<(&'a str, Option<&'a str>)>,
}

#[derive(Debug, Default)]
pub struct FirstContactRec<'a> {
    pub id: i64,
    pub status: &'a str,
    pub owner: Option<i64>,
    pub country: Option<i64>,
    pub date: Option<&'a str>,
    pub leader: Option<i64>,
    pub location: Option<i64>,
    pub stage: Option<&'a str>,
    pub completed: Vec<(Option<&'a str>, Option<&'a str>)>,
}

#[derive(Debug, Default)]
pub struct SituationRec<'a> {
    pub id: i64,
    pub stype: &'a str,
    pub stage: Option<i64>,
    pub country: Option<i64>,
    pub progress: Option<f64>,
    pub last_month_progress: Option<f64>,
    pub stage_durations: Vec<(Option<f64>, Option<f64>)>,
    pub target_type: Option<&'a str>,
    pub target_id: Option<i64>,
}

#[derive(Debug, Default)]
pub struct EspionageOpRec<'a> {
    pub id: i64,
    pub otype: &'a str,
    pub spy_network: Option<i64>,
    /// Dates of the monthly rolls in the current chapter
    pub log_dates: Vec<&'a str>,
    /// One date per finished chapter
    pub completed_dates: Vec<&'a str>,
    pub assigned_assets: Vec<i64>,
}

#[derive(Debug, Default)]
pub struct SpyNetworkRec<'a> {
    pub owner: Option<i64>,
    pub target: Option<i64>,
    pub leader: Option<i64>,
    pub power: f64,
    /// When the network had some infiltration for the first time
    pub formed: Option<&'a str>,
    pub stored_assets: Vec<i64>,
}

impl SpyNetworkRec<'_> {
    /// The game keeps a network for every pair of countries that ever met.
    pub fn is_in_use(&self) -> bool {
        self.power > 0.0 || self.leader.is_some_and(|leader| (0..4_294_967_295).contains(&leader))
    }
}

#[derive(Debug, Default)]
pub struct EspionageAssetRec<'a> {
    pub atype: &'a str,
    /// None for things, e.g. a hacked machine
    pub name_raw: Option<&'a str>,
}

#[derive(Debug, Default)]
pub struct MegastructureRec<'a> {
    pub mtype: &'a str,
    pub coord_origin: Option<i64>,
    pub x: f64,
    pub y: f64,
    pub owner: Option<i64>,
    pub planet: Option<i64>,
}

#[derive(Debug, Default)]
pub struct AgreementRec<'a> {
    pub owner: Option<i64>,
    pub target: Option<i64>,
    pub preset: Option<&'a str>,
}

#[derive(Debug, Default)]
pub struct WarPartyRec<'a> {
    pub country: Option<i64>,
    pub caller: Option<i64>,
    pub call_type: Option<&'a str>,
}

#[derive(Debug, Default)]
pub struct BattleRec<'a> {
    pub attackers: Vec<i64>,
    pub defenders: Vec<i64>,
    pub attacker_victory: Option<bool>,
    pub planet: i64,
    pub system: Option<i64>,
    pub btype: &'a str,
    pub date: Option<&'a str>,
    pub attacker_we: f64,
    pub defender_we: f64,
}

#[derive(Debug, Default)]
pub struct WarRec<'a> {
    pub id: i64,
    pub name_raw: Option<&'a str>,
    pub start_date: Option<&'a str>,
    pub attacker_we: f64,
    pub defender_we: f64,
    pub attacker_war_goal: Option<&'a str>,
    pub defender_war_goal: Option<&'a str>,
    pub attackers: Vec<WarPartyRec<'a>>,
    pub defenders: Vec<WarPartyRec<'a>>,
    pub battles: Vec<BattleRec<'a>>,
}

#[derive(Debug, Default)]
pub struct TruceRec<'a> {
    pub truce_type: &'a str,
    pub start_date: Option<&'a str>,
}

#[derive(Debug, Default)]
pub struct PopJobRec<'a> {
    pub jtype: &'a str,
    pub assignments: Vec<(i64, i64)>, // (pop_group_id, amount)
}

#[derive(Debug, Default)]
pub struct PopGroupRec<'a> {
    pub id: i64,
    pub planet: i64,
    pub size: i64,
    pub species: i64,
    pub category: &'a str,
    pub crime: f64,
    pub happiness: f64,
    pub power: f64,
    pub key_ethic: Option<&'a str>,
    pub has_key_pop_faction: bool,
    pub key_pop_faction: Option<i64>,
    pub has_ethos_map: bool,
    pub ethos_names: Vec<&'a str>,
    pub ethos_pops: Vec<i64>,
    pub faction_ids: Vec<i64>,
    pub faction_pops: Vec<i64>,
}

/// Self-owning container holding both the inflated `PaddedBytes` and the zero-copy `SaveData`.
pub struct OwnedSave {
    // Field order matters: `data` borrows from `_raw`, so `data` drops first!
    data: SaveData<'static>,
    _raw: Box<PaddedBytes>,
}

unsafe impl Send for OwnedSave {}

impl OwnedSave {
    #[inline]
    pub fn data(&self) -> &SaveData<'_> {
        &self.data
    }
}

// ===========================================================================
// Low-Level Zero-Copy Cursor over PaddedBytes (AVX2/SSE2 SIMD accelerated)
// ===========================================================================

struct Cursor<'a> {
    b: &'a [u8],
    pos: usize,
    len: usize,
}

impl<'a> Cursor<'a> {
    #[inline]
    fn from_padded(padded: &'a [u8], start: usize, end: usize) -> Self {
        debug_assert!(padded.len() >= end + 32);
        Self {
            b: padded,
            pos: start,
            len: end,
        }
    }

    #[inline]
    fn ws(&mut self) {
        self.pos = skip_ws(self.b, self.pos, self.len);
    }

    #[inline]
    fn peek(&self) -> u8 {
        if self.pos < self.len {
            self.b[self.pos]
        } else {
            0
        }
    }

    #[inline]
    fn read_atom(&mut self) -> &'a str {
        self.ws();
        if self.pos >= self.len {
            return "";
        }
        if self.b[self.pos] == b'"' {
            let start = self.pos + 1;
            let end = scan_quoted_end(self.b, start, self.len).unwrap_or(self.len);
            self.pos = (end + 1).min(self.len);
            unsafe { std::str::from_utf8_unchecked(&self.b[start..end]) }
        } else {
            let start = self.pos;
            let end = scan_unquoted_end(self.b, start, self.len);
            if end == start {
                // Unexpected delimiter/punctuation byte; advance by 1 so loops always terminate
                self.pos = start + 1;
                return "";
            }
            self.pos = end;
            unsafe { std::str::from_utf8_unchecked(&self.b[start..end]) }
        }
    }

    /// Read a scalar OR an entire `{ ... }` block as a raw zero-copy `&'a str` slice!
    #[inline]
    fn read_raw_value(&mut self) -> &'a str {
        self.ws();
        let start = self.pos;
        if start >= self.len {
            return "";
        }
        match self.b[start] {
            b'{' => {
                let end = skip_balanced_braces(self.b, start + 1, self.len).unwrap_or(self.len);
                self.pos = end;
                unsafe { std::str::from_utf8_unchecked(&self.b[start..end]) }
            }
            b'"' => {
                let qend = scan_quoted_end(self.b, start + 1, self.len).unwrap_or(self.len);
                let end = (qend + 1).min(self.len);
                self.pos = end;
                unsafe { std::str::from_utf8_unchecked(&self.b[start..end]) }
            }
            _ => {
                let end = scan_unquoted_end(self.b, start, self.len);
                self.pos = end;
                unsafe { std::str::from_utf8_unchecked(&self.b[start..end]) }
            }
        }
    }

    #[inline]
    fn skip_value(&mut self) {
        self.ws();
        if self.pos >= self.len {
            return;
        }
        match self.b[self.pos] {
            b'{' => {
                self.pos = skip_balanced_braces(self.b, self.pos + 1, self.len).unwrap_or(self.len);
            }
            b'"' => {
                let end = scan_quoted_end(self.b, self.pos + 1, self.len).unwrap_or(self.len);
                self.pos = (end + 1).min(self.len);
            }
            _ => {
                let end = scan_unquoted_end(self.b, self.pos, self.len);
                self.pos = if end == self.pos { self.pos + 1 } else { end };
                self.ws();
                // Handle color prefix e.g. `hsv { ... }` or `rgb { ... }`
                if self.pos < self.len && self.b[self.pos] == b'{' {
                    self.pos =
                        skip_balanced_braces(self.b, self.pos + 1, self.len).unwrap_or(self.len);
                }
            }
        }
    }

    #[inline]
    fn expect_lbrace(&mut self) -> bool {
        self.ws();
        if self.pos < self.len && self.b[self.pos] == b'{' {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    #[inline]
    fn next_kv(&mut self) -> Option<&'a str> {
        loop {
            self.ws();
            if self.pos >= self.len {
                return None;
            }
            let c = self.b[self.pos];
            if c == b'}' {
                self.pos += 1;
                return None;
            }
            if c == b'{' {
                self.pos = skip_balanced_braces(self.b, self.pos + 1, self.len).unwrap_or(self.len);
                continue;
            }
            let k = self.read_atom();
            self.ws();
            if self.pos < self.len && self.b[self.pos] == b'=' {
                self.pos += 1;
                return Some(k);
            }
            // Stray list item inside map; skip it
        }
    }

    #[inline]
    fn read_i64_or_skip(&mut self) -> Option<i64> {
        self.ws();
        if self.peek() == b'{' {
            self.skip_value();
            return None;
        }
        let s = self.read_atom();
        parse_i64_ascii(s.as_bytes()).or_else(|| parse_f64_ascii(s.as_bytes()).map(|f| f as i64))
    }

    #[inline]
    fn read_f64_or_skip(&mut self) -> Option<f64> {
        self.ws();
        if self.peek() == b'{' {
            self.skip_value();
            return None;
        }
        let s = self.read_atom();
        parse_f64_ascii(s.as_bytes())
    }

    #[inline]
    fn read_str_or_skip(&mut self) -> Option<&'a str> {
        self.ws();
        if self.peek() == b'{' {
            self.skip_value();
            return None;
        }
        Some(self.read_atom())
    }

    /// Reads either an integer scalar OR `{ reference = <id> ... }`.
    #[inline]
    fn read_ref_id(&mut self) -> Option<i64> {
        self.ws();
        if self.peek() == b'{' {
            self.pos += 1;
            let mut res = None;
            while let Some(k) = self.next_kv() {
                if k == "reference" {
                    res = self.read_i64_or_skip();
                } else {
                    self.skip_value();
                }
            }
            res
        } else {
            self.read_i64_or_skip()
        }
    }

    /// Whether a list whose opening brace is already read has another item. Reads the closing brace.
    #[inline]
    fn list_continues(&mut self) -> bool {
        self.ws();
        let end = self.pos >= self.len || self.b[self.pos] == b'}';
        if end {
            self.pos = (self.pos + 1).min(self.len);
        }
        !end
    }

    #[inline]
    fn read_i64_list_into(&mut self, out: &mut Vec<i64>) {
        self.ws();
        if self.peek() == b'{' {
            self.pos += 1;
            while self.list_continues() {
                if let Some(v) = self.read_ref_id() {
                    out.push(v);
                }
            }
        } else if let Some(v) = self.read_i64_or_skip() {
            out.push(v);
        }
    }

    #[inline]
    fn read_f64_list_into(&mut self, out: &mut Vec<f64>) {
        self.ws();
        if self.peek() == b'{' {
            self.pos += 1;
            while self.list_continues() {
                if self.b[self.pos] == b'{' {
                    self.skip_value();
                } else {
                    let s = self.read_atom();
                    if let Some(f) = parse_f64_ascii(s.as_bytes()) {
                        out.push(f);
                    }
                }
            }
        } else if let Some(f) = self.read_f64_or_skip() {
            out.push(f);
        }
    }

    #[inline]
    fn read_str_list_into(&mut self, out: &mut Vec<&'a str>) {
        self.ws();
        if self.peek() == b'{' {
            self.pos += 1;
            while self.list_continues() {
                if self.b[self.pos] == b'{' {
                    self.skip_value();
                } else {
                    out.push(self.read_atom());
                }
            }
        } else if let Some(s) = self.read_str_or_skip() {
            out.push(s);
        }
    }

    /// Reads a flag value: either bare integer `62808000` or `{ flag_date = 62808000 ... }`.
    #[inline]
    fn read_flag_date(&mut self) -> Option<i64> {
        self.ws();
        if self.peek() == b'{' {
            self.pos += 1;
            let mut res = None;
            while let Some(k) = self.next_kv() {
                if k == "flag_date" {
                    res = self.read_i64_or_skip();
                } else {
                    self.skip_value();
                }
            }
            res
        } else {
            self.read_i64_or_skip()
        }
    }

    /// Checks whether the `{` at current position starts a KV map (`key = val`) vs a list.
    #[inline]
    fn peek_block_is_map(&self) -> bool {
        let mut p = skip_ws(self.b, self.pos + 1, self.len);
        if p >= self.len || self.b[p] == b'}' || self.b[p] == b'{' {
            return false;
        }
        p = if self.b[p] == b'"' {
            (scan_quoted_end(self.b, p + 1, self.len).unwrap_or(self.len) + 1).min(self.len)
        } else {
            scan_unquoted_end(self.b, p, self.len)
        };
        p = skip_ws(self.b, p, self.len);
        p < self.len && self.b[p] == b'='
    }

    /// The entries of a block. Any other value is skipped. `read` has to read or skip each value.
    #[inline]
    fn block(&mut self, read: impl FnMut(&mut Self, &'a str)) {
        if self.expect_lbrace() {
            self.fields(read);
        } else {
            self.skip_value();
        }
    }

    /// The entries of a block whose opening brace is already read.
    #[inline]
    fn fields(&mut self, mut read: impl FnMut(&mut Self, &'a str)) {
        while let Some(key) = self.next_kv() {
            read(self, key);
        }
    }

    /// The value of one key of a block. Everything else in it is skipped.
    #[inline]
    fn inside(&mut self, key: &str, read: impl FnMut(&mut Self)) {
        if self.expect_lbrace() {
            self.only(key, read);
        } else {
            self.skip_value();
        }
    }

    /// Like `inside`, for a block whose opening brace is already read.
    #[inline]
    fn only(&mut self, key: &str, mut read: impl FnMut(&mut Self)) {
        self.fields(|cur, k| {
            if k == key {
                read(cur);
            } else {
                cur.skip_value();
            }
        });
    }

    /// The records of a table: a block with an ID and a block per record. `read` gets the ID, and starts
    /// inside the record. The game writes `ID=none` for deleted records, which are skipped.
    #[inline]
    fn records(&mut self, mut read: impl FnMut(&mut Self, i64)) {
        self.block(|cur, key| match parse_i64_ascii(key.as_bytes()) {
            Some(id) if cur.expect_lbrace() => read(cur, id),
            _ => cur.skip_value(),
        });
    }

    /// Sets `field` to the next value. Keeps it as it is if the value has another type.
    #[inline]
    fn set<T: Scalar<'a>>(&mut self, field: &mut T) {
        if let Some(value) = T::read(self) {
            *field = value;
        }
    }

    /// Iterates over a value that is either a single map `{ ... }` or a list of maps `{ { ... } { ... } }`.
    #[inline(never)]
    fn for_each_map_or_list<F: FnMut(&mut Self)>(&mut self, mut f: F) {
        self.ws();
        if self.peek() != b'{' {
            self.skip_value();
            return;
        }
        if self.peek_block_is_map() {
            self.pos += 1;
            f(self);
        } else {
            self.pos += 1;
            while self.list_continues() {
                if self.b[self.pos] == b'{' {
                    self.pos += 1;
                    f(self);
                } else {
                    self.skip_value();
                }
            }
        }
    }
}

/// Values that `Cursor::set` can read.
trait Scalar<'a>: Sized {
    fn read(cur: &mut Cursor<'a>) -> Option<Self>;
}

impl<'a> Scalar<'a> for &'a str {
    fn read(cur: &mut Cursor<'a>) -> Option<Self> {
        cur.read_str_or_skip()
    }
}

impl<'a> Scalar<'a> for i64 {
    fn read(cur: &mut Cursor<'a>) -> Option<Self> {
        cur.read_i64_or_skip()
    }
}

impl<'a> Scalar<'a> for f64 {
    fn read(cur: &mut Cursor<'a>) -> Option<Self> {
        cur.read_f64_or_skip()
    }
}

// ===========================================================================
// Section Extractors
// ===========================================================================

#[inline(never)]
fn extract_section<'a>(cur: &mut Cursor<'a>, section: &'a str, gs: &mut SaveData<'a>) {
    match section {
        "date" => cur.set(&mut gs.date),
        "galaxy" => {
            cur.block(|cur, k| match k {
                "template" => cur.set(&mut gs.galaxy_template),
                "shape" => cur.set(&mut gs.galaxy_shape),
                "difficulty" => cur.set(&mut gs.galaxy_difficulty),
                _ => cur.skip_value(),
            });
        }
        "player" => {
            cur.for_each_map_or_list(|c| {
                let mut name = "";
                let mut cid = -1i64;
                c.fields(|c, k| match k {
                    "name" => c.set(&mut name),
                    "country" => c.set(&mut cid),
                    _ => c.skip_value(),
                });
                if cid >= 0 {
                    gs.players.push((name, cid));
                }
            });
        }
        "flags" => {
            cur.block(|cur, k| {
                let fd = cur.read_flag_date();
                gs.global_flags.push((k, fd));
            });
        }
        "galactic_object" => {
            cur.records(|cur, id| extract_one_system(cur, id, gs));
        }
        // one section per nebula
        "nebula" => {
            let mut rec = NebulaRec::default();
            cur.block(|cur, k| match k {
                "name" => rec.name_raw = cur.read_raw_value(),
                "coordinate" => cur.block(|cur, ck| match ck {
                    "x" => cur.set(&mut rec.x),
                    "y" => cur.set(&mut rec.y),
                    _ => cur.skip_value(),
                }),
                "radius" => cur.set(&mut rec.radius),
                _ => cur.skip_value(),
            });
            gs.nebulae.push(rec);
        }
        "bypasses" => {
            cur.records(|cur, id| {
                let mut rec = BypassRec {
                    btype: "unknown",
                    active: true,
                    connections: Vec::new(),
                };
                cur.fields(|cur, k| match k {
                    "type" => cur.set(&mut rec.btype),
                    "active" => {
                        if let Some(s) = cur.read_str_or_skip() {
                            rec.active = s != "no";
                        }
                    }
                    "connections" => cur.read_i64_list_into(&mut rec.connections),
                    _ => cur.skip_value(),
                });
                gs.bypasses.insert(id, rec);
            });
        }
        "country" => {
            cur.records(|cur, id| extract_one_country(cur, id, gs));
        }
        "starbase_mgr" => {
            cur.inside("starbases", |cur| {
                cur.records(|cur, id| {
                    let mut rec = StarbaseRec::default();
                    cur.fields(|cur, sk| match sk {
                        "station" => rec.station = cur.read_i64_or_skip(),
                        "level" => cur.set(&mut rec.level),
                        "type" => cur.set(&mut rec.focus),
                        "modules" => cur.block(|cur, _| rec.modules.extend(cur.read_str_or_skip())),
                        "buildings" => cur.block(|cur, _| rec.buildings.extend(cur.read_str_or_skip())),
                        _ => cur.skip_value(),
                    });
                    gs.starbases.insert(id, rec);
                });
            });
        }
        "ships" => {
            cur.records(|cur, id| extract_one_ship(cur, id, gs));
        }
        "ship_design" => {
            cur.records(|cur, id| {
                let mut stages = Vec::new();
                cur.only("growth_stages", |cur| {
                    cur.for_each_map_or_list(|c| {
                        let mut sz = "";
                        c.fields(|c, gk| {
                            if gk == "ship_size" {
                                c.set(&mut sz);
                            } else {
                                c.skip_value();
                            }
                        });
                        stages.push(sz);
                    });
                });
                if !stages.is_empty() {
                    gs.ship_designs.insert(id, stages);
                }
            });
        }
        "fleet" => {
            cur.records(|cur, id| extract_one_fleet(cur, id, gs));
        }
        "trade_deal" => {
            cur.records(|cur, _id| {
                let mut rec = TradeDealRec {
                    date: "2200.01.01",
                    ..Default::default()
                };
                cur.fields(|cur, k| match k {
                    "date" => cur.set(&mut rec.date),
                    "length" => cur.set(&mut rec.length),
                    "first" => {
                        cur.inside("country", |cur| {
                            rec.first_country = cur.read_i64_or_skip();
                        });
                    }
                    "second" => {
                        cur.block(|cur, sk| match sk {
                            "country" => rec.second_country = cur.read_i64_or_skip(),
                            "sensor_link" => {
                                rec.second_sensor_link = cur.read_str_or_skip() == Some("yes")
                            }
                            _ => cur.skip_value(),
                        });
                    }
                    _ => cur.skip_value(),
                });
                gs.trade_deals.push(rec);
            });
        }
        "market" => {
            if cur.expect_lbrace() {
                gs.market.present = true;
                cur.fields(|cur, k| match k {
                    "galactic_market_resources" => {
                        cur.read_i64_list_into(&mut gs.market.galactic_resources)
                    }
                    "fluctuations" => cur.read_f64_list_into(&mut gs.market.fluctuations),
                    "resources_bought" => {
                        cur.inside("amount", |cur| {
                            let mut row = Vec::new();
                            cur.read_f64_list_into(&mut row);
                            gs.market.bought_by_country.push(row);
                        });
                    }
                    "resources_sold" => {
                        cur.inside("amount", |cur| {
                            let mut row = Vec::new();
                            cur.read_f64_list_into(&mut row);
                            gs.market.sold_by_country.push(row);
                        });
                    }
                    "internal_market_fluctuations" => {
                        cur.block(|cur, ik| match ik {
                            "country" => {
                                gs.market.internal_countries.extend(cur.read_i64_or_skip())
                            }
                            "resources" => {
                                if cur.expect_lbrace() {
                                    let mut items = Vec::new();
                                    cur.fields(|cur, rk| {
                                        if let Some(f) = cur.read_f64_or_skip() {
                                            items.push((rk, f));
                                        }
                                    });
                                    gs.market.internal_resources.push(items);
                                } else {
                                    cur.skip_value();
                                    gs.market.internal_resources.push(Vec::new());
                                }
                            }
                            _ => cur.skip_value(),
                        });
                    }
                    _ => cur.skip_value(),
                });
            } else {
                cur.skip_value();
            }
        }
        "species_db" => {
            cur.records(|cur, id| {
                let mut rec = SpeciesRec {
                    id,
                    base: -1,
                    home_planet: -1,
                    ..Default::default()
                };
                cur.fields(|cur, k| match k {
                    "name" => rec.name_raw = cur.read_raw_value(),
                    "class" => rec.class = cur.read_str_or_skip(),
                    "base" => {
                        if let Some(v) = cur.read_ref_id() {
                            rec.base = v;
                        }
                    }
                    "home_planet" => {
                        if let Some(v) = cur.read_ref_id() {
                            rec.home_planet = v;
                        }
                    }
                    "traits" => {
                        cur.inside("trait", |cur| {
                            cur.read_str_list_into(&mut rec.traits);
                        });
                    }
                    _ => cur.skip_value(),
                });
                gs.species.push(rec);
            });
        }
        "planets" => {
            cur.inside("planet", |cur| {
                cur.block(|cur, id_s| extract_one_planet(cur, id_s, gs));
            });
        }
        "colony" => {
            gs.has_colony_table = true;
            cur.records(|cur, id| {
                let mut rec = ColonyRec::default();
                cur.fields(|cur, k| match k {
                    "carrier" => {
                        cur.block(|cur, ck| match ck {
                            "type" => cur.set(&mut rec.carrier_type),
                            "reference" => rec.carrier_ref = cur.read_i64_or_skip(),
                            _ => cur.skip_value(),
                        });
                    }
                    "colonize_date" => rec.colonize_date = cur.read_str_or_skip(),
                    "is_under_colonization" => {
                        rec.is_under_colonization = cur.read_str_or_skip() == Some("yes")
                    }
                    "governor" => rec.governor = cur.read_i64_or_skip(),
                    "districts" => cur.read_i64_list_into(&mut rec.districts),
                    "buildings_cache" => {
                        let mut v = Vec::new();
                        cur.read_i64_list_into(&mut v);
                        rec.buildings_cache = Some(v);
                    }
                    "free_amenities" => cur.set(&mut rec.free_amenities),
                    "free_housing" => cur.set(&mut rec.free_housing),
                    "stability" => cur.set(&mut rec.stability),
                    _ => cur.skip_value(),
                });
                gs.colonies.insert(id, rec);
            });
        }
        "districts" => {
            cur.records(|cur, id| {
                let mut rec = DistrictRec {
                    dtype: "",
                    level: 1,
                    zones: Vec::new(),
                };
                cur.fields(|cur, k| match k {
                    "type" => cur.set(&mut rec.dtype),
                    "level" => cur.set(&mut rec.level),
                    "zones" => cur.read_i64_list_into(&mut rec.zones),
                    _ => cur.skip_value(),
                });
                gs.districts.insert(id, rec);
            });
        }
        "zones" => {
            cur.records(|cur, id| {
                let mut bldgs = Vec::new();
                cur.only("buildings", |cur| {
                    cur.read_i64_list_into(&mut bldgs);
                });
                if !bldgs.is_empty() {
                    gs.zones.insert(id, bldgs);
                }
            });
        }
        "buildings" => {
            cur.records(|cur, id| {
                let mut btype = "Unknown type";
                cur.only("type", |cur| {
                    cur.set(&mut btype);
                });
                gs.buildings.insert(id, btype);
            });
        }
        "deposit" => {
            cur.records(|cur, id| {
                let mut dtype = None;
                cur.only("type", |cur| {
                    dtype = cur.read_str_or_skip();
                });
                if let Some(dt) = dtype {
                    gs.deposits.insert(id, dt);
                }
            });
        }
        "sectors" => {
            cur.records(|cur, id| {
                let mut rec = SectorRec::default();
                cur.fields(|cur, k| match k {
                    "name" => rec.name_raw = cur.read_raw_value(),
                    "local_capital" => rec.local_capital = cur.read_ref_id(),
                    "systems" => cur.read_i64_list_into(&mut rec.systems),
                    _ => cur.skip_value(),
                });
                gs.sectors.insert(id, rec);
            });
        }
        "leaders" => {
            cur.records(|cur, id| extract_one_leader(cur, id, gs));
        }
        "council_positions" => {
            cur.inside("council_positions", |cur| {
                cur.records(|cur, id| {
                    let mut rec = CouncilPosRec {
                        id,
                        ptype: "unknown councilor type",
                        ..Default::default()
                    };
                    cur.fields(|cur, ck| match ck {
                        "country" => rec.country = cur.read_i64_or_skip(),
                        "leader" => rec.leader = cur.read_i64_or_skip(),
                        "type" => cur.set(&mut rec.ptype),
                        _ => cur.skip_value(),
                    });
                    gs.council_positions.push(rec);
                });
            });
        }
        "pop_factions" => {
            cur.records(|cur, id| {
                let mut rec = PopFactionRec {
                    id,
                    ..Default::default()
                };
                cur.fields(|cur, k| match k {
                    "country" => rec.country = cur.read_i64_or_skip(),
                    "name" => rec.name_raw = cur.read_raw_value(),
                    "type" => rec.ftype = cur.read_str_or_skip(),
                    "leader" => rec.leader = cur.read_i64_or_skip(),
                    "faction_approval" => cur.set(&mut rec.approval),
                    "support_percent" => cur.set(&mut rec.support),
                    _ => cur.skip_value(),
                });
                gs.pop_factions.push(rec);
            });
        }
        "federation" => {
            cur.records(|cur, id| {
                let mut rec = FederationRec {
                    id,
                    ..Default::default()
                };
                cur.fields(|cur, k| match k {
                    "name" => rec.name_raw = cur.read_raw_value(),
                    "start_date" => rec.start_date = cur.read_str_or_skip(),
                    "leader" => rec.leader = cur.read_ref_id(),
                    "members" => cur.read_i64_list_into(&mut rec.members),
                    "associates" => cur.read_i64_list_into(&mut rec.associates),
                    "federation_progression" => {
                        if cur.expect_lbrace() {
                            rec.has_progression = true;
                            cur.fields(|cur, pk| match pk {
                                "federation_type" => rec.fed_type = cur.read_str_or_skip(),
                                "levels" => rec.level = cur.read_i64_or_skip(),
                                "last_succession_date" => {
                                    rec.last_succession_date = cur.read_str_or_skip()
                                }
                                _ => cur.skip_value(),
                            });
                        } else {
                            cur.skip_value();
                        }
                    }
                    _ => cur.skip_value(),
                });
                gs.federations.push(rec);
            });
        }
        "galactic_community" => {
            if cur.expect_lbrace() {
                gs.galactic_community.present = true;
                cur.fields(|cur, k| match k {
                    "community_formed" => {
                        gs.galactic_community.community_formed = cur.read_str_or_skip()
                    }
                    "council_established" => {
                        gs.galactic_community.council_established = cur.read_str_or_skip()
                    }
                    "leader" => gs.galactic_community.leader = cur.read_i64_or_skip(),
                    "members" => cur.read_i64_list_into(&mut gs.galactic_community.members),
                    "council" => cur.read_i64_list_into(&mut gs.galactic_community.council),
                    _ => cur.skip_value(),
                });
            } else {
                cur.skip_value();
            }
        }
        "resolution" => {
            cur.records(|cur, _id| {
                let mut rec = ResolutionRec::default();
                cur.fields(|cur, k| match k {
                    "type" => cur.set(&mut rec.rtype),
                    "pass_date" => cur.set(&mut rec.pass_date),
                    "country" => rec.country = cur.read_i64_or_skip(),
                    "target" => rec.target = cur.read_i64_or_skip(),
                    _ => cur.skip_value(),
                });
                if !rec.rtype.is_empty() && !rec.pass_date.is_empty() {
                    gs.resolutions.push(rec);
                }
            });
        }
        "archaeological_sites" => {
            cur.inside("sites", |cur| {
                cur.records(|cur, id| {
                    let mut rec = ArchSiteRec {
                        id,
                        ..Default::default()
                    };
                    cur.fields(|cur, sk| match sk {
                        "type" => cur.set(&mut rec.stype),
                        "excavator_fleet" => rec.excavator_fleet = cur.read_i64_or_skip(),
                        "location" => {
                            cur.inside("id", |cur| {
                                rec.location_id = cur.read_i64_or_skip();
                            });
                        }
                        "completed" => {
                            cur.for_each_map_or_list(|c| {
                                let mut country = None;
                                let mut date = None;
                                c.fields(|c, ck| match ck {
                                    "country" => country = c.read_i64_or_skip(),
                                    "date" => date = c.read_str_or_skip(),
                                    _ => c.skip_value(),
                                });
                                rec.completed.push((country, date));
                            });
                        }
                        _ => cur.skip_value(),
                    });
                    gs.arch_sites.push(rec);
                });
            });
        }
        "astral_rifts" => {
            cur.inside("rifts", |cur| {
                cur.records(|cur, id| {
                    let mut rec = AstralRiftRec {
                        id,
                        ..Default::default()
                    };
                    cur.fields(|cur, rk| match rk {
                        "type" => cur.set(&mut rec.rtype),
                        "explorer" => rec.explorer = cur.read_i64_or_skip(),
                        "leader" => rec.leader = cur.read_i64_or_skip(),
                        "status" => cur.set(&mut rec.status),
                        "coordinate" => {
                            cur.inside("origin", |cur| {
                                rec.coord_origin = cur.read_i64_or_skip();
                            });
                        }
                        "completed" => {
                            cur.for_each_map_or_list(|c| {
                                let mut ev_id = "";
                                let mut date = None;
                                c.fields(|c, ck| match ck {
                                    "event_id" => c.set(&mut ev_id),
                                    "date" => date = c.read_str_or_skip(),
                                    _ => c.skip_value(),
                                });
                                rec.completed.push((ev_id, date));
                            });
                        }
                        _ => cur.skip_value(),
                    });
                    gs.astral_rifts.push(rec);
                });
            });
        }
        "first_contacts" => {
            cur.inside("contacts", |cur| {
                cur.records(|cur, id| {
                    let mut rec = FirstContactRec {
                        id,
                        ..Default::default()
                    };
                    cur.fields(|cur, fk| match fk {
                        "status" => cur.set(&mut rec.status),
                        "owner" => rec.owner = cur.read_i64_or_skip(),
                        "country" => rec.country = cur.read_i64_or_skip(),
                        "date" => rec.date = cur.read_str_or_skip(),
                        "leader" => rec.leader = cur.read_i64_or_skip(),
                        "location" => rec.location = cur.read_i64_or_skip(),
                        "stage" => rec.stage = cur.read_str_or_skip(),
                        "completed" => {
                            cur.for_each_map_or_list(|c| {
                                let mut st = None;
                                let mut dt = None;
                                c.fields(|c, ck| match ck {
                                    "stage" => st = c.read_str_or_skip(),
                                    "date" => dt = c.read_str_or_skip(),
                                    _ => c.skip_value(),
                                });
                                rec.completed.push((st, dt));
                            });
                        }
                        _ => cur.skip_value(),
                    });
                    gs.first_contacts.push(rec);
                });
            });
        }
        "situations" => {
            cur.inside("situations", |cur| {
                cur.records(|cur, id| {
                    let mut rec = SituationRec {
                        id,
                        ..Default::default()
                    };
                    cur.fields(|cur, sk| match sk {
                        "type" => cur.set(&mut rec.stype),
                        "stage" => rec.stage = cur.read_i64_or_skip(),
                        "country" => rec.country = cur.read_i64_or_skip(),
                        "progress" => rec.progress = cur.read_f64_or_skip(),
                        "last_month_progress" => rec.last_month_progress = cur.read_f64_or_skip(),
                        "stage_durations" => {
                            cur.for_each_map_or_list(|c| {
                                let mut s = None;
                                let mut e = None;
                                c.fields(|c, dk| match dk {
                                    "start" => s = c.read_f64_or_skip(),
                                    "end" => e = c.read_f64_or_skip(),
                                    _ => c.skip_value(),
                                });
                                rec.stage_durations.push((s, e));
                            });
                        }
                        "target" => {
                            cur.block(|cur, tk| match tk {
                                "type" => rec.target_type = cur.read_str_or_skip(),
                                "id" => rec.target_id = cur.read_i64_or_skip(),
                                _ => cur.skip_value(),
                            });
                        }
                        _ => cur.skip_value(),
                    });
                    gs.situations.push(rec);
                });
            });
        }
        "espionage_operations" => {
            cur.inside("operations", |cur| {
                cur.records(|cur, id| {
                    let mut rec = EspionageOpRec {
                        id,
                        ..Default::default()
                    };
                    cur.fields(|cur, ek| match ek {
                        "type" => cur.set(&mut rec.otype),
                        "spy_network" => rec.spy_network = cur.read_i64_or_skip(),
                        "log" => {
                            cur.for_each_map_or_list(|c| {
                                c.only("date", |c| rec.log_dates.extend(c.read_str_or_skip()));
                            });
                        }
                        "completed" => {
                            cur.for_each_map_or_list(|c| {
                                c.only("date", |c| {
                                    rec.completed_dates.extend(c.read_str_or_skip());
                                });
                            });
                        }
                        "assigned_assets" => cur.read_i64_list_into(&mut rec.assigned_assets),
                        _ => cur.skip_value(),
                    });
                    gs.espionage_ops.push(rec);
                });
            });
        }
        "spy_networks" => {
            cur.records(|cur, id| {
                let mut rec = SpyNetworkRec::default();
                cur.fields(|cur, k| match k {
                    "owner" => rec.owner = cur.read_i64_or_skip(),
                    "target" => rec.target = cur.read_i64_or_skip(),
                    "leader" => rec.leader = cur.read_i64_or_skip(),
                    "power" => cur.set(&mut rec.power),
                    "formed" => rec.formed = cur.read_str_or_skip(),
                    "stored_assets" => cur.read_i64_list_into(&mut rec.stored_assets),
                    _ => cur.skip_value(),
                });
                gs.spy_networks.insert(id, rec);
            });
        }
        "espionage_assets" => {
            cur.records(|cur, id| {
                let mut rec = EspionageAssetRec::default();
                cur.fields(|cur, k| match k {
                    "type" => cur.set(&mut rec.atype),
                    "name" => cur.inside("full_names", |cur| {
                        rec.name_raw = Some(cur.read_raw_value());
                    }),
                    _ => cur.skip_value(),
                });
                gs.espionage_assets.insert(id, rec);
            });
        }
        "megastructures" => {
            cur.records(|cur, id| {
                let mut rec = MegastructureRec::default();
                cur.fields(|cur, k| match k {
                    "type" => cur.set(&mut rec.mtype),
                    "coordinate" => cur.block(|cur, ck| match ck {
                        "x" => cur.set(&mut rec.x),
                        "y" => cur.set(&mut rec.y),
                        "origin" => rec.coord_origin = cur.read_i64_or_skip(),
                        _ => cur.skip_value(),
                    }),
                    "owner" => rec.owner = cur.read_i64_or_skip(),
                    "planet" => rec.planet = cur.read_i64_or_skip(),
                    _ => cur.skip_value(),
                });
                gs.megastructures.insert(id, rec);
            });
        }
        "agreements" => {
            cur.inside("agreements", |cur| {
                cur.records(|cur, _id| {
                    let mut rec = AgreementRec::default();
                    cur.fields(|cur, ak| match ak {
                        "owner" => rec.owner = cur.read_i64_or_skip(),
                        "target" => rec.target = cur.read_i64_or_skip(),
                        "term_data" => {
                            cur.inside("agreement_preset", |cur| {
                                rec.preset = cur.read_str_or_skip();
                            });
                        }
                        _ => cur.skip_value(),
                    });
                    gs.agreements.push(rec);
                });
            });
        }
        "war" => {
            cur.records(|cur, id| extract_one_war(cur, id, gs));
        }
        "truce" => {
            cur.records(|cur, id| {
                let mut rec = TruceRec {
                    truce_type: "other",
                    start_date: None,
                };
                cur.fields(|cur, k| match k {
                    "truce_type" => cur.set(&mut rec.truce_type),
                    "start_date" => rec.start_date = cur.read_str_or_skip(),
                    _ => cur.skip_value(),
                });
                gs.truces.insert(id, rec);
            });
        }
        "pop_jobs" => {
            cur.records(|cur, _id| {
                let mut rec = PopJobRec::default();
                cur.fields(|cur, k| match k {
                    "type" => cur.set(&mut rec.jtype),
                    "pop_groups" => {
                        cur.for_each_map_or_list(|c| {
                            let mut pg = -1i64;
                            let mut amt = 0i64;
                            c.fields(|c, pk| match pk {
                                "pop_group" => c.set(&mut pg),
                                "amount" => c.set(&mut amt),
                                _ => c.skip_value(),
                            });
                            if pg >= 0 {
                                rec.assignments.push((pg, amt));
                            }
                        });
                    }
                    _ => cur.skip_value(),
                });
                if !rec.assignments.is_empty() && !rec.jtype.is_empty() {
                    gs.pop_jobs.push(rec);
                }
            });
        }
        "pop_groups" => {
            cur.records(|cur, id| extract_one_pop_group(cur, id, gs));
        }
        _ => cur.skip_value(),
    }
}

#[inline(never)]
fn extract_one_system<'a>(cur: &mut Cursor<'a>, id: i64, gs: &mut SaveData<'a>) {
    let mut rec = SystemRec {
        id,
        star_class: "Unknown",
        ..Default::default()
    };
    cur.fields(|cur, k| match k {
        "name" => rec.name_raw = cur.read_raw_value(),
        "star_class" => cur.set(&mut rec.star_class),
        "coordinate" => {
            cur.block(|cur, ck| match ck {
                "x" => cur.set(&mut rec.x),
                "y" => cur.set(&mut rec.y),
                _ => cur.skip_value(),
            });
        }
        "hyperlane" => {
            cur.for_each_map_or_list(|c| {
                c.only("to", |c| {
                    rec.hyperlanes.extend(c.read_i64_or_skip());
                });
            });
        }
        "starbases" => cur.read_i64_list_into(&mut rec.starbases),
        "planet" => cur.read_i64_list_into(&mut rec.planets),
        "bypasses" => cur.read_i64_list_into(&mut rec.bypasses),
        "previous_owner" => rec.previous_owner = cur.read_i64_or_skip(),
        _ => cur.skip_value(),
    });
    gs.systems.push(rec);
}

/// Relations between countries that a save marks with "yes".
const RELATION_FLAGS: [(&str, u16); 11] = [
    ("is_rival", DIPLO_RIVALRY),
    ("defensive_pact", DIPLO_DEFENSIVE_PACT),
    ("alliance", DIPLO_FEDERATION),
    ("non_aggression_pledge", DIPLO_NON_AGGRESSION),
    ("closed_borders", DIPLO_CLOSED_BORDERS),
    ("communications", DIPLO_COMMUNICATIONS),
    ("migration_access", DIPLO_MIGRATION),
    ("commercial_pact", DIPLO_COMMERCIAL),
    ("borders", DIPLO_NEIGHBOR),
    ("research_agreement", DIPLO_RESEARCH),
    ("embassy", DIPLO_EMBASSY),
];

#[inline(never)]
/// Reads a list of `{ <country id> { intel = .. reports = { { .. } .. } } }`.
fn extract_intel<'a>(cur: &mut Cursor<'a>, out: &mut Vec<IntelRec<'a>>) {
    if !cur.expect_lbrace() {
        return cur.skip_value();
    }
    while cur.list_continues() {
        if !cur.expect_lbrace() {
            cur.skip_value();
            continue;
        }
        let mut country = None;
        while cur.list_continues() {
            if cur.peek() != b'{' {
                country = cur.read_i64_or_skip();
                continue;
            }
            let mut rec = IntelRec::default();
            cur.block(|cur, k| match k {
                "intel" => cur.set(&mut rec.intel),
                "reports" => cur.for_each_map_or_list(|c| {
                    let mut report = IntelReportRec::default();
                    c.fields(|c, rk| match rk {
                        "category" => c.set(&mut report.category),
                        "level" => c.set(&mut report.level),
                        "end_date" => c.set(&mut report.end_date),
                        _ => c.skip_value(),
                    });
                    rec.reports.push(report);
                }),
                _ => cur.skip_value(),
            });
            if let Some(country) = country.take() {
                rec.country = country;
                out.push(rec);
            }
        }
    }
}

fn extract_one_country<'a>(cur: &mut Cursor<'a>, id: i64, gs: &mut SaveData<'a>) {
    let mut rec = CountryRec {
        id,
        ..Default::default()
    };
    cur.fields(|cur, k| match k {
        "type" => rec.ctype = cur.read_str_or_skip(),
        "name" => rec.name_raw = cur.read_raw_value(),
        "flag" => {
            cur.inside("colors", |cur| {
                cur.read_str_list_into(&mut rec.flag_colors);
            });
        }
        "government" => {
            cur.block(|cur, gk| match gk {
                "origin" => rec.origin = cur.read_str_or_skip(),
                "authority" => rec.authority = cur.read_str_or_skip(),
                "type" => rec.gov_type = cur.read_str_or_skip(),
                "civics" => cur.read_str_list_into(&mut rec.civics),
                "council_agenda" => rec.council_agenda = cur.read_str_or_skip(),
                "council_agenda_cooldowns" => {
                    cur.for_each_map_or_list(|c| {
                        let mut ca = "";
                        let mut sd = "";
                        c.fields(|c, ck| match ck {
                            "council_agenda" => c.set(&mut ca),
                            "start_date" => c.set(&mut sd),
                            _ => c.skip_value(),
                        });
                        if !ca.is_empty() {
                            rec.council_agenda_cooldowns.push((ca, sd));
                        }
                    });
                }
                _ => cur.skip_value(),
            });
        }
        "intel_manager" if gs.players.iter().any(|&(_, player)| player == id) => {
            cur.inside("intel", |cur| extract_intel(cur, &mut rec.intel));
        }
        "preftl_age" => rec.pre_ftl_age = cur.read_str_or_skip(),
        "personality" => rec.personality = cur.read_str_or_skip(),
        "ethos" => {
            cur.inside("ethic", |cur| {
                cur.read_str_list_into(&mut rec.ethos);
            });
        }
        "ruler" => rec.ruler = cur.read_i64_or_skip(),
        "capital" => rec.capital = cur.read_i64_or_skip(),
        "overlord" => rec.overlord = cur.read_i64_or_skip(),
        "subject_date" => rec.subject_date = cur.read_str_or_skip(),
        "last_changed_country_type" => rec.last_changed_country_type = cur.read_str_or_skip(),
        "owned_planets" => cur.read_i64_list_into(&mut rec.owned_planets),
        "owned_leaders" => cur.read_i64_list_into(&mut rec.owned_leaders),
        "fleets_manager" => {
            cur.inside("owned_fleets", |cur| {
                cur.for_each_map_or_list(|c| {
                    c.only("fleet", |c| {
                        rec.owned_fleets.extend(c.read_i64_or_skip());
                    });
                });
            });
        }
        "sectors" => {
            cur.inside("owned", |cur| {
                cur.read_i64_list_into(&mut rec.owned_sectors);
            });
        }
        "traditions" => cur.read_str_list_into(&mut rec.traditions),
        "ascension_perks" => cur.read_str_list_into(&mut rec.ascension_perks),
        "edicts" => {
            cur.for_each_map_or_list(|c| {
                let mut ed = EdictRec::default();
                c.fields(|c, ek| match ek {
                    "edict" => c.set(&mut ed.edict),
                    "date" => ed.date = c.read_str_or_skip(),
                    "perpetual" => ed.perpetual = c.read_str_or_skip() == Some("yes"),
                    _ => c.skip_value(),
                });
                if !ed.edict.is_empty() {
                    rec.edicts.push(ed);
                }
            });
        }
        "active_policies" => {
            cur.for_each_map_or_list(|c| {
                let mut pol = PolicyRec::default();
                c.fields(|c, pk| match pk {
                    "policy" => c.set(&mut pol.policy),
                    "selected" => c.set(&mut pol.selected),
                    "date" => pol.date = c.read_str_or_skip(),
                    _ => c.skip_value(),
                });
                if !pol.policy.is_empty() {
                    rec.active_policies.push(pol);
                }
            });
        }
        "tech_status" => {
            if cur.expect_lbrace() {
                let mut techs: Vec<&'a str> = Vec::new();
                let mut levels: Vec<i64> = Vec::new();
                cur.fields(|cur, tk| match tk {
                    "technology" => techs.extend(cur.read_str_or_skip()),
                    "level" => levels.extend(cur.read_i64_or_skip()),
                    "physics_queue" | "society_queue" | "engineering_queue" => {
                        let mut first_done = false;
                        cur.for_each_map_or_list(|c| {
                            if first_done {
                                while c.next_kv().is_some() {
                                    c.skip_value();
                                }
                                return;
                            }
                            first_done = true;
                            let mut q = TechQueueRec {
                                technology: "",
                                level: 1,
                                date: None,
                            };
                            c.fields(|c, qk| match qk {
                                "technology" => c.set(&mut q.technology),
                                "level" => c.set(&mut q.level),
                                "date" => q.date = c.read_str_or_skip(),
                                _ => c.skip_value(),
                            });
                            if !q.technology.is_empty() {
                                rec.tech_queues.push(q);
                            }
                        });
                    }
                    _ => cur.skip_value(),
                });
                for (i, t) in techs.into_iter().enumerate() {
                    let lv = levels.get(i).copied().unwrap_or(1);
                    rec.tech_completed.push((t, lv));
                }
            } else {
                cur.skip_value();
            }
        }
        "victory_rank" => cur.set(&mut rec.victory_rank),
        "victory_score" => cur.set(&mut rec.victory_score),
        "economy_power" => cur.set(&mut rec.economy_power),
        "tech_power" => cur.set(&mut rec.tech_power),
        "military_power" => cur.set(&mut rec.military_power),
        "fleet_size" => cur.set(&mut rec.fleet_size),
        "empire_size" => cur.set(&mut rec.empire_size),
        "empire_cohesion" => cur.set(&mut rec.empire_cohesion),
        "ai" => {
            cur.inside("attitude", |cur| {
                cur.for_each_map_or_list(|c| {
                    let mut cid = -1i64;
                    let mut att = "";
                    c.fields(|c, tk| match tk {
                        "country" => c.set(&mut cid),
                        "attitude" => c.set(&mut att),
                        _ => c.skip_value(),
                    });
                    if cid >= 0 && !att.is_empty() {
                        rec.ai_attitudes.push((cid, att));
                    }
                });
            });
        }
        "budget" => {
            cur.inside("current_month", |cur| {
                cur.inside("balance", |cur| {
                    cur.block(|cur, cat| {
                        if !cur.expect_lbrace() {
                            cur.skip_value();
                            return;
                        }
                        let mut items = Vec::new();
                        cur.fields(|cur, res| {
                            if let Some(f) = cur.read_f64_or_skip() {
                                items.push((res, f));
                            }
                        });
                        if !items.is_empty() {
                            rec.budget_balance.push((cat, items));
                        }
                    });
                });
            });
        }
        "relations_manager" => {
            cur.inside("relation", |cur| {
                cur.for_each_map_or_list(|c| {
                    let mut rel = RelationRec {
                        target_country: -1,
                        flags: 0,
                        truce_id: None,
                    };
                    c.fields(|c, fk| match fk {
                        "country" => c.set(&mut rel.target_country),
                        "truce" => rel.truce_id = c.read_i64_or_skip(),
                        flag => {
                            let is_set = c.read_str_or_skip() == Some("yes");
                            if let (true, Some((_, bit))) = (
                                is_set,
                                RELATION_FLAGS.iter().find(|(name, _)| *name == flag),
                            ) {
                                rel.flags |= bit;
                            }
                        }
                    });
                    if rel.target_country >= 0 && (rel.flags != 0 || rel.truce_id.is_some()) {
                        rec.relations.push(rel);
                    }
                });
            });
        }
        "flags" => {
            cur.block(|cur, fk| {
                if fk == "has_market_access" {
                    rec.has_market_access = true;
                    cur.skip_value();
                } else if matches!(
                    fk,
                    "sleepers_awake_first_sleeper"
                        | "sleepers_awake_ancient_rival"
                        | "war_in_heaven_league_leader"
                        | "fallen_empire_lost_war"
                        | "declared_crisis"
                ) {
                    let fd = cur.read_flag_date();
                    rec.flags.push((fk, fd));
                } else {
                    cur.skip_value();
                }
            });
        }
        "crisis_progression" => {
            if cur.expect_lbrace() {
                let mut lvls = Vec::new();
                cur.only("level", |cur| {
                    cur.read_str_list_into(&mut lvls);
                });
                rec.crisis_levels = Some(lvls);
            } else {
                cur.skip_value();
            }
        }
        "relics" => cur.read_str_list_into(&mut rec.relics),
        "events" => {
            cur.inside("special_project", |cur| {
                cur.for_each_map_or_list(|c| {
                    c.only("special_project", |c| {
                        if let Some(s) = c.read_str_or_skip() {
                            if !s.is_empty() {
                                rec.special_projects.push(s);
                            }
                        }
                    });
                });
            });
        }
        "last_completed_special_project" => {
            rec.last_completed_special_project = cur.read_str_or_skip()
        }
        "timeline_events" => {
            cur.for_each_map_or_list(|c| {
                let mut te = TimelineEventRec::default();
                c.fields(|c, tk| match tk {
                    "definition" => c.set(&mut te.definition),
                    "date" => c.set(&mut te.date),
                    "data" => {
                        if c.expect_lbrace() {
                            while c.list_continues() {
                                te.data.push(c.read_i64_or_skip().unwrap_or(-1));
                            }
                        } else {
                            te.data.extend(c.read_i64_or_skip());
                        }
                    }
                    _ => c.skip_value(),
                });
                if matches!(
                    te.definition,
                    "timeline_war_won"
                        | "timeline_first_war_won"
                        | "timeline_war_lost"
                        | "timeline_first_war_lost"
                        | "timeline_destroyed_leviathan"
                        | "timeline_megastructure"
                        | "timeline_first_megastructure"
                ) && !te.date.is_empty()
                {
                    rec.timeline_events.push(te);
                }
            });
        }
        _ => cur.skip_value(),
    });
    gs.countries.push(rec);
}

#[inline(never)]
fn extract_one_ship<'a>(cur: &mut Cursor<'a>, id: i64, gs: &mut SaveData<'a>) {
    let mut rec = ShipRec::default();
    cur.fields(|cur, k| match k {
        "fleet" => rec.fleet = cur.read_i64_or_skip(),
        "leader" => rec.leader = cur.read_i64_or_skip(),
        "colonize_date" => rec.colonize_date = cur.read_str_or_skip(),
        "coordinate" => cur.block(|cur, ck| match ck {
            "x" => cur.set(&mut rec.x),
            "y" => cur.set(&mut rec.y),
            "origin" => rec.coord_origin = cur.read_ref_id(),
            _ => cur.skip_value(),
        }),
        "ship_design_implementation" => {
            cur.block(|cur, dk| match dk {
                "design" => rec.design_id = cur.read_ref_id(),
                "growth_stage" => {
                    if let Some(i) = cur.read_i64_or_skip() {
                        rec.growth_stage = i as i32;
                    }
                }
                _ => cur.skip_value(),
            });
        }
        _ => cur.skip_value(),
    });
    gs.ships.insert(id, rec);
}

#[inline(never)]
fn extract_one_fleet<'a>(cur: &mut Cursor<'a>, id: i64, gs: &mut SaveData<'a>) {
    let mut rec = FleetRec {
        id,
        ..Default::default()
    };
    cur.fields(|cur, k| match k {
        "name" => rec.name_raw = cur.read_raw_value(),
        "ships" => cur.read_i64_list_into(&mut rec.ships),
        "military_power" => cur.set(&mut rec.military_power),
        "movement_manager" => {
            cur.inside("coordinate", |cur| {
                cur.inside("origin", |cur| {
                    rec.coord_origin = cur.read_i64_or_skip();
                });
            });
        }
        "current_order" => {
            cur.for_each_map_or_list(|c| {
                c.only("research_anomaly_order", |c| {
                    c.inside("planet", |c| {
                        rec.anomaly_order_planets.extend(c.read_i64_or_skip());
                    });
                });
            });
        }
        _ => cur.skip_value(),
    });
    gs.fleets.push(rec);
}

#[inline(never)]
fn extract_one_planet<'a>(cur: &mut Cursor<'a>, id_s: &'a str, gs: &mut SaveData<'a>) {
    let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
        cur.skip_value();
        return;
    };
    if !cur.expect_lbrace() {
        cur.skip_value();
        gs.none_planets.insert(id);
        return;
    }
    let mut rec = PlanetRec::default();
    cur.fields(|cur, k| match k {
        "name" => rec.name_raw = cur.read_raw_value(),
        "planet_class" => rec.planet_class = cur.read_str_or_skip(),
        "planet_size" => rec.place.size = cur.read_i64_or_skip(),
        "orbit" => cur.set(&mut rec.place.orbit),
        "coordinate" => cur.block(|cur, ck| match ck {
            "x" => cur.set(&mut rec.place.x),
            "y" => cur.set(&mut rec.place.y),
            _ => cur.skip_value(),
        }),
        "moon_of" => rec.place.moon_of = cur.read_ref_id(),
        "shipclass_orbital_station" => rec.station_fleet = cur.read_ref_id(),
        "colony" => rec.colony_id = cur.read_ref_id(),
        "colonize_date" => rec.colonize_date = cur.read_str_or_skip(),
        "is_under_colonization" => {
            rec.is_under_colonization = cur.read_str_or_skip() == Some("yes")
        }
        "governor" => rec.governor = cur.read_i64_or_skip(),
        "districts" => cur.read_i64_list_into(&mut rec.districts),
        "buildings_cache" => {
            let mut v = Vec::new();
            cur.read_i64_list_into(&mut v);
            rec.buildings_cache = Some(v);
        }
        "deposits" => cur.read_i64_list_into(&mut rec.deposits),
        "timed_modifier" => cur.inside("items", |cur| {
            cur.for_each_map_or_list(|c| {
                let mut name = None;
                let mut days = None;
                c.fields(|c, mk| match mk {
                    "modifier" => name = c.read_str_or_skip(),
                    "days" => days = c.read_i64_or_skip().filter(|&d| d >= 0),
                    _ => c.skip_value(),
                });
                if let Some(name) = name {
                    rec.timed_modifiers.push((name, days));
                }
            });
        }),
        "planet_modifier" => cur.read_str_list_into(&mut rec.planet_modifiers),
        "terraform_process" => {
            cur.inside("planet_class", |cur| {
                rec.terraform_target_class = cur.read_str_or_skip();
            });
        }
        "anomaly" => rec.anomaly = cur.read_str_or_skip(),
        "surveyed_by" => rec.surveyed_by = cur.read_i64_or_skip(),
        "free_amenities" => cur.set(&mut rec.free_amenities),
        "free_housing" => cur.set(&mut rec.free_housing),
        "stability" => cur.set(&mut rec.stability),
        _ => cur.skip_value(),
    });
    gs.planets.insert(id, rec);
}

#[inline(never)]
fn extract_one_leader<'a>(cur: &mut Cursor<'a>, id: i64, gs: &mut SaveData<'a>) {
    let mut rec = LeaderRec {
        level: -1,
        species: -1,
        planet: -1,
        ..Default::default()
    };
    let mut has_planet = false;
    cur.fields(|cur, k| match k {
        "name" => {
            cur.inside("full_names", |cur| {
                rec.full_names_raw = cur.read_raw_value();
            });
        }
        "class" => rec.class = cur.read_str_or_skip(),
        "gender" => rec.gender = cur.read_str_or_skip(),
        "level" => cur.set(&mut rec.level),
        "species" => {
            if let Some(i) = cur.read_ref_id() {
                rec.species = i;
            }
        }
        "traits" => cur.read_str_list_into(&mut rec.traits),
        "ethic" => rec.ethic = cur.read_str_or_skip(),
        "job" => rec.job = cur.read_str_or_skip(),
        "planet" => {
            if let Some(i) = cur.read_ref_id() {
                rec.planet = i;
                has_planet = true;
            }
        }
        "background_planet" => {
            if !has_planet {
                if let Some(i) = cur.read_ref_id() {
                    rec.planet = i;
                }
            } else {
                cur.skip_value();
            }
        }
        "creator" => rec.creator = cur.read_i64_or_skip(),
        "country" => rec.country = cur.read_i64_or_skip(),
        "age" => cur.set(&mut rec.age),
        "date" => rec.date = cur.read_str_or_skip(),
        "start" => rec.start = cur.read_str_or_skip(),
        "date_added" => rec.date_added = cur.read_str_or_skip(),
        "location" => {
            cur.block(|cur, lk| match lk {
                "assignment" => rec.location_assignment = cur.read_str_or_skip(),
                "id" => rec.location_id = cur.read_i64_or_skip(),
                _ => cur.skip_value(),
            });
        }
        _ => cur.skip_value(),
    });
    gs.leaders.insert(id, rec);
}

#[inline(never)]
fn extract_one_war<'a>(cur: &mut Cursor<'a>, id: i64, gs: &mut SaveData<'a>) {
    let mut rec = WarRec {
        id,
        ..Default::default()
    };
    cur.fields(|cur, k| match k {
        "name" => {
            let raw = cur.read_raw_value();
            if raw.starts_with('{') {
                rec.name_raw = Some(raw);
            }
        }
        "start_date" => rec.start_date = cur.read_str_or_skip(),
        "attacker_war_exhaustion" => cur.set(&mut rec.attacker_we),
        "defender_war_exhaustion" => cur.set(&mut rec.defender_we),
        "attacker_war_goal" => {
            cur.inside("type", |cur| {
                rec.attacker_war_goal = cur.read_str_or_skip();
            });
        }
        "defender_war_goal" => {
            cur.inside("type", |cur| {
                rec.defender_war_goal = cur.read_str_or_skip();
            });
        }
        "attackers" => {
            cur.for_each_map_or_list(|c| {
                let mut p = WarPartyRec::default();
                c.fields(|c, pk| match pk {
                    "country" => p.country = c.read_i64_or_skip(),
                    "caller" => p.caller = c.read_i64_or_skip(),
                    "call_type" => p.call_type = c.read_str_or_skip(),
                    _ => c.skip_value(),
                });
                rec.attackers.push(p);
            });
        }
        "defenders" => {
            cur.for_each_map_or_list(|c| {
                let mut p = WarPartyRec::default();
                c.fields(|c, pk| match pk {
                    "country" => p.country = c.read_i64_or_skip(),
                    "caller" => p.caller = c.read_i64_or_skip(),
                    "call_type" => p.call_type = c.read_str_or_skip(),
                    _ => c.skip_value(),
                });
                rec.defenders.push(p);
            });
        }
        "battles" => {
            cur.for_each_map_or_list(|c| {
                let mut b = BattleRec {
                    planet: -1,
                    btype: "other",
                    ..Default::default()
                };
                c.fields(|c, bk| match bk {
                    "attackers" => c.read_i64_list_into(&mut b.attackers),
                    "defenders" => c.read_i64_list_into(&mut b.defenders),
                    "attacker_victory" => {
                        b.attacker_victory = match c.read_str_or_skip() {
                            Some("yes") => Some(true),
                            Some("no") => Some(false),
                            _ => None,
                        };
                    }
                    "planet" => {
                        if let Some(i) = c.read_ref_id() {
                            b.planet = i;
                        }
                    }
                    "system" => b.system = c.read_i64_or_skip(),
                    "type" => c.set(&mut b.btype),
                    "date" => b.date = c.read_str_or_skip(),
                    "attacker_war_exhaustion" => c.set(&mut b.attacker_we),
                    "defender_war_exhaustion" => c.set(&mut b.defender_we),
                    _ => c.skip_value(),
                });
                rec.battles.push(b);
            });
        }
        _ => cur.skip_value(),
    });
    gs.wars.push(rec);
}

#[inline(never)]
fn extract_one_pop_group<'a>(cur: &mut Cursor<'a>, id: i64, gs: &mut SaveData<'a>) {
    let mut rec = PopGroupRec {
        id,
        planet: -1,
        species: -1,
        category: "unknown stratum",
        ..Default::default()
    };
    cur.fields(|cur, k| match k {
        "planet" => {
            if let Some(i) = cur.read_ref_id() {
                rec.planet = i;
            }
        }
        "size" => cur.set(&mut rec.size),
        "crime" => cur.set(&mut rec.crime),
        "happiness" => cur.set(&mut rec.happiness),
        "power" => cur.set(&mut rec.power),
        "key" => {
            cur.block(|cur, kk| match kk {
                "species" => {
                    if let Some(i) = cur.read_ref_id() {
                        rec.species = i;
                    }
                }
                "category" => cur.set(&mut rec.category),
                "ethos" => {
                    cur.inside("ethic", |cur| {
                        rec.key_ethic = cur.read_str_or_skip();
                    });
                }
                "pop_faction" => {
                    rec.has_key_pop_faction = true;
                    rec.key_pop_faction = cur.read_ref_id();
                }
                _ => cur.skip_value(),
            });
        }
        "ethos" => {
            if cur.expect_lbrace() {
                rec.has_ethos_map = true;
                cur.fields(|cur, ek| match ek {
                    "ethics" => cur.read_str_list_into(&mut rec.ethos_names),
                    "pops" => cur.read_i64_list_into(&mut rec.ethos_pops),
                    _ => cur.skip_value(),
                });
            } else {
                cur.skip_value();
            }
        }
        "factions" => {
            cur.block(|cur, fk| match fk {
                "objects" => cur.read_i64_list_into(&mut rec.faction_ids),
                "pops" => cur.read_i64_list_into(&mut rec.faction_pops),
                _ => cur.skip_value(),
            });
        }
        _ => cur.skip_value(),
    });
    gs.pop_groups.push(rec);
}

// ===========================================================================
// Public Entry Points: Single-Threaded Direct & Overlapped Streaming Direct
// ===========================================================================

fn validate_clausewitz_structure(bytes: &[u8]) -> Result<(), String> {
    let mut depth: i32 = 0;
    let mut in_q = false;
    let mut esc = false;
    for &b in bytes {
        if in_q {
            if esc {
                esc = false;
            } else if b == b'\\' {
                esc = true;
            } else if b == b'"' {
                in_q = false;
            }
        } else {
            match b {
                b'"' => in_q = true,
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth < 0 {
                        return Err("Unexpected closing brace '}' in gamestate".to_string());
                    }
                }
                _ => {}
            }
        }
    }
    if in_q {
        return Err("Unterminated string literal in gamestate".to_string());
    }
    if depth != 0 {
        return Err(format!(
            "Unbalanced braces in gamestate (unclosed depth {})",
            depth
        ));
    }
    Ok(())
}

pub fn extract_from_padded<'a>(padded: &'a [u8], len: usize) -> Result<SaveData<'a>, String> {
    simdutf8::basic::from_utf8(&padded[..len]).map_err(|e| format!("UTF-8 error: {}", e))?;
    validate_clausewitz_structure(&padded[..len])?;
    let mut cur = Cursor::from_padded(padded, 0, len);
    let mut gs = SaveData::default();
    while let Some(section) = cur.next_kv() {
        extract_section(&mut cur, section, &mut gs);
    }
    Ok(gs)
}

/// Reads the gamestate of a save file (a zip archive).
pub fn extract_save(zip_bytes: &[u8]) -> Result<OwnedSave, String> {
    extract_owned(read_zip_entry(zip_bytes, "gamestate")?)
}

/// Reads uncompressed gamestate text.
pub fn extract_save_from_text(text: &[u8]) -> Result<OwnedSave, String> {
    if text.is_empty() {
        return Err("gamestate text is empty".to_string());
    }
    extract_owned(PaddedBytes::from_slice(text))
}

fn extract_owned(raw: PaddedBytes) -> Result<OwnedSave, String> {
    let raw = Box::new(raw);
    let len = raw.len();
    // SAFETY: `data` borrows from the boxed text, which `OwnedSave` keeps next to it and never changes.
    let padded: &'static [u8] =
        unsafe { std::slice::from_raw_parts(raw.as_padded().as_ptr(), raw.as_padded().len()) };
    let data = extract_from_padded(padded, len)?;
    Ok(OwnedSave { data, _raw: raw })
}

#[cfg(test)]
mod tests {
    use super::validate_clausewitz_structure;

    #[test]
    fn test_validate_clausewitz_structure() {
        assert!(validate_clausewitz_structure(br#"a="hello { } \"world\"" b={ c=1 }"#).is_ok());
        assert!(validate_clausewitz_structure(br#"a="unterminated"#).is_err());
        assert!(validate_clausewitz_structure(br#"a={ b=1"#).is_err());
        assert!(validate_clausewitz_structure(br#"a={ b=1 } }"#).is_err());
    }
}
