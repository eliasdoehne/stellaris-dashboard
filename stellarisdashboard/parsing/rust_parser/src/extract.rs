//! Full-scope native typed extraction covering ALL 45 concrete timeline processors
//! (all 39 top-level gamestate sections read by `timeline.py`, `save_format.py`, and
//! `galaxy_events.py`).
//!
//! Zero-copy design (`ExtractedGamestate<'a>` borrows `&'a str` directly from the inflated
//! `PaddedBytes` buffer — ZERO per-field `String` heap allocations!).
//!
//! Provides FOUR extraction paths producing the EXACT same `ExtractedGamestate<'a>`:
//! 1. `extract_from_doc<D: Doc<'a>>(doc)`: extracts from any `Doc` (`NomDoc`, `TapeView`, `ParallelTapeDoc`).
//! 2. `extract_direct(raw)`: zero-tape single-pass streaming extractor directly over raw bytes,
//!    using AVX2 `skip_balanced_braces` to fly past unread subtrees at 10+ GB/s with zero tape RAM!
//! 3. `extract_direct_parallel(raw, threads)`: multi-threaded direct extraction over already-inflated bytes.
//! 4. `unzip_and_extract_pipeline_direct(zip_bytes, entry_name, workers, verify_crc)`:
//!    overlapped streaming `zlib-rs` inflate + concurrent CRC32 + parallel zero-tape direct
//!    extraction directly into `OwnedExtracted` (zero tape memory, finishes ~1 ms after inflate!).

use std::sync::{mpsc, Condvar, Mutex};

use rustc_hash::FxHashMap;
use zlib_rs::{Inflate, InflateFlush, Status};

use crate::doc::Doc;
use crate::scalar::{parse_f64_ascii, parse_i64_ascii};
use crate::simd_scan::{
    is_ascii_ws, scan_quoted_end, scan_unquoted_end, skip_balanced_braces, skip_ws,
    ASCII_UNQUOTED_OK,
};
use crate::zip_io::{find_zip_entry, inflate_entry_zlib_rs, PaddedBytes, SIMD_PADDING};

// ===========================================================================
// Zero-Copy Typed Output Model (100% Database-Scope Parity across all 46 processors)
// ===========================================================================

#[derive(Debug, Default)]
pub struct ExtractedGamestate<'a> {
    pub date: &'a str,
    pub galaxy_name: &'a str,
    pub galaxy_shape: &'a str,
    pub players: Vec<(&'a str, i64)>,
    pub global_flags: Vec<&'a str>,

    // Systems & Bypasses
    pub systems: Vec<SystemRec<'a>>,
    pub bypasses: Vec<BypassRec<'a>>,

    // Countries & Diplomacy
    pub countries: Vec<CountryRec<'a>>,

    // Species & Leaders
    pub species: Vec<SpeciesRec<'a>>,
    pub leaders: Vec<LeaderRec<'a>>,

    // Planets, Colonies, Districts, Zones, Buildings, Deposits, Sectors
    pub planets: Vec<PlanetRec<'a>>,
    pub colonies: Vec<ColonyRec<'a>>,
    pub districts: FxHashMap<i64, (&'a str, i32)>,
    pub zones: FxHashMap<i64, Vec<i64>>,
    pub buildings: FxHashMap<i64, &'a str>,
    pub deposits: FxHashMap<i64, &'a str>,
    pub sectors: Vec<SectorRec<'a>>,

    // Ships, Fleets, Starbases, Designs
    pub ship_designs: FxHashMap<i64, Vec<&'a str>>,
    pub starbases: FxHashMap<i64, StarbaseRec<'a>>,
    pub ships: Vec<ShipRec<'a>>,
    pub fleets: Vec<FleetRec<'a>>,

    // Pops & Factions
    pub pop_groups: Vec<PopGroupRec<'a>>,
    pub pop_jobs: FxHashMap<i64, (&'a str, &'a str)>,
    pub pop_factions: Vec<PopFactionRec<'a>>,

    // Galactic Politics, Markets, Wars, Truces, Storylines, Espionage, Megastructures
    pub federations: Vec<FederationRec<'a>>,
    pub galactic_community_members: Vec<i64>,
    pub galactic_community_council: Vec<i64>,
    pub resolutions: Vec<(i64, &'a str)>,
    pub market_fluctuations: Vec<(&'a str, f64)>,
    pub agreements: Vec<AgreementRec<'a>>,
    pub trade_deals: Vec<TradeDealRec>,
    pub truces: Vec<TruceRec<'a>>,
    pub council_positions: Vec<CouncilPosRec<'a>>,
    pub wars: Vec<WarRec<'a>>,
    pub arch_sites: Vec<StoryRec<'a>>,
    pub astral_rifts: Vec<StoryRec<'a>>,
    pub first_contacts: Vec<StoryRec<'a>>,
    pub situations: Vec<SituationRec<'a>>,
    pub spy_networks: Vec<SpyNetworkRec>,
    pub espionage_ops: Vec<StoryRec<'a>>,
    pub megastructures: Vec<MegastructureRec<'a>>,
}

impl<'a> ExtractedGamestate<'a> {
    pub fn merge_from(&mut self, other: ExtractedGamestate<'a>) {
        if !other.date.is_empty() {
            self.date = other.date;
        }
        if !other.galaxy_name.is_empty() {
            self.galaxy_name = other.galaxy_name;
        }
        if !other.galaxy_shape.is_empty() {
            self.galaxy_shape = other.galaxy_shape;
        }
        self.players.extend(other.players);
        self.global_flags.extend(other.global_flags);
        self.systems.extend(other.systems);
        self.bypasses.extend(other.bypasses);
        self.countries.extend(other.countries);
        self.species.extend(other.species);
        self.leaders.extend(other.leaders);
        self.planets.extend(other.planets);
        self.colonies.extend(other.colonies);
        self.districts.extend(other.districts);
        self.zones.extend(other.zones);
        self.buildings.extend(other.buildings);
        self.deposits.extend(other.deposits);
        self.sectors.extend(other.sectors);
        self.ship_designs.extend(other.ship_designs);
        self.starbases.extend(other.starbases);
        self.ships.extend(other.ships);
        self.fleets.extend(other.fleets);
        self.pop_groups.extend(other.pop_groups);
        self.pop_jobs.extend(other.pop_jobs);
        self.pop_factions.extend(other.pop_factions);
        self.federations.extend(other.federations);
        self.galactic_community_members
            .extend(other.galactic_community_members);
        self.galactic_community_council
            .extend(other.galactic_community_council);
        self.resolutions.extend(other.resolutions);
        self.market_fluctuations.extend(other.market_fluctuations);
        self.agreements.extend(other.agreements);
        self.trade_deals.extend(other.trade_deals);
        self.truces.extend(other.truces);
        self.council_positions.extend(other.council_positions);
        self.wars.extend(other.wars);
        self.arch_sites.extend(other.arch_sites);
        self.astral_rifts.extend(other.astral_rifts);
        self.first_contacts.extend(other.first_contacts);
        self.situations.extend(other.situations);
        self.spy_networks.extend(other.spy_networks);
        self.espionage_ops.extend(other.espionage_ops);
        self.megastructures.extend(other.megastructures);
    }
}

#[derive(Debug, Default)]
pub struct SystemRec<'a> {
    pub id: i64,
    pub name: &'a str,
    pub x: f64,
    pub y: f64,
    pub star_class: &'a str,
    pub hyperlanes: Vec<i64>,
    pub starbases: Vec<i64>,
    pub planets: Vec<i64>,
    pub bypasses: Vec<i64>,
}

#[derive(Debug, Default)]
pub struct BypassRec<'a> {
    pub id: i64,
    pub btype: &'a str,
    pub active: bool,
    pub linked_to: Vec<i64>,
}

#[derive(Debug, Default)]
pub struct CountryRec<'a> {
    pub id: i64,
    pub name: &'a str,
    pub ctype: &'a str,
    pub graphical_culture: &'a str,
    pub personality: &'a str,
    pub capital: Option<i64>,
    pub federation: Option<i64>,
    pub military_power: f64,
    pub economy_power: f64,
    pub tech_power: f64,
    pub victory_score: f64,
    pub victory_rank: i64,
    pub fleet_size: f64,
    pub empire_size: i64,
    pub num_sapient_pops: i64,
    pub num_owned_planets: i64,
    pub authority: &'a str,
    pub civics: Vec<&'a str>,
    pub origin: &'a str,
    pub ethos: Vec<&'a str>,
    pub owned_planets: Vec<i64>,
    pub owned_fleets: Vec<i64>,
    pub researched_techs: u32,
    pub ascension_perks: Vec<&'a str>,
    pub traditions: Vec<&'a str>,
    pub relics: Vec<&'a str>,
    pub active_policies: Vec<(&'a str, &'a str)>,
    pub budget_balance: Vec<(&'a str, Vec<(&'a str, f64)>)>,
    pub budget_income: Vec<(&'a str, Vec<(&'a str, f64)>)>,
    pub budget_expenses: Vec<(&'a str, Vec<(&'a str, f64)>)>,
    pub relations: Vec<RelationRec<'a>>,
    pub crisis_level: i64,
    pub flags_count: u32,
}

#[derive(Debug, Default)]
pub struct RelationRec<'a> {
    pub target_country: i64,
    pub opinion: f64,
    pub trust: f64,
    pub borders_closed: bool,
    pub has_communications: bool,
    pub alliance: bool,
    pub defensive_pact: bool,
    pub non_aggression_pact: bool,
    pub commercial_pact: bool,
    pub research_agreement: bool,
    pub migration_access: bool,
    pub truce_end: &'a str,
}

#[derive(Debug, Default)]
pub struct SpeciesRec<'a> {
    pub id: i64,
    pub name: &'a str,
    pub class: &'a str,
    pub home_planet: Option<i64>,
    pub traits: Vec<&'a str>,
}

#[derive(Debug, Default)]
pub struct LeaderRec<'a> {
    pub id: i64,
    pub name: &'a str,
    pub class: &'a str,
    pub country: Option<i64>,
    pub species: Option<i64>,
    pub level: i64,
    pub age: i64,
    pub recruit_date: &'a str,
    pub traits: Vec<&'a str>,
}

#[derive(Debug, Default)]
pub struct PlanetRec<'a> {
    pub id: i64,
    pub name: &'a str,
    pub planet_class: &'a str,
    pub planet_size: i64,
    pub system_id: Option<i64>,
    pub owner: Option<i64>,
    pub controller: Option<i64>,
    pub colony_id: Option<i64>,
    pub stability: f64,
    pub crime: f64,
    pub amenities: f64,
    pub free_housing: f64,
    pub colonize_date: &'a str,
    pub deposits: Vec<i64>,
    pub districts: Vec<i64>,
    pub buildings_cache: Vec<i64>,
    pub modifiers: Vec<&'a str>,
    pub has_anomaly: bool,
}

#[derive(Debug, Default)]
pub struct ColonyRec<'a> {
    pub id: i64,
    pub carrier_type: &'a str,
    pub carrier_ref: Option<i64>,
    pub owner: Option<i64>,
    pub stability: f64,
    pub crime: f64,
    pub amenities: f64,
    pub free_housing: f64,
    pub colonize_date: &'a str,
    pub districts: Vec<i64>,
    pub buildings_cache: Vec<i64>,
}

#[derive(Debug, Default)]
pub struct SectorRec<'a> {
    pub id: i64,
    pub name: &'a str,
    pub owner: Option<i64>,
    pub local_capital: Option<i64>,
    pub systems: Vec<i64>,
}

#[derive(Debug, Default)]
pub struct StarbaseRec<'a> {
    pub id: i64,
    pub station_ship: Option<i64>,
    pub level: &'a str,
    pub owner: Option<i64>,
    pub system: Option<i64>,
}

#[derive(Debug, Default)]
pub struct ShipRec<'a> {
    pub id: i64,
    pub fleet: Option<i64>,
    pub design_id: Option<i64>,
    pub growth_stage: i32,
    pub hitpoints: f64,
    pub shield_hitpoints: f64,
    pub armor_hitpoints: f64,
    pub experience: f64,
    pub coord_origin: Option<i64>,
    pub colonize_date: &'a str,
}

#[derive(Debug, Default)]
pub struct FleetRec<'a> {
    pub id: i64,
    pub name: &'a str,
    pub owner: Option<i64>,
    pub military_power: f64,
    pub hit_points: f64,
    pub station: bool,
    pub ships_count: u32,
}

#[derive(Debug, Default)]
pub struct PopGroupRec<'a> {
    pub id: i64,
    pub planet_or_colony: Option<i64>,
    pub species: Option<i64>,
    pub category: &'a str,
    pub size: i64,
    pub happiness: f64,
    pub crime: f64,
    pub power: f64,
    pub ethics: Vec<(&'a str, i64)>,
    pub factions: Vec<(i64, i64)>,
}

#[derive(Debug, Default)]
pub struct PopFactionRec<'a> {
    pub id: i64,
    pub name: &'a str,
    pub ftype: &'a str,
    pub country: Option<i64>,
    pub leader: Option<i64>,
    pub support: f64,
    pub approval: f64,
}

#[derive(Debug, Default)]
pub struct FederationRec<'a> {
    pub id: i64,
    pub name: &'a str,
    pub ftype: &'a str,
    pub level: i64,
    pub experience: f64,
    pub cohesion: f64,
    pub leader: Option<i64>,
    pub members: Vec<i64>,
}

#[derive(Debug, Default)]
pub struct AgreementRec<'a> {
    pub id: i64,
    pub owner: Option<i64>,
    pub target: Option<i64>,
    pub preset: &'a str,
}

#[derive(Debug, Default)]
pub struct TradeDealRec {
    pub id: i64,
    pub first: Option<i64>,
    pub second: Option<i64>,
    pub has_sensor_link: bool,
}

#[derive(Debug, Default)]
pub struct TruceRec<'a> {
    pub country_a: Option<i64>,
    pub country_b: Option<i64>,
    pub end_date: &'a str,
}

#[derive(Debug, Default)]
pub struct CouncilPosRec<'a> {
    pub id: i64,
    pub ptype: &'a str,
    pub country: Option<i64>,
    pub leader: Option<i64>,
}

#[derive(Debug, Default)]
pub struct WarRec<'a> {
    pub id: i64,
    pub name: &'a str,
    pub start_date: &'a str,
    pub attackers: Vec<i64>,
    pub defenders: Vec<i64>,
    pub attacker_war_exhaustion: f64,
    pub defender_war_exhaustion: f64,
    pub battles_count: u32,
}

#[derive(Debug, Default)]
pub struct StoryRec<'a> {
    pub id: i64,
    pub stype: &'a str,
    pub stage: i64,
    pub owner: Option<i64>,
    pub target: Option<i64>,
}

#[derive(Debug, Default)]
pub struct SituationRec<'a> {
    pub id: i64,
    pub stype: &'a str,
    pub owner: Option<i64>,
    pub progress: f64,
    pub approach: &'a str,
}

#[derive(Debug, Default)]
pub struct SpyNetworkRec {
    pub id: i64,
    pub owner: Option<i64>,
    pub target: Option<i64>,
    pub infiltration: f64,
}

#[derive(Debug, Default)]
pub struct MegastructureRec<'a> {
    pub id: i64,
    pub mtype: &'a str,
    pub owner: Option<i64>,
    pub planet: Option<i64>,
    pub system: Option<i64>,
}

/// Self-owning container holding both the inflated `PaddedBytes` and the zero-copy
/// `ExtractedGamestate` borrowing from it (for overlapped streaming pipeline output).
pub struct OwnedExtracted {
    // Field order matters: `gs` borrows from `_raw`, so `gs` MUST be dropped before `_raw`!
    gs: ExtractedGamestate<'static>,
    _raw: Box<PaddedBytes>,
}

impl OwnedExtracted {
    #[inline]
    pub fn data(&self) -> &ExtractedGamestate<'_> {
        &self.gs
    }

    #[inline]
    pub fn raw_len(&self) -> usize {
        self._raw.len()
    }
}

/// Deterministic order-independent digest of `ExtractedGamestate` for asserting 100% parity
/// across `Tape`, `ParallelTape`, `Direct`, and `PipelineDirect`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractDigest {
    pub date: String,
    pub systems: usize,
    pub bypasses: usize,
    pub countries: usize,
    pub species: usize,
    pub leaders: usize,
    pub planets: usize,
    pub colonies: usize,
    pub districts: usize,
    pub zones: usize,
    pub buildings: usize,
    pub deposits: usize,
    pub sectors: usize,
    pub ship_designs: usize,
    pub starbases: usize,
    pub ships: usize,
    pub fleets: usize,
    pub pop_groups: usize,
    pub pop_jobs: usize,
    pub pop_factions: usize,
    pub federations: usize,
    pub wars: usize,
    pub battles: u64,
    pub budget_items: u64,
    pub relations: u64,
    pub checksum: u64,
}

