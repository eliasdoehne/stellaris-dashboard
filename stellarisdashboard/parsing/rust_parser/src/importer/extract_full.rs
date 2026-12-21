//! Reads a save into typed records, in one pass over the text and without an intermediate tree.
//!
//! The records borrow from the text of the save and cover all fields that the processors read.

use crate::scalar::{parse_f64_ascii, parse_i64_ascii};
use crate::simd_scan::{
    scan_quoted_end, scan_unquoted_end, skip_balanced_braces, skip_ws,
};
use crate::zip_io::{read_zip_entry, PaddedBytes};
use rustc_hash::{FxHashMap, FxHashSet};

// ===========================================================================
// Zero-Copy Typed Save Data Model (100% of all 43 tables / 45 processors)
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
    pub spy_networks: FxHashMap<i64, SpyNetworkRec>,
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
}

#[derive(Debug, Default)]
pub struct ShipRec<'a> {
    pub fleet: Option<i64>,
    pub leader: Option<i64>,
    pub design_id: Option<i64>,
    pub growth_stage: i32,
    pub coord_origin: Option<i64>,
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

#[derive(Debug, Default)]
pub struct PlanetRec<'a> {
    pub name_raw: &'a str,
    pub planet_class: Option<&'a str>,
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
    pub target_id: Option<i64>,
    pub log: Vec<(Option<&'a str>, Option<f64>)>,
    pub has_completed_key: bool,
    pub completed_dates: Vec<&'a str>,
}

#[derive(Debug, Default)]
pub struct SpyNetworkRec {
    pub owner: Option<i64>,
    pub leader: Option<i64>,
}

