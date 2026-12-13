//! Extraction workload matching Section 4 of the hand-off brief:
//! - For every country: ~15 scalar fields, iterate `budget.current_month.balance`,
//!   walk `relations_manager.relation`;
//! - Join `galactic_object` -> `starbases` -> `starbase_mgr.starbases` -> `ships` -> `fleet`
//!   -> owning country (via `country.fleets_manager.owned_fleets`);
//! - Iterate all ships, fleets, planets and leaders, reading several fields of each.
//!
//! Written generically over `Doc` using single-pass field dispatch so extraction runs at peak
//! speed on both `nom` and `Tape` and produces an order-independent deterministic summary checksum.

use rust_parser::doc::{build_id_index, Doc};
use rust_parser::scalar::parse_i64_ascii;
use rustc_hash::FxHashMap;

#[derive(Debug, Default, Clone, PartialEq)]
pub struct WorkloadSummary {
    pub countries: u64,
    pub budget_entries: u64,
    pub budget_sum_milli: i64,
    pub relations: u64,
    pub owned_systems: u64,
    pub ships: u64,
    pub fleets: u64,
    pub planets: u64,
    pub leaders: u64,
    pub scalar_checksum: u64,
}

#[inline(always)]
fn mix_u64(acc: &mut u64, v: u64) {
    // Order-independent mixing (wrapping_add of splitmix64) so HashMap iteration order in `nom`
    // matches source order in `Tape` 100% deterministically!
    let mut x = v.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^= x >> 31;
    *acc = acc.wrapping_add(x);
}

#[inline(always)]
fn mix_str(acc: &mut u64, s: &str) {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in s.as_bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    mix_u64(acc, h);
}