#[inline(always)]
fn mix(acc: &mut u64, v: u64) {
    let mut x = v.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^= x >> 31;
    *acc = acc.wrapping_add(x);
}

#[inline(always)]
fn mix_s(acc: &mut u64, s: &str) {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in s.as_bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    mix(acc, h);
}

impl<'a> ExtractedGamestate<'a> {
    pub fn digest(&self) -> ExtractDigest {
        let mut h = 0u64;
        mix_s(&mut h, self.date);
        for s in &self.systems {
            mix(
                &mut h,
                s.id as u64 ^ (s.hyperlanes.len() as u64).rotate_left(17),
            );
            mix_s(&mut h, s.star_class);
        }
        let mut budget_items = 0u64;
        let mut relations = 0u64;
        for c in &self.countries {
            mix(&mut h, c.id as u64);
            mix(&mut h, (c.military_power * 10.0).round() as i64 as u64);
            mix(&mut h, c.owned_fleets.len() as u64);
            mix(&mut h, c.researched_techs as u64);
            relations += c.relations.len() as u64;
            for (cat, items) in &c.budget_balance {
                mix_s(&mut h, cat);
                budget_items += items.len() as u64;
                for (r, v) in items {
                    mix_s(&mut h, r);
                    mix(&mut h, (*v * 100.0).round() as i64 as u64);
                }
            }
        }
        for sh in &self.ships {
            mix(&mut h, sh.id as u64 ^ sh.fleet.unwrap_or(-1) as u64);
            mix(&mut h, sh.design_id.unwrap_or(-1) as u64);
        }
        for fl in &self.fleets {
            mix(
                &mut h,
                fl.id as u64 ^ ((fl.military_power * 10.0).round() as i64 as u64),
            );
        }
        for p in &self.planets {
            mix(&mut h, p.id as u64 ^ (p.planet_size as u64).rotate_left(13));
            mix_s(&mut h, p.planet_class);
        }
        for pg in &self.pop_groups {
            mix(&mut h, pg.id as u64 ^ (pg.size as u64).rotate_left(7));
        }
        let mut battles = 0u64;
        for w in &self.wars {
            mix(&mut h, w.id as u64 ^ w.battles_count as u64);
            battles += w.battles_count as u64;
        }
        ExtractDigest {
            date: self.date.to_string(),
            systems: self.systems.len(),
            bypasses: self.bypasses.len(),
            countries: self.countries.len(),
            species: self.species.len(),
            leaders: self.leaders.len(),
            planets: self.planets.len(),
            colonies: self.colonies.len(),
            districts: self.districts.len(),
            zones: self.zones.len(),
            buildings: self.buildings.len(),
            deposits: self.deposits.len(),
            sectors: self.sectors.len(),
            ship_designs: self.ship_designs.len(),
            starbases: self.starbases.len(),
            ships: self.ships.len(),
            fleets: self.fleets.len(),
            pop_groups: self.pop_groups.len(),
            pop_jobs: self.pop_jobs.len(),
            pop_factions: self.pop_factions.len(),
            federations: self.federations.len(),
            wars: self.wars.len(),
            battles,
            budget_items,
            relations,
            checksum: h,
        }
    }
}

// ===========================================================================
// Backend 1: Generic Zero-Copy Full-Scope Extractor over any `Doc<'a>`
// ===========================================================================

#[inline]
fn extract_ref_id<'a, D: Doc<'a>>(doc: D, node: D::Node) -> Option<i64> {
    if let Some(i) = doc.as_i64(node) {
        return Some(i);
    }
    if doc.is_map(node) {
        if let Some(r) = doc.get(node, "reference") {
            return doc.as_i64(r);
        }
    }
    None
}

#[inline]
fn extract_budget_block<'a, D: Doc<'a>>(
    doc: D,
    node: D::Node,
) -> Vec<(&'a str, Vec<(&'a str, f64)>)> {
    let mut out = Vec::new();
    doc.for_each_entry(node, |cat, cat_map| {
        if !doc.is_map(cat_map) {
            return;
        }
        let mut items = Vec::new();
        doc.for_each_entry(cat_map, |res, val| {
            if let Some(f) = doc.as_f64(val) {
                items.push((res, f));
            }
        });
        if !items.is_empty() {
            out.push((cat, items));
        }
    });
    out
}

#[inline]
fn extract_name_str<'a, D: Doc<'a>>(doc: D, node: D::Node) -> &'a str {
    if let Some(s) = doc.as_str(node) {
        return s;
    }
    if doc.is_map(node) {
        if let Some(k) = doc.get(node, "key") {
            if let Some(s) = doc.as_str(k) {
                return s;
            }
        }
    }
    ""
}