#[derive(Debug, Default)]
pub struct MegastructureRec<'a> {
    pub mtype: &'a str,
    pub coord_origin: Option<i64>,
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

    #[inline]
    fn read_i64_list_into(&mut self, out: &mut Vec<i64>) {
        self.ws();
        if self.peek() == b'{' {
            self.pos += 1;
            loop {
                self.ws();
                if self.pos >= self.len {
                    break;
                }
                if self.b[self.pos] == b'}' {
                    self.pos += 1;
                    break;
                }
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
            loop {
                self.ws();
                if self.pos >= self.len {
                    break;
                }
                if self.b[self.pos] == b'}' {
                    self.pos += 1;
                    break;
                }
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
            loop {
                self.ws();
                if self.pos >= self.len {
                    break;
                }
                if self.b[self.pos] == b'}' {
                    self.pos += 1;
                    break;
                }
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
            loop {
                self.ws();
                if self.pos >= self.len {
                    break;
                }
                if self.b[self.pos] == b'}' {
                    self.pos += 1;
                    break;
                }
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

// ===========================================================================
// Section Extractors
// ===========================================================================

#[inline(never)]
fn extract_section<'a>(cur: &mut Cursor<'a>, section: &'a str, gs: &mut SaveData<'a>) {
    match section {
        "date" => {
            if let Some(s) = cur.read_str_or_skip() {
                gs.date = s;
            }
        }
        "galaxy" => {
            if cur.expect_lbrace() {
                while let Some(k) = cur.next_kv() {
                    match k {
                        "template" => {
                            if let Some(s) = cur.read_str_or_skip() {
                                gs.galaxy_template = s;
                            }
                        }
                        "shape" => {
                            if let Some(s) = cur.read_str_or_skip() {
                                gs.galaxy_shape = s;
                            }
                        }
                        "difficulty" => {
                            if let Some(s) = cur.read_str_or_skip() {
                                gs.galaxy_difficulty = s;
                            }
                        }
                        _ => cur.skip_value(),
                    }
                }
            } else {
                cur.skip_value();
            }
        }
        "player" => {
            cur.for_each_map_or_list(|c| {
                let mut name = "";
                let mut cid = -1i64;
                while let Some(k) = c.next_kv() {
                    match k {
                        "name" => {
                            if let Some(s) = c.read_str_or_skip() {
                                name = s;
                            }
                        }
                        "country" => {
                            if let Some(i) = c.read_i64_or_skip() {
                                cid = i;
                            }
                        }
                        _ => c.skip_value(),
                    }
                }
                if cid >= 0 {
                    gs.players.push((name, cid));
                }
            });
        }
        "flags" => {
            if cur.expect_lbrace() {
                while let Some(k) = cur.next_kv() {
                    let fd = cur.read_flag_date();
                    gs.global_flags.push((k, fd));
                }
            } else {
                cur.skip_value();
            }
        }
        "galactic_object" => {
            if cur.expect_lbrace() {
                while let Some(id_s) = cur.next_kv() {
                    extract_one_system(cur, id_s, gs);
                }
            } else {
                cur.skip_value();
            }
        }
        "bypasses" => {
            if cur.expect_lbrace() {
                while let Some(id_s) = cur.next_kv() {
                    let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
                        cur.skip_value();
                        continue;
                    };
                    if !cur.expect_lbrace() {
                        cur.skip_value();
                        continue;
                    }
                    let mut rec = BypassRec {
                        btype: "unknown",
                        active: true,
                        connections: Vec::new(),
                    };
                    while let Some(k) = cur.next_kv() {
                        match k {
                            "type" => {
                                if let Some(s) = cur.read_str_or_skip() {
                                    rec.btype = s;
                                }
                            }
                            "active" => {
                                if let Some(s) = cur.read_str_or_skip() {
                                    rec.active = s != "no";
                                }
                            }
                            "connections" => cur.read_i64_list_into(&mut rec.connections),
                            _ => cur.skip_value(),
                        }
                    }
                    gs.bypasses.insert(id, rec);
                }
            } else {
                cur.skip_value();
            }
        }
        "country" => {
            if cur.expect_lbrace() {
                while let Some(id_s) = cur.next_kv() {
                    extract_one_country(cur, id_s, gs);
                }
            } else {
                cur.skip_value();
            }
        }
        "starbase_mgr" => {
            if cur.expect_lbrace() {
                while let Some(k) = cur.next_kv() {
                    if k == "starbases" && cur.expect_lbrace() {
                        while let Some(id_s) = cur.next_kv() {
                            let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
                                cur.skip_value();
                                continue;
                            };
                            if !cur.expect_lbrace() {
                                cur.skip_value();
                                continue;
                            }
                            let mut rec = StarbaseRec::default();
                            while let Some(sk) = cur.next_kv() {
                                match sk {
                                    "station" => rec.station = cur.read_i64_or_skip(),
                                    "level" => {
                                        if let Some(s) = cur.read_str_or_skip() {
                                            rec.level = s;
                                        }
                                    }
                                    _ => cur.skip_value(),
                                }
                            }
                            gs.starbases.insert(id, rec);
                        }
                    } else {
                        cur.skip_value();
                    }
                }
            } else {
                cur.skip_value();
            }
        }
        "ships" => {
            if cur.expect_lbrace() {
                while let Some(id_s) = cur.next_kv() {
                    extract_one_ship(cur, id_s, gs);
                }
            } else {
                cur.skip_value();
            }
        }
        "ship_design" => {
            if cur.expect_lbrace() {
                while let Some(id_s) = cur.next_kv() {
                    let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
                        cur.skip_value();
                        continue;
                    };
                    if !cur.expect_lbrace() {
                        cur.skip_value();
                        continue;
                    }
                    let mut stages = Vec::new();
                    while let Some(k) = cur.next_kv() {
                        if k == "growth_stages" {
                            cur.for_each_map_or_list(|c| {
                                let mut sz = "";
                                while let Some(gk) = c.next_kv() {
                                    if gk == "ship_size" {
                                        if let Some(s) = c.read_str_or_skip() {
                                            sz = s;
                                        }
                                    } else {
                                        c.skip_value();
                                    }
                                }
                                stages.push(sz);
                            });
                        } else {
                            cur.skip_value();
                        }
                    }
                    if !stages.is_empty() {
                        gs.ship_designs.insert(id, stages);
                    }
                }
            } else {
                cur.skip_value();
            }
        }
        "fleet" => {
            if cur.expect_lbrace() {
                while let Some(id_s) = cur.next_kv() {
                    extract_one_fleet(cur, id_s, gs);
                }
            } else {
                cur.skip_value();
            }
        }
        "trade_deal" => {
            if cur.expect_lbrace() {
                while let Some(_id_s) = cur.next_kv() {
                    if !cur.expect_lbrace() {
                        cur.skip_value();
                        continue;
                    }
                    let mut rec = TradeDealRec {
                        date: "2200.01.01",
                        ..Default::default()
                    };
                    while let Some(k) = cur.next_kv() {
                        match k {
                            "date" => {
                                if let Some(s) = cur.read_str_or_skip() {
                                    rec.date = s;
                                }
                            }
                            "length" => {
                                if let Some(i) = cur.read_i64_or_skip() {
                                    rec.length = i;
                                }
                            }
                            "first" => {
                                if cur.expect_lbrace() {
                                    while let Some(fk) = cur.next_kv() {
                                        if fk == "country" {
                                            rec.first_country = cur.read_i64_or_skip();
                                        } else {
                                            cur.skip_value();
                                        }
                                    }
                                } else {
                                    cur.skip_value();
                                }
                            }
                            "second" => {
                                if cur.expect_lbrace() {
                                    while let Some(sk) = cur.next_kv() {
                                        match sk {
                                            "country" => {
                                                rec.second_country = cur.read_i64_or_skip();
                                            }
                                            "sensor_link" => {
                                                rec.second_sensor_link =
                                                    cur.read_str_or_skip() == Some("yes");
                                            }
                                            _ => cur.skip_value(),
                                        }
                                    }
                                } else {
                                    cur.skip_value();
                                }
                            }
                            _ => cur.skip_value(),
                        }
                    }
                    gs.trade_deals.push(rec);
                }
            } else {
                cur.skip_value();
            }
        }
        "market" => {
            if cur.expect_lbrace() {
                gs.market.present = true;
                while let Some(k) = cur.next_kv() {
                    match k {
                        "galactic_market_resources" => {
                            cur.read_i64_list_into(&mut gs.market.galactic_resources);
                        }
                        "fluctuations" => {
                            cur.read_f64_list_into(&mut gs.market.fluctuations);
                        }
                        "resources_bought" => {
                            if cur.expect_lbrace() {
                                while let Some(bk) = cur.next_kv() {
                                    if bk == "amount" {
                                        let mut row = Vec::new();
                                        cur.read_f64_list_into(&mut row);
                                        gs.market.bought_by_country.push(row);
                                    } else {
                                        cur.skip_value();
                                    }
                                }
                            } else {
                                cur.skip_value();
                            }
                        }
                        "resources_sold" => {
                            if cur.expect_lbrace() {
                                while let Some(sk) = cur.next_kv() {
                                    if sk == "amount" {
                                        let mut row = Vec::new();
                                        cur.read_f64_list_into(&mut row);
                                        gs.market.sold_by_country.push(row);
                                    } else {
                                        cur.skip_value();
                                    }
                                }
                            } else {
                                cur.skip_value();
                            }
                        }
                        "internal_market_fluctuations" => {
                            if cur.expect_lbrace() {
                                while let Some(ik) = cur.next_kv() {
                                    match ik {
                                        "country" => {
                                            if let Some(cid) = cur.read_i64_or_skip() {
                                                gs.market.internal_countries.push(cid);
                                            }
                                        }
                                        "resources" => {
                                            if cur.expect_lbrace() {
                                                let mut items = Vec::new();
                                                while let Some(rk) = cur.next_kv() {
                                                    if let Some(f) = cur.read_f64_or_skip() {
                                                        items.push((rk, f));
                                                    }
                                                }
                                                gs.market.internal_resources.push(items);
                                            } else {
                                                cur.skip_value();
                                                gs.market.internal_resources.push(Vec::new());
                                            }
                                        }
                                        _ => cur.skip_value(),
                                    }
                                }
                            } else {
                                cur.skip_value();
                            }
                        }
                        _ => cur.skip_value(),
                    }
                }
            } else {
                cur.skip_value();
            }
        }
        "species_db" => {
            if cur.expect_lbrace() {
                while let Some(id_s) = cur.next_kv() {
                    let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
                        cur.skip_value();
                        continue;
                    };
                    if !cur.expect_lbrace() {
                        cur.skip_value();
                        continue;
                    }
                    let mut rec = SpeciesRec {
                        id,
                        base: -1,
                        home_planet: -1,
                        ..Default::default()
                    };
                    while let Some(k) = cur.next_kv() {
                        match k {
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
                                if cur.expect_lbrace() {
                                    while let Some(tk) = cur.next_kv() {
                                        if tk == "trait" {
                                            cur.read_str_list_into(&mut rec.traits);
                                        } else {
                                            cur.skip_value();
                                        }
                                    }
                                } else {
                                    cur.skip_value();
                                }
                            }
                            _ => cur.skip_value(),
                        }
                    }
                    gs.species.push(rec);
                }
            } else {
                cur.skip_value();
            }
        }
        "planets" => {
            if cur.expect_lbrace() {
                while let Some(k) = cur.next_kv() {
                    if k == "planet" && cur.expect_lbrace() {
                        while let Some(id_s) = cur.next_kv() {
                            extract_one_planet(cur, id_s, gs);
                        }
                    } else {
                        cur.skip_value();
                    }
                }
            } else {
                cur.skip_value();
            }
        }
        "colony" => {
            if cur.expect_lbrace() {
                gs.has_colony_table = true;
                while let Some(id_s) = cur.next_kv() {
                    let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
                        cur.skip_value();
                        continue;
                    };
                    if !cur.expect_lbrace() {
                        cur.skip_value();
                        continue;
                    }
                    let mut rec = ColonyRec::default();
                    while let Some(k) = cur.next_kv() {
                        match k {
                            "carrier" => {
                                if cur.expect_lbrace() {
                                    while let Some(ck) = cur.next_kv() {
                                        match ck {
                                            "type" => {
                                                if let Some(s) = cur.read_str_or_skip() {
                                                    rec.carrier_type = s;
                                                }
                                            }
                                            "reference" => rec.carrier_ref = cur.read_i64_or_skip(),
                                            _ => cur.skip_value(),
                                        }
                                    }
                                } else {
                                    cur.skip_value();
                                }
                            }
                            "colonize_date" => rec.colonize_date = cur.read_str_or_skip(),
                            "is_under_colonization" => {
                                rec.is_under_colonization = cur.read_str_or_skip() == Some("yes");
                            }
                            "governor" => rec.governor = cur.read_i64_or_skip(),
                            "districts" => cur.read_i64_list_into(&mut rec.districts),
                            "buildings_cache" => {
                                let mut v = Vec::new();
                                cur.read_i64_list_into(&mut v);
                                rec.buildings_cache = Some(v);
                            }
                            "free_amenities" => {
                                if let Some(f) = cur.read_f64_or_skip() {
                                    rec.free_amenities = f;
                                }
                            }
                            "free_housing" => {
                                if let Some(f) = cur.read_f64_or_skip() {
                                    rec.free_housing = f;
                                }
                            }
                            "stability" => {
                                if let Some(f) = cur.read_f64_or_skip() {
                                    rec.stability = f;
                                }
                            }
                            _ => cur.skip_value(),
                        }
                    }
                    gs.colonies.insert(id, rec);
                }
            } else {
                cur.skip_value();
            }
        }
        "districts" => {
            if cur.expect_lbrace() {
                while let Some(id_s) = cur.next_kv() {
                    let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
                        cur.skip_value();
                        continue;
                    };
                    if !cur.expect_lbrace() {
                        cur.skip_value();
                        continue;
                    }
                    let mut rec = DistrictRec {
                        dtype: "",
                        level: 1,
                        zones: Vec::new(),
                    };
                    while let Some(k) = cur.next_kv() {
                        match k {
                            "type" => {
                                if let Some(s) = cur.read_str_or_skip() {
                                    rec.dtype = s;
                                }
                            }
                            "level" => {
                                if let Some(i) = cur.read_i64_or_skip() {
                                    rec.level = i;
                                }
                            }
                            "zones" => cur.read_i64_list_into(&mut rec.zones),
                            _ => cur.skip_value(),
                        }
                    }
                    gs.districts.insert(id, rec);
                }
            } else {
                cur.skip_value();
            }
        }
        "zones" => {
            if cur.expect_lbrace() {
                while let Some(id_s) = cur.next_kv() {
                    let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
                        cur.skip_value();
                        continue;
                    };
                    if !cur.expect_lbrace() {
                        cur.skip_value();
                        continue;
                    }
                    let mut bldgs = Vec::new();
                    while let Some(k) = cur.next_kv() {
                        if k == "buildings" {
                            cur.read_i64_list_into(&mut bldgs);
                        } else {
                            cur.skip_value();
                        }
                    }
                    if !bldgs.is_empty() {
                        gs.zones.insert(id, bldgs);
                    }
                }
            } else {
                cur.skip_value();
            }
        }
        "buildings" => {
            if cur.expect_lbrace() {
                while let Some(id_s) = cur.next_kv() {
                    let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
                        cur.skip_value();
                        continue;
                    };
                    if !cur.expect_lbrace() {
                        cur.skip_value();
                        continue;
                    }
                    let mut btype = "Unknown type";
                    while let Some(k) = cur.next_kv() {
                        if k == "type" {
                            if let Some(s) = cur.read_str_or_skip() {
                                btype = s;
                            }
                        } else {
                            cur.skip_value();
                        }
                    }
                    gs.buildings.insert(id, btype);
                }
            } else {
                cur.skip_value();
            }
        }
        "deposit" => {
            if cur.expect_lbrace() {
                while let Some(id_s) = cur.next_kv() {
                    let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
                        cur.skip_value();
                        continue;
                    };
                    if !cur.expect_lbrace() {
                        cur.skip_value();
                        continue;
                    }
                    let mut dtype = None;
                    while let Some(k) = cur.next_kv() {
                        if k == "type" {
                            dtype = cur.read_str_or_skip();
                        } else {
                            cur.skip_value();
                        }
                    }
                    if let Some(dt) = dtype {
                        gs.deposits.insert(id, dt);
                    }
                }
            } else {
                cur.skip_value();
            }
        }
        "sectors" => {
            if cur.expect_lbrace() {
                while let Some(id_s) = cur.next_kv() {
                    let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
                        cur.skip_value();
                        continue;
                    };
                    if !cur.expect_lbrace() {
                        cur.skip_value();
                        continue;
                    }
                    let mut rec = SectorRec::default();
                    while let Some(k) = cur.next_kv() {
                        match k {
                            "name" => rec.name_raw = cur.read_raw_value(),
                            "local_capital" => rec.local_capital = cur.read_ref_id(),
                            "systems" => cur.read_i64_list_into(&mut rec.systems),
                            _ => cur.skip_value(),
                        }
                    }
                    gs.sectors.insert(id, rec);
                }
            } else {
                cur.skip_value();
            }
        }
        "leaders" => {
            if cur.expect_lbrace() {
                while let Some(id_s) = cur.next_kv() {
                    extract_one_leader(cur, id_s, gs);
                }
            } else {
                cur.skip_value();
            }
        }
        "council_positions" => {
            if cur.expect_lbrace() {
                while let Some(k) = cur.next_kv() {
                    if k == "council_positions" && cur.expect_lbrace() {
                        while let Some(id_s) = cur.next_kv() {
                            let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
                                cur.skip_value();
                                continue;
                            };
                            if !cur.expect_lbrace() {
                                cur.skip_value();
                                continue;
                            }
                            let mut rec = CouncilPosRec {
                                id,
                                ptype: "unknown councilor type",
                                ..Default::default()
                            };
                            while let Some(ck) = cur.next_kv() {
                                match ck {
                                    "country" => rec.country = cur.read_i64_or_skip(),
                                    "leader" => rec.leader = cur.read_i64_or_skip(),
                                    "type" => {
                                        if let Some(s) = cur.read_str_or_skip() {
                                            rec.ptype = s;
                                        }
                                    }
                                    _ => cur.skip_value(),
                                }
                            }
                            gs.council_positions.push(rec);
                        }
                    } else {
                        cur.skip_value();
                    }
                }
            } else {
                cur.skip_value();
            }
        }
        "pop_factions" => {
            if cur.expect_lbrace() {
                while let Some(id_s) = cur.next_kv() {
                    let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
                        cur.skip_value();
                        continue;
                    };
                    if !cur.expect_lbrace() {
                        cur.skip_value();
                        continue;
                    }
                    let mut rec = PopFactionRec {
                        id,
                        ..Default::default()
                    };
                    while let Some(k) = cur.next_kv() {
                        match k {
                            "country" => rec.country = cur.read_i64_or_skip(),
                            "name" => rec.name_raw = cur.read_raw_value(),
                            "type" => rec.ftype = cur.read_str_or_skip(),
                            "leader" => rec.leader = cur.read_i64_or_skip(),
                            "faction_approval" => {
                                if let Some(f) = cur.read_f64_or_skip() {
                                    rec.approval = f;
                                }
                            }
                            "support_percent" => {
                                if let Some(f) = cur.read_f64_or_skip() {
                                    rec.support = f;
                                }
                            }
                            _ => cur.skip_value(),
                        }
                    }
                    gs.pop_factions.push(rec);
                }
            } else {
                cur.skip_value();
            }
        }
        "federation" => {
            if cur.expect_lbrace() {
                while let Some(id_s) = cur.next_kv() {
                    let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
                        cur.skip_value();
                        continue;
                    };
                    if !cur.expect_lbrace() {
                        cur.skip_value();
                        continue;
                    }
                    let mut rec = FederationRec {
                        id,
                        ..Default::default()
                    };
                    while let Some(k) = cur.next_kv() {
                        match k {
                            "name" => rec.name_raw = cur.read_raw_value(),
                            "start_date" => rec.start_date = cur.read_str_or_skip(),
                            "leader" => rec.leader = cur.read_ref_id(),
                            "members" => cur.read_i64_list_into(&mut rec.members),
                            "associates" => cur.read_i64_list_into(&mut rec.associates),
                            "federation_progression" => {
                                if cur.expect_lbrace() {
                                    rec.has_progression = true;
                                    while let Some(pk) = cur.next_kv() {
                                        match pk {
                                            "federation_type" => {
                                                rec.fed_type = cur.read_str_or_skip();
                                            }
                                            "levels" => rec.level = cur.read_i64_or_skip(),
                                            "last_succession_date" => {
                                                rec.last_succession_date = cur.read_str_or_skip();
                                            }
                                            _ => cur.skip_value(),
                                        }
                                    }
                                } else {
                                    cur.skip_value();
                                }
                            }
                            _ => cur.skip_value(),
                        }
                    }
                    gs.federations.push(rec);
                }
            } else {
                cur.skip_value();
            }
        }
        "galactic_community" => {
            if cur.expect_lbrace() {
                gs.galactic_community.present = true;
                while let Some(k) = cur.next_kv() {
                    match k {
                        "community_formed" => {
                            gs.galactic_community.community_formed = cur.read_str_or_skip();
                        }
                        "council_established" => {
                            gs.galactic_community.council_established = cur.read_str_or_skip();
                        }
                        "leader" => gs.galactic_community.leader = cur.read_i64_or_skip(),
                        "members" => {
                            cur.read_i64_list_into(&mut gs.galactic_community.members);
                        }
                        "council" => {
                            cur.read_i64_list_into(&mut gs.galactic_community.council);
                        }
                        _ => cur.skip_value(),
                    }
                }
            } else {
                cur.skip_value();
            }
        }
        "resolution" => {
            if cur.expect_lbrace() {
                while let Some(_id_s) = cur.next_kv() {
                    if !cur.expect_lbrace() {
                        cur.skip_value();
                        continue;
                    }
                    let mut rec = ResolutionRec::default();
                    while let Some(k) = cur.next_kv() {
                        match k {
                            "type" => {
                                if let Some(s) = cur.read_str_or_skip() {
                                    rec.rtype = s;
                                }
                            }
                            "pass_date" => {
                                if let Some(s) = cur.read_str_or_skip() {
                                    rec.pass_date = s;
                                }
                            }
                            "country" => rec.country = cur.read_i64_or_skip(),
                            "target" => rec.target = cur.read_i64_or_skip(),
                            _ => cur.skip_value(),
                        }
                    }
                    if !rec.rtype.is_empty() && !rec.pass_date.is_empty() {
                        gs.resolutions.push(rec);
                    }
                }
            } else {
                cur.skip_value();
            }
        }
        "archaeological_sites" => {
            if cur.expect_lbrace() {
                while let Some(k) = cur.next_kv() {
                    if k == "sites" && cur.expect_lbrace() {
                        while let Some(id_s) = cur.next_kv() {
                            let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
                                cur.skip_value();
                                continue;
                            };
                            if !cur.expect_lbrace() {
                                cur.skip_value();
                                continue;
                            }
                            let mut rec = ArchSiteRec {
                                id,
                                ..Default::default()
                            };
                            while let Some(sk) = cur.next_kv() {
                                match sk {
                                    "type" => {
                                        if let Some(s) = cur.read_str_or_skip() {
                                            rec.stype = s;
                                        }
                                    }
                                    "excavator_fleet" => {
                                        rec.excavator_fleet = cur.read_i64_or_skip();
                                    }
                                    "location" => {
                                        if cur.expect_lbrace() {
                                            while let Some(lk) = cur.next_kv() {
                                                if lk == "id" {
                                                    rec.location_id = cur.read_i64_or_skip();
                                                } else {
                                                    cur.skip_value();
                                                }
                                            }
                                        } else {
                                            cur.skip_value();
                                        }
                                    }
                                    "completed" => {
                                        cur.for_each_map_or_list(|c| {
                                            let mut country = None;
                                            let mut date = None;
                                            while let Some(ck) = c.next_kv() {
                                                match ck {
                                                    "country" => country = c.read_i64_or_skip(),
                                                    "date" => date = c.read_str_or_skip(),
                                                    _ => c.skip_value(),
                                                }
                                            }
                                            rec.completed.push((country, date));
                                        });
                                    }
                                    _ => cur.skip_value(),
                                }
                            }
                            gs.arch_sites.push(rec);
                        }
                    } else {
                        cur.skip_value();
                    }
                }
            } else {
                cur.skip_value();
            }
        }
        "astral_rifts" => {
            if cur.expect_lbrace() {
                while let Some(k) = cur.next_kv() {
                    if k == "rifts" && cur.expect_lbrace() {
                        while let Some(id_s) = cur.next_kv() {
                            let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
                                cur.skip_value();
                                continue;
                            };
                            if !cur.expect_lbrace() {
                                cur.skip_value();
                                continue;
                            }
                            let mut rec = AstralRiftRec {
                                id,
                                ..Default::default()
                            };
                            while let Some(rk) = cur.next_kv() {
                                match rk {
                                    "type" => {
                                        if let Some(s) = cur.read_str_or_skip() {
                                            rec.rtype = s;
                                        }
                                    }
                                    "explorer" => rec.explorer = cur.read_i64_or_skip(),
                                    "leader" => rec.leader = cur.read_i64_or_skip(),
                                    "status" => {
                                        if let Some(s) = cur.read_str_or_skip() {
                                            rec.status = s;
                                        }
                                    }
                                    "coordinate" => {
                                        if cur.expect_lbrace() {
                                            while let Some(ck) = cur.next_kv() {
                                                if ck == "origin" {
                                                    rec.coord_origin = cur.read_i64_or_skip();
                                                } else {
                                                    cur.skip_value();
                                                }
                                            }
                                        } else {
                                            cur.skip_value();
                                        }
                                    }
                                    "completed" => {
                                        cur.for_each_map_or_list(|c| {
                                            let mut ev_id = "";
                                            let mut date = None;
                                            while let Some(ck) = c.next_kv() {
                                                match ck {
                                                    "event_id" => {
                                                        if let Some(s) = c.read_str_or_skip() {
                                                            ev_id = s;
                                                        }
                                                    }
                                                    "date" => date = c.read_str_or_skip(),
                                                    _ => c.skip_value(),
                                                }
                                            }
                                            rec.completed.push((ev_id, date));
                                        });
                                    }
                                    _ => cur.skip_value(),
                                }
                            }
                            gs.astral_rifts.push(rec);
                        }
                    } else {
                        cur.skip_value();
                    }
                }
            } else {
                cur.skip_value();
            }
        }
        "first_contacts" => {
            if cur.expect_lbrace() {
                while let Some(k) = cur.next_kv() {
                    if k == "contacts" && cur.expect_lbrace() {
                        while let Some(id_s) = cur.next_kv() {
                            let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
                                cur.skip_value();
                                continue;
                            };
                            if !cur.expect_lbrace() {
                                cur.skip_value();
                                continue;
                            }
                            let mut rec = FirstContactRec {
                                id,
                                ..Default::default()
                            };
                            while let Some(fk) = cur.next_kv() {
                                match fk {
                                    "status" => {
                                        if let Some(s) = cur.read_str_or_skip() {
                                            rec.status = s;
                                        }
                                    }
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
                                            while let Some(ck) = c.next_kv() {
                                                match ck {
                                                    "stage" => st = c.read_str_or_skip(),
                                                    "date" => dt = c.read_str_or_skip(),
                                                    _ => c.skip_value(),
                                                }
                                            }
                                            rec.completed.push((st, dt));
                                        });
                                    }
                                    _ => cur.skip_value(),
                                }
                            }
                            gs.first_contacts.push(rec);
                        }
                    } else {
                        cur.skip_value();
                    }
                }
            } else {
                cur.skip_value();
            }
        }
        "situations" => {
            if cur.expect_lbrace() {
                while let Some(k) = cur.next_kv() {
                    if k == "situations" && cur.expect_lbrace() {
                        while let Some(id_s) = cur.next_kv() {
                            let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
                                cur.skip_value();
                                continue;
                            };
                            if !cur.expect_lbrace() {
                                cur.skip_value();
                                continue;
                            }
                            let mut rec = SituationRec {
                                id,
                                ..Default::default()
                            };
                            while let Some(sk) = cur.next_kv() {
                                match sk {
                                    "type" => {
                                        if let Some(s) = cur.read_str_or_skip() {
                                            rec.stype = s;
                                        }
                                    }
                                    "stage" => rec.stage = cur.read_i64_or_skip(),
                                    "country" => rec.country = cur.read_i64_or_skip(),
                                    "progress" => rec.progress = cur.read_f64_or_skip(),
                                    "last_month_progress" => {
                                        rec.last_month_progress = cur.read_f64_or_skip();
                                    }
                                    "stage_durations" => {
                                        cur.for_each_map_or_list(|c| {
                                            let mut s = None;
                                            let mut e = None;
                                            while let Some(dk) = c.next_kv() {
                                                match dk {
                                                    "start" => s = c.read_f64_or_skip(),
                                                    "end" => e = c.read_f64_or_skip(),
                                                    _ => c.skip_value(),
                                                }
                                            }
                                            rec.stage_durations.push((s, e));
                                        });
                                    }
                                    "target" => {
                                        if cur.expect_lbrace() {
                                            while let Some(tk) = cur.next_kv() {
                                                match tk {
                                                    "type" => {
                                                        rec.target_type = cur.read_str_or_skip();
                                                    }
                                                    "id" => rec.target_id = cur.read_i64_or_skip(),
                                                    _ => cur.skip_value(),
                                                }
                                            }
                                        } else {
                                            cur.skip_value();
                                        }
                                    }
                                    _ => cur.skip_value(),
                                }
                            }
                            gs.situations.push(rec);
                        }
                    } else {
                        cur.skip_value();
                    }
                }
            } else {
                cur.skip_value();
            }
        }
        "espionage_operations" => {
            if cur.expect_lbrace() {
                while let Some(k) = cur.next_kv() {
                    if k == "operations" && cur.expect_lbrace() {
                        while let Some(id_s) = cur.next_kv() {
                            let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
                                cur.skip_value();
                                continue;
                            };
                            if !cur.expect_lbrace() {
                                cur.skip_value();
                                continue;
                            }
                            let mut rec = EspionageOpRec {
                                id,
                                ..Default::default()
                            };
                            while let Some(ek) = cur.next_kv() {
                                match ek {
                                    "type" => {
                                        if let Some(s) = cur.read_str_or_skip() {
                                            rec.otype = s;
                                        }
                                    }
                                    "spy_network" => rec.spy_network = cur.read_i64_or_skip(),
                                    "target" => {
                                        if cur.expect_lbrace() {
                                            while let Some(tk) = cur.next_kv() {
                                                if tk == "id" {
                                                    rec.target_id = cur.read_i64_or_skip();
                                                } else {
                                                    cur.skip_value();
                                                }
                                            }
                                        } else {
                                            cur.skip_value();
                                        }
                                    }
                                    "log" => {
                                        cur.for_each_map_or_list(|c| {
                                            let mut dt = None;
                                            let mut info = None;
                                            while let Some(lk) = c.next_kv() {
                                                match lk {
                                                    "date" => dt = c.read_str_or_skip(),
                                                    "info" => info = c.read_f64_or_skip(),
                                                    _ => c.skip_value(),
                                                }
                                            }
                                            rec.log.push((dt, info));
                                        });
                                    }
                                    "completed" => {
                                        rec.has_completed_key = true;
                                        cur.for_each_map_or_list(|c| {
                                            while let Some(ck) = c.next_kv() {
                                                if ck == "date" {
                                                    if let Some(s) = c.read_str_or_skip() {
                                                        rec.completed_dates.push(s);
                                                    }
                                                } else {
                                                    c.skip_value();
                                                }
                                            }
                                        });
                                    }
                                    _ => cur.skip_value(),
                                }
                            }
                            gs.espionage_ops.push(rec);
                        }
                    } else {
                        cur.skip_value();
                    }
                }
            } else {
                cur.skip_value();
            }
        }
        "spy_networks" => {
            if cur.expect_lbrace() {
                while let Some(id_s) = cur.next_kv() {
                    let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
                        cur.skip_value();
                        continue;
                    };
                    if !cur.expect_lbrace() {
                        cur.skip_value();
                        continue;
                    }
                    let mut rec = SpyNetworkRec::default();
                    while let Some(k) = cur.next_kv() {
                        match k {
                            "owner" => rec.owner = cur.read_i64_or_skip(),
                            "leader" => rec.leader = cur.read_i64_or_skip(),
                            _ => cur.skip_value(),
                        }
                    }
                    gs.spy_networks.insert(id, rec);
                }
            } else {
                cur.skip_value();
            }
        }
        "megastructures" => {
            if cur.expect_lbrace() {
                while let Some(id_s) = cur.next_kv() {
                    let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
                        cur.skip_value();
                        continue;
                    };
                    if !cur.expect_lbrace() {
                        cur.skip_value();
                        continue;
                    }
                    let mut rec = MegastructureRec::default();
                    while let Some(k) = cur.next_kv() {
                        match k {
                            "type" => {
                                if let Some(s) = cur.read_str_or_skip() {
                                    rec.mtype = s;
                                }
                            }
                            "coordinate" => {
                                if cur.expect_lbrace() {
                                    while let Some(ck) = cur.next_kv() {
                                        if ck == "origin" {
                                            rec.coord_origin = cur.read_i64_or_skip();
                                        } else {
                                            cur.skip_value();
                                        }
                                    }
                                } else {
                                    cur.skip_value();
                                }
                            }
                            _ => cur.skip_value(),
                        }
                    }
                    gs.megastructures.insert(id, rec);
                }
            } else {
                cur.skip_value();
            }
        }
        "agreements" => {
            if cur.expect_lbrace() {
                while let Some(k) = cur.next_kv() {
                    if k == "agreements" && cur.expect_lbrace() {
                        while let Some(_id_s) = cur.next_kv() {
                            if !cur.expect_lbrace() {
                                cur.skip_value();
                                continue;
                            }
                            let mut rec = AgreementRec::default();
                            while let Some(ak) = cur.next_kv() {
                                match ak {
                                    "owner" => rec.owner = cur.read_i64_or_skip(),
                                    "target" => rec.target = cur.read_i64_or_skip(),
                                    "term_data" => {
                                        if cur.expect_lbrace() {
                                            while let Some(tk) = cur.next_kv() {
                                                if tk == "agreement_preset" {
                                                    rec.preset = cur.read_str_or_skip();
                                                } else {
                                                    cur.skip_value();
                                                }
                                            }
                                        } else {
                                            cur.skip_value();
                                        }
                                    }
                                    _ => cur.skip_value(),
                                }
                            }
                            gs.agreements.push(rec);
                        }
                    } else {
                        cur.skip_value();
                    }
                }
            } else {
                cur.skip_value();
            }
        }
        "war" => {
            if cur.expect_lbrace() {
                while let Some(id_s) = cur.next_kv() {
                    extract_one_war(cur, id_s, gs);
                }
            } else {
                cur.skip_value();
            }
        }
        "truce" => {
            if cur.expect_lbrace() {
                while let Some(id_s) = cur.next_kv() {
                    let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
                        cur.skip_value();
                        continue;
                    };
                    if !cur.expect_lbrace() {
                        cur.skip_value();
                        continue;
                    }
                    let mut rec = TruceRec {
                        truce_type: "other",
                        start_date: None,
                    };
                    while let Some(k) = cur.next_kv() {
                        match k {
                            "truce_type" => {
                                if let Some(s) = cur.read_str_or_skip() {
                                    rec.truce_type = s;
                                }
                            }
                            "start_date" => rec.start_date = cur.read_str_or_skip(),
                            _ => cur.skip_value(),
                        }
                    }
                    gs.truces.insert(id, rec);
                }
            } else {
                cur.skip_value();
            }
        }
        "pop_jobs" => {
            if cur.expect_lbrace() {
                while let Some(_id_s) = cur.next_kv() {
                    if !cur.expect_lbrace() {
                        cur.skip_value();
                        continue;
                    }
                    let mut rec = PopJobRec::default();
                    while let Some(k) = cur.next_kv() {
                        match k {
                            "type" => {
                                if let Some(s) = cur.read_str_or_skip() {
                                    rec.jtype = s;
                                }
                            }
                            "pop_groups" => {
                                cur.for_each_map_or_list(|c| {
                                    let mut pg = -1i64;
                                    let mut amt = 0i64;
                                    while let Some(pk) = c.next_kv() {
                                        match pk {
                                            "pop_group" => {
                                                if let Some(i) = c.read_i64_or_skip() {
                                                    pg = i;
                                                }
                                            }
                                            "amount" => {
                                                if let Some(i) = c.read_i64_or_skip() {
                                                    amt = i;
                                                }
                                            }
                                            _ => c.skip_value(),
                                        }
                                    }
                                    if pg >= 0 {
                                        rec.assignments.push((pg, amt));
                                    }
                                });
                            }
                            _ => cur.skip_value(),
                        }
                    }
                    if !rec.assignments.is_empty() && !rec.jtype.is_empty() {
                        gs.pop_jobs.push(rec);
                    }
                }
            } else {
                cur.skip_value();
            }
        }
        "pop_groups" => {
            if cur.expect_lbrace() {
                while let Some(id_s) = cur.next_kv() {
                    extract_one_pop_group(cur, id_s, gs);
                }
            } else {
                cur.skip_value();
            }
        }
        _ => cur.skip_value(),
    }
}