/// Run the extraction workload over any `Doc` implementation.
pub fn run_workload<'a, D: Doc<'a>>(doc: D) -> WorkloadSummary {
    let mut out = WorkloadSummary::default();
    let root = doc.root();

    // Locate top-level sections in one pass over root
    let mut country_node = None;
    let mut gal_obj_node = None;
    let mut starbase_mgr_node = None;
    let mut ships_node = None;
    let mut fleet_node = None;
    let mut planets_node = None;
    let mut leaders_node = None;

    doc.for_each_entry(root, |k, v| match k {
        "country" => country_node = Some(v),
        "galactic_object" => gal_obj_node = Some(v),
        "starbase_mgr" => starbase_mgr_node = Some(v),
        "ships" => ships_node = Some(v),
        "fleet" => fleet_node = Some(v),
        "planets" => planets_node = Some(v),
        "leaders" => leaders_node = Some(v),
        _ => {}
    });

    // 1. Countries + owned_fleets reverse map (fleet_id -> country_id)
    let mut fleet_owner: FxHashMap<i64, i64> = FxHashMap::default();
    if let Some(countries) = country_node {
        doc.for_each_entry(countries, |cid_str, cnode| {
            let Some(cid) = parse_i64_ascii(cid_str.as_bytes()) else {
                return;
            };
            if !doc.is_map(cnode) {
                return;
            }
            out.countries += 1;
            mix_u64(&mut out.scalar_checksum, cid as u64);

            // Single-pass scan over country fields!
            doc.for_each_entry(cnode, |k, v| match k {
                "type" | "graphical_culture" | "personality" | "capital" | "military_power"
                | "economy_power" | "tech_power" | "victory_score" | "victory_rank"
                | "fleet_size" | "empire_size" | "num_sapient_pops" | "num_owned_planets"
                | "tech_status" | "federation" => {
                    if let Some(i) = doc.as_i64(v) {
                        mix_u64(&mut out.scalar_checksum, i as u64);
                    } else if let Some(f) = doc.as_f64(v) {
                        mix_u64(&mut out.scalar_checksum, (f * 100.0).round() as i64 as u64);
                    } else if let Some(s) = doc.as_str(v) {
                        mix_str(&mut out.scalar_checksum, s);
                    }
                }
                "budget" => {
                    if let Some(cm) = doc.get(v, "current_month") {
                        if let Some(bal) = doc.get(cm, "balance") {
                            doc.for_each_entry(bal, |cat_name, cat_map| {
                                let mut read_cat = |m: D::Node| {
                                    mix_str(&mut out.scalar_checksum, cat_name);
                                    doc.for_each_entry(m, |res_name, val| {
                                        let mut add_val = |n: D::Node| {
                                            if let Some(f) = doc.as_f64(n) {
                                                out.budget_entries += 1;
                                                out.budget_sum_milli += (f * 1000.0).round() as i64;
                                                mix_str(&mut out.scalar_checksum, res_name);
                                            }
                                        };
                                        if doc.is_list(val) {
                                            doc.for_each_item(val, |it| add_val(it));
                                        } else {
                                            add_val(val);
                                        }
                                    });
                                };
                                if doc.is_list(cat_map) {
                                    doc.for_each_item(cat_map, |m| read_cat(m));
                                } else {
                                    read_cat(cat_map);
                                }
                            });
                        }
                    }
                }
                "relations_manager" => {
                    doc.for_each_value(v, "relation", |rel| {
                        if doc.is_map(rel) {
                            out.relations += 1;
                            doc.for_each_entry(rel, |rk, rv| match rk {
                                "country" | "trust" | "opinion" | "relation_current" => {
                                    if let Some(f) = doc.as_f64(rv) {
                                        mix_u64(
                                            &mut out.scalar_checksum,
                                            (f * 10.0).round() as i64 as u64,
                                        );
                                    }
                                }
                                _ => {}
                            });
                        }
                    });
                }
                "fleets_manager" => {
                    if let Some(owned) = doc.get(v, "owned_fleets") {
                        doc.for_each_item(owned, |entry| {
                            if let Some(fid_node) = doc.get(entry, "fleet") {
                                if let Some(fid) = doc.as_i64(fid_node) {
                                    fleet_owner.insert(fid, cid);
                                }
                            }
                        });
                    }
                }
                _ => {}
            });
        });
    }

    // 2. Build on-demand integer ID indices for ships & starbases, and iterate ships
    let mut ship_to_fleet: FxHashMap<i64, i64> = FxHashMap::default();
    if let Some(ships) = ships_node {
        doc.for_each_entry(ships, |sid_str, snode| {
            let Some(sid) = parse_i64_ascii(sid_str.as_bytes()) else {
                return;
            };
            if !doc.is_map(snode) {
                return;
            }
            out.ships += 1;
            doc.for_each_entry(snode, |k, v| match k {
                "fleet" => {
                    if let Some(fid) = doc.as_i64(v) {
                        ship_to_fleet.insert(sid, fid);
                        mix_u64(&mut out.scalar_checksum, fid as u64);
                    }
                }
                "hitpoints" | "shield_hitpoints" | "armor_hitpoints" | "experience" => {
                    if let Some(f) = doc.as_f64(v) {
                        mix_u64(&mut out.scalar_checksum, (f * 10.0).round() as i64 as u64);
                    }
                }
                _ => {}
            });
        });
    }

    // 3. Join galactic_object -> starbases -> starbase_mgr.starbases -> station ship -> fleet -> owner
    let starbase_station: FxHashMap<i64, i64> = if let Some(mgr) = starbase_mgr_node {
        if let Some(sbs) = doc.get(mgr, "starbases") {
            let mut m = FxHashMap::default();
            doc.for_each_entry(sbs, |sbid_str, sbnode| {
                if let Some(sbid) = parse_i64_ascii(sbid_str.as_bytes()) {
                    if let Some(st) = doc.get(sbnode, "station") {
                        if let Some(ship_id) = doc.as_i64(st) {
                            m.insert(sbid, ship_id);
                        }
                    }
                }
            });
            m
        } else {
            FxHashMap::default()
        }
    } else {
        FxHashMap::default()
    };

    if let Some(gal_obj) = gal_obj_node {
        doc.for_each_entry(gal_obj, |_sys_id, sys_node| {
            if !doc.is_map(sys_node) {
                return;
            }
            let mut found_owner = None;
            doc.for_each_value(sys_node, "starbases", |sb_id_node| {
                if found_owner.is_some() {
                    return;
                }
                if let Some(sb_id) = doc.as_i64(sb_id_node) {
                    if let Some(&ship_id) = starbase_station.get(&sb_id) {
                        if let Some(&fleet_id) = ship_to_fleet.get(&ship_id) {
                            if let Some(&owner) = fleet_owner.get(&fleet_id) {
                                found_owner = Some(owner);
                            }
                        }
                    }
                }
            });
            if let Some(owner) = found_owner {
                out.owned_systems += 1;
                mix_u64(&mut out.scalar_checksum, owner as u64);
            }
        });
    }

    // 4. Iterate all fleets
    if let Some(fleets) = fleet_node {
        doc.for_each_entry(fleets, |_fid, fnode| {
            if !doc.is_map(fnode) {
                return;
            }
            out.fleets += 1;
            doc.for_each_entry(fnode, |k, v| match k {
                "military_power" | "hit_points" | "owner" | "station" => {
                    if let Some(f) = doc.as_f64(v) {
                        mix_u64(&mut out.scalar_checksum, (f * 10.0).round() as i64 as u64);
                    } else if let Some(s) = doc.as_str(v) {
                        mix_str(&mut out.scalar_checksum, s);
                    }
                }
                _ => {}
            });
        });
    }

    // 5. Iterate all planets (`planets.planet`)
    if let Some(planets_wrap) = planets_node {
        if let Some(planets) = doc.get(planets_wrap, "planet") {
            doc.for_each_entry(planets, |_pid, pnode| {
                if !doc.is_map(pnode) {
                    return;
                }
                out.planets += 1;
                doc.for_each_entry(pnode, |k, v| match k {
                    "planet_class" | "planet_size" | "owner" | "colony" | "controller" => {
                        if let Some(i) = doc.as_i64(v) {
                            mix_u64(&mut out.scalar_checksum, i as u64);
                        } else if let Some(s) = doc.as_str(v) {
                            mix_str(&mut out.scalar_checksum, s);
                        }
                    }
                    _ => {}
                });
            });
        }
    }

    // 6. Iterate all leaders
    if let Some(leaders) = leaders_node {
        doc.for_each_entry(leaders, |_lid, lnode| {
            if !doc.is_map(lnode) {
                return;
            }
            out.leaders += 1;
            doc.for_each_entry(lnode, |k, v| match k {
                "class" | "level" | "age" | "country" | "species_index" => {
                    if let Some(i) = doc.as_i64(v) {
                        mix_u64(&mut out.scalar_checksum, i as u64);
                    } else if let Some(s) = doc.as_str(v) {
                        mix_str(&mut out.scalar_checksum, s);
                    }
                }
                _ => {}
            });
        });
    }

    let _ = build_id_index::<D>;
    out
}