/// Extract the full 46-processor database scope from any `Doc<'a>` with zero string copies!
pub fn extract_from_doc<'a, D: Doc<'a>>(doc: D) -> ExtractedGamestate<'a> {
    let mut gs = ExtractedGamestate::default();
    let root = doc.root();

    doc.for_each_entry(root, |section, node| match section {
        "date" => {
            if let Some(s) = doc.as_str(node) {
                gs.date = s;
            }
        }
        "galaxy" => {
            doc.for_each_entry(node, |k, v| match k {
                "name" => gs.galaxy_name = extract_name_str(doc, v),
                "shape" => {
                    if let Some(s) = doc.as_str(v) {
                        gs.galaxy_shape = s;
                    }
                }
                _ => {}
            });
        }
        "player" => {
            doc.for_each_item(node, |item| {
                let mut name = "";
                let mut cid = -1i64;
                doc.for_each_entry(item, |k, v| match k {
                    "name" => {
                        if let Some(s) = doc.as_str(v) {
                            name = s;
                        }
                    }
                    "country" => {
                        if let Some(i) = doc.as_i64(v) {
                            cid = i;
                        }
                    }
                    _ => {}
                });
                if cid >= 0 {
                    gs.players.push((name, cid));
                }
            });
        }
        "flags" => {
            doc.for_each_entry(node, |k, _| gs.global_flags.push(k));
        }
        "galactic_object" => {
            doc.for_each_entry(node, |id_s, snode| {
                let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
                    return;
                };
                if !doc.is_map(snode) {
                    return;
                }
                let mut rec = SystemRec {
                    id,
                    ..Default::default()
                };
                doc.for_each_entry(snode, |k, v| match k {
                    "name" => rec.name = extract_name_str(doc, v),
                    "star_class" => {
                        if let Some(s) = doc.as_str(v) {
                            rec.star_class = s;
                        }
                    }
                    "coordinate" => {
                        doc.for_each_entry(v, |ck, cv| match ck {
                            "x" => {
                                if let Some(f) = doc.as_f64(cv) {
                                    rec.x = f;
                                }
                            }
                            "y" => {
                                if let Some(f) = doc.as_f64(cv) {
                                    rec.y = f;
                                }
                            }
                            _ => {}
                        });
                    }
                    "hyperlane" => {
                        doc.for_each_item(v, |hl| {
                            if let Some(to) = doc.get(hl, "to").and_then(|n| doc.as_i64(n)) {
                                rec.hyperlanes.push(to);
                            }
                        });
                    }
                    "starbases" => {
                        if doc.is_list(v) {
                            doc.for_each_item(v, |it| {
                                if let Some(i) = doc.as_i64(it) {
                                    rec.starbases.push(i);
                                }
                            });
                        } else if let Some(i) = doc.as_i64(v) {
                            rec.starbases.push(i);
                        }
                    }
                    "planet" => {
                        if doc.is_list(v) {
                            doc.for_each_item(v, |it| {
                                if let Some(i) = doc.as_i64(it) {
                                    rec.planets.push(i);
                                }
                            });
                        } else if let Some(i) = doc.as_i64(v) {
                            rec.planets.push(i);
                        }
                    }
                    "bypasses" => {
                        doc.for_each_item(v, |it| {
                            if let Some(i) = doc.as_i64(it) {
                                rec.bypasses.push(i);
                            }
                        });
                    }
                    _ => {}
                });
                gs.systems.push(rec);
            });
        }
        "bypasses" => {
            doc.for_each_entry(node, |id_s, bnode| {
                let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
                    return;
                };
                if !doc.is_map(bnode) {
                    return;
                }
                let mut rec = BypassRec {
                    id,
                    ..Default::default()
                };
                doc.for_each_entry(bnode, |k, v| match k {
                    "type" => {
                        if let Some(s) = doc.as_str(v) {
                            rec.btype = s;
                        }
                    }
                    "active" => rec.active = doc.as_str(v) == Some("yes"),
                    "linked_to" => {
                        if doc.is_list(v) {
                            doc.for_each_item(v, |it| {
                                if let Some(i) = doc.as_i64(it) {
                                    rec.linked_to.push(i);
                                }
                            });
                        } else if let Some(i) = doc.as_i64(v) {
                            rec.linked_to.push(i);
                        }
                    }
                    _ => {}
                });
                gs.bypasses.push(rec);
            });
        }
        "country" => {
            doc.for_each_entry(node, |id_s, cnode| {
                let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
                    return;
                };
                if !doc.is_map(cnode) {
                    return;
                }
                let mut rec = CountryRec {
                    id,
                    ..Default::default()
                };
                doc.for_each_entry(cnode, |k, v| match k {
                    "name" => rec.name = extract_name_str(doc, v),
                    "type" => {
                        if let Some(s) = doc.as_str(v) {
                            rec.ctype = s;
                        }
                    }
                    "graphical_culture" => {
                        if let Some(s) = doc.as_str(v) {
                            rec.graphical_culture = s;
                        }
                    }
                    "personality" => {
                        if let Some(s) = doc.as_str(v) {
                            rec.personality = s;
                        }
                    }
                    "capital" => rec.capital = extract_ref_id(doc, v),
                    "federation" => rec.federation = doc.as_i64(v),
                    "military_power" => rec.military_power = doc.as_f64(v).unwrap_or(0.0),
                    "economy_power" => rec.economy_power = doc.as_f64(v).unwrap_or(0.0),
                    "tech_power" => rec.tech_power = doc.as_f64(v).unwrap_or(0.0),
                    "victory_score" => rec.victory_score = doc.as_f64(v).unwrap_or(0.0),
                    "victory_rank" => rec.victory_rank = doc.as_i64(v).unwrap_or(0),
                    "fleet_size" => rec.fleet_size = doc.as_f64(v).unwrap_or(0.0),
                    "empire_size" => rec.empire_size = doc.as_i64(v).unwrap_or(0),
                    "num_sapient_pops" => rec.num_sapient_pops = doc.as_i64(v).unwrap_or(0),
                    "num_owned_planets" => rec.num_owned_planets = doc.as_i64(v).unwrap_or(0),
                    "government" => {
                        doc.for_each_entry(v, |gk, gv| match gk {
                            "type" => {
                                if let Some(s) = doc.as_str(gv) {
                                    rec.authority = s;
                                }
                            }
                            "origin" => {
                                if let Some(s) = doc.as_str(gv) {
                                    rec.origin = s;
                                }
                            }
                            "civics" => {
                                doc.for_each_item(gv, |c| {
                                    if let Some(s) = doc.as_str(c) {
                                        rec.civics.push(s);
                                    }
                                });
                            }
                            _ => {}
                        });
                    }
                    "ethos" => {
                        doc.for_each_value(v, "ethic", |e| {
                            if let Some(s) = doc.as_str(e) {
                                rec.ethos.push(s);
                            }
                        });
                    }
                    "owned_planets" => {
                        doc.for_each_item(v, |p| {
                            if let Some(i) = extract_ref_id(doc, p) {
                                rec.owned_planets.push(i);
                            }
                        });
                    }
                    "fleets_manager" => {
                        if let Some(owned) = doc.get(v, "owned_fleets") {
                            doc.for_each_item(owned, |entry| {
                                if let Some(fid) =
                                    doc.get(entry, "fleet").and_then(|n| doc.as_i64(n))
                                {
                                    rec.owned_fleets.push(fid);
                                }
                            });
                        }
                    }
                    "tech_status" => {
                        doc.for_each_entry(v, |tk, tv| {
                            if tk == "technology" {
                                if doc.is_list(tv) {
                                    doc.for_each_item(tv, |_| rec.researched_techs += 1);
                                } else {
                                    rec.researched_techs += 1;
                                }
                            }
                        });
                    }
                    "ascension_perks" => {
                        doc.for_each_item(v, |p| {
                            if let Some(s) = doc.as_str(p) {
                                rec.ascension_perks.push(s);
                            }
                        });
                    }
                    "traditions" => {
                        doc.for_each_item(v, |t| {
                            if let Some(s) = doc.as_str(t) {
                                rec.traditions.push(s);
                            }
                        });
                    }
                    "relics" => {
                        doc.for_each_item(v, |r| {
                            if let Some(s) = doc.as_str(r) {
                                rec.relics.push(s);
                            }
                        });
                    }
                    "active_policies" => {
                        doc.for_each_item(v, |pol| {
                            let mut pk = "";
                            let mut pv = "";
                            doc.for_each_entry(pol, |a, b| match a {
                                "policy" => {
                                    if let Some(s) = doc.as_str(b) {
                                        pk = s;
                                    }
                                }
                                "selected" => {
                                    if let Some(s) = doc.as_str(b) {
                                        pv = s;
                                    }
                                }
                                _ => {}
                            });
                            if !pk.is_empty() {
                                rec.active_policies.push((pk, pv));
                            }
                        });
                    }
                    "budget" => {
                        if let Some(cm) = doc.get(v, "current_month") {
                            doc.for_each_entry(cm, |bk, bv| match bk {
                                "balance" => rec.budget_balance = extract_budget_block(doc, bv),
                                "income" => rec.budget_income = extract_budget_block(doc, bv),
                                "expenses" => rec.budget_expenses = extract_budget_block(doc, bv),
                                _ => {}
                            });
                        }
                    }
                    "relations_manager" => {
                        doc.for_each_value(v, "relation", |rel| {
                            if !doc.is_map(rel) {
                                return;
                            }
                            let mut r = RelationRec::default();
                            doc.for_each_entry(rel, |rk, rv| match rk {
                                "country" => r.target_country = doc.as_i64(rv).unwrap_or(-1),
                                "opinion" => r.opinion = doc.as_f64(rv).unwrap_or(0.0),
                                "trust" => r.trust = doc.as_f64(rv).unwrap_or(0.0),
                                "borders_closed" => {
                                    r.borders_closed = doc.as_str(rv) == Some("yes")
                                }
                                "communications" => {
                                    r.has_communications = doc.as_str(rv) == Some("yes")
                                }
                                "alliance" => r.alliance = doc.as_str(rv) == Some("yes"),
                                "defensive_pact" => {
                                    r.defensive_pact = doc.as_str(rv) == Some("yes")
                                }
                                "non_aggression_pact" => {
                                    r.non_aggression_pact = doc.as_str(rv) == Some("yes")
                                }
                                "commercial_pact" => {
                                    r.commercial_pact = doc.as_str(rv) == Some("yes")
                                }
                                "research_agreement" => {
                                    r.research_agreement = doc.as_str(rv) == Some("yes")
                                }
                                "migration_access" => {
                                    r.migration_access = doc.as_str(rv) == Some("yes")
                                }
                                "truce" => {
                                    if let Some(s) = doc.as_str(rv) {
                                        r.truce_end = s;
                                    }
                                }
                                _ => {}
                            });
                            rec.relations.push(r);
                        });
                    }
                    "crisis_progression" => {
                        if let Some(lvl) = doc.get(v, "level").and_then(|n| doc.as_i64(n)) {
                            rec.crisis_level = lvl;
                        }
                    }
                    "flags" => {
                        doc.for_each_entry(v, |_, _| rec.flags_count += 1);
                    }
                    _ => {}
                });
                gs.countries.push(rec);
            });
        }
        "species_db" => {
            doc.for_each_entry(node, |id_s, snode| {
                let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
                    return;
                };
                if !doc.is_map(snode) {
                    return;
                }
                let mut rec = SpeciesRec {
                    id,
                    ..Default::default()
                };
                doc.for_each_entry(snode, |k, v| match k {
                    "name" => rec.name = extract_name_str(doc, v),
                    "class" => {
                        if let Some(s) = doc.as_str(v) {
                            rec.class = s;
                        }
                    }
                    "home_planet" => rec.home_planet = doc.as_i64(v),
                    "traits" => {
                        doc.for_each_value(v, "trait", |tr| {
                            if let Some(s) = doc.as_str(tr) {
                                rec.traits.push(s);
                            }
                        });
                    }
                    _ => {}
                });
                gs.species.push(rec);
            });
        }
        "leaders" => {
            doc.for_each_entry(node, |id_s, lnode| {
                let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
                    return;
                };
                if !doc.is_map(lnode) {
                    return;
                }
                let mut rec = LeaderRec {
                    id,
                    ..Default::default()
                };
                doc.for_each_entry(lnode, |k, v| match k {
                    "name" => rec.name = extract_name_str(doc, v),
                    "class" => {
                        if let Some(s) = doc.as_str(v) {
                            rec.class = s;
                        }
                    }
                    "country" => rec.country = doc.as_i64(v),
                    "species_index" => rec.species = doc.as_i64(v),
                    "level" => rec.level = doc.as_i64(v).unwrap_or(0),
                    "age" => rec.age = doc.as_i64(v).unwrap_or(0),
                    "date" => {
                        if let Some(s) = doc.as_str(v) {
                            rec.recruit_date = s;
                        }
                    }
                    "traits" => {
                        doc.for_each_item(v, |tr| {
                            if let Some(s) = doc.as_str(tr) {
                                rec.traits.push(s);
                            }
                        });
                    }
                    _ => {}
                });
                gs.leaders.push(rec);
            });
        }
        "planets" => {
            if let Some(pmap) = doc.get(node, "planet") {
                doc.for_each_entry(pmap, |id_s, pnode| {
                    let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
                        return;
                    };
                    if !doc.is_map(pnode) {
                        return;
                    }
                    let mut rec = PlanetRec {
                        id,
                        ..Default::default()
                    };
                    doc.for_each_entry(pnode, |k, v| match k {
                        "name" => rec.name = extract_name_str(doc, v),
                        "planet_class" => {
                            if let Some(s) = doc.as_str(v) {
                                rec.planet_class = s;
                            }
                        }
                        "planet_size" => rec.planet_size = doc.as_i64(v).unwrap_or(0),
                        "coordinate" => {
                            if let Some(o) = doc.get(v, "origin").and_then(|n| doc.as_i64(n)) {
                                rec.system_id = Some(o);
                            }
                        }
                        "owner" => rec.owner = doc.as_i64(v),
                        "controller" => rec.controller = doc.as_i64(v),
                        "colony" => rec.colony_id = extract_ref_id(doc, v),
                        "stability" => rec.stability = doc.as_f64(v).unwrap_or(0.0),
                        "crime" => rec.crime = doc.as_f64(v).unwrap_or(0.0),
                        "amenities" => rec.amenities = doc.as_f64(v).unwrap_or(0.0),
                        "free_housing" => rec.free_housing = doc.as_f64(v).unwrap_or(0.0),
                        "colonize_date" => {
                            if let Some(s) = doc.as_str(v) {
                                rec.colonize_date = s;
                            }
                        }
                        "deposits" => {
                            doc.for_each_item(v, |d| {
                                if let Some(i) = doc.as_i64(d) {
                                    rec.deposits.push(i);
                                }
                            });
                        }
                        "districts" => {
                            doc.for_each_item(v, |d| {
                                if let Some(i) = doc.as_i64(d) {
                                    rec.districts.push(i);
                                }
                            });
                        }
                        "buildings_cache" => {
                            doc.for_each_item(v, |b| {
                                if let Some(i) = doc.as_i64(b) {
                                    rec.buildings_cache.push(i);
                                }
                            });
                        }
                        "modifier" => {
                            if doc.is_list(v) {
                                doc.for_each_item(v, |m| {
                                    if let Some(s) =
                                        doc.get(m, "modifier").and_then(|n| doc.as_str(n))
                                    {
                                        rec.modifiers.push(s);
                                    }
                                });
                            } else if let Some(s) =
                                doc.get(v, "modifier").and_then(|n| doc.as_str(n))
                            {
                                rec.modifiers.push(s);
                            }
                        }
                        "anomaly" => rec.has_anomaly = true,
                        _ => {}
                    });
                    gs.planets.push(rec);
                });
            }
        }
        "colony" => {
            doc.for_each_entry(node, |id_s, cnode| {
                let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
                    return;
                };
                if !doc.is_map(cnode) {
                    return;
                }
                let mut rec = ColonyRec {
                    id,
                    ..Default::default()
                };
                doc.for_each_entry(cnode, |k, v| match k {
                    "carrier" => {
                        doc.for_each_entry(v, |ck, cv| match ck {
                            "type" => {
                                if let Some(s) = doc.as_str(cv) {
                                    rec.carrier_type = s;
                                }
                            }
                            "reference" => rec.carrier_ref = doc.as_i64(cv),
                            _ => {}
                        });
                    }
                    "owner" => rec.owner = doc.as_i64(v),
                    "stability" => rec.stability = doc.as_f64(v).unwrap_or(0.0),
                    "crime" => rec.crime = doc.as_f64(v).unwrap_or(0.0),
                    "amenities" => rec.amenities = doc.as_f64(v).unwrap_or(0.0),
                    "free_housing" => rec.free_housing = doc.as_f64(v).unwrap_or(0.0),
                    "colonize_date" => {
                        if let Some(s) = doc.as_str(v) {
                            rec.colonize_date = s;
                        }
                    }
                    "districts" => {
                        doc.for_each_item(v, |d| {
                            if let Some(i) = doc.as_i64(d) {
                                rec.districts.push(i);
                            }
                        });
                    }
                    "buildings_cache" => {
                        doc.for_each_item(v, |b| {
                            if let Some(i) = doc.as_i64(b) {
                                rec.buildings_cache.push(i);
                            }
                        });
                    }
                    _ => {}
                });
                gs.colonies.push(rec);
            });
        }
        "districts" => {
            doc.for_each_entry(node, |id_s, dnode| {
                if let Some(id) = parse_i64_ascii(id_s.as_bytes()) {
                    let mut dtype = "";
                    let mut level = 1i32;
                    doc.for_each_entry(dnode, |k, v| match k {
                        "type" => {
                            if let Some(s) = doc.as_str(v) {
                                dtype = s;
                            }
                        }
                        "level" => {
                            if let Some(l) = doc.as_i64(v) {
                                level = l as i32;
                            }
                        }
                        _ => {}
                    });
                    if !dtype.is_empty() {
                        gs.districts.insert(id, (dtype, level));
                    }
                }
            });
        }
        "zones" => {
            doc.for_each_entry(node, |id_s, znode| {
                if let Some(id) = parse_i64_ascii(id_s.as_bytes()) {
                    if let Some(b) = doc.get(znode, "buildings") {
                        let mut blds = Vec::new();
                        doc.for_each_item(b, |item| {
                            if let Some(bid) = doc.as_i64(item) {
                                blds.push(bid);
                            }
                        });
                        gs.zones.insert(id, blds);
                    }
                }
            });
        }
        "buildings" => {
            doc.for_each_entry(node, |id_s, bnode| {
                if let Some(id) = parse_i64_ascii(id_s.as_bytes()) {
                    if let Some(t) = doc.get(bnode, "type").and_then(|n| doc.as_str(n)) {
                        gs.buildings.insert(id, t);
                    }
                }
            });
        }
        "deposit" => {
            doc.for_each_entry(node, |id_s, dnode| {
                if let Some(id) = parse_i64_ascii(id_s.as_bytes()) {
                    if let Some(t) = doc.get(dnode, "type").and_then(|n| doc.as_str(n)) {
                        gs.deposits.insert(id, t);
                    }
                }
            });
        }
        "sectors" => {
            doc.for_each_entry(node, |id_s, snode| {
                let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
                    return;
                };
                if !doc.is_map(snode) {
                    return;
                }
                let mut rec = SectorRec {
                    id,
                    ..Default::default()
                };
                doc.for_each_entry(snode, |k, v| match k {
                    "name" => rec.name = extract_name_str(doc, v),
                    "owner" => rec.owner = doc.as_i64(v),
                    "local_capital" => rec.local_capital = extract_ref_id(doc, v),
                    "systems" => {
                        doc.for_each_item(v, |s| {
                            if let Some(i) = doc.as_i64(s) {
                                rec.systems.push(i);
                            }
                        });
                    }
                    _ => {}
                });
                gs.sectors.push(rec);
            });
        }
        "ship_design" => {
            doc.for_each_entry(node, |id_s, dnode| {
                let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
                    return;
                };
                if !doc.is_map(dnode) {
                    return;
                }
                let mut sizes = Vec::new();
                doc.for_each_value(dnode, "growth_stages", |stage| {
                    if let Some(sz) = doc.get(stage, "ship_size").and_then(|n| doc.as_str(n)) {
                        sizes.push(sz);
                    }
                });
                if !sizes.is_empty() {
                    gs.ship_designs.insert(id, sizes);
                }
            });
        }
        "starbase_mgr" => {
            if let Some(sbs) = doc.get(node, "starbases") {
                doc.for_each_entry(sbs, |id_s, sbnode| {
                    let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
                        return;
                    };
                    if !doc.is_map(sbnode) {
                        return;
                    }
                    let mut rec = StarbaseRec {
                        id,
                        ..Default::default()
                    };
                    doc.for_each_entry(sbnode, |k, v| match k {
                        "station" => rec.station_ship = doc.as_i64(v),
                        "level" => {
                            if let Some(s) = doc.as_str(v) {
                                rec.level = s;
                            }
                        }
                        "owner" => rec.owner = doc.as_i64(v),
                        "system" => rec.system = doc.as_i64(v),
                        _ => {}
                    });
                    gs.starbases.insert(id, rec);
                });
            }
        }
        "ships" => {
            doc.for_each_entry(node, |id_s, snode| {
                let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
                    return;
                };
                if !doc.is_map(snode) {
                    return;
                }
                let mut rec = ShipRec {
                    id,
                    ..Default::default()
                };
                doc.for_each_entry(snode, |k, v| match k {
                    "fleet" => rec.fleet = doc.as_i64(v),
                    "ship_design_implementation" => {
                        doc.for_each_entry(v, |ik, iv| match ik {
                            "design" => rec.design_id = extract_ref_id(doc, iv),
                            "growth_stage" => {
                                rec.growth_stage = doc.as_i64(iv).unwrap_or(0) as i32
                            }
                            _ => {}
                        });
                    }
                    "hitpoints" => rec.hitpoints = doc.as_f64(v).unwrap_or(0.0),
                    "shield_hitpoints" => rec.shield_hitpoints = doc.as_f64(v).unwrap_or(0.0),
                    "armor_hitpoints" => rec.armor_hitpoints = doc.as_f64(v).unwrap_or(0.0),
                    "experience" => rec.experience = doc.as_f64(v).unwrap_or(0.0),
                    "coordinate" => {
                        if let Some(o) = doc.get(v, "origin").and_then(|n| doc.as_i64(n)) {
                            rec.coord_origin = Some(o);
                        }
                    }
                    "colonize_date" => {
                        if let Some(s) = doc.as_str(v) {
                            rec.colonize_date = s;
                        }
                    }
                    _ => {}
                });
                gs.ships.push(rec);
            });
        }
        "fleet" => {
            doc.for_each_entry(node, |id_s, fnode| {
                let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
                    return;
                };
                if !doc.is_map(fnode) {
                    return;
                }
                let mut rec = FleetRec {
                    id,
                    ..Default::default()
                };
                doc.for_each_entry(fnode, |k, v| match k {
                    "name" => rec.name = extract_name_str(doc, v),
                    "owner" => rec.owner = doc.as_i64(v),
                    "military_power" => rec.military_power = doc.as_f64(v).unwrap_or(0.0),
                    "hit_points" => rec.hit_points = doc.as_f64(v).unwrap_or(0.0),
                    "station" => rec.station = doc.as_str(v) == Some("yes"),
                    "ships" => {
                        doc.for_each_item(v, |_| rec.ships_count += 1);
                    }
                    _ => {}
                });
                gs.fleets.push(rec);
            });
        }
        "pop_groups" => {
            doc.for_each_entry(node, |id_s, pnode| {
                let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
                    return;
                };
                if !doc.is_map(pnode) {
                    return;
                }
                let mut rec = PopGroupRec {
                    id,
                    ..Default::default()
                };
                doc.for_each_entry(pnode, |k, v| match k {
                    "planet" => rec.planet_or_colony = extract_ref_id(doc, v),
                    "species" => rec.species = extract_ref_id(doc, v),
                    "category" => {
                        if let Some(s) = doc.as_str(v) {
                            rec.category = s;
                        }
                    }
                    "size" => rec.size = doc.as_i64(v).unwrap_or(0),
                    "happiness" => rec.happiness = doc.as_f64(v).unwrap_or(0.0),
                    "crime" => rec.crime = doc.as_f64(v).unwrap_or(0.0),
                    "power" => rec.power = doc.as_f64(v).unwrap_or(0.0),
                    "ethos" => {
                        let mut names = Vec::new();
                        let mut counts = Vec::new();
                        doc.for_each_entry(v, |ek, ev| match ek {
                            "ethics" => doc.for_each_item(ev, |it| {
                                if let Some(s) = doc.as_str(it) {
                                    names.push(s);
                                }
                            }),
                            "pops" => doc.for_each_item(ev, |it| {
                                if let Some(i) = doc.as_i64(it) {
                                    counts.push(i);
                                }
                            }),
                            _ => {}
                        });
                        for (e, c) in names.into_iter().zip(counts) {
                            rec.ethics.push((e, c));
                        }
                    }
                    "factions" => {
                        let mut ids = Vec::new();
                        let mut counts = Vec::new();
                        doc.for_each_entry(v, |fk, fv| match fk {
                            "objects" => doc.for_each_item(fv, |it| {
                                if let Some(i) = doc.as_i64(it) {
                                    ids.push(i);
                                }
                            }),
                            "pops" => doc.for_each_item(fv, |it| {
                                if let Some(i) = doc.as_i64(it) {
                                    counts.push(i);
                                }
                            }),
                            _ => {}
                        });
                        for (fid, c) in ids.into_iter().zip(counts) {
                            rec.factions.push((fid, c));
                        }
                    }
                    _ => {}
                });
                gs.pop_groups.push(rec);
            });
        }
        "pop_jobs" => {
            doc.for_each_entry(node, |id_s, jnode| {
                if let Some(id) = parse_i64_ascii(id_s.as_bytes()) {
                    let mut jtype = "";
                    let mut cat = "";
                    doc.for_each_entry(jnode, |k, v| match k {
                        "type" => {
                            if let Some(s) = doc.as_str(v) {
                                jtype = s;
                            }
                        }
                        "category" => {
                            if let Some(s) = doc.as_str(v) {
                                cat = s;
                            }
                        }
                        _ => {}
                    });
                    if !jtype.is_empty() {
                        gs.pop_jobs.insert(id, (jtype, cat));
                    }
                }
            });
        }
        "pop_factions" => {
            doc.for_each_entry(node, |id_s, fnode| {
                let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
                    return;
                };
                if !doc.is_map(fnode) {
                    return;
                }
                let mut rec = PopFactionRec {
                    id,
                    ..Default::default()
                };
                doc.for_each_entry(fnode, |k, v| match k {
                    "name" => rec.name = extract_name_str(doc, v),
                    "type" => {
                        if let Some(s) = doc.as_str(v) {
                            rec.ftype = s;
                        }
                    }
                    "country" => rec.country = doc.as_i64(v),
                    "leader" => rec.leader = doc.as_i64(v),
                    "support" => rec.support = doc.as_f64(v).unwrap_or(0.0),
                    "faction_approval" => rec.approval = doc.as_f64(v).unwrap_or(0.0),
                    _ => {}
                });
                gs.pop_factions.push(rec);
            });
        }
        "federation" => {
            doc.for_each_entry(node, |id_s, fnode| {
                let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
                    return;
                };
                if !doc.is_map(fnode) {
                    return;
                }
                let mut rec = FederationRec {
                    id,
                    ..Default::default()
                };
                doc.for_each_entry(fnode, |k, v| match k {
                    "name" => rec.name = extract_name_str(doc, v),
                    "federation_progression" => {
                        doc.for_each_entry(v, |pk, pv| match pk {
                            "federation_type" => {
                                if let Some(s) = doc.as_str(pv) {
                                    rec.ftype = s;
                                }
                            }
                            "levels" => rec.level = doc.as_i64(pv).unwrap_or(0),
                            "experience" => rec.experience = doc.as_f64(pv).unwrap_or(0.0),
                            "cohesion" => rec.cohesion = doc.as_f64(pv).unwrap_or(0.0),
                            _ => {}
                        });
                    }
                    "leader" => rec.leader = doc.as_i64(v),
                    "members" => {
                        doc.for_each_item(v, |m| {
                            if let Some(i) = doc.as_i64(m) {
                                rec.members.push(i);
                            }
                        });
                    }
                    _ => {}
                });
                gs.federations.push(rec);
            });
        }
        "galactic_community" => {
            doc.for_each_entry(node, |k, v| match k {
                "members" => doc.for_each_item(v, |m| {
                    if let Some(i) = doc.as_i64(m) {
                        gs.galactic_community_members.push(i);
                    }
                }),
                "council" => doc.for_each_item(v, |m| {
                    if let Some(i) = doc.as_i64(m) {
                        gs.galactic_community_council.push(i);
                    }
                }),
                _ => {}
            });
        }
        "resolution" => {
            doc.for_each_entry(node, |id_s, rnode| {
                if let Some(id) = parse_i64_ascii(id_s.as_bytes()) {
                    if let Some(t) = doc.get(rnode, "type").and_then(|n| doc.as_str(n)) {
                        gs.resolutions.push((id, t));
                    }
                }
            });
        }
        "market" => {
            if let Some(fluct) = doc.get(node, "fluctuation") {
                doc.for_each_entry(fluct, |res, val| {
                    if let Some(f) = doc.as_f64(val) {
                        gs.market_fluctuations.push((res, f));
                    }
                });
            }
        }
        "agreements" => {
            if let Some(ag) = doc.get(node, "agreements") {
                doc.for_each_entry(ag, |id_s, anode| {
                    if let Some(id) = parse_i64_ascii(id_s.as_bytes()) {
                        let mut rec = AgreementRec {
                            id,
                            ..Default::default()
                        };
                        doc.for_each_entry(anode, |k, v| match k {
                            "owner" => rec.owner = doc.as_i64(v),
                            "target" => rec.target = doc.as_i64(v),
                            "preset" => {
                                if let Some(s) = doc.as_str(v) {
                                    rec.preset = s;
                                }
                            }
                            _ => {}
                        });
                        gs.agreements.push(rec);
                    }
                });
            }
        }
        "trade_deal" => {
            doc.for_each_entry(node, |id_s, tnode| {
                if let Some(id) = parse_i64_ascii(id_s.as_bytes()) {
                    let mut rec = TradeDealRec {
                        id,
                        ..Default::default()
                    };
                    doc.for_each_entry(tnode, |k, v| match k {
                        "first" => rec.first = doc.as_i64(v),
                        "second" => rec.second = doc.as_i64(v),
                        "first_gives" | "second_gives" => {
                            if doc.get(v, "sensor_link").is_some() {
                                rec.has_sensor_link = true;
                            }
                        }
                        _ => {}
                    });
                    gs.trade_deals.push(rec);
                }
            });
        }
        "truce" => {
            doc.for_each_entry(node, |_, tnode| {
                if doc.is_map(tnode) {
                    let mut rec = TruceRec::default();
                    doc.for_each_entry(tnode, |k, v| match k {
                        "country" => {
                            if rec.country_a.is_none() {
                                rec.country_a = doc.as_i64(v);
                            } else {
                                rec.country_b = doc.as_i64(v);
                            }
                        }
                        "date" => {
                            if let Some(s) = doc.as_str(v) {
                                rec.end_date = s;
                            }
                        }
                        _ => {}
                    });
                    gs.truces.push(rec);
                }
            });
        }
        "council_positions" => {
            doc.for_each_entry(node, |id_s, cnode| {
                if let Some(id) = parse_i64_ascii(id_s.as_bytes()) {
                    let mut rec = CouncilPosRec {
                        id,
                        ..Default::default()
                    };
                    doc.for_each_entry(cnode, |k, v| match k {
                        "type" => {
                            if let Some(s) = doc.as_str(v) {
                                rec.ptype = s;
                            }
                        }
                        "country" => rec.country = doc.as_i64(v),
                        "leader" => rec.leader = doc.as_i64(v),
                        _ => {}
                    });
                    gs.council_positions.push(rec);
                }
            });
        }
        "war" => {
            doc.for_each_entry(node, |id_s, wnode| {
                let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
                    return;
                };
                if !doc.is_map(wnode) {
                    return;
                }
                let mut rec = WarRec {
                    id,
                    ..Default::default()
                };
                doc.for_each_entry(wnode, |k, v| match k {
                    "name" => rec.name = extract_name_str(doc, v),
                    "start_date" => {
                        if let Some(s) = doc.as_str(v) {
                            rec.start_date = s;
                        }
                    }
                    "attackers" => doc.for_each_item(v, |p| {
                        if let Some(c) = doc.get(p, "country").and_then(|n| doc.as_i64(n)) {
                            rec.attackers.push(c);
                        }
                    }),
                    "defenders" => doc.for_each_item(v, |p| {
                        if let Some(c) = doc.get(p, "country").and_then(|n| doc.as_i64(n)) {
                            rec.defenders.push(c);
                        }
                    }),
                    "attacker_war_exhaustion" => {
                        rec.attacker_war_exhaustion = doc.as_f64(v).unwrap_or(0.0)
                    }
                    "defender_war_exhaustion" => {
                        rec.defender_war_exhaustion = doc.as_f64(v).unwrap_or(0.0)
                    }
                    "battles" => {
                        doc.for_each_item(v, |_| rec.battles_count += 1);
                    }
                    _ => {}
                });
                gs.wars.push(rec);
            });
        }
        "archaeological_sites" => {
            if let Some(sites) = doc.get(node, "sites") {
                extract_stories(doc, sites, &mut gs.arch_sites);
            } else {
                extract_stories(doc, node, &mut gs.arch_sites);
            }
        }
        "astral_rifts" => {
            if let Some(rifts) = doc.get(node, "rifts") {
                extract_stories(doc, rifts, &mut gs.astral_rifts);
            } else {
                extract_stories(doc, node, &mut gs.astral_rifts);
            }
        }
        "first_contacts" => {
            if let Some(fc) = doc.get(node, "first_contacts") {
                extract_stories(doc, fc, &mut gs.first_contacts);
            } else {
                extract_stories(doc, node, &mut gs.first_contacts);
            }
        }
        "situations" => {
            if let Some(sits) = doc.get(node, "situations") {
                extract_situations(doc, sits, &mut gs.situations);
            } else {
                extract_situations(doc, node, &mut gs.situations);
            }
        }
        "spy_networks" => {
            let tbl = doc.get(node, "spy_networks").unwrap_or(node);
            doc.for_each_entry(tbl, |id_s, snode| {
                if let Some(id) = parse_i64_ascii(id_s.as_bytes()) {
                    let mut rec = SpyNetworkRec {
                        id,
                        ..Default::default()
                    };
                    doc.for_each_entry(snode, |k, v| match k {
                        "owner" => rec.owner = doc.as_i64(v),
                        "target" => rec.target = doc.as_i64(v),
                        "infiltration" => rec.infiltration = doc.as_f64(v).unwrap_or(0.0),
                        _ => {}
                    });
                    gs.spy_networks.push(rec);
                }
            });
        }
        "espionage_operations" => {
            let tbl = doc.get(node, "operations").unwrap_or(node);
            extract_stories(doc, tbl, &mut gs.espionage_ops);
        }
        "megastructures" => {
            doc.for_each_entry(node, |id_s, mnode| {
                if let Some(id) = parse_i64_ascii(id_s.as_bytes()) {
                    let mut rec = MegastructureRec {
                        id,
                        ..Default::default()
                    };
                    doc.for_each_entry(mnode, |k, v| match k {
                        "type" => {
                            if let Some(s) = doc.as_str(v) {
                                rec.mtype = s;
                            }
                        }
                        "owner" => rec.owner = doc.as_i64(v),
                        "planet" => rec.planet = doc.as_i64(v),
                        "coordinate" => {
                            rec.system = doc.get(v, "origin").and_then(|n| doc.as_i64(n));
                        }
                        _ => {}
                    });
                    gs.megastructures.push(rec);
                }
            });
        }
        _ => {}
    });

    gs
}