#[inline(never)]
fn extract_one_system<'a>(cur: &mut Cursor<'a>, id_s: &'a str, gs: &mut SaveData<'a>) {
    let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
        cur.skip_value();
        return;
    };
    if !cur.expect_lbrace() {
        cur.skip_value();
        return;
    }
    let mut rec = SystemRec {
        id,
        star_class: "Unknown",
        ..Default::default()
    };
    while let Some(k) = cur.next_kv() {
        match k {
            "name" => rec.name_raw = cur.read_raw_value(),
            "star_class" => {
                if let Some(s) = cur.read_str_or_skip() {
                    rec.star_class = s;
                }
            }
            "coordinate" => {
                if cur.expect_lbrace() {
                    while let Some(ck) = cur.next_kv() {
                        match ck {
                            "x" => {
                                if let Some(f) = cur.read_f64_or_skip() {
                                    rec.x = f;
                                }
                            }
                            "y" => {
                                if let Some(f) = cur.read_f64_or_skip() {
                                    rec.y = f;
                                }
                            }
                            _ => cur.skip_value(),
                        }
                    }
                } else {
                    cur.skip_value();
                }
            }
            "hyperlane" => {
                cur.for_each_map_or_list(|c| {
                    while let Some(hk) = c.next_kv() {
                        if hk == "to" {
                            if let Some(to) = c.read_i64_or_skip() {
                                rec.hyperlanes.push(to);
                            }
                        } else {
                            c.skip_value();
                        }
                    }
                });
            }
            "starbases" => cur.read_i64_list_into(&mut rec.starbases),
            "planet" => cur.read_i64_list_into(&mut rec.planets),
            "bypasses" => cur.read_i64_list_into(&mut rec.bypasses),
            "previous_owner" => rec.previous_owner = cur.read_i64_or_skip(),
            _ => cur.skip_value(),
        }
    }
    gs.systems.push(rec);
}

#[inline(never)]
fn extract_one_country<'a>(cur: &mut Cursor<'a>, id_s: &'a str, gs: &mut SaveData<'a>) {
    let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
        cur.skip_value();
        return;
    };
    if !cur.expect_lbrace() {
        cur.skip_value();
        return;
    }
    let mut rec = CountryRec {
        id,
        ..Default::default()
    };
    while let Some(k) = cur.next_kv() {
        match k {
            "type" => rec.ctype = cur.read_str_or_skip(),
            "name" => rec.name_raw = cur.read_raw_value(),
            "flag" => {
                if cur.expect_lbrace() {
                    while let Some(fk) = cur.next_kv() {
                        if fk == "colors" {
                            cur.read_str_list_into(&mut rec.flag_colors);
                        } else {
                            cur.skip_value();
                        }
                    }
                } else {
                    cur.skip_value();
                }
            }
            "government" => {
                if cur.expect_lbrace() {
                    while let Some(gk) = cur.next_kv() {
                        match gk {
                            "origin" => rec.origin = cur.read_str_or_skip(),
                            "authority" => rec.authority = cur.read_str_or_skip(),
                            "type" => rec.gov_type = cur.read_str_or_skip(),
                            "civics" => cur.read_str_list_into(&mut rec.civics),
                            "council_agenda" => rec.council_agenda = cur.read_str_or_skip(),
                            "council_agenda_cooldowns" => {
                                // Match Python's `for a in gov_dict.get("council_agenda_cooldowns", [])`:
                                // repeated key -> list of dicts (included); single occurrence -> single dict
                                // (Python iterates over its string keys, so a single cooldown is ignored).
                                let mut ca = "";
                                let mut sd = "";
                                cur.for_each_map_or_list(|c| {
                                    ca = "";
                                    sd = "";
                                    while let Some(ck) = c.next_kv() {
                                        match ck {
                                            "council_agenda" => {
                                                if let Some(s) = c.read_str_or_skip() {
                                                    ca = s;
                                                }
                                            }
                                            "start_date" => {
                                                if let Some(s) = c.read_str_or_skip() {
                                                    sd = s;
                                                }
                                            }
                                            _ => c.skip_value(),
                                        }
                                    }
                                    if !ca.is_empty() {
                                        rec.council_agenda_cooldowns.push((ca, sd));
                                    }
                                });
                            }
                            _ => cur.skip_value(),
                        }
                    }
                } else {
                    cur.skip_value();
                }
            }
            "preftl_age" => rec.pre_ftl_age = cur.read_str_or_skip(),
            "personality" => rec.personality = cur.read_str_or_skip(),
            "ethos" => {
                if cur.expect_lbrace() {
                    while let Some(ek) = cur.next_kv() {
                        if ek == "ethic" {
                            cur.read_str_list_into(&mut rec.ethos);
                        } else {
                            cur.skip_value();
                        }
                    }
                } else {
                    cur.skip_value();
                }
            }
            "ruler" => rec.ruler = cur.read_i64_or_skip(),
            "capital" => rec.capital = cur.read_i64_or_skip(),
            "overlord" => rec.overlord = cur.read_i64_or_skip(),
            "subject_date" => rec.subject_date = cur.read_str_or_skip(),
            "last_changed_country_type" => rec.last_changed_country_type = cur.read_str_or_skip(),
            "owned_planets" => cur.read_i64_list_into(&mut rec.owned_planets),
            "owned_leaders" => cur.read_i64_list_into(&mut rec.owned_leaders),
            "fleets_manager" => {
                if cur.expect_lbrace() {
                    while let Some(fk) = cur.next_kv() {
                        if fk == "owned_fleets" {
                            cur.for_each_map_or_list(|c| {
                                while let Some(ofk) = c.next_kv() {
                                    if ofk == "fleet" {
                                        if let Some(fid) = c.read_i64_or_skip() {
                                            rec.owned_fleets.push(fid);
                                        }
                                    } else {
                                        c.skip_value();
                                    }
                                }
                            });
                        } else {
                            cur.skip_value();
                        }
                    }
                } else {
                    cur.skip_value();
                }
            }
            "sectors" => {
                if cur.expect_lbrace() {
                    while let Some(sk) = cur.next_kv() {
                        if sk == "owned" {
                            cur.read_i64_list_into(&mut rec.owned_sectors);
                        } else {
                            cur.skip_value();
                        }
                    }
                } else {
                    cur.skip_value();
                }
            }
            "traditions" => cur.read_str_list_into(&mut rec.traditions),
            "ascension_perks" => cur.read_str_list_into(&mut rec.ascension_perks),
            "edicts" => {
                cur.for_each_map_or_list(|c| {
                    let mut ed = EdictRec::default();
                    while let Some(ek) = c.next_kv() {
                        match ek {
                            "edict" => {
                                if let Some(s) = c.read_str_or_skip() {
                                    ed.edict = s;
                                }
                            }
                            "date" => ed.date = c.read_str_or_skip(),
                            "perpetual" => ed.perpetual = c.read_str_or_skip() == Some("yes"),
                            _ => c.skip_value(),
                        }
                    }
                    if !ed.edict.is_empty() {
                        rec.edicts.push(ed);
                    }
                });
            }
            "active_policies" => {
                cur.for_each_map_or_list(|c| {
                    let mut pol = PolicyRec::default();
                    while let Some(pk) = c.next_kv() {
                        match pk {
                            "policy" => {
                                if let Some(s) = c.read_str_or_skip() {
                                    pol.policy = s;
                                }
                            }
                            "selected" => {
                                if let Some(s) = c.read_str_or_skip() {
                                    pol.selected = s;
                                }
                            }
                            "date" => pol.date = c.read_str_or_skip(),
                            _ => c.skip_value(),
                        }
                    }
                    if !pol.policy.is_empty() {
                        rec.active_policies.push(pol);
                    }
                });
            }
            "tech_status" => {
                if cur.expect_lbrace() {
                    let mut techs: Vec<&'a str> = Vec::new();
                    let mut levels: Vec<i64> = Vec::new();
                    while let Some(tk) = cur.next_kv() {
                        match tk {
                            "technology" => {
                                if let Some(s) = cur.read_str_or_skip() {
                                    techs.push(s);
                                }
                            }
                            "level" => {
                                if let Some(i) = cur.read_i64_or_skip() {
                                    levels.push(i);
                                }
                            }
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
                                    while let Some(qk) = c.next_kv() {
                                        match qk {
                                            "technology" => {
                                                if let Some(s) = c.read_str_or_skip() {
                                                    q.technology = s;
                                                }
                                            }
                                            "level" => {
                                                if let Some(i) = c.read_i64_or_skip() {
                                                    q.level = i;
                                                }
                                            }
                                            "date" => q.date = c.read_str_or_skip(),
                                            _ => c.skip_value(),
                                        }
                                    }
                                    if !q.technology.is_empty() {
                                        rec.tech_queues.push(q);
                                    }
                                });
                            }
                            _ => cur.skip_value(),
                        }
                    }
                    for (i, t) in techs.into_iter().enumerate() {
                        let lv = levels.get(i).copied().unwrap_or(1);
                        rec.tech_completed.push((t, lv));
                    }
                } else {
                    cur.skip_value();
                }
            }
            "victory_rank" => {
                if let Some(i) = cur.read_i64_or_skip() {
                    rec.victory_rank = i;
                }
            }
            "victory_score" => {
                if let Some(f) = cur.read_f64_or_skip() {
                    rec.victory_score = f;
                }
            }
            "economy_power" => {
                if let Some(f) = cur.read_f64_or_skip() {
                    rec.economy_power = f;
                }
            }
            "tech_power" => {
                if let Some(f) = cur.read_f64_or_skip() {
                    rec.tech_power = f;
                }
            }
            "military_power" => {
                if let Some(f) = cur.read_f64_or_skip() {
                    rec.military_power = f;
                }
            }
            "fleet_size" => {
                if let Some(f) = cur.read_f64_or_skip() {
                    rec.fleet_size = f;
                }
            }
            "empire_size" => {
                if let Some(f) = cur.read_f64_or_skip() {
                    rec.empire_size = f;
                }
            }
            "empire_cohesion" => {
                if let Some(f) = cur.read_f64_or_skip() {
                    rec.empire_cohesion = f;
                }
            }
            "ai" => {
                if cur.expect_lbrace() {
                    while let Some(ak) = cur.next_kv() {
                        if ak == "attitude" {
                            cur.for_each_map_or_list(|c| {
                                let mut cid = -1i64;
                                let mut att = "";
                                while let Some(tk) = c.next_kv() {
                                    match tk {
                                        "country" => {
                                            if let Some(i) = c.read_i64_or_skip() {
                                                cid = i;
                                            }
                                        }
                                        "attitude" => {
                                            if let Some(s) = c.read_str_or_skip() {
                                                att = s;
                                            }
                                        }
                                        _ => c.skip_value(),
                                    }
                                }
                                if cid >= 0 && !att.is_empty() {
                                    rec.ai_attitudes.push((cid, att));
                                }
                            });
                        } else {
                            cur.skip_value();
                        }
                    }
                } else {
                    cur.skip_value();
                }
            }
            "budget" => {
                if cur.expect_lbrace() {
                    while let Some(bk) = cur.next_kv() {
                        if bk == "current_month" && cur.expect_lbrace() {
                            while let Some(mk) = cur.next_kv() {
                                if mk == "balance" && cur.expect_lbrace() {
                                    while let Some(cat) = cur.next_kv() {
                                        if !cur.expect_lbrace() {
                                            cur.skip_value();
                                            continue;
                                        }
                                        let mut items = Vec::new();
                                        while let Some(res) = cur.next_kv() {
                                            if let Some(f) = cur.read_f64_or_skip() {
                                                items.push((res, f));
                                            }
                                        }
                                        if !items.is_empty() {
                                            rec.budget_balance.push((cat, items));
                                        }
                                    }
                                } else {
                                    cur.skip_value();
                                }
                            }
                        } else {
                            cur.skip_value();
                        }
                    }
                } else {
                    cur.skip_value();
                }
            }
            "relations_manager" => {
                if cur.expect_lbrace() {
                    while let Some(rk) = cur.next_kv() {
                        if rk == "relation" {
                            cur.for_each_map_or_list(|c| {
                                let mut rel = RelationRec {
                                    target_country: -1,
                                    flags: 0,
                                    truce_id: None,
                                };
                                while let Some(fk) = c.next_kv() {
                                    match fk {
                                        "country" => {
                                            if let Some(i) = c.read_i64_or_skip() {
                                                rel.target_country = i;
                                            }
                                        }
                                        "is_rival" => {
                                            if c.read_str_or_skip() == Some("yes") {
                                                rel.flags |= DIPLO_RIVALRY;
                                            }
                                        }
                                        "defensive_pact" => {
                                            if c.read_str_or_skip() == Some("yes") {
                                                rel.flags |= DIPLO_DEFENSIVE_PACT;
                                            }
                                        }
                                        "alliance" => {
                                            if c.read_str_or_skip() == Some("yes") {
                                                rel.flags |= DIPLO_FEDERATION;
                                            }
                                        }
                                        "non_aggression_pledge" => {
                                            if c.read_str_or_skip() == Some("yes") {
                                                rel.flags |= DIPLO_NON_AGGRESSION;
                                            }
                                        }
                                        "closed_borders" => {
                                            if c.read_str_or_skip() == Some("yes") {
                                                rel.flags |= DIPLO_CLOSED_BORDERS;
                                            }
                                        }
                                        "communications" => {
                                            if c.read_str_or_skip() == Some("yes") {
                                                rel.flags |= DIPLO_COMMUNICATIONS;
                                            }
                                        }
                                        "migration_access" => {
                                            if c.read_str_or_skip() == Some("yes") {
                                                rel.flags |= DIPLO_MIGRATION;
                                            }
                                        }
                                        "commercial_pact" => {
                                            if c.read_str_or_skip() == Some("yes") {
                                                rel.flags |= DIPLO_COMMERCIAL;
                                            }
                                        }
                                        "borders" => {
                                            if c.read_str_or_skip() == Some("yes") {
                                                rel.flags |= DIPLO_NEIGHBOR;
                                            }
                                        }
                                        "research_agreement" => {
                                            if c.read_str_or_skip() == Some("yes") {
                                                rel.flags |= DIPLO_RESEARCH;
                                            }
                                        }
                                        "embassy" => {
                                            if c.read_str_or_skip() == Some("yes") {
                                                rel.flags |= DIPLO_EMBASSY;
                                            }
                                        }
                                        "truce" => rel.truce_id = c.read_i64_or_skip(),
                                        _ => c.skip_value(),
                                    }
                                }
                                if rel.target_country >= 0
                                    && (rel.flags != 0 || rel.truce_id.is_some())
                                {
                                    rec.relations.push(rel);
                                }
                            });
                        } else {
                            cur.skip_value();
                        }
                    }
                } else {
                    cur.skip_value();
                }
            }
            "flags" => {
                if cur.expect_lbrace() {
                    while let Some(fk) = cur.next_kv() {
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
                    }
                } else {
                    cur.skip_value();
                }
            }
            "crisis_progression" => {
                if cur.expect_lbrace() {
                    let mut lvls = Vec::new();
                    while let Some(ck) = cur.next_kv() {
                        if ck == "level" {
                            cur.read_str_list_into(&mut lvls);
                        } else {
                            cur.skip_value();
                        }
                    }
                    rec.crisis_levels = Some(lvls);
                } else {
                    cur.skip_value();
                }
            }
            "relics" => cur.read_str_list_into(&mut rec.relics),
            "events" => {
                if cur.expect_lbrace() {
                    while let Some(ek) = cur.next_kv() {
                        if ek == "special_project" {
                            cur.for_each_map_or_list(|c| {
                                while let Some(pk) = c.next_kv() {
                                    if pk == "special_project" {
                                        if let Some(s) = c.read_str_or_skip() {
                                            if !s.is_empty() {
                                                rec.special_projects.push(s);
                                            }
                                        }
                                    } else {
                                        c.skip_value();
                                    }
                                }
                            });
                        } else {
                            cur.skip_value();
                        }
                    }
                } else {
                    cur.skip_value();
                }
            }
            "last_completed_special_project" => {
                rec.last_completed_special_project = cur.read_str_or_skip();
            }
            "timeline_events" => {
                cur.for_each_map_or_list(|c| {
                    let mut te = TimelineEventRec::default();
                    while let Some(tk) = c.next_kv() {
                        match tk {
                            "definition" => {
                                if let Some(s) = c.read_str_or_skip() {
                                    te.definition = s;
                                }
                            }
                            "date" => {
                                if let Some(s) = c.read_str_or_skip() {
                                    te.date = s;
                                }
                            }
                            "data" => {
                                if c.expect_lbrace() {
                                    loop {
                                        c.ws();
                                        if c.peek() == b'}' {
                                            c.pos += 1;
                                            break;
                                        }
                                        if c.pos >= c.len {
                                            break;
                                        }
                                        if let Some(v) = c.read_i64_or_skip() {
                                            te.data.push(v);
                                        } else {
                                            te.data.push(-1);
                                        }
                                    }
                                } else if let Some(v) = c.read_i64_or_skip() {
                                    te.data.push(v);
                                }
                            }
                            _ => c.skip_value(),
                        }
                    }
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
        }
    }
    gs.countries.push(rec);
}