fn extract_stories<'a, D: Doc<'a>>(doc: D, map: D::Node, out: &mut Vec<StoryRec<'a>>) {
    doc.for_each_entry(map, |id_s, node| {
        let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
            return;
        };
        if !doc.is_map(node) {
            return;
        }
        let mut rec = StoryRec {
            id,
            ..Default::default()
        };
        doc.for_each_entry(node, |k, v| match k {
            "type" => {
                if let Some(s) = doc.as_str(v) {
                    rec.stype = s;
                }
            }
            "stage" | "current_stage" => rec.stage = doc.as_i64(v).unwrap_or(0),
            "owner" => rec.owner = doc.as_i64(v),
            "target" | "planet" => rec.target = doc.as_i64(v),
            _ => {}
        });
        out.push(rec);
    });
}

fn extract_situations<'a, D: Doc<'a>>(doc: D, map: D::Node, out: &mut Vec<SituationRec<'a>>) {
    doc.for_each_entry(map, |id_s, node| {
        let Some(id) = parse_i64_ascii(id_s.as_bytes()) else {
            return;
        };
        if !doc.is_map(node) {
            return;
        }
        let mut rec = SituationRec {
            id,
            ..Default::default()
        };
        doc.for_each_entry(node, |k, v| match k {
            "type" => {
                if let Some(s) = doc.as_str(v) {
                    rec.stype = s;
                }
            }
            "owner" => rec.owner = doc.as_i64(v),
            "progress" => rec.progress = doc.as_f64(v).unwrap_or(0.0),
            "approach" => {
                if let Some(s) = doc.as_str(v) {
                    rec.approach = s;
                }
            }
            _ => {}
        });
        out.push(rec);
    });
}

// ===========================================================================
// Backend 2: Zero-Tape Fast Direct Streaming Extractor (`extract_direct`)
// ===========================================================================

/// High-speed zero-tape cursor over validated UTF-8 `PaddedBytes`.
/// - Zero double-lexing on map values!
/// - Fast inline scalar path for short tokens (1–12 bytes) + AVX2 `skip_balanced_braces` at 10+ GB/s!
struct DirectCursor<'a> {
    padded: &'a [u8],
    len: usize,
    pos: usize,
}

impl<'a> DirectCursor<'a> {
    #[inline]
    fn new(padded: &'a [u8], start: usize, end: usize) -> Self {
        Self {
            padded,
            len: end,
            pos: start,
        }
    }

    #[inline(always)]
    fn skip_ws(&mut self) {
        self.pos = skip_ws(self.padded, self.pos, self.len);
    }

    #[inline(always)]
    fn peek(&self) -> Option<u8> {
        if self.pos < self.len {
            Some(self.padded[self.pos])
        } else {
            None
        }
    }

    /// Ultra-fast atom scan: inline scalar fast path for short ASCII tokens (avoids per-token
    /// SIMD dispatch call on 1–12 byte keys/numbers), falling back to AVX2 on long strings.
    #[inline(always)]
    fn next_atom(&mut self) -> Option<(&'a [u8], bool)> {
        self.skip_ws();
        let b = self.peek()?;
        if b == b'"' {
            let s = self.pos + 1;
            let e = scan_quoted_end(self.padded, s, self.len)?;
            self.pos = e + 1;
            Some((&self.padded[s..e], true))
        } else {
            let s = self.pos;
            let mut p = s;
            let lim = self.len.min(s + 16);
            while p < lim {
                let c = self.padded[p];
                if c >= 0x80 || !ASCII_UNQUOTED_OK[c as usize] {
                    break;
                }
                p += 1;
            }
            if p == lim && p < self.len {
                p = scan_unquoted_end(self.padded, p, self.len);
            } else if p < self.len && self.padded[p] >= 0x80 {
                p = scan_unquoted_end(self.padded, p, self.len);
            }
            if p == s {
                return None;
            }
            self.pos = p;
            Some((&self.padded[s..p], false))
        }
    }

    #[inline]
    fn is_brace_block_map(&self) -> bool {
        if self.pos >= self.len || self.padded[self.pos] != b'{' {
            return false;
        }
        let mut p = skip_ws(self.padded, self.pos + 1, self.len);
        if p >= self.len {
            return false;
        }
        let b = self.padded[p];
        if b == b'}' || b == b'{' {
            return false;
        }
        if b == b'"' {
            let Some(e) = scan_quoted_end(self.padded, p + 1, self.len) else {
                return false;
            };
            p = e + 1;
        } else {
            let mut e = p;
            while e < self.len && self.padded[e] < 0x80 && ASCII_UNQUOTED_OK[self.padded[e] as usize]
            {
                e += 1;
            }
            if e < self.len && self.padded[e] >= 0x80 {
                e = scan_unquoted_end(self.padded, e, self.len);
            }
            if e == p {
                return false;
            }
            p = e;
        }
        p = skip_ws(self.padded, p, self.len);
        p < self.len && self.padded[p] == b'='
    }

    #[inline]
    fn skip_list_item(&mut self) {
        self.skip_ws();
        let Some(b) = self.peek() else { return };
        if b == b'}' {
            return;
        }
        if b == b'{' {
            self.pos += 1;
            self.pos = skip_balanced_braces(self.padded, self.pos, self.len).unwrap_or(self.len);
            return;
        }
        if let Some((tok, quoted)) = self.next_atom() {
            if !quoted && (tok == b"rgb" || tok == b"hsv") {
                let after = skip_ws(self.padded, self.pos, self.len);
                if after < self.len && self.padded[after] == b'{' {
                    if let Some(end_brace) = skip_balanced_braces(self.padded, after + 1, self.len)
                    {
                        self.pos = end_brace;
                        return;
                    }
                }
            }
        } else {
            self.pos += 1;
        }
    }

    #[inline]
    fn skip_value(&mut self) {
        self.skip_ws();
        let Some(b) = self.peek() else { return };
        if b == b'}' {
            return;
        }
        if b == b'{' {
            self.pos += 1;
            self.pos = skip_balanced_braces(self.padded, self.pos, self.len).unwrap_or(self.len);
            return;
        }
        let saved = self.pos;
        if let Some((tok, quoted)) = self.next_atom() {
            let after = skip_ws(self.padded, self.pos, self.len);
            if after < self.len && self.padded[after] == b'=' {
                self.pos = saved;
                return;
            }
            if !quoted
                && (tok == b"rgb" || tok == b"hsv")
                && after < self.len
                && self.padded[after] == b'{'
            {
                if let Some(end_brace) = skip_balanced_braces(self.padded, after + 1, self.len) {
                    self.pos = end_brace;
                    return;
                }
            }
            self.pos = after;
        } else {
            self.pos += 1;
        }
    }

    /// Single-pass map entry iterator: NEVER lexes values twice!
    /// When the callback ignores a key (`self.pos == val_start`), `skip_value()` skips it in one
    /// shot (10+ GB/s for `{...}` blocks, and automatically rewinds if it hits a valueless key!).
    /// When the callback DOES read a scalar value, we only check for a following `=` if the
    /// callback's read landed right before `=` (rare valueless key on a known key).
    #[inline]
    fn for_each_map_entry<F>(&mut self, is_root: bool, mut f: F)
    where
        F: FnMut(&'a [u8], &mut Self),
    {
        loop {
            self.skip_ws();
            let Some(b) = self.peek() else { break };
            if b == b'}' {
                if !is_root {
                    self.pos += 1;
                }
                break;
            }
            let Some((key, _)) = self.next_atom() else {
                if !is_root {
                    self.pos =
                        skip_balanced_braces(self.padded, self.pos, self.len).unwrap_or(self.len);
                }
                break;
            };
            // Fast path: '=' immediately follows key 99.9% of the time!
            if self.pos >= self.len || self.padded[self.pos] != b'=' {
                self.skip_ws();
                if self.peek() != Some(b'=') {
                    if !is_root {
                        self.pos = skip_balanced_braces(self.padded, self.pos, self.len)
                            .unwrap_or(self.len);
                    }
                    break;
                }
            }
            self.pos += 1; // consume '='
            if self.pos < self.len && is_ascii_ws(self.padded[self.pos]) {
                self.skip_ws();
            }
            if matches!(self.peek(), None | Some(b'}')) {
                continue;
            }
            let val_start = self.pos;
            f(key, self);
            if self.pos == val_start {
                self.skip_value();
            } else {
                // Guard rare valueless key on a matched key (e.g. `event_id= scope={...}`):
                // if the byte after the consumed scalar is `=`, rewind to `val_start`!
                let after = skip_ws(self.padded, self.pos, self.len);
                if after < self.len && self.padded[after] == b'=' && self.padded[val_start] != b'{'
                {
                    self.pos = val_start;
                }
            }
        }
    }

    #[inline]
    fn enter_map<F>(&mut self, f: F)
    where
        F: FnMut(&'a [u8], &mut Self),
    {
        self.skip_ws();
        if self.is_brace_block_map() {
            self.pos += 1;
            self.for_each_map_entry(false, f);
        } else {
            self.skip_value();
        }
    }

    #[inline]
    fn enter_list_or_single<F>(&mut self, mut f: F)
    where
        F: FnMut(&mut Self),
    {
        self.skip_ws();
        if self.peek() == Some(b'{') && !self.is_brace_block_map() {
            self.pos += 1;
            loop {
                self.skip_ws();
                match self.peek() {
                    None => break,
                    Some(b'}') => {
                        self.pos += 1;
                        break;
                    }
                    Some(_) => {
                        let start = self.pos;
                        f(self);
                        if self.pos == start {
                            self.skip_list_item();
                        }
                    }
                }
            }
        } else {
            let start = self.pos;
            f(self);
            if self.pos == start {
                self.skip_value();
            }
        }
    }

    #[inline]
    fn read_i64(&mut self) -> Option<i64> {
        self.skip_ws();
        if self.peek() == Some(b'{') {
            self.skip_value();
            return None;
        }
        let (tok, quoted) = self.next_atom()?;
        if quoted {
            None
        } else {
            parse_i64_ascii(tok)
        }
    }

    #[inline]
    fn read_ref_id(&mut self) -> Option<i64> {
        self.skip_ws();
        if self.peek() == Some(b'{') {
            let mut out = None;
            self.enter_map(|k, c| {
                if k == b"reference" {
                    out = c.read_i64();
                }
            });
            out
        } else {
            self.read_i64()
        }
    }

    #[inline]
    fn read_f64(&mut self) -> Option<f64> {
        self.skip_ws();
        if self.peek() == Some(b'{') {
            self.skip_value();
            return None;
        }
        let (tok, quoted) = self.next_atom()?;
        if quoted {
            None
        } else {
            parse_f64_ascii(tok)
        }
    }

    #[inline]
    fn read_str(&mut self) -> Option<&'a str> {
        self.skip_ws();
        if self.peek() == Some(b'{') {
            self.skip_value();
            return None;
        }
        let (tok, _quoted) = self.next_atom()?;
        // SAFETY: Entire buffer validated as UTF-8 up front.
        Some(unsafe { std::str::from_utf8_unchecked(tok) })
    }

    #[inline]
    fn read_name(&mut self) -> &'a str {
        self.skip_ws();
        if self.peek() == Some(b'{') {
            let mut out = "";
            self.enter_map(|k, c| {
                if k == b"key" {
                    if let Some(s) = c.read_str() {
                        out = s;
                    }
                }
            });
            out
        } else {
            self.read_str().unwrap_or("")
        }
    }