#[inline(never)]
fn extract_one_ship<'a>(cur: &mut Cursor<'a>, id_s: &'a str, gs: &mut SaveData<'a>) {
    let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
        cur.skip_value();
        return;
    };
    if !cur.expect_lbrace() {
        cur.skip_value();
        return;
    }
    let mut rec = ShipRec::default();
    while let Some(k) = cur.next_kv() {
        match k {
            "fleet" => rec.fleet = cur.read_i64_or_skip(),
            "leader" => rec.leader = cur.read_i64_or_skip(),
            "colonize_date" => rec.colonize_date = cur.read_str_or_skip(),
            "coordinate" => {
                if cur.expect_lbrace() {
                    while let Some(ck) = cur.next_kv() {
                        if ck == "origin" {
                            rec.coord_origin = cur.read_ref_id();
                        } else {
                            cur.skip_value();
                        }
                    }
                } else {
                    cur.skip_value();
                }
            }
            "ship_design_implementation" => {
                if cur.expect_lbrace() {
                    while let Some(dk) = cur.next_kv() {
                        match dk {
                            "design" => rec.design_id = cur.read_ref_id(),
                            "growth_stage" => {
                                if let Some(i) = cur.read_i64_or_skip() {
                                    rec.growth_stage = i as i32;
                                }
                            }
                            _ => cur.skip_value(),
                        }
                    }
                } else {
                    cur.skip_value();
                }
            }
            _ => cur.skip_value(),
        }
    }
    gs.ships.insert(id, rec);
}

#[inline(never)]
fn extract_one_fleet<'a>(cur: &mut Cursor<'a>, id_s: &'a str, gs: &mut SaveData<'a>) {
    let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
        cur.skip_value();
        return;
    };
    if !cur.expect_lbrace() {
        cur.skip_value();
        return;
    }
    let mut rec = FleetRec {
        id,
        ..Default::default()
    };
    while let Some(k) = cur.next_kv() {
        match k {
            "name" => rec.name_raw = cur.read_raw_value(),
            "ships" => cur.read_i64_list_into(&mut rec.ships),
            "military_power" => {
                if let Some(f) = cur.read_f64_or_skip() {
                    rec.military_power = f;
                }
            }
            "movement_manager" => {
                if cur.expect_lbrace() {
                    while let Some(mk) = cur.next_kv() {
                        if mk == "coordinate" && cur.expect_lbrace() {
                            while let Some(ck) = cur.next_kv() {
                                if ck == "origin" {
                                    rec.coord_origin = cur.read_i64_or_skip();
                                } else {
                                    cur.skip_value();
                                }
                            }
                        } else {
                            cur.skip_value();
                        }
                    }
                } else {
                    cur.skip_value();
                }
            }
            "current_order" => {
                cur.for_each_map_or_list(|c| {
                    while let Some(ok) = c.next_kv() {
                        if ok == "research_anomaly_order" && c.expect_lbrace() {
                            while let Some(rk) = c.next_kv() {
                                if rk == "planet" {
                                    if let Some(pid) = c.read_i64_or_skip() {
                                        rec.anomaly_order_planets.push(pid);
                                    }
                                } else {
                                    c.skip_value();
                                }
                            }
                        } else {
                            c.skip_value();
                        }
                    }
                });
            }
            _ => cur.skip_value(),
        }
    }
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
    while let Some(k) = cur.next_kv() {
        match k {
            "name" => rec.name_raw = cur.read_raw_value(),
            "planet_class" => rec.planet_class = cur.read_str_or_skip(),
            "colony" => rec.colony_id = cur.read_ref_id(),
            "colonize_date" => rec.colonize_date = cur.read_str_or_skip(),
            "is_under_colonization" => {
                rec.is_under_colonization = cur.read_str_or_skip() == Some("yes");
            }
            "governor" => rec.governor = cur.read_i64_or_skip(),
            "districts" => cur.read_i64_list_into(&mut rec.districts),
            "buildings_cache" => {
                let mut v = Vec::new();
                cur.read_i64_list_into(&mut v);
                rec.buildings_cache = Some(v);
            }
            "deposits" => cur.read_i64_list_into(&mut rec.deposits),
            "timed_modifier" => {
                cur.for_each_map_or_list(|c| {
                    let mut mname = "no modifier";
                    let mut days = None;
                    while let Some(mk) = c.next_kv() {
                        match mk {
                            "modifier" => {
                                if let Some(s) = c.read_str_or_skip() {
                                    mname = s;
                                }
                            }
                            "days" => {
                                if let Some(d) = c.read_i64_or_skip() {
                                    days = if d == -1 { None } else { Some(d) };
                                }
                            }
                            _ => c.skip_value(),
                        }
                    }
                    rec.timed_modifiers.push((mname, days));
                });
            }
            "planet_modifier" => cur.read_str_list_into(&mut rec.planet_modifiers),
            "terraform_process" => {
                if cur.expect_lbrace() {
                    while let Some(tk) = cur.next_kv() {
                        if tk == "planet_class" {
                            rec.terraform_target_class = cur.read_str_or_skip();
                        } else {
                            cur.skip_value();
                        }
                    }
                } else {
                    cur.skip_value();
                }
            }
            "anomaly" => rec.anomaly = cur.read_str_or_skip(),
            "surveyed_by" => rec.surveyed_by = cur.read_i64_or_skip(),
            "free_amenities" => {
                if let Some(f) = cur.read_f64_or_skip() {
                    rec.free_amenities = f;
                }
            }
            "free_housing" => {
                if let Some(f) = cur.read_f64_or_skip() {
                    rec.free_housing = f;
                }
            }
            "stability" => {
                if let Some(f) = cur.read_f64_or_skip() {
                    rec.stability = f;
                }
            }
            _ => cur.skip_value(),
        }
    }
    gs.planets.insert(id, rec);
}