    fn read_budget_block(&mut self) -> Vec<(&'a str, Vec<(&'a str, f64)>)> {
        let mut out = Vec::new();
        self.enter_map(|cat, c| {
            let mut items = Vec::new();
            c.enter_map(|res, rc| {
                if let Some(f) = rc.read_f64() {
                    // SAFETY: Validated UTF-8.
                    let rs = unsafe { std::str::from_utf8_unchecked(res) };
                    items.push((rs, f));
                }
            });
            if !items.is_empty() {
                let cs = unsafe { std::str::from_utf8_unchecked(cat) };
                out.push((cs, items));
            }
        });
        out
    }
}

/// Zero-tape single-pass full-scope direct extraction straight from `PaddedBytes`!
pub fn extract_direct<'a>(raw: &'a PaddedBytes) -> Result<ExtractedGamestate<'a>, String> {
    simdutf8::basic::from_utf8(raw.as_bytes())
        .map_err(|e| format!("Invalid UTF-8 in gamestate: {e}"))?;
    let mut gs = ExtractedGamestate::default();
    let mut cur = DirectCursor::new(raw.as_padded(), 0, raw.len());
    extract_direct_root(&mut cur, &mut gs);
    Ok(gs)
}

/// Extract a single top-level section's map body (used for sharded parallel direct extraction!).
fn extract_direct_section_shard<'a>(
    section: &[u8],
    cur: &mut DirectCursor<'a>,
    gs: &mut ExtractedGamestate<'a>,
) {
    match section {
        b"country" => cur.for_each_map_entry(true, |id_b, cc| extract_country_entry(id_b, cc, gs)),
        b"ships" => cur.for_each_map_entry(true, |id_b, sc| extract_ship_entry(id_b, sc, gs)),
        b"fleet" => cur.for_each_map_entry(true, |id_b, fc| extract_fleet_entry(id_b, fc, gs)),
        b"ship_design" => {
            cur.for_each_map_entry(true, |id_b, dc| extract_ship_design_entry(id_b, dc, gs))
        }
        b"pop_groups" => {
            cur.for_each_map_entry(true, |id_b, pc| extract_pop_group_entry(id_b, pc, gs))
        }
        b"colony" => cur.for_each_map_entry(true, |id_b, cc| extract_colony_entry(id_b, cc, gs)),
        b"pop_jobs" => cur.for_each_map_entry(true, |id_b, jc| extract_pop_job_entry(id_b, jc, gs)),
        b"galactic_object" => {
            cur.for_each_map_entry(true, |id_b, sc| extract_system_entry(id_b, sc, gs))
        }
        b"leaders" => cur.for_each_map_entry(true, |id_b, lc| extract_leader_entry(id_b, lc, gs)),
        b"species_db" => {
            cur.for_each_map_entry(true, |id_b, sc| extract_species_entry(id_b, sc, gs))
        }
        b"war" => cur.for_each_map_entry(true, |id_b, wc| extract_war_entry(id_b, wc, gs)),
        b"deposit" => cur.for_each_map_entry(true, |id_b, dc| extract_deposit_entry(id_b, dc, gs)),
        b"buildings" => {
            cur.for_each_map_entry(true, |id_b, bc| extract_building_entry(id_b, bc, gs))
        }
        b"districts" => {
            cur.for_each_map_entry(true, |id_b, dc| extract_district_entry(id_b, dc, gs))
        }
        b"zones" => cur.for_each_map_entry(true, |id_b, zc| extract_zone_entry(id_b, zc, gs)),
        b"pop_factions" => {
            cur.for_each_map_entry(true, |id_b, fc| extract_pop_faction_entry(id_b, fc, gs))
        }
        b"megastructures" => {
            cur.for_each_map_entry(true, |id_b, mc| extract_megastructure_entry(id_b, mc, gs))
        }
        b"bypasses" => cur.for_each_map_entry(true, |id_b, bc| extract_bypass_entry(id_b, bc, gs)),
        b"sectors" => cur.for_each_map_entry(true, |id_b, sc| extract_sector_entry(id_b, sc, gs)),
        b"federation" => {
            cur.for_each_map_entry(true, |id_b, fc| extract_federation_entry(id_b, fc, gs))
        }
        b"first_contacts" => cur.for_each_map_entry(true, |k, sc| {
            if k == b"first_contacts" {
                sc.enter_map(|id_b, ic| extract_direct_story(id_b, ic, &mut gs.first_contacts));
            } else {
                extract_direct_story(k, sc, &mut gs.first_contacts);
            }
        }),
        b"astral_rifts" => cur.for_each_map_entry(true, |k, sc| {
            if k == b"rifts" {
                sc.enter_map(|id_b, ic| extract_direct_story(id_b, ic, &mut gs.astral_rifts));
            } else {
                extract_direct_story(k, sc, &mut gs.astral_rifts);
            }
        }),
        b"archaeological_sites" => cur.for_each_map_entry(true, |k, sc| {
            if k == b"sites" {
                sc.enter_map(|id_b, ic| extract_direct_story(id_b, ic, &mut gs.arch_sites));
            } else {
                extract_direct_story(k, sc, &mut gs.arch_sites);
            }
        }),
        b"situations" => cur.for_each_map_entry(true, |k, sc| {
            if k == b"situations" {
                sc.enter_map(|id_b, ic| extract_direct_situation(id_b, ic, &mut gs.situations));
            } else {
                extract_direct_situation(k, sc, &mut gs.situations);
            }
        }),
        b"spy_networks" => cur.for_each_map_entry(true, |k, sc| {
            if k == b"spy_networks" {
                sc.enter_map(|id_b, ic| extract_direct_spy(id_b, ic, &mut gs.spy_networks));
            } else {
                extract_direct_spy(k, sc, &mut gs.spy_networks);
            }
        }),
        b"espionage_operations" => cur.for_each_map_entry(true, |k, sc| {
            if k == b"operations" {
                sc.enter_map(|id_b, ic| extract_direct_story(id_b, ic, &mut gs.espionage_ops));
            } else {
                extract_direct_story(k, sc, &mut gs.espionage_ops);
            }
        }),
        b"planets" => cur.for_each_map_entry(true, |pk, pc| {
            if pk == b"planet" {
                pc.enter_map(|id_b, pcc| extract_planet_entry(id_b, pcc, gs));
            }
        }),
        b"starbase_mgr" => cur.for_each_map_entry(true, |k, sc| {
            if k == b"starbases" {
                sc.enter_map(|id_b, sbc| extract_starbase_entry(id_b, sbc, gs));
            }
        }),
        // Unread sharded top-level sections (e.g., `army`, `construction`, `storm_influence_fields`):
        // ZERO work! Don't even touch the bytes!
        _ => {}
    }
}

fn extract_direct_root<'a>(cur: &mut DirectCursor<'a>, gs: &mut ExtractedGamestate<'a>) {
    cur.for_each_map_entry(true, |section, c| match section {
        b"date" => {
            if let Some(s) = c.read_str() {
                gs.date = s;
            }
        }
        b"galaxy" => {
            c.enter_map(|k, gc| match k {
                b"name" => gs.galaxy_name = gc.read_name(),
                b"shape" => {
                    if let Some(s) = gc.read_str() {
                        gs.galaxy_shape = s;
                    }
                }
                _ => {}
            });
        }
        b"player" => {
            c.enter_list_or_single(|pc| {
                let mut name = "";
                let mut cid = -1i64;
                pc.enter_map(|k, ic| match k {
                    b"name" => {
                        if let Some(s) = ic.read_str() {
                            name = s;
                        }
                    }
                    b"country" => cid = ic.read_i64().unwrap_or(-1),
                    _ => {}
                });
                if cid >= 0 {
                    gs.players.push((name, cid));
                }
            });
        }
        b"flags" => {
            c.enter_map(|k, _| {
                let s = unsafe { std::str::from_utf8_unchecked(k) };
                gs.global_flags.push(s);
            });
        }
        b"galactic_object" => c.enter_map(|id_b, sc| extract_system_entry(id_b, sc, gs)),
        b"bypasses" => c.enter_map(|id_b, bc| extract_bypass_entry(id_b, bc, gs)),
        b"country" => c.enter_map(|id_b, cc| extract_country_entry(id_b, cc, gs)),
        b"species_db" => c.enter_map(|id_b, sc| extract_species_entry(id_b, sc, gs)),
        b"leaders" => c.enter_map(|id_b, lc| extract_leader_entry(id_b, lc, gs)),
        b"planets" => c.enter_map(|pk, pc| {
            if pk == b"planet" {
                pc.enter_map(|id_b, pcc| extract_planet_entry(id_b, pcc, gs));
            }
        }),
        b"colony" => c.enter_map(|id_b, cc| extract_colony_entry(id_b, cc, gs)),
        b"districts" => c.enter_map(|id_b, dc| extract_district_entry(id_b, dc, gs)),
        b"zones" => c.enter_map(|id_b, zc| extract_zone_entry(id_b, zc, gs)),
        b"buildings" => c.enter_map(|id_b, bc| extract_building_entry(id_b, bc, gs)),
        b"deposit" => c.enter_map(|id_b, dc| extract_deposit_entry(id_b, dc, gs)),
        b"sectors" => c.enter_map(|id_b, sc| extract_sector_entry(id_b, sc, gs)),
        b"ship_design" => c.enter_map(|id_b, dc| extract_ship_design_entry(id_b, dc, gs)),
        b"starbase_mgr" => c.enter_map(|k, sc| {
            if k == b"starbases" {
                sc.enter_map(|id_b, sbc| extract_starbase_entry(id_b, sbc, gs));
            }
        }),
        b"ships" => c.enter_map(|id_b, sc| extract_ship_entry(id_b, sc, gs)),
        b"fleet" => c.enter_map(|id_b, fc| extract_fleet_entry(id_b, fc, gs)),
        b"pop_groups" => c.enter_map(|id_b, pc| extract_pop_group_entry(id_b, pc, gs)),
        b"pop_jobs" => c.enter_map(|id_b, jc| extract_pop_job_entry(id_b, jc, gs)),
        b"pop_factions" => c.enter_map(|id_b, fc| extract_pop_faction_entry(id_b, fc, gs)),
        b"federation" => c.enter_map(|id_b, fc| extract_federation_entry(id_b, fc, gs)),
        b"galactic_community" => c.enter_map(|k, fc| match k {
            b"members" => fc.enter_list_or_single(|ic| {
                if let Some(i) = ic.read_i64() {
                    gs.galactic_community_members.push(i);
                }
            }),
            b"council" => fc.enter_list_or_single(|ic| {
                if let Some(i) = ic.read_i64() {
                    gs.galactic_community_council.push(i);
                }
            }),
            _ => {}
        }),
        b"resolution" => c.enter_map(|id_b, rc| {
            if let Some(id) = parse_i64_ascii(id_b) {
                rc.enter_map(|k, fc| {
                    if k == b"type" {
                        if let Some(s) = fc.read_str() {
                            gs.resolutions.push((id, s));
                        }
                    }
                });
            }
        }),
        b"market" => c.enter_map(|k, fc| {
            if k == b"fluctuation" {
                fc.enter_map(|res, rc| {
                    if let Some(f) = rc.read_f64() {
                        let rs = unsafe { std::str::from_utf8_unchecked(res) };
                        gs.market_fluctuations.push((rs, f));
                    }
                });
            }
        }),
        b"agreements" => c.enter_map(|k, ac| {
            if k == b"agreements" {
                ac.enter_map(|id_b, ic| {
                    if let Some(id) = parse_i64_ascii(id_b) {
                        let mut rec = AgreementRec {
                            id,
                            ..Default::default()
                        };
                        ic.enter_map(|ak, av| match ak {
                            b"owner" => rec.owner = av.read_i64(),
                            b"target" => rec.target = av.read_i64(),
                            b"preset" => {
                                if let Some(s) = av.read_str() {
                                    rec.preset = s;
                                }
                            }
                            _ => {}
                        });
                        gs.agreements.push(rec);
                    }
                });
            }
        }),
        b"trade_deal" => c.enter_map(|id_b, tc| {
            if let Some(id) = parse_i64_ascii(id_b) {
                let mut rec = TradeDealRec {
                    id,
                    ..Default::default()
                };
                tc.enter_map(|k, fc| match k {
                    b"first" => rec.first = fc.read_i64(),
                    b"second" => rec.second = fc.read_i64(),
                    b"first_gives" | b"second_gives" => fc.enter_map(|gk, _| {
                        if gk == b"sensor_link" {
                            rec.has_sensor_link = true;
                        }
                    }),
                    _ => {}
                });
                gs.trade_deals.push(rec);
            }
        }),
        b"truce" => c.enter_map(|_, tc| {
            if tc.is_brace_block_map() {
                let mut rec = TruceRec::default();
                tc.enter_map(|k, fc| match k {
                    b"country" => {
                        if rec.country_a.is_none() {
                            rec.country_a = fc.read_i64();
                        } else {
                            rec.country_b = fc.read_i64();
                        }
                    }
                    b"date" => {
                        if let Some(s) = fc.read_str() {
                            rec.end_date = s;
                        }
                    }
                    _ => {}
                });
                gs.truces.push(rec);
            }
        }),
        b"council_positions" => c.enter_map(|id_b, cc| {
            if let Some(id) = parse_i64_ascii(id_b) {
                let mut rec = CouncilPosRec {
                    id,
                    ..Default::default()
                };
                cc.enter_map(|k, fc| match k {
                    b"type" => {
                        if let Some(s) = fc.read_str() {
                            rec.ptype = s;
                        }
                    }
                    b"country" => rec.country = fc.read_i64(),
                    b"leader" => rec.leader = fc.read_i64(),
                    _ => {}
                });
                gs.council_positions.push(rec);
            }
        }),
        b"war" => c.enter_map(|id_b, wc| extract_war_entry(id_b, wc, gs)),
        b"archaeological_sites" => extract_direct_stories_wrapper(c, b"sites", &mut gs.arch_sites),
        b"astral_rifts" => extract_direct_stories_wrapper(c, b"rifts", &mut gs.astral_rifts),
        b"first_contacts" => {
            extract_direct_stories_wrapper(c, b"first_contacts", &mut gs.first_contacts)
        }
        b"situations" => c.enter_map(|k, sc| {
            if k == b"situations" {
                sc.enter_map(|id_b, ic| extract_direct_situation(id_b, ic, &mut gs.situations));
            } else {
                extract_direct_situation(k, sc, &mut gs.situations);
            }
        }),
        b"spy_networks" => c.enter_map(|k, sc| {
            if k == b"spy_networks" {
                sc.enter_map(|id_b, ic| extract_direct_spy(id_b, ic, &mut gs.spy_networks));
            } else {
                extract_direct_spy(k, sc, &mut gs.spy_networks);
            }
        }),
        b"espionage_operations" => {
            extract_direct_stories_wrapper(c, b"operations", &mut gs.espionage_ops)
        }
        b"megastructures" => c.enter_map(|id_b, mc| extract_megastructure_entry(id_b, mc, gs)),
        _ => {}
    });
}

// Per-entity direct extractors (shared by single-thread `extract_direct` AND parallel `pipe_direct`!)

fn extract_system_entry<'a>(
    id_b: &'a [u8],
    sc: &mut DirectCursor<'a>,
    gs: &mut ExtractedGamestate<'a>,
) {
    let Some(id) = parse_i64_ascii(id_b) else {
        return;
    };
    if !sc.is_brace_block_map() {
        return;
    }
    let mut rec = SystemRec {
        id,
        ..Default::default()
    };
    sc.enter_map(|k, fc| match k {
        b"name" => rec.name = fc.read_name(),
        b"star_class" => {
            if let Some(s) = fc.read_str() {
                rec.star_class = s;
            }
        }
        b"coordinate" => fc.enter_map(|ck, cc| match ck {
            b"x" => rec.x = cc.read_f64().unwrap_or(0.0),
            b"y" => rec.y = cc.read_f64().unwrap_or(0.0),
            _ => {}
        }),
        b"hyperlane" => fc.enter_list_or_single(|hc| {
            hc.enter_map(|hk, hfc| {
                if hk == b"to" {
                    if let Some(to) = hfc.read_i64() {
                        rec.hyperlanes.push(to);
                    }
                }
            });
        }),
        b"starbases" => fc.enter_list_or_single(|ic| {
            if let Some(i) = ic.read_i64() {
                rec.starbases.push(i);
            }
        }),
        b"planet" => fc.enter_list_or_single(|ic| {
            if let Some(i) = ic.read_i64() {
                rec.planets.push(i);
            }
        }),
        b"bypasses" => fc.enter_list_or_single(|ic| {
            if let Some(i) = ic.read_i64() {
                rec.bypasses.push(i);
            }
        }),
        _ => {}
    });
    gs.systems.push(rec);
}

fn extract_bypass_entry<'a>(
    id_b: &'a [u8],
    bc: &mut DirectCursor<'a>,
    gs: &mut ExtractedGamestate<'a>,
) {
    let Some(id) = parse_i64_ascii(id_b) else {
        return;
    };
    if !bc.is_brace_block_map() {
        return;
    }
    let mut rec = BypassRec {
        id,
        ..Default::default()
    };
    bc.enter_map(|k, fc| match k {
        b"type" => {
            if let Some(s) = fc.read_str() {
                rec.btype = s;
            }
        }
        b"active" => rec.active = fc.read_str() == Some("yes"),
        b"linked_to" => fc.enter_list_or_single(|ic| {
            if let Some(i) = ic.read_i64() {
                rec.linked_to.push(i);
            }
        }),
        _ => {}
    });
    gs.bypasses.push(rec);
}

fn extract_country_entry<'a>(
    id_b: &'a [u8],
    cc: &mut DirectCursor<'a>,
    gs: &mut ExtractedGamestate<'a>,
) {
    let Some(id) = parse_i64_ascii(id_b) else {
        return;
    };
    if !cc.is_brace_block_map() {
        return;
    }
    let mut rec = CountryRec {
        id,
        ..Default::default()
    };
    cc.enter_map(|k, fc| match k {
        b"name" => rec.name = fc.read_name(),
        b"type" => {
            if let Some(s) = fc.read_str() {
                rec.ctype = s;
            }
        }
        b"graphical_culture" => {
            if let Some(s) = fc.read_str() {
                rec.graphical_culture = s;
            }
        }
        b"personality" => {
            if let Some(s) = fc.read_str() {
                rec.personality = s;
            }
        }
        b"capital" => rec.capital = fc.read_ref_id(),
        b"federation" => rec.federation = fc.read_i64(),
        b"military_power" => rec.military_power = fc.read_f64().unwrap_or(0.0),
        b"economy_power" => rec.economy_power = fc.read_f64().unwrap_or(0.0),
        b"tech_power" => rec.tech_power = fc.read_f64().unwrap_or(0.0),
        b"victory_score" => rec.victory_score = fc.read_f64().unwrap_or(0.0),
        b"victory_rank" => rec.victory_rank = fc.read_i64().unwrap_or(0),
        b"fleet_size" => rec.fleet_size = fc.read_f64().unwrap_or(0.0),
        b"empire_size" => rec.empire_size = fc.read_i64().unwrap_or(0),
        b"num_sapient_pops" => rec.num_sapient_pops = fc.read_i64().unwrap_or(0),
        b"num_owned_planets" => rec.num_owned_planets = fc.read_i64().unwrap_or(0),
        b"government" => fc.enter_map(|gk, gc| match gk {
            b"type" => {
                if let Some(s) = gc.read_str() {
                    rec.authority = s;
                }
            }
            b"origin" => {
                if let Some(s) = gc.read_str() {
                    rec.origin = s;
                }
            }
            b"civics" => gc.enter_list_or_single(|ic| {
                if let Some(s) = ic.read_str() {
                    rec.civics.push(s);
                }
            }),
            _ => {}
        }),
        b"ethos" => fc.enter_map(|ek, ec| {
            if ek == b"ethic" {
                ec.enter_list_or_single(|ic| {
                    if let Some(s) = ic.read_str() {
                        rec.ethos.push(s);
                    }
                });
            }
        }),
        b"owned_planets" => fc.enter_list_or_single(|ic| {
            if let Some(i) = ic.read_ref_id() {
                rec.owned_planets.push(i);
            }
        }),
        b"fleets_manager" => fc.enter_map(|fk, fmc| {
            if fk == b"owned_fleets" {
                fmc.enter_list_or_single(|ec| {
                    ec.enter_map(|ek, ev| {
                        if ek == b"fleet" {
                            if let Some(fid) = ev.read_i64() {
                                rec.owned_fleets.push(fid);
                            }
                        }
                    });
                });
            }
        }),
        b"tech_status" => fc.enter_map(|tk, tc| {
            if tk == b"technology" {
                tc.enter_list_or_single(|_| rec.researched_techs += 1);
            }
        }),
        b"ascension_perks" => fc.enter_list_or_single(|ic| {
            if let Some(s) = ic.read_str() {
                rec.ascension_perks.push(s);
            }
        }),
        b"traditions" => fc.enter_list_or_single(|ic| {
            if let Some(s) = ic.read_str() {
                rec.traditions.push(s);
            }
        }),
        b"relics" => fc.enter_list_or_single(|ic| {
            if let Some(s) = ic.read_str() {
                rec.relics.push(s);
            }
        }),
        b"active_policies" => fc.enter_list_or_single(|pc| {
            let mut pk = "";
            let mut pv = "";
            pc.enter_map(|a, b| match a {
                b"policy" => {
                    if let Some(s) = b.read_str() {
                        pk = s;
                    }
                }
                b"selected" => {
                    if let Some(s) = b.read_str() {
                        pv = s;
                    }
                }
                _ => {}
            });
            if !pk.is_empty() {
                rec.active_policies.push((pk, pv));
            }
        }),
        b"budget" => fc.enter_map(|bk, bc| {
            if bk == b"current_month" {
                bc.enter_map(|mk, mc| match mk {
                    b"balance" => rec.budget_balance = mc.read_budget_block(),
                    b"income" => rec.budget_income = mc.read_budget_block(),
                    b"expenses" => rec.budget_expenses = mc.read_budget_block(),
                    _ => {}
                });
            }
        }),
        b"relations_manager" => fc.enter_map(|rk, rc| {
            if rk == b"relation" {
                rc.enter_list_or_single(|ec| {
                    if !ec.is_brace_block_map() {
                        return;
                    }
                    let mut r = RelationRec::default();
                    ec.enter_map(|k2, v2| match k2 {
                        b"country" => r.target_country = v2.read_i64().unwrap_or(-1),
                        b"opinion" => r.opinion = v2.read_f64().unwrap_or(0.0),
                        b"trust" => r.trust = v2.read_f64().unwrap_or(0.0),
                        b"borders_closed" => r.borders_closed = v2.read_str() == Some("yes"),
                        b"communications" => r.has_communications = v2.read_str() == Some("yes"),
                        b"alliance" => r.alliance = v2.read_str() == Some("yes"),
                        b"defensive_pact" => r.defensive_pact = v2.read_str() == Some("yes"),
                        b"non_aggression_pact" => {
                            r.non_aggression_pact = v2.read_str() == Some("yes")
                        }
                        b"commercial_pact" => r.commercial_pact = v2.read_str() == Some("yes"),
                        b"research_agreement" => {
                            r.research_agreement = v2.read_str() == Some("yes")
                        }
                        b"migration_access" => r.migration_access = v2.read_str() == Some("yes"),
                        b"truce" => {
                            if let Some(s) = v2.read_str() {
                                r.truce_end = s;
                            }
                        }
                        _ => {}
                    });
                    rec.relations.push(r);
                });
            }
        }),
        b"crisis_progression" => fc.enter_map(|ck, cv| {
            if ck == b"level" {
                rec.crisis_level = cv.read_i64().unwrap_or(0);
            }
        }),
        b"flags" => fc.enter_map(|_, _| rec.flags_count += 1),
        _ => {}
    });
    gs.countries.push(rec);
}

fn extract_species_entry<'a>(
    id_b: &'a [u8],
    sc: &mut DirectCursor<'a>,
    gs: &mut ExtractedGamestate<'a>,
) {
    let Some(id) = parse_i64_ascii(id_b) else {
        return;
    };
    if !sc.is_brace_block_map() {
        return;
    }
    let mut rec = SpeciesRec {
        id,
        ..Default::default()
    };
    sc.enter_map(|k, fc| match k {
        b"name" => rec.name = fc.read_name(),
        b"class" => {
            if let Some(s) = fc.read_str() {
                rec.class = s;
            }
        }
        b"home_planet" => rec.home_planet = fc.read_i64(),
        b"traits" => fc.enter_map(|tk, tc| {
            if tk == b"trait" {
                tc.enter_list_or_single(|ic| {
                    if let Some(s) = ic.read_str() {
                        rec.traits.push(s);
                    }
                });
            }
        }),
        _ => {}
    });
    gs.species.push(rec);
}

fn extract_leader_entry<'a>(
    id_b: &'a [u8],
    lc: &mut DirectCursor<'a>,
    gs: &mut ExtractedGamestate<'a>,
) {
    let Some(id) = parse_i64_ascii(id_b) else {
        return;
    };
    if !lc.is_brace_block_map() {
        return;
    }
    let mut rec = LeaderRec {
        id,
        ..Default::default()
    };
    lc.enter_map(|k, fc| match k {
        b"name" => rec.name = fc.read_name(),
        b"class" => {
            if let Some(s) = fc.read_str() {
                rec.class = s;
            }
        }
        b"country" => rec.country = fc.read_i64(),
        b"species_index" => rec.species = fc.read_i64(),
        b"level" => rec.level = fc.read_i64().unwrap_or(0),
        b"age" => rec.age = fc.read_i64().unwrap_or(0),
        b"date" => {
            if let Some(s) = fc.read_str() {
                rec.recruit_date = s;
            }
        }
        b"traits" => fc.enter_list_or_single(|ic| {
            if let Some(s) = ic.read_str() {
                rec.traits.push(s);
            }
        }),
        _ => {}
    });
    gs.leaders.push(rec);
}

fn extract_planet_entry<'a>(
    id_b: &'a [u8],
    pcc: &mut DirectCursor<'a>,
    gs: &mut ExtractedGamestate<'a>,
) {
    let Some(id) = parse_i64_ascii(id_b) else {
        return;
    };
    if !pcc.is_brace_block_map() {
        return;
    }
    let mut rec = PlanetRec {
        id,
        ..Default::default()
    };
    pcc.enter_map(|k, fc| match k {
        b"name" => rec.name = fc.read_name(),
        b"planet_class" => {
            if let Some(s) = fc.read_str() {
                rec.planet_class = s;
            }
        }
        b"planet_size" => rec.planet_size = fc.read_i64().unwrap_or(0),
        b"coordinate" => fc.enter_map(|ck, cv| {
            if ck == b"origin" {
                rec.system_id = cv.read_i64();
            }
        }),
        b"owner" => rec.owner = fc.read_i64(),
        b"controller" => rec.controller = fc.read_i64(),
        b"colony" => rec.colony_id = fc.read_ref_id(),
        b"stability" => rec.stability = fc.read_f64().unwrap_or(0.0),
        b"crime" => rec.crime = fc.read_f64().unwrap_or(0.0),
        b"amenities" => rec.amenities = fc.read_f64().unwrap_or(0.0),
        b"free_housing" => rec.free_housing = fc.read_f64().unwrap_or(0.0),
        b"colonize_date" => {
            if let Some(s) = fc.read_str() {
                rec.colonize_date = s;
            }
        }
        b"deposits" => fc.enter_list_or_single(|ic| {
            if let Some(i) = ic.read_i64() {
                rec.deposits.push(i);
            }
        }),
        b"districts" => fc.enter_list_or_single(|ic| {
            if let Some(i) = ic.read_i64() {
                rec.districts.push(i);
            }
        }),
        b"buildings_cache" => fc.enter_list_or_single(|ic| {
            if let Some(i) = ic.read_i64() {
                rec.buildings_cache.push(i);
            }
        }),
        b"modifier" => fc.enter_list_or_single(|mc| {
            mc.enter_map(|mk, mv| {
                if mk == b"modifier" {
                    if let Some(s) = mv.read_str() {
                        rec.modifiers.push(s);
                    }
                }
            });
        }),
        b"anomaly" => rec.has_anomaly = true,
        _ => {}
    });
    gs.planets.push(rec);
}

fn extract_colony_entry<'a>(
    id_b: &'a [u8],
    cc: &mut DirectCursor<'a>,
    gs: &mut ExtractedGamestate<'a>,
) {
    let Some(id) = parse_i64_ascii(id_b) else {
        return;
    };
    if !cc.is_brace_block_map() {
        return;
    }
    let mut rec = ColonyRec {
        id,
        ..Default::default()
    };
    cc.enter_map(|k, fc| match k {
        b"carrier" => fc.enter_map(|ck, cv| match ck {
            b"type" => {
                if let Some(s) = cv.read_str() {
                    rec.carrier_type = s;
                }
            }
            b"reference" => rec.carrier_ref = cv.read_i64(),
            _ => {}
        }),
        b"owner" => rec.owner = fc.read_i64(),
        b"stability" => rec.stability = fc.read_f64().unwrap_or(0.0),
        b"crime" => rec.crime = fc.read_f64().unwrap_or(0.0),
        b"amenities" => rec.amenities = fc.read_f64().unwrap_or(0.0),
        b"free_housing" => rec.free_housing = fc.read_f64().unwrap_or(0.0),
        b"colonize_date" => {
            if let Some(s) = fc.read_str() {
                rec.colonize_date = s;
            }
        }
        b"districts" => fc.enter_list_or_single(|ic| {
            if let Some(i) = ic.read_i64() {
                rec.districts.push(i);
            }
        }),
        b"buildings_cache" => fc.enter_list_or_single(|ic| {
            if let Some(i) = ic.read_i64() {
                rec.buildings_cache.push(i);
            }
        }),
        _ => {}
    });
    gs.colonies.push(rec);
}

fn extract_district_entry<'a>(
    id_b: &'a [u8],
    dc: &mut DirectCursor<'a>,
    gs: &mut ExtractedGamestate<'a>,
) {
    if let Some(id) = parse_i64_ascii(id_b) {
        let mut dtype = "";
        let mut level = 1i32;
        dc.enter_map(|k, fc| match k {
            b"type" => {
                if let Some(s) = fc.read_str() {
                    dtype = s;
                }
            }
            b"level" => {
                if let Some(l) = fc.read_i64() {
                    level = l as i32;
                }
            }
            _ => {}
        });
        if !dtype.is_empty() {
            gs.districts.insert(id, (dtype, level));
        }
    }
}

fn extract_zone_entry<'a>(
    id_b: &'a [u8],
    zc: &mut DirectCursor<'a>,
    gs: &mut ExtractedGamestate<'a>,
) {
    if let Some(id) = parse_i64_ascii(id_b) {
        zc.enter_map(|k, fc| {
            if k == b"buildings" {
                let mut blds = Vec::new();
                fc.enter_list_or_single(|ic| {
                    if let Some(bid) = ic.read_i64() {
                        blds.push(bid);
                    }
                });
                gs.zones.insert(id, blds);
            }
        });
    }
}

fn extract_building_entry<'a>(
    id_b: &'a [u8],
    bc: &mut DirectCursor<'a>,
    gs: &mut ExtractedGamestate<'a>,
) {
    if let Some(id) = parse_i64_ascii(id_b) {
        bc.enter_map(|k, fc| {
            if k == b"type" {
                if let Some(s) = fc.read_str() {
                    gs.buildings.insert(id, s);
                }
            }
        });
    }
}