#[inline(never)]
fn extract_one_leader<'a>(cur: &mut Cursor<'a>, id_s: &'a str, gs: &mut SaveData<'a>) {
    let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
        cur.skip_value();
        return;
    };
    if !cur.expect_lbrace() {
        cur.skip_value();
        return;
    }
    let mut rec = LeaderRec {
        level: -1,
        species: -1,
        planet: -1,
        ..Default::default()
    };
    let mut has_planet = false;
    while let Some(k) = cur.next_kv() {
        match k {
            "name" => {
                if cur.expect_lbrace() {
                    while let Some(nk) = cur.next_kv() {
                        if nk == "full_names" {
                            rec.full_names_raw = cur.read_raw_value();
                        } else {
                            cur.skip_value();
                        }
                    }
                } else {
                    cur.skip_value();
                }
            }
            "class" => rec.class = cur.read_str_or_skip(),
            "gender" => rec.gender = cur.read_str_or_skip(),
            "level" => {
                if let Some(i) = cur.read_i64_or_skip() {
                    rec.level = i;
                }
            }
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
            "age" => {
                if let Some(f) = cur.read_f64_or_skip() {
                    rec.age = f;
                }
            }
            "date" => rec.date = cur.read_str_or_skip(),
            "start" => rec.start = cur.read_str_or_skip(),
            "date_added" => rec.date_added = cur.read_str_or_skip(),
            "location" => {
                if cur.expect_lbrace() {
                    while let Some(lk) = cur.next_kv() {
                        match lk {
                            "assignment" => rec.location_assignment = cur.read_str_or_skip(),
                            "id" => rec.location_id = cur.read_i64_or_skip(),
                            _ => cur.skip_value(),
                        }
                    }
                } else {
                    cur.skip_value();
                }
            }
            _ => cur.skip_value(),
        }
    }
    gs.leaders.insert(id, rec);
}