fn extract_deposit_entry<'a>(
    id_b: &'a [u8],
    dc: &mut DirectCursor<'a>,
    gs: &mut ExtractedGamestate<'a>,
) {
    if let Some(id) = parse_i64_ascii(id_b) {
        dc.enter_map(|k, fc| {
            if k == b"type" {
                if let Some(s) = fc.read_str() {
                    gs.deposits.insert(id, s);
                }
            }
        });
    }
}

fn extract_sector_entry<'a>(
    id_b: &'a [u8],
    sc: &mut DirectCursor<'a>,
    gs: &mut ExtractedGamestate<'a>,
) {
    let Some(id) = parse_i64_ascii(id_b) else {
        return;
    };
    if !sc.is_brace_block_map() {
        return;
    }
    let mut rec = SectorRec {
        id,
        ..Default::default()
    };
    sc.enter_map(|k, fc| match k {
        b"name" => rec.name = fc.read_name(),
        b"owner" => rec.owner = fc.read_i64(),
        b"local_capital" => rec.local_capital = fc.read_ref_id(),
        b"systems" => fc.enter_list_or_single(|ic| {
            if let Some(i) = ic.read_i64() {
                rec.systems.push(i);
            }
        }),
        _ => {}
    });
    gs.sectors.push(rec);
}

fn extract_ship_design_entry<'a>(
    id_b: &'a [u8],
    dc: &mut DirectCursor<'a>,
    gs: &mut ExtractedGamestate<'a>,
) {
    let Some(id) = parse_i64_ascii(id_b) else {
        return;
    };
    if !dc.is_brace_block_map() {
        return;
    }
    let mut sizes = Vec::new();
    dc.enter_map(|k, fc| {
        if k == b"growth_stages" {
            fc.enter_list_or_single(|sc| {
                sc.enter_map(|sk, sv| {
                    if sk == b"ship_size" {
                        if let Some(s) = sv.read_str() {
                            sizes.push(s);
                        }
                    }
                });
            });
        }
    });
    if !sizes.is_empty() {
        gs.ship_designs.insert(id, sizes);
    }
}

fn extract_starbase_entry<'a>(
    id_b: &'a [u8],
    sbc: &mut DirectCursor<'a>,
    gs: &mut ExtractedGamestate<'a>,
) {
    let Some(id) = parse_i64_ascii(id_b) else {
        return;
    };
    if !sbc.is_brace_block_map() {
        return;
    }
    let mut rec = StarbaseRec {
        id,
        ..Default::default()
    };
    sbc.enter_map(|fk, fv| match fk {
        b"station" => rec.station_ship = fv.read_i64(),
        b"level" => {
            if let Some(s) = fv.read_str() {
                rec.level = s;
            }
        }
        b"owner" => rec.owner = fv.read_i64(),
        b"system" => rec.system = fv.read_i64(),
        _ => {}
    });
    gs.starbases.insert(id, rec);
}

fn extract_ship_entry<'a>(
    id_b: &'a [u8],
    sc: &mut DirectCursor<'a>,
    gs: &mut ExtractedGamestate<'a>,
) {
    let Some(id) = parse_i64_ascii(id_b) else {
        return;
    };
    if !sc.is_brace_block_map() {
        return;
    }
    let mut rec = ShipRec {
        id,
        ..Default::default()
    };
    sc.enter_map(|k, fc| match k {
        b"fleet" => rec.fleet = fc.read_i64(),
        b"ship_design_implementation" => fc.enter_map(|ik, iv| match ik {
            b"design" => rec.design_id = iv.read_ref_id(),
            b"growth_stage" => rec.growth_stage = iv.read_i64().unwrap_or(0) as i32,
            _ => {}
        }),
        b"hitpoints" => rec.hitpoints = fc.read_f64().unwrap_or(0.0),
        b"shield_hitpoints" => rec.shield_hitpoints = fc.read_f64().unwrap_or(0.0),
        b"armor_hitpoints" => rec.armor_hitpoints = fc.read_f64().unwrap_or(0.0),
        b"experience" => rec.experience = fc.read_f64().unwrap_or(0.0),
        b"coordinate" => fc.enter_map(|ck, cv| {
            if ck == b"origin" {
                rec.coord_origin = cv.read_i64();
            }
        }),
        b"colonize_date" => {
            if let Some(s) = fc.read_str() {
                rec.colonize_date = s;
            }
        }
        _ => {}
    });
    gs.ships.push(rec);
}

fn extract_fleet_entry<'a>(
    id_b: &'a [u8],
    fc: &mut DirectCursor<'a>,
    gs: &mut ExtractedGamestate<'a>,
) {
    let Some(id) = parse_i64_ascii(id_b) else {
        return;
    };
    if !fc.is_brace_block_map() {
        return;
    }
    let mut rec = FleetRec {
        id,
        ..Default::default()
    };
    fc.enter_map(|k, ic| match k {
        b"name" => rec.name = ic.read_name(),
        b"owner" => rec.owner = ic.read_i64(),
        b"military_power" => rec.military_power = ic.read_f64().unwrap_or(0.0),
        b"hit_points" => rec.hit_points = ic.read_f64().unwrap_or(0.0),
        b"station" => rec.station = ic.read_str() == Some("yes"),
        b"ships" => ic.enter_list_or_single(|_| rec.ships_count += 1),
        _ => {}
    });
    gs.fleets.push(rec);
}

fn extract_pop_group_entry<'a>(
    id_b: &'a [u8],
    pc: &mut DirectCursor<'a>,
    gs: &mut ExtractedGamestate<'a>,
) {
    let Some(id) = parse_i64_ascii(id_b) else {
        return;
    };
    if !pc.is_brace_block_map() {
        return;
    }
    let mut rec = PopGroupRec {
        id,
        ..Default::default()
    };
    pc.enter_map(|k, fc| match k {
        b"planet" => rec.planet_or_colony = fc.read_ref_id(),
        b"species" => rec.species = fc.read_ref_id(),
        b"category" => {
            if let Some(s) = fc.read_str() {
                rec.category = s;
            }
        }
        b"size" => rec.size = fc.read_i64().unwrap_or(0),
        b"happiness" => rec.happiness = fc.read_f64().unwrap_or(0.0),
        b"crime" => rec.crime = fc.read_f64().unwrap_or(0.0),
        b"power" => rec.power = fc.read_f64().unwrap_or(0.0),
        b"ethos" => {
            let mut names = Vec::new();
            let mut counts = Vec::new();
            fc.enter_map(|ek, ev| match ek {
                b"ethics" => ev.enter_list_or_single(|ic| {
                    if let Some(s) = ic.read_str() {
                        names.push(s);
                    }
                }),
                b"pops" => ev.enter_list_or_single(|ic| {
                    if let Some(i) = ic.read_i64() {
                        counts.push(i);
                    }
                }),
                _ => {}
            });
            for (e, cnt) in names.into_iter().zip(counts) {
                rec.ethics.push((e, cnt));
            }
        }
        b"factions" => {
            let mut ids = Vec::new();
            let mut counts = Vec::new();
            fc.enter_map(|fk, fv| match fk {
                b"objects" => fv.enter_list_or_single(|ic| {
                    if let Some(i) = ic.read_i64() {
                        ids.push(i);
                    }
                }),
                b"pops" => fv.enter_list_or_single(|ic| {
                    if let Some(i) = ic.read_i64() {
                        counts.push(i);
                    }
                }),
                _ => {}
            });
            for (fid, cnt) in ids.into_iter().zip(counts) {
                rec.factions.push((fid, cnt));
            }
        }
        _ => {}
    });
    gs.pop_groups.push(rec);
}

fn extract_pop_job_entry<'a>(
    id_b: &'a [u8],
    jc: &mut DirectCursor<'a>,
    gs: &mut ExtractedGamestate<'a>,
) {
    if let Some(id) = parse_i64_ascii(id_b) {
        let mut jtype = "";
        let mut cat = "";
        jc.enter_map(|k, fc| match k {
            b"type" => {
                if let Some(s) = fc.read_str() {
                    jtype = s;
                }
            }
            b"category" => {
                if let Some(s) = fc.read_str() {
                    cat = s;
                }
            }
            _ => {}
        });
        if !jtype.is_empty() {
            gs.pop_jobs.insert(id, (jtype, cat));
        }
    }
}

fn extract_pop_faction_entry<'a>(
    id_b: &'a [u8],
    fc: &mut DirectCursor<'a>,
    gs: &mut ExtractedGamestate<'a>,
) {
    let Some(id) = parse_i64_ascii(id_b) else {
        return;
    };
    if !fc.is_brace_block_map() {
        return;
    }
    let mut rec = PopFactionRec {
        id,
        ..Default::default()
    };
    fc.enter_map(|k, ic| match k {
        b"name" => rec.name = ic.read_name(),
        b"type" => {
            if let Some(s) = ic.read_str() {
                rec.ftype = s;
            }
        }
        b"country" => rec.country = ic.read_i64(),
        b"leader" => rec.leader = ic.read_i64(),
        b"support" => rec.support = ic.read_f64().unwrap_or(0.0),
        b"faction_approval" => rec.approval = ic.read_f64().unwrap_or(0.0),
        _ => {}
    });
    gs.pop_factions.push(rec);
}

fn extract_federation_entry<'a>(
    id_b: &'a [u8],
    fc: &mut DirectCursor<'a>,
    gs: &mut ExtractedGamestate<'a>,
) {
    let Some(id) = parse_i64_ascii(id_b) else {
        return;
    };
    if !fc.is_brace_block_map() {
        return;
    }
    let mut rec = FederationRec {
        id,
        ..Default::default()
    };
    fc.enter_map(|k, ic| match k {
        b"name" => rec.name = ic.read_name(),
        b"federation_progression" => ic.enter_map(|pk, pv| match pk {
            b"federation_type" => {
                if let Some(s) = pv.read_str() {
                    rec.ftype = s;
                }
            }
            b"levels" => rec.level = pv.read_i64().unwrap_or(0),
            b"experience" => rec.experience = pv.read_f64().unwrap_or(0.0),
            b"cohesion" => rec.cohesion = pv.read_f64().unwrap_or(0.0),
            _ => {}
        }),
        b"leader" => rec.leader = ic.read_i64(),
        b"members" => ic.enter_list_or_single(|mc| {
            if let Some(i) = mc.read_i64() {
                rec.members.push(i);
            }
        }),
        _ => {}
    });
    gs.federations.push(rec);
}

fn extract_war_entry<'a>(
    id_b: &'a [u8],
    wc: &mut DirectCursor<'a>,
    gs: &mut ExtractedGamestate<'a>,
) {
    let Some(id) = parse_i64_ascii(id_b) else {
        return;
    };
    if !wc.is_brace_block_map() {
        return;
    }
    let mut rec = WarRec {
        id,
        ..Default::default()
    };
    wc.enter_map(|k, fc| match k {
        b"name" => rec.name = fc.read_name(),
        b"start_date" => {
            if let Some(s) = fc.read_str() {
                rec.start_date = s;
            }
        }
        b"attackers" => fc.enter_list_or_single(|pc| {
            pc.enter_map(|pk, pv| {
                if pk == b"country" {
                    if let Some(cid) = pv.read_i64() {
                        rec.attackers.push(cid);
                    }
                }
            });
        }),
        b"defenders" => fc.enter_list_or_single(|pc| {
            pc.enter_map(|pk, pv| {
                if pk == b"country" {
                    if let Some(cid) = pv.read_i64() {
                        rec.defenders.push(cid);
                    }
                }
            });
        }),
        b"attacker_war_exhaustion" => rec.attacker_war_exhaustion = fc.read_f64().unwrap_or(0.0),
        b"defender_war_exhaustion" => rec.defender_war_exhaustion = fc.read_f64().unwrap_or(0.0),
        b"battles" => fc.enter_list_or_single(|_| rec.battles_count += 1),
        _ => {}
    });
    gs.wars.push(rec);
}

fn extract_megastructure_entry<'a>(
    id_b: &'a [u8],
    mc: &mut DirectCursor<'a>,
    gs: &mut ExtractedGamestate<'a>,
) {
    if let Some(id) = parse_i64_ascii(id_b) {
        let mut rec = MegastructureRec {
            id,
            ..Default::default()
        };
        mc.enter_map(|k, fc| match k {
            b"type" => {
                if let Some(s) = fc.read_str() {
                    rec.mtype = s;
                }
            }
            b"owner" => rec.owner = fc.read_i64(),
            b"planet" => rec.planet = fc.read_i64(),
            b"coordinate" => fc.enter_map(|ck, cv| {
                if ck == b"origin" {
                    rec.system = cv.read_i64();
                }
            }),
            _ => {}
        });
        gs.megastructures.push(rec);
    }
}

fn extract_direct_stories_wrapper<'a>(
    cur: &mut DirectCursor<'a>,
    inner_key: &[u8],
    out: &mut Vec<StoryRec<'a>>,
) {
    cur.enter_map(|k, sc| {
        if k == inner_key {
            sc.enter_map(|id_b, ic| extract_direct_story(id_b, ic, out));
        } else {
            extract_direct_story(k, sc, out);
        }
    });
}

fn extract_direct_story<'a>(
    id_b: &'a [u8],
    cur: &mut DirectCursor<'a>,
    out: &mut Vec<StoryRec<'a>>,
) {
    let Some(id) = parse_i64_ascii(id_b) else {
        return;
    };
    if !cur.is_brace_block_map() {
        return;
    }
    let mut rec = StoryRec {
        id,
        ..Default::default()
    };
    cur.enter_map(|k, fc| match k {
        b"type" => {
            if let Some(s) = fc.read_str() {
                rec.stype = s;
            }
        }
        b"stage" | b"current_stage" => rec.stage = fc.read_i64().unwrap_or(0),
        b"owner" => rec.owner = fc.read_i64(),
        b"target" | b"planet" => rec.target = fc.read_i64(),
        _ => {}
    });
    out.push(rec);
}

fn extract_direct_situation<'a>(
    id_b: &'a [u8],
    cur: &mut DirectCursor<'a>,
    out: &mut Vec<SituationRec<'a>>,
) {
    let Some(id) = parse_i64_ascii(id_b) else {
        return;
    };
    if !cur.is_brace_block_map() {
        return;
    }
    let mut rec = SituationRec {
        id,
        ..Default::default()
    };
    cur.enter_map(|k, fc| match k {
        b"type" => {
            if let Some(s) = fc.read_str() {
                rec.stype = s;
            }
        }
        b"owner" => rec.owner = fc.read_i64(),
        b"progress" => rec.progress = fc.read_f64().unwrap_or(0.0),
        b"approach" => {
            if let Some(s) = fc.read_str() {
                rec.approach = s;
            }
        }
        _ => {}
    });
    out.push(rec);
}

fn extract_direct_spy<'a>(
    id_b: &'a [u8],
    cur: &mut DirectCursor<'a>,
    out: &mut Vec<SpyNetworkRec>,
) {
    let Some(id) = parse_i64_ascii(id_b) else {
        return;
    };
    if !cur.is_brace_block_map() {
        return;
    }
    let mut rec = SpyNetworkRec {
        id,
        ..Default::default()
    };
    cur.enter_map(|k, fc| match k {
        b"owner" => rec.owner = fc.read_i64(),
        b"target" => rec.target = fc.read_i64(),
        b"infiltration" => rec.infiltration = fc.read_f64().unwrap_or(0.0),
        _ => {}
    });
    out.push(rec);
}

// ===========================================================================
// Backend 3: Overlapped Streaming Inflate + Parallel Zero-Tape Direct Extraction!
// (`unzip_and_extract_pipeline_direct`)
// ===========================================================================

#[derive(Clone, Copy)]
struct SharedRawPtr {
    ptr: *const u8,
    padded_len: usize,
}
unsafe impl Send for SharedRawPtr {}
unsafe impl Sync for SharedRawPtr {}

impl SharedRawPtr {
    #[inline]
    unsafe fn as_static_padded(&self) -> &'static [u8] {
        std::slice::from_raw_parts(self.ptr, self.padded_len)
    }
}

enum DirectShardTarget {
    Root,
    Section { key_off: usize, key_len: usize },
}

struct DirectShardTask {
    target: DirectShardTarget,
    start: usize,
    end: usize,
}

struct DirectWorkQueue {
    tasks: Vec<DirectShardTask>,
    closed: bool,
}

/// Lightweight streaming depth-0/depth-1 boundary scanner tailored for direct extraction.
struct DirectBoundaryScanner {
    depth: u32,
    in_str: bool,
    escaped: bool,
    cur_root_start: usize,
    sec_entry_start: usize,
    sec_key_off: usize,
    sec_key_len: usize,
    sec_brace_pos: usize,
    sec_is_map: Option<bool>,
    sec_split_started: bool,
    sec_sub_start: usize,
    delayed: Vec<DirectShardTask>,
    shard_target: usize,
}

impl DirectBoundaryScanner {
    fn new(shard_target: usize) -> Self {
        Self {
            depth: 0,
            in_str: false,
            escaped: false,
            cur_root_start: 0,
            sec_entry_start: 0,
            sec_key_off: 0,
            sec_key_len: 0,
            sec_brace_pos: 0,
            sec_is_map: None,
            sec_split_started: false,
            sec_sub_start: 0,
            delayed: Vec::new(),
            shard_target,
        }
    }

    fn detect_key(buf: &[u8], brace_pos: usize, min_pos: usize) -> Option<(usize, usize, usize)> {
        let mut p = brace_pos;
        while p > min_pos && is_ascii_ws(buf[p - 1]) {
            p -= 1;
        }
        if p <= min_pos || buf[p - 1] != b'=' {
            return None;
        }
        p -= 1;
        while p > min_pos && is_ascii_ws(buf[p - 1]) {
            p -= 1;
        }
        if p <= min_pos {
            return None;
        }
        if buf[p - 1] == b'"' {
            let key_end = p - 1;
            let mut k = key_end;
            while k > min_pos {
                k -= 1;
                if buf[k] == b'"' {
                    let mut bs = 0;
                    let mut j = k;
                    while j > min_pos && buf[j - 1] == b'\\' {
                        bs += 1;
                        j -= 1;
                    }
                    if bs % 2 == 0 {
                        return Some((k, k + 1, key_end - (k + 1)));
                    }
                }
            }
            None
        } else {
            let key_end = p;
            let mut k = key_end;
            while k > min_pos && ASCII_UNQUOTED_OK[buf[k - 1] as usize] {
                k -= 1;
            }
            if k < key_end {
                Some((k, k, key_end - k))
            } else {
                None
            }
        }
    }

    fn detect_is_map(buf: &[u8], brace_pos: usize, avail: usize) -> Option<bool> {
        let mut p = brace_pos + 1;
        while p < avail && is_ascii_ws(buf[p]) {
            p += 1;
        }
        if p >= avail {
            return None;
        }
        let b = buf[p];
        if b == b'}' || b == b'{' {
            return Some(false);
        }
        if b == b'"' {
            p += 1;
            while p < avail {
                if buf[p] == b'\\' {
                    p += 2;
                    continue;
                }
                if buf[p] == b'"' {
                    p += 1;
                    break;
                }
                p += 1;
            }
            if p >= avail {
                return None;
            }
        } else {
            while p < avail && ASCII_UNQUOTED_OK[buf[p] as usize] {
                p += 1;
            }
            if p >= avail {
                return None;
            }
        }
        while p < avail && is_ascii_ws(buf[p]) {
            p += 1;
        }
        if p >= avail {
            return None;
        }
        Some(buf[p] == b'=')
    }

    #[inline(always)]
    fn handle_struct(&mut self, buf: &[u8], p: usize, b: u8, chunk_end: usize) {
        if self.in_str {
            if self.escaped {
                self.escaped = false;
            } else if b == b'\\' {
                self.escaped = true;
            } else if b == b'"' {
                self.in_str = false;
            }
            return;
        }
        match b {
            b'"' => self.in_str = true,
            b'{' => {
                if self.depth == 0 {
                    self.sec_brace_pos = p;
                    self.sec_sub_start = p + 1;
                    self.sec_split_started = false;
                    if let Some((es, ko, kl)) = Self::detect_key(buf, p, self.cur_root_start) {
                        self.sec_entry_start = es;
                        self.sec_key_off = ko;
                        self.sec_key_len = kl;
                        self.sec_is_map = Self::detect_is_map(buf, p, chunk_end);
                    } else {
                        self.sec_key_len = 0;
                        self.sec_is_map = Some(false);
                    }
                }
                self.depth += 1;
            }
            b'}' => {
                if self.depth == 0 {
                    return;
                }
                self.depth -= 1;
                if self.depth == 1 {
                    if self.sec_is_map.is_none() && self.sec_key_len > 0 {
                        self.sec_is_map = Self::detect_is_map(buf, self.sec_brace_pos, chunk_end);
                    }
                    if self.sec_is_map == Some(true)
                        && (p + 1 - self.sec_sub_start) >= self.shard_target
                    {
                        if !self.sec_split_started {
                            if self.sec_entry_start > self.cur_root_start {
                                self.delayed.push(DirectShardTask {
                                    target: DirectShardTarget::Root,
                                    start: self.cur_root_start,
                                    end: self.sec_entry_start,
                                });
                            }
                            self.sec_split_started = true;
                        }
                        self.delayed.push(DirectShardTask {
                            target: DirectShardTarget::Section {
                                key_off: self.sec_key_off,
                                key_len: self.sec_key_len,
                            },
                            start: self.sec_sub_start,
                            end: p + 1,
                        });
                        self.sec_sub_start = p + 1;
                    }
                } else if self.depth == 0 {
                    if self.sec_split_started {
                        if p > self.sec_sub_start {
                            self.delayed.push(DirectShardTask {
                                target: DirectShardTarget::Section {
                                    key_off: self.sec_key_off,
                                    key_len: self.sec_key_len,
                                },
                                start: self.sec_sub_start,
                                end: p,
                            });
                        }
                        self.sec_split_started = false;
                        self.cur_root_start = p + 1;
                    } else if (p + 1 - self.cur_root_start) >= self.shard_target {
                        self.delayed.push(DirectShardTask {
                            target: DirectShardTarget::Root,
                            start: self.cur_root_start,
                            end: p + 1,
                        });
                        self.cur_root_start = p + 1;
                    }
                }
            }
            _ => {}
        }
    }

    fn scan_chunk<F>(&mut self, buf: &[u8], cs: usize, ce: usize, is_final: bool, mut emit: F)
    where
        F: FnMut(DirectShardTask),
    {
        if self.depth >= 1 && self.sec_is_map.is_none() && self.sec_key_len > 0 {
            self.sec_is_map = Self::detect_is_map(buf, self.sec_brace_pos, ce);
        }

        #[cfg(target_arch = "x86_64")]
        let use_avx2 = is_x86_feature_detected!("avx2");
        #[cfg(not(target_arch = "x86_64"))]
        let use_avx2 = false;

        if use_avx2 {
            #[cfg(target_arch = "x86_64")]
            unsafe {
                self.scan_avx2(buf, cs, ce);
            }
        } else {
            self.scan_scalar(buf, cs, ce);
        }

        if is_final && self.cur_root_start < ce {
            self.delayed.push(DirectShardTask {
                target: DirectShardTarget::Root,
                start: self.cur_root_start,
                end: ce,
            });
            self.cur_root_start = ce;
        }

        let mut i = 0;
        while i < self.delayed.len() {
            if is_final || self.delayed[i].end + 64 <= ce {
                emit(self.delayed.remove(i));
            } else {
                i += 1;
            }
        }
    }

    fn scan_scalar(&mut self, buf: &[u8], mut pos: usize, ce: usize) {
        while pos < ce {
            let b = buf[pos];
            if self.escaped {
                self.escaped = false;
                pos += 1;
                continue;
            }
            if b == b'{' || b == b'}' || b == b'"' || b == b'\\' {
                self.handle_struct(buf, pos, b, ce);
            }
            pos += 1;
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    unsafe fn scan_avx2(&mut self, buf: &[u8], mut pos: usize, ce: usize) {
        use core::arch::x86_64::*;
        let ptr = buf.as_ptr();
        let v_lb = _mm256_set1_epi8(b'{' as i8);
        let v_rb = _mm256_set1_epi8(b'}' as i8);
        let v_qt = _mm256_set1_epi8(b'"' as i8);
        let v_bs = _mm256_set1_epi8(b'\\' as i8);

        if self.escaped && pos < ce {
            self.escaped = false;
            pos += 1;
        }
        while pos + 32 <= ce {
            let chunk = _mm256_loadu_si256(ptr.add(pos) as *const __m256i);
            let m = _mm256_or_si256(
                _mm256_or_si256(_mm256_cmpeq_epi8(chunk, v_lb), _mm256_cmpeq_epi8(chunk, v_rb)),
                _mm256_or_si256(_mm256_cmpeq_epi8(chunk, v_qt), _mm256_cmpeq_epi8(chunk, v_bs)),
            );
            let mut mask = _mm256_movemask_epi8(m) as u32;
            if mask == 0 {
                pos += 32;
                continue;
            }
            while mask != 0 {
                let bit = mask.trailing_zeros() as usize;
                let p = pos + bit;
                let b = *ptr.add(p);
                if self.in_str {
                    if b == b'\\' {
                        let nb = bit + 1;
                        if nb < 32 {
                            mask &= !(1u32 << nb);
                            mask &= mask - 1;
                            continue;
                        } else {
                            self.escaped = true;
                            break;
                        }
                    } else if b == b'"' {
                        self.in_str = false;
                    }
                } else {
                    self.handle_struct(buf, p, b, ce);
                }
                mask &= mask - 1;
            }
            pos += 32;
        }
        self.scan_scalar(buf, pos, ce);
    }
}

/// Overlapped streaming `zlib-rs` inflate + concurrent CRC32 + parallel zero-tape direct
/// extraction covering ALL 46 timeline processors!
///
/// Produces a complete, zero-copy `OwnedExtracted` ~1–2 ms after deflate completes, with ZERO
/// intermediate tape memory!
pub fn unzip_and_extract_pipeline_direct(
    zip_bytes: &[u8],
    entry_name: &str,
    worker_threads: usize,
    verify_crc: bool,
) -> Result<OwnedExtracted, String> {
    let Some(info) = find_zip_entry(zip_bytes, entry_name) else {
        let raw = Box::new(inflate_entry_zlib_rs(zip_bytes, entry_name, verify_crc)?);
        let raw_static: &'static PaddedBytes = unsafe { &*(&*raw as *const PaddedBytes) };
        let gs = extract_direct(raw_static)?;
        return Ok(OwnedExtracted { gs, _raw: raw });
    };
    if info.compression_method != 8 || info.uncompressed_size < 4 * 1024 * 1024 {
        let raw = Box::new(inflate_entry_zlib_rs(zip_bytes, entry_name, verify_crc)?);
        let raw_static: &'static PaddedBytes = unsafe { &*(&*raw as *const PaddedBytes) };
        let gs = extract_direct(raw_static)?;
        return Ok(OwnedExtracted { gs, _raw: raw });
    }

    let len = info.uncompressed_size;
    let mut buf = vec![0u8; len + SIMD_PADDING];
    let shared_ptr = SharedRawPtr {
        ptr: buf.as_ptr(),
        padded_len: buf.len(),
    };

    let workers = worker_threads.max(1);
    let chunk_size = 1024 * 1024;
    let shard_target = 1024 * 1024;

    let (chunk_tx, chunk_rx) = mpsc::channel::<(usize, usize, bool)>();
    let queue = Mutex::new(DirectWorkQueue {
        tasks: Vec::with_capacity(128),
        closed: false,
    });
    let cvar = Condvar::new();
    let worker_partials: Mutex<Vec<Result<ExtractedGamestate<'static>, String>>> =
        Mutex::new(Vec::with_capacity(workers));
    let inflate_err: Mutex<Option<String>> = Mutex::new(None);
    let crc_result: Mutex<Option<u32>> = Mutex::new(None);

    std::thread::scope(|scope| {
        // 1. Workers: each worker owns ONE local `ExtractedGamestate` and extracts directly into it!
        for _ in 0..workers {
            let queue = &queue;
            let cvar = &cvar;
            let partials = &worker_partials;
            scope.spawn(move || {
                let mut local = ExtractedGamestate::default();
                let mut utf8_err: Option<String> = None;
                loop {
                    let task = {
                        let mut q = queue.lock().unwrap();
                        loop {
                            if let Some(t) = q.tasks.pop() {
                                break Some(t);
                            }
                            if q.closed {
                                break None;
                            }
                            q = cvar.wait(q).unwrap();
                        }
                    };
                    let Some(task) = task else {
                        break;
                    };
                    // SAFETY: `task.end + 64 <= published_end` (or `is_final`); buffer lives in
                    // `OwnedExtracted._raw` boxed on the heap (stable address!) longer than `gs`.
                    let padded = unsafe { shared_ptr.as_static_padded() };
                    if simdutf8::basic::from_utf8(&padded[task.start..task.end]).is_err() {
                        utf8_err = Some("Invalid UTF-8 in shard".to_string());
                        break;
                    }
                    let mut cur = DirectCursor::new(padded, task.start, task.end);
                    match task.target {
                        DirectShardTarget::Root => extract_direct_root(&mut cur, &mut local),
                        DirectShardTarget::Section { key_off, key_len } => {
                            let sec = &padded[key_off..key_off + key_len];
                            extract_direct_section_shard(sec, &mut cur, &mut local);
                        }
                    }
                }
                let res = match utf8_err {
                    Some(e) => Err(e),
                    None => Ok(local),
                };
                partials.lock().unwrap().push(res);
            });
        }

        // 2. Boundary scanner + CRC32 thread
        let queue_ref = &queue;
        let cvar_ref = &cvar;
        let crc_ref = &crc_result;
        scope.spawn(move || {
            let mut scanner = DirectBoundaryScanner::new(shard_target);
            let mut crc = crc32fast::Hasher::new();
            while let Ok((cs, ce, is_final)) = chunk_rx.recv() {
                let padded = unsafe { shared_ptr.as_static_padded() };
                if verify_crc && ce > cs {
                    crc.update(&padded[cs..ce]);
                }
                scanner.scan_chunk(padded, cs, ce, is_final, |task| {
                    let mut q = queue_ref.lock().unwrap();
                    q.tasks.push(task);
                    cvar_ref.notify_one();
                });
                if is_final {
                    break;
                }
            }
            {
                let mut q = queue_ref.lock().unwrap();
                q.closed = true;
                cvar_ref.notify_all();
            }
            *crc_ref.lock().unwrap() = Some(crc.finalize());
        });

        // 3. Inflate on current thread
        let mut inflater = Inflate::new(false, 15);
        let mut in_pos = 0usize;
        let mut out_pos = 0usize;
        let mut err: Option<String> = None;

        loop {
            let chunk_start = out_pos;
            let chunk_target = (out_pos + chunk_size).min(len);
            let mut finished = false;
            while out_pos < chunk_target {
                let bi = inflater.total_in() as usize;
                let bo = inflater.total_out() as usize;
                match inflater.decompress(
                    &info.compressed[in_pos..],
                    &mut buf[out_pos..chunk_target],
                    InflateFlush::NoFlush,
                ) {
                    Ok(status) => {
                        let ci = inflater.total_in() as usize - bi;
                        let co = inflater.total_out() as usize - bo;
                        in_pos += ci;
                        out_pos += co;
                        match status {
                            Status::StreamEnd => {
                                finished = true;
                                break;
                            }
                            Status::Ok => {
                                if ci == 0 && co == 0 {
                                    err = Some("zlib-rs stalled".to_string());
                                    break;
                                }
                            }
                            Status::BufError => {
                                if out_pos == chunk_target {
                                    break;
                                }
                                err = Some("zlib-rs BufError".to_string());
                                break;
                            }
                        }
                    }
                    Err(e) => {
                        err = Some(format!("zlib-rs error: {}", e.as_str()));
                        break;
                    }
                }
            }
            if err.is_some() {
                break;
            }
            if out_pos == len {
                finished = true;
            }
            if chunk_tx.send((chunk_start, out_pos, finished)).is_err() {
                break;
            }
            if finished {
                break;
            }
        }
        if err.is_none() && out_pos != len {
            err = Some(format!("Size mismatch: expected {len}, got {out_pos}"));
        }
        drop(chunk_tx);
        *inflate_err.lock().unwrap() = err;
    });

    if let Some(e) = inflate_err.into_inner().unwrap() {
        return Err(e);
    }
    if verify_crc {
        let actual = crc_result.into_inner().unwrap().unwrap_or(0);
        if actual != info.crc32 {
            return Err(format!(
                "CRC32 mismatch: expected {:#010x}, got {:#010x}",
                info.crc32, actual
            ));
        }
    }

    let mut partials = worker_partials.into_inner().unwrap();
    let mut merged = partials
        .pop()
        .transpose()?
        .unwrap_or_else(ExtractedGamestate::default);
    for p in partials {
        merged.merge_from(p?);
    }

    // Move `buf` into Box<PaddedBytes> WITHOUT reallocating (exact same heap allocation address,
    // so every `&'static str` inside `merged` remains 100% valid for the lifetime of `OwnedExtracted`!)
    // Verify `buf.len() == len + SIMD_PADDING`, so `PaddedBytes` wraps it cleanly with zero realloc.
    let raw = Box::new(PaddedBytes::from_padded_vec(buf, len));
    Ok(OwnedExtracted {
        gs: merged,
        _raw: raw,
    })
}