#[inline(never)]
fn extract_one_war<'a>(cur: &mut Cursor<'a>, id_s: &'a str, gs: &mut SaveData<'a>) {
    let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
        cur.skip_value();
        return;
    };
    if !cur.expect_lbrace() {
        cur.skip_value();
        return;
    }
    let mut rec = WarRec {
        id,
        ..Default::default()
    };
    while let Some(k) = cur.next_kv() {
        match k {
            "name" => {
                let raw = cur.read_raw_value();
                if raw.starts_with('{') {
                    rec.name_raw = Some(raw);
                }
            }
            "start_date" => rec.start_date = cur.read_str_or_skip(),
            "attacker_war_exhaustion" => {
                if let Some(f) = cur.read_f64_or_skip() {
                    rec.attacker_we = f;
                }
            }
            "defender_war_exhaustion" => {
                if let Some(f) = cur.read_f64_or_skip() {
                    rec.defender_we = f;
                }
            }
            "attacker_war_goal" => {
                if cur.expect_lbrace() {
                    while let Some(wk) = cur.next_kv() {
                        if wk == "type" {
                            rec.attacker_war_goal = cur.read_str_or_skip();
                        } else {
                            cur.skip_value();
                        }
                    }
                } else {
                    cur.skip_value();
                }
            }
            "defender_war_goal" => {
                if cur.expect_lbrace() {
                    while let Some(wk) = cur.next_kv() {
                        if wk == "type" {
                            rec.defender_war_goal = cur.read_str_or_skip();
                        } else {
                            cur.skip_value();
                        }
                    }
                } else {
                    cur.skip_value();
                }
            }
            "attackers" => {
                cur.for_each_map_or_list(|c| {
                    let mut p = WarPartyRec::default();
                    while let Some(pk) = c.next_kv() {
                        match pk {
                            "country" => p.country = c.read_i64_or_skip(),
                            "caller" => p.caller = c.read_i64_or_skip(),
                            "call_type" => p.call_type = c.read_str_or_skip(),
                            _ => c.skip_value(),
                        }
                    }
                    rec.attackers.push(p);
                });
            }
            "defenders" => {
                cur.for_each_map_or_list(|c| {
                    let mut p = WarPartyRec::default();
                    while let Some(pk) = c.next_kv() {
                        match pk {
                            "country" => p.country = c.read_i64_or_skip(),
                            "caller" => p.caller = c.read_i64_or_skip(),
                            "call_type" => p.call_type = c.read_str_or_skip(),
                            _ => c.skip_value(),
                        }
                    }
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
                    while let Some(bk) = c.next_kv() {
                        match bk {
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
                            "type" => {
                                if let Some(s) = c.read_str_or_skip() {
                                    b.btype = s;
                                }
                            }
                            "date" => b.date = c.read_str_or_skip(),
                            "attacker_war_exhaustion" => {
                                if let Some(f) = c.read_f64_or_skip() {
                                    b.attacker_we = f;
                                }
                            }
                            "defender_war_exhaustion" => {
                                if let Some(f) = c.read_f64_or_skip() {
                                    b.defender_we = f;
                                }
                            }
                            _ => c.skip_value(),
                        }
                    }
                    rec.battles.push(b);
                });
            }
            _ => cur.skip_value(),
        }
    }
    gs.wars.push(rec);
}

#[inline(never)]
fn extract_one_pop_group<'a>(cur: &mut Cursor<'a>, id_s: &'a str, gs: &mut SaveData<'a>) {
    let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
        cur.skip_value();
        return;
    };
    if !cur.expect_lbrace() {
        cur.skip_value();
        return;
    }
    let mut rec = PopGroupRec {
        id,
        planet: -1,
        species: -1,
        category: "unknown stratum",
        ..Default::default()
    };
    while let Some(k) = cur.next_kv() {
        match k {
            "planet" => {
                if let Some(i) = cur.read_ref_id() {
                    rec.planet = i;
                }
            }
            "size" => {
                if let Some(i) = cur.read_i64_or_skip() {
                    rec.size = i;
                }
            }
            "crime" => {
                if let Some(f) = cur.read_f64_or_skip() {
                    rec.crime = f;
                }
            }
            "happiness" => {
                if let Some(f) = cur.read_f64_or_skip() {
                    rec.happiness = f;
                }
            }
            "power" => {
                if let Some(f) = cur.read_f64_or_skip() {
                    rec.power = f;
                }
            }
            "key" => {
                if cur.expect_lbrace() {
                    while let Some(kk) = cur.next_kv() {
                        match kk {
                            "species" => {
                                if let Some(i) = cur.read_ref_id() {
                                    rec.species = i;
                                }
                            }
                            "category" => {
                                if let Some(s) = cur.read_str_or_skip() {
                                    rec.category = s;
                                }
                            }
                            "ethos" => {
                                if cur.expect_lbrace() {
                                    while let Some(ek) = cur.next_kv() {
                                        if ek == "ethic" {
                                            rec.key_ethic = cur.read_str_or_skip();
                                        } else {
                                            cur.skip_value();
                                        }
                                    }
                                } else {
                                    cur.skip_value();
                                }
                            }
                            "pop_faction" => {
                                rec.has_key_pop_faction = true;
                                rec.key_pop_faction = cur.read_ref_id();
                            }
                            _ => cur.skip_value(),
                        }
                    }
                } else {
                    cur.skip_value();
                }
            }
            "ethos" => {
                if cur.expect_lbrace() {
                    rec.has_ethos_map = true;
                    while let Some(ek) = cur.next_kv() {
                        match ek {
                            "ethics" => cur.read_str_list_into(&mut rec.ethos_names),
                            "pops" => cur.read_i64_list_into(&mut rec.ethos_pops),
                            _ => cur.skip_value(),
                        }
                    }
                } else {
                    cur.skip_value();
                }
            }
            "factions" => {
                if cur.expect_lbrace() {
                    while let Some(fk) = cur.next_kv() {
                        match fk {
                            "objects" => cur.read_i64_list_into(&mut rec.faction_ids),
                            "pops" => cur.read_i64_list_into(&mut rec.faction_pops),
                            _ => cur.skip_value(),
                        }
                    }
                } else {
                    cur.skip_value();
                }
            }
            _ => cur.skip_value(),
        }
    }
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
