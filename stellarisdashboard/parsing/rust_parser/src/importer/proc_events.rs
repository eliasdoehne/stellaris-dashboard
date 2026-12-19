//! Processors 23–45: First contact, federations, galactic community, crisis progress,
//! scientist/tech, envoys, fleets, anomalies, archaeology, astral rifts, situations,
//! special projects, relics, leviathans, megastructures, espionage, galaxy events,
//! wars, truces, country destroyed, subjects, and pop stats!

use rusqlite::Result as SqlResult;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::importer::clausewitz_json::*;
use crate::importer::extract_full::*;
use crate::importer::proc_core::{as_game_id, emit_event, get_or_add_desc, resolve_colony_to_planet_id, SaveContext};
use crate::importer::sink::{DbSink, HistoricalEventRow};
use crate::importer::state::*;

// ===========================================================================
// FirstContactProcessor
// ===========================================================================
pub fn proc_first_contact(
    state: &mut CampaignState,
    save: &SaveData<'_>,
    ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    let mut fcs: Vec<&FirstContactRec<'_>> = save.first_contacts.iter().collect();
    fcs.sort_unstable_by_key(|f| f.id);

    for fc in fcs {
        let sl_state = match fc.status {
            "in_progress" => "active",
            "finished" => "completed",
            "aborted" => "abandoned",
            _ => continue,
        };
        let (Some(oid), Some(tid), Some(dstr)) = (as_game_id(fc.owner), as_game_id(fc.country), fc.date) else {
            continue;
        };
        let Some(start_day) = date_to_days(dstr) else {
            continue;
        };
        if !ctx.country_rec_map.contains_key(&oid) || !ctx.country_rec_map.contains_key(&tid) {
            continue;
        }
        let (Some(oc), Some(tc)) = (state.countries.get(&oid), state.countries.get(&tid)) else {
            continue;
        };
        let o_db = oc.db_id;
        let o_met = oc.has_met_player();
        let o_real = oc.is_real(&state.game_meta);
        let t_db = tc.db_id;
        let leader_db = as_game_id(fc.leader)
            .and_then(|l| state.leaders.get(&l))
            .map(|l| l.db_id);
        let sys_db = as_game_id(fc.location)
            .and_then(|s| state.systems.get(&s))
            .map(|s| s.db_id);

        let key = (oid, tid, start_day);
        let was_open = state
            .fc_events
            .get(&key)
            .map(|e| e.end_date_days.is_none())
            .unwrap_or(false);
        let end_day = if fc.status == "in_progress" {
            None
        } else {
            let last_stage = fc
                .completed
                .iter()
                .filter_map(|&(_, dt)| dt.and_then(date_to_days))
                .max()
                .unwrap_or(start_day);
            Some(if was_open {
                (ctx.today - 1).max(last_stage)
            } else {
                last_stage
            })
        };

        let status_desc = get_or_add_desc(state, sink, fc.status)?;
        let (ev_id, ev_end) = if let Some(ev) = state.fc_events.get_mut(&key) {
            let mut chg = false;
            if was_open && end_day.is_some() {
                ev.end_date_days = end_day;
                chg = true;
            }
            if ev.status != fc.status {
                ev.status = fc.status.to_string();
                chg = true;
            }
            if ev.leader_db_id.is_none() && leader_db.is_some() {
                ev.leader_db_id = leader_db;
                chg = true;
            }
            let eid = ev.event_id;
            let eend = ev.end_date_days;
            let eldr = ev.leader_db_id;
            if chg {
                sink.update_event_fc(eid, eend, status_desc, eldr)?;
            }
            (eid, eend)
        } else {
            let eid = emit_event(
                state,
                sink,
                Some(o_real),
                HistoricalEventRow {
                    id: 0,
                    event_type: "first_contact_process",
                    start_date_days: start_day,
                    end_date_days: end_day,
                    is_known: o_met,
                    country_id: Some(o_db),
                    target_country_id: Some(t_db),
                    leader_id: leader_db,
                    system_id: sys_db,
                    description_id: Some(status_desc),
                    war_id: None,
                    combat_id: None,
                    planet_id: None,
                    faction_id: None,
                    fleet_id: None,
                    federation_id: None,
                    storyline_id: None,
                    stage_index: None,
                },
            )?
            .unwrap();
            state.fc_pairs.insert((o_db, t_db));
            state.fc_events.insert(
                key,
                OpenFirstContactEvent {
                    event_id: eid,
                    end_date_days: end_day,
                    status: fc.status.to_string(),
                    leader_db_id: leader_db,
                    storyline_db_id: None,
                },
            );
            (eid, end_day)
        };

        let outcome = if fc.status != "in_progress" {
            fc.stage
        } else {
            None
        };
        let need_new_sl = match state.fc_storylines.get(&fc.id) {
            None => true,
            Some(sl) => {
                sl.country_db_id != Some(o_db)
                    || sl.target_country_db_id != Some(t_db)
                    || sl.start_date_days != start_day
            }
        };
        let (sl_db_id, sl_leader) = if need_new_sl {
            state.ids.storyline += 1;
            let sid = state.ids.storyline;
            sink.insert_storyline(
                sid,
                "first_contact",
                fc.id,
                None,
                sl_state,
                outcome,
                start_day,
                ev_end,
                None,
                None,
                Some(o_db),
                Some(t_db),
                leader_db,
                sys_db,
                None,
            )?;
            state.fc_storylines.insert(
                fc.id,
                StorylineStateRec {
                    db_id: sid,
                    title: None,
                    state: sl_state,
                    outcome: outcome.map(str::to_string),
                    start_date_days: start_day,
                    end_date_days: ev_end,
                    progress: None,
                    progress_per_month: None,
                    country_db_id: Some(o_db),
                    target_country_db_id: Some(t_db),
                    leader_db_id: leader_db,
                    system_db_id: sys_db,
                    planet_db_id: None,
                    span_event_id: None,
                },
            );
            (sid, leader_db)
        } else {
            let sl = state.fc_storylines.get_mut(&fc.id).unwrap();
            let new_ldr = leader_db.or(sl.leader_db_id);
            let new_sys = sys_db.or(sl.system_db_id);
            if sl.leader_db_id != new_ldr
                || sl.system_db_id != new_sys
                || sl.end_date_days != ev_end
                || sl.state != sl_state
                || sl.outcome.as_deref() != outcome
            {
                sl.leader_db_id = new_ldr;
                sl.system_db_id = new_sys;
                sl.end_date_days = ev_end;
                sl.state = sl_state;
                sl.outcome = outcome.map(str::to_string);
                sink.update_storyline(
                    sl.db_id,
                    sl_state,
                    outcome,
                    sl.start_date_days,
                    ev_end,
                    None,
                    None,
                    sl.country_db_id,
                    new_ldr,
                    new_sys,
                )?;
            }
            (sl.db_id, sl.leader_db_id)
        };

        if let Some(ev) = state.fc_events.get_mut(&key) {
            if ev.storyline_db_id != Some(sl_db_id) {
                ev.storyline_db_id = Some(sl_db_id);
                sink.update_event_storyline(ev_id, sl_db_id, None)?;
            }
        }

        for (idx, &(stage_opt, sdate_opt)) in fc.completed.iter().enumerate() {
            let index = (idx + 1) as i64;
            let (Some(stage), Some(sd)) = (stage_opt, sdate_opt) else {
                continue;
            };
            if state.known_fc_stages.contains(&(sl_db_id, index)) {
                continue;
            }
            let Some(stage_day) = date_to_days(sd) else {
                continue;
            };
            let sdesc = get_or_add_desc(state, sink, stage)?;
            emit_event(
                state,
                sink,
                Some(o_real),
                HistoricalEventRow {
                    id: 0,
                    event_type: "first_contact_stage",
                    start_date_days: stage_day,
                    end_date_days: None,
                    is_known: o_met,
                    country_id: Some(o_db),
                    target_country_id: Some(t_db),
                    leader_id: leader_db.or(sl_leader),
                    system_id: sys_db,
                    description_id: Some(sdesc),
                    storyline_id: Some(sl_db_id),
                    stage_index: Some(index),
                    war_id: None,
                    combat_id: None,
                    planet_id: None,
                    faction_id: None,
                    fleet_id: None,
                    federation_id: None,
                },
            )?;
            state.known_fc_stages.insert((sl_db_id, index));
        }
    }
    Ok(())
}

// ===========================================================================
// FederationProcessor & FederationProgressProcessor
// ===========================================================================
pub fn proc_federations(
    state: &mut CampaignState,
    save: &SaveData<'_>,
    ctx: &mut SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    let today = ctx.today;
    let yesterday = today - 1;
    let prev_date = state.prev_date;

    let mut current: FxHashMap<i64, (String, Option<i64>, FxHashMap<i64, bool>, Option<i64>)> =
        FxHashMap::default();
    for f in &save.federations {
        let start = f.start_date.and_then(date_to_days);
        let mut roles: FxHashMap<i64, bool> = FxHashMap::default();
        for &cid in &f.associates {
            if state.countries.get(&cid).map(|c| c.is_real(&state.game_meta)).unwrap_or(false) {
                roles.insert(cid, true);
            }
        }
        for &cid in &f.members {
            if state.countries.get(&cid).map(|c| c.is_real(&state.game_meta)).unwrap_or(false) {
                roles.insert(cid, false);
            }
        }
        let name = clausewitz_slice_to_py_json(f.name_raw, "Unnamed Federation");
        current.insert(f.id, (name, start, roles, f.leader));
    }

    // Dissolve federations no longer active
    let active_fids: Vec<i64> = state.active_federations.keys().copied().collect();
    for fid in active_fids {
        let keep = current
            .get(&fid)
            .map(|(_, st, _, _)| {
                st.is_none() || *st == Some(state.active_federations[&fid].start_date_days)
            })
            .unwrap_or(false);
        if keep {
            continue;
        }
        let fed = state.active_federations.remove(&fid).unwrap();
        let end = fed.start_date_days.max(yesterday);
        ctx.dissolved_fed_ends.insert(fed.db_id, end);
        sink.update_federation(
            fed.db_id,
            &fed.name,
            Some(end),
            fed.fed_type.as_deref(),
            fed.level,
        )?;
        for (cid, (mid, c_db, _, mstart)) in fed.open_memberships {
            sink.close_federation_membership(mid, fed.db_id, c_db, mstart, mstart.max(yesterday))?;
            let (c_met, c_real) = state
                .countries
                .get(&cid)
                .map(|c| (c.has_met_player(), c.is_real(&state.game_meta)))
                .unwrap_or((false, true));
            emit_event(
                state,
                sink,
                Some(c_real),
                HistoricalEventRow {
                    id: 0,
                    event_type: "dissolved_federation",
                    start_date_days: today,
                    end_date_days: None,
                    is_known: c_met,
                    country_id: Some(c_db),
                    federation_id: Some(fed.db_id),
                    leader_id: None,
                    war_id: None,
                    combat_id: None,
                    system_id: None,
                    planet_id: None,
                    faction_id: None,
                    description_id: None,
                    target_country_id: None,
                    fleet_id: None,
                    storyline_id: None,
                    stage_index: None,
                },
            )?;
        }
    }

    let mut fids: Vec<i64> = current.keys().copied().collect();
    fids.sort_unstable();
    for fid in fids {
        ctx.save_feds.push(fid);
        let (name, start_opt, roles, leader_opt) = current.remove(&fid).unwrap();
        if !state.active_federations.contains_key(&fid) {
            let start = start_opt.unwrap_or(today);
            state.ids.federation += 1;
            let fdb = state.ids.federation;
            sink.insert_federation(fdb, fid, &name, start)?;
            let founded = prev_date.map(|pd| start > pd).unwrap_or(false);
            let mut open_m = FxHashMap::default();
            let mut r_cids: Vec<i64> = roles.keys().copied().collect();
            r_cids.sort_unstable();
            for cid in r_cids {
                let is_assoc = roles[&cid];
                let c_db = state.countries[&cid].db_id;
                let c_met = state.countries[&cid].has_met_player();
                let mstart = if founded { start } else { today };
                state.ids.federation_membership += 1;
                let mid = state.ids.federation_membership;
                sink.insert_federation_membership(mid, fdb, c_db, is_assoc, mstart)?;
                open_m.insert(cid, (mid, c_db, is_assoc, mstart));
                if founded {
                    emit_event(
                        state,
                        sink,
                        Some(true),
                        HistoricalEventRow {
                            id: 0,
                            event_type: if is_assoc {
                                "joined_federation"
                            } else {
                                "founded_federation"
                            },
                            start_date_days: start,
                            end_date_days: None,
                            is_known: c_met,
                            country_id: Some(c_db),
                            federation_id: Some(fdb),
                            leader_id: None,
                            war_id: None,
                            combat_id: None,
                            system_id: None,
                            planet_id: None,
                            faction_id: None,
                            description_id: None,
                            target_country_id: None,
                            fleet_id: None,
                            storyline_id: None,
                            stage_index: None,
                        },
                    )?;
                }
            }
            state.active_federations.insert(
                fid,
                FederationState {
                    db_id: fdb,
                    ingame_id: fid,
                    name,
                    start_date_days: start,
                    end_date_days: None,
                    fed_type: None,
                    level: None,
                    open_memberships: open_m,
                },
            );
            continue;
        }

        // Existing federation
        let fdb = state.active_federations[&fid].db_id;
        let old_name = state.active_federations[&fid].name.clone();
        if !old_name.is_empty() && old_name != name {
            let pres_cid = leader_opt
                .filter(|c| state.countries.contains_key(c))
                .or_else(|| roles.keys().copied().min());
            if let Some(pcid) = pres_cid {
                let p_db = state.countries[&pcid].db_id;
                let p_met = state.countries[&pcid].has_met_player();
                let desc = get_or_add_desc(state, sink, &old_name)?;
                emit_event(
                    state,
                    sink,
                    Some(true),
                    HistoricalEventRow {
                        id: 0,
                        event_type: "federation_renamed",
                        start_date_days: today,
                        end_date_days: None,
                        is_known: p_met,
                        country_id: Some(p_db),
                        federation_id: Some(fdb),
                        description_id: Some(desc),
                        leader_id: None,
                        war_id: None,
                        combat_id: None,
                        system_id: None,
                        planet_id: None,
                        faction_id: None,
                        target_country_id: None,
                        fleet_id: None,
                        storyline_id: None,
                        stage_index: None,
                    },
                )?;
            }
            let fed = state.active_federations.get_mut(&fid).unwrap();
            fed.name = name.clone();
            sink.update_federation(fdb, &name, fed.end_date_days, fed.fed_type.as_deref(), fed.level)?;
        }

        // Check left members
        let existing_cids: Vec<i64> = state.active_federations[&fid]
            .open_memberships
            .keys()
            .copied()
            .collect();
        for cid in existing_cids {
            if !roles.contains_key(&cid) {
                let (mid, c_db, _, mstart) = state
                    .active_federations
                    .get_mut(&fid)
                    .unwrap()
                    .open_memberships
                    .remove(&cid)
                    .unwrap();
                sink.close_federation_membership(mid, fdb, c_db, mstart, mstart.max(yesterday))?;
                let c_met = state.countries.get(&cid).map(|c| c.has_met_player()).unwrap_or(false);
                emit_event(
                    state,
                    sink,
                    Some(true),
                    HistoricalEventRow {
                        id: 0,
                        event_type: "left_federation",
                        start_date_days: today,
                        end_date_days: None,
                        is_known: c_met,
                        country_id: Some(c_db),
                        federation_id: Some(fdb),
                        leader_id: None,
                        war_id: None,
                        combat_id: None,
                        system_id: None,
                        planet_id: None,
                        faction_id: None,
                        description_id: None,
                        target_country_id: None,
                        fleet_id: None,
                        storyline_id: None,
                        stage_index: None,
                    },
                )?;
            }
        }

        // Check joined or status-changed members
        let mut r_cids: Vec<i64> = roles.keys().copied().collect();
        r_cids.sort_unstable();
        for cid in r_cids {
            let is_assoc = roles[&cid];
            if let Some(&(mid, c_db, old_assoc, mstart)) =
                state.active_federations[&fid].open_memberships.get(&cid)
            {
                if old_assoc == is_assoc {
                    continue;
                }
                sink.close_federation_membership(mid, fdb, c_db, mstart, mstart.max(yesterday))?;
            }
            let c_db = state.countries[&cid].db_id;
            let c_met = state.countries[&cid].has_met_player();
            state.ids.federation_membership += 1;
            let mid = state.ids.federation_membership;
            sink.insert_federation_membership(mid, fdb, c_db, is_assoc, today)?;
            state
                .active_federations
                .get_mut(&fid)
                .unwrap()
                .open_memberships
                .insert(cid, (mid, c_db, is_assoc, today));
            emit_event(
                state,
                sink,
                Some(true),
                HistoricalEventRow {
                    id: 0,
                    event_type: "joined_federation",
                    start_date_days: today,
                    end_date_days: None,
                    is_known: c_met,
                    country_id: Some(c_db),
                    federation_id: Some(fdb),
                    leader_id: None,
                    war_id: None,
                    combat_id: None,
                    system_id: None,
                    planet_id: None,
                    faction_id: None,
                    description_id: None,
                    target_country_id: None,
                    fleet_id: None,
                    storyline_id: None,
                    stage_index: None,
                },
            )?;
        }
    }
    Ok(())
}

pub fn proc_federation_progress(
    state: &mut CampaignState,
    save: &SaveData<'_>,
    ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    let today = ctx.today;
    let prev_date = state.prev_date;
    let fed_rec_map: FxHashMap<i64, &FederationRec<'_>> =
        save.federations.iter().map(|f| (f.id, f)).collect();
    let mut live_fed_dbs: FxHashSet<i64> = FxHashSet::default();

    for &fid in &ctx.save_feds {
        let Some(frec) = fed_rec_map.get(&fid) else {
            continue;
        };
        if !frec.has_progression {
            continue;
        }
        let Some(pcid) = as_game_id(frec.leader) else {
            continue;
        };
        let Some(pcs) = state.countries.get(&pcid) else {
            continue;
        };
        let p_db = pcs.db_id;
        let p_met = pcs.has_met_player();
        let p_real = pcs.is_real(&state.game_meta);

        let (fdb, fstart, fname, old_type, old_level) = {
            let fs = &state.active_federations[&fid];
            (
                fs.db_id,
                fs.start_date_days,
                fs.name.clone(),
                fs.fed_type.clone(),
                fs.level,
            )
        };
        live_fed_dbs.insert(fdb);

        let newly_founded = prev_date.map(|pd| fstart > pd).unwrap_or(false);
        let new_type = frec
            .fed_type
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or(old_type.clone());

        // President span
        let cur_pres = state.open_fed_presidents.get(&fdb).cloned();
        if cur_pres.as_ref().map(|p| p.country_db_id) != Some(p_db) {
            let exact = frec.last_succession_date.and_then(date_to_days);
            let mut start = match exact {
                Some(d) if d <= today => match &cur_pres {
                    Some(cp) if d <= cp.start_date_days => today,
                    _ => d,
                },
                _ => today,
            };
            if cur_pres.is_none() && newly_founded && start == today {
                start = fstart;
            }
            if let Some(cp) = cur_pres {
                sink.update_event_end(cp.event_id, start.max(cp.start_date_days))?;
            }
            if let Some(eid) = emit_event(
                state,
                sink,
                Some(p_real),
                HistoricalEventRow {
                    id: 0,
                    event_type: "federation_president",
                    start_date_days: start,
                    end_date_days: None,
                    is_known: p_met,
                    country_id: Some(p_db),
                    federation_id: Some(fdb),
                    leader_id: None,
                    war_id: None,
                    combat_id: None,
                    system_id: None,
                    planet_id: None,
                    faction_id: None,
                    description_id: None,
                    target_country_id: None,
                    fleet_id: None,
                    storyline_id: None,
                    stage_index: None,
                },
            )? {
                state.open_fed_presidents.insert(
                    fdb,
                    OpenFedPresident {
                        event_id: eid,
                        country_db_id: p_db,
                        start_date_days: start,
                    },
                );
            }
        }

        // Level ups
        if let Some(lv) = frec.level {
            let known = old_level.or(if newly_founded { Some(1) } else { None });
            if let Some(k) = known {
                if lv > k {
                    let desc = get_or_add_desc(state, sink, &lv.to_string())?;
                    emit_event(
                        state,
                        sink,
                        Some(p_real),
                        HistoricalEventRow {
                            id: 0,
                            event_type: "federation_level_up",
                            start_date_days: today,
                            end_date_days: None,
                            is_known: p_met,
                            country_id: Some(p_db),
                            federation_id: Some(fdb),
                            description_id: Some(desc),
                            leader_id: None,
                            war_id: None,
                            combat_id: None,
                            system_id: None,
                            planet_id: None,
                            faction_id: None,
                            target_country_id: None,
                            fleet_id: None,
                            storyline_id: None,
                            stage_index: None,
                        },
                    )?;
                }
            }
            if new_type != old_type || Some(lv) != old_level {
                let fs = state.active_federations.get_mut(&fid).unwrap();
                fs.fed_type = new_type.clone();
                fs.level = Some(lv);
                sink.update_federation(fdb, &fname, fs.end_date_days, new_type.as_deref(), Some(lv))?;
            }
        } else if new_type != old_type {
            let fs = state.active_federations.get_mut(&fid).unwrap();
            fs.fed_type = new_type.clone();
            sink.update_federation(fdb, &fname, fs.end_date_days, new_type.as_deref(), fs.level)?;
        }
    }

    // Close open presidencies of dissolved federations
    let stale: Vec<(i64, OpenFedPresident)> = state
        .open_fed_presidents
        .iter()
        .filter(|(&fdb, _)| !live_fed_dbs.contains(&fdb))
        .map(|(&k, v)| (k, v.clone()))
        .collect();
    for (fdb, op) in stale {
        let end = ctx.dissolved_fed_ends.get(&fdb).copied().unwrap_or(today);
        sink.update_event_end(op.event_id, end.max(op.start_date_days))?;
        state.open_fed_presidents.remove(&fdb);
    }
    Ok(())
}

// ===========================================================================
// CrisisProgressProcessor
// ===========================================================================
pub fn proc_crisis_progress(
    state: &mut CampaignState,
    _save: &SaveData<'_>,
    ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    for &cid in &ctx.country_ids_sorted {
        let crec = ctx.country_rec_map[&cid];
        let Some(ref levels) = crec.crisis_levels else {
            continue;
        };
        let stored = state.countries[&cid].crisis_level;
        let new_count = levels.len() as i64;
        let (new_levels, updated) = match stored {
            None => (&[][..], new_count),
            Some(s) => {
                let start = (s as usize).min(levels.len());
                (&levels[start..], s.max(new_count))
            }
        };
        if stored != Some(updated) {
            state.countries.get_mut(&cid).unwrap().crisis_level = Some(updated);
            let c_db = state.countries[&cid].db_id;
            sink.update_country_crisis_level(c_db, updated)?;
        }
        let c_db = state.countries[&cid].db_id;
        let c_met = state.countries[&cid].has_met_player();
        let c_real = state.countries[&cid].is_real(&state.game_meta);
        for &lv in new_levels {
            let desc = get_or_add_desc(state, sink, lv)?;
            emit_event(
                state,
                sink,
                Some(c_real),
                HistoricalEventRow {
                    id: 0,
                    event_type: "crisis_level_up",
                    start_date_days: ctx.today,
                    end_date_days: None,
                    is_known: c_met,
                    country_id: Some(c_db),
                    description_id: Some(desc),
                    leader_id: None,
                    war_id: None,
                    combat_id: None,
                    system_id: None,
                    planet_id: None,
                    faction_id: None,
                    target_country_id: None,
                    fleet_id: None,
                    federation_id: None,
                    storyline_id: None,
                    stage_index: None,
                },
            )?;
        }
    }
    Ok(())
}

// ===========================================================================
// GalacticCommunityProcessor
// ===========================================================================
pub fn proc_galactic_community(
    state: &mut CampaignState,
    save: &SaveData<'_>,
    ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    let gc = &save.galactic_community;
    if !gc.present {
        return Ok(());
    }
    let today = ctx.today;
    let prev_date = state.prev_date;
    let founding = |s: Option<&str>| -> i64 {
        if let (Some(pd), Some(d)) = (prev_date, s.and_then(date_to_days)) {
            if pd < d && d <= today {
                return d;
            }
        }
        today
    };

    let comm_date = founding(gc.community_formed);
    let council_date = founding(gc.council_established);

    update_galcom_group(state, ctx, sink, false, &gc.members, comm_date)?;
    update_galcom_group(state, ctx, sink, true, &gc.council, council_date)?;

    // Passed resolutions
    let mut passed: Vec<(i64, &str, Option<i64>, Option<i64>)> = save
        .resolutions
        .iter()
        .filter_map(|r| {
            let d = date_to_days(r.pass_date)?;
            Some((d, r.rtype, as_game_id(r.country), as_game_id(r.target)))
        })
        .collect();
    passed.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1)));

    for &(dday, rtype, prop_cid, tgt_cid) in &passed {
        if dday > today || state.known_resolutions.contains(&(rtype.to_string(), dday)) {
            continue;
        }
        let Some(prop_cs) = prop_cid.and_then(|c| state.countries.get(&c)) else {
            continue;
        };
        let p_db = prop_cs.db_id;
        let p_met = prop_cs.has_met_player();
        let p_real = prop_cs.is_real(&state.game_meta);
        let t_db = tgt_cid
            .and_then(|c| state.countries.get(&c))
            .map(|c| c.db_id)
            .filter(|&id| id != p_db);
        state.known_resolutions.insert((rtype.to_string(), dday));
        let desc = get_or_add_desc(state, sink, rtype)?;
        emit_event(
            state,
            sink,
            Some(p_real),
            HistoricalEventRow {
                id: 0,
                event_type: "galactic_resolution_passed",
                start_date_days: dday,
                end_date_days: None,
                is_known: p_met,
                country_id: Some(p_db),
                target_country_id: t_db,
                description_id: Some(desc),
                leader_id: None,
                war_id: None,
                combat_id: None,
                system_id: None,
                planet_id: None,
                faction_id: None,
                fleet_id: None,
                federation_id: None,
                storyline_id: None,
                stage_index: None,
            },
        )?;
    }

    // Custodian / Emperor
    let leader_cid = as_game_id(gc.leader).filter(|c| state.countries.contains_key(c));
    let (role, mut start) = {
        let valid: Vec<_> = passed.iter().filter(|r| r.0 <= today).collect();
        let proc_day = valid
            .iter()
            .filter(|r| {
                r.1 == "resolution_custodian_form_empire"
                    || r.1 == "resolution_awakened_galactic_empire"
            })
            .map(|r| r.0)
            .max();
        let max_nom = valid
            .iter()
            .filter(|r| r.1 == "resolution_galacticreforms_nominate_custodian")
            .map(|r| r.0)
            .max();
        if let Some(pd) = proc_day {
            if pd >= max_nom.unwrap_or(pd) {
                ("emperor", pd)
            } else {
                let own = valid
                    .iter()
                    .filter(|r| {
                        r.1 == "resolution_galacticreforms_nominate_custodian"
                            && r.3 == leader_cid
                    })
                    .map(|r| r.0)
                    .max()
                    .unwrap_or(today);
                ("custodian", own)
            }
        } else {
            let own = valid
                .iter()
                .filter(|r| {
                    r.1 == "resolution_galacticreforms_nominate_custodian" && r.3 == leader_cid
                })
                .map(|r| r.0)
                .max()
                .unwrap_or(today);
            ("custodian", own)
        }
    };

    let leader_db = leader_cid.map(|c| state.countries[&c].db_id);
    if let Some((oeid, oc_db, orole, ostart)) = state.open_custodian.clone() {
        if leader_db == Some(oc_db) && orole == role {
            return Ok(());
        }
        start = start.max(ostart);
        if leader_db.is_none() {
            start = passed
                .iter()
                .filter(|r| {
                    (r.1 == "resolution_galacticreforms_unseat_custodian"
                        || r.1 == "resolution_custodian_end_custodianship")
                        && ostart <= r.0
                        && r.0 <= today
                })
                .map(|r| r.0)
                .max()
                .unwrap_or(today);
        }
        sink.update_event_end(oeid, start)?;
        state.open_custodian = None;
    }
    if let (Some(lcid), Some(ldb)) = (leader_cid, leader_db) {
        let met = state.countries[&lcid].has_met_player();
        let real = state.countries[&lcid].is_real(&state.game_meta);
        let desc = get_or_add_desc(state, sink, role)?;
        if let Some(eid) = emit_event(
            state,
            sink,
            Some(real),
            HistoricalEventRow {
                id: 0,
                event_type: "galactic_custodian",
                start_date_days: start,
                end_date_days: None,
                is_known: met,
                country_id: Some(ldb),
                description_id: Some(desc),
                leader_id: None,
                war_id: None,
                combat_id: None,
                system_id: None,
                planet_id: None,
                faction_id: None,
                target_country_id: None,
                fleet_id: None,
                federation_id: None,
                storyline_id: None,
                stage_index: None,
            },
        )? {
            state.open_custodian = Some((eid, ldb, role.to_string(), start));
        }
    }
    Ok(())
}

fn update_galcom_group(
    state: &mut CampaignState,
    ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
    is_council: bool,
    members: &[i64],
    join_date: i64,
) -> SqlResult<()> {
    let mset: FxHashSet<i64> = members.iter().copied().collect();
    let (join_et, left_et) = if is_council {
        ("joined_galactic_council", "left_galactic_council")
    } else {
        ("joined_galactic_community", "left_galactic_community")
    };
    for &cid in members {
        apply_galcom_member(state, ctx, sink, is_council, cid, true, join_et, join_date)?;
    }
    for &cid in &ctx.country_ids_sorted {
        if !mset.contains(&cid) {
            apply_galcom_member(state, ctx, sink, is_council, cid, false, left_et, ctx.today)?;
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn apply_galcom_member(
    state: &mut CampaignState,
    ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
    is_council: bool,
    cid: i64,
    is_join: bool,
    et: &'static str,
    start_day: i64,
) -> SqlResult<()> {
    let Some(cs) = state.countries.get(&cid) else {
        return Ok(());
    };
    let c_db = cs.db_id;
    let c_met = cs.has_met_player();
    let c_real = cs.is_real(&state.game_meta);
    let prev = state.open_galcom_membership.get(&(is_council, c_db)).copied();
    if prev.is_none() && !is_join {
        return Ok(());
    }
    if let Some((_, prev_join)) = prev {
        if prev_join == is_join {
            return Ok(());
        }
    }
    if let Some((prev_eid, _)) = prev {
        sink.update_event_end_and_known(prev_eid, ctx.today, c_met)?;
    }
    if let Some(eid) = emit_event(
        state,
        sink,
        Some(c_real),
        HistoricalEventRow {
            id: 0,
            event_type: et,
            start_date_days: start_day,
            end_date_days: None,
            is_known: c_met,
            country_id: Some(c_db),
            leader_id: ctx.rulers.get(&cid).copied(),
            war_id: None,
            combat_id: None,
            system_id: None,
            planet_id: None,
            faction_id: None,
            description_id: None,
            target_country_id: None,
            fleet_id: None,
            federation_id: None,
            storyline_id: None,
            stage_index: None,
        },
    )? {
        state
            .open_galcom_membership
            .insert((is_council, c_db), (eid, is_join));
    }
    Ok(())
}

// ===========================================================================
// ScientistEventProcessor (Technology)
// ===========================================================================
pub fn proc_scientist(
    state: &mut CampaignState,
    _save: &SaveData<'_>,
    ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    for &cid in &ctx.country_ids_sorted {
        let crec = ctx.country_rec_map[&cid];
        let c_db = state.countries[&cid].db_id;
        let c_met = state.countries[&cid].has_met_player();
        let c_real = state.countries[&cid].is_real(&state.game_meta);

        let mut still_in_progress: FxHashSet<String> = FxHashSet::default();
        for q in &crec.tech_queues {
            let tname = if q.level > 1 {
                format!("{}_level_{}", q.technology, q.level)
            } else {
                q.technology.to_string()
            };
            if let Some(&(_, completed, _)) = state.country_techs.get(&(c_db, tname.clone())) {
                if completed {
                    continue;
                }
                still_in_progress.insert(tname);
            } else {
                let desc = get_or_add_desc(state, sink, &tname)?;
                state.ids.technology += 1;
                let tid = state.ids.technology;
                sink.insert_technology(tid, c_db, desc, false)?;
                let sday = q.date.and_then(date_to_days).unwrap_or(ctx.today);
                let eid = emit_event(
                    state,
                    sink,
                    Some(c_real),
                    HistoricalEventRow {
                        id: 0,
                        event_type: "researched_technology",
                        start_date_days: sday,
                        end_date_days: None,
                        is_known: c_met,
                        country_id: Some(c_db),
                        description_id: Some(desc),
                        leader_id: None,
                        war_id: None,
                        combat_id: None,
                        system_id: None,
                        planet_id: None,
                        faction_id: None,
                        target_country_id: None,
                        fleet_id: None,
                        federation_id: None,
                        storyline_id: None,
                        stage_index: None,
                    },
                )?;
                state
                    .country_techs
                    .insert((c_db, tname.clone()), (tid, false, eid));
                still_in_progress.insert(tname);
            }
        }

        for &(tech, level) in &crec.tech_completed {
            let tname = if level > 1 {
                format!("{}_level_{}", tech, level)
            } else {
                tech.to_string()
            };
            if still_in_progress.contains(&tname) {
                continue;
            }
            if let Some(&(tid, completed, eid)) = state.country_techs.get(&(c_db, tname.clone())) {
                if !completed {
                    let desc = get_or_add_desc(state, sink, &tname)?;
                    sink.complete_technology(tid, c_db, desc)?;
                    if let Some(ev) = eid {
                        sink.update_event_end(ev, ctx.today - 1)?;
                    }
                    state.country_techs.insert((c_db, tname), (tid, true, eid));
                }
            }
        }
    }
    Ok(())
}

// ===========================================================================
// EnvoyEventProcessor
// ===========================================================================
pub fn proc_envoy(
    state: &mut CampaignState,
    save: &SaveData<'_>,
    ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    let mut lids: Vec<i64> = save.leaders.keys().copied().collect();
    lids.sort_unstable();
    let fed_names: FxHashMap<i64, &str> = save.federations.iter().map(|f| (f.id, f.name_raw)).collect();

    for lid in lids {
        let lrec = &save.leaders[&lid];
        if !matches!(lrec.class, Some("envoy") | Some("official")) {
            continue;
        }
        let Some(ls) = state.leaders.get(&lid) else {
            continue;
        };
        let l_db = ls.db_id;
        let Some(c_db) = ls.country_db_id else {
            continue;
        };
        let c_cid = ls.country_ingame_id;
        let (c_met, c_real) = c_cid
            .and_then(|c| state.countries.get(&c))
            .map(|c| (c.has_met_player(), c.is_real(&state.game_meta)))
            .unwrap_or((false, true));

        let mut target_db: Option<i64> = None;
        let mut target_met = true;
        let mut desc_id: Option<i64> = None;
        let etype: Option<&'static str> = match lrec.location_assignment.unwrap_or("idle") {
            "improve_relations" => {
                if let Some(tc) = lrec.location_id.and_then(|c| state.countries.get(&c)) {
                    target_db = Some(tc.db_id);
                    target_met = tc.has_met_player();
                }
                Some("envoy_improving_relations")
            }
            "harm_relations" => {
                if let Some(tc) = lrec.location_id.and_then(|c| state.countries.get(&c)) {
                    target_db = Some(tc.db_id);
                    target_met = tc.has_met_player();
                }
                Some("envoy_harming_relations")
            }
            "galactic_community" => Some("envoy_community"),
            "federation" => {
                let raw = lrec
                    .location_id
                    .and_then(|fid| fed_names.get(&fid).copied())
                    .unwrap_or("");
                let fname = clausewitz_slice_to_py_json(raw, "Unknown Federation");
                desc_id = Some(get_or_add_desc(state, sink, &fname)?);
                Some("envoy_federation")
            }
            _ => None,
        };

        let mut same = false;
        if let Some(&(peid, pet, ptgt, _)) = state.open_envoy_events.get(&l_db) {
            if Some(pet) == etype && ptgt == target_db {
                same = true;
            } else {
                sink.update_event_end(peid, ctx.today - 1)?;
                state.open_envoy_events.remove(&l_db);
            }
        }
        if !same {
            if let Some(et) = etype {
                let known = if target_db.is_some() {
                    c_met && target_met
                } else {
                    c_met
                };
                if let Some(eid) = emit_event(
                    state,
                    sink,
                    Some(c_real),
                    HistoricalEventRow {
                        id: 0,
                        event_type: et,
                        start_date_days: ctx.today,
                        end_date_days: None,
                        is_known: known,
                        country_id: Some(c_db),
                        leader_id: Some(l_db),
                        target_country_id: target_db,
                        description_id: desc_id,
                        war_id: None,
                        combat_id: None,
                        system_id: None,
                        planet_id: None,
                        faction_id: None,
                        fleet_id: None,
                        federation_id: None,
                        storyline_id: None,
                        stage_index: None,
                    },
                )? {
                    state
                        .open_envoy_events
                        .insert(l_db, (eid, et, target_db, ctx.today));
                }
            }
        }
    }

    // Close open envoy events for dead/inactive leaders
    let inactive_ldbs: FxHashSet<i64> = state
        .leaders
        .values()
        .filter(|l| !l.is_active)
        .map(|l| l.db_id)
        .collect();
    let dead_ev: Vec<(i64, i64, i64)> = state
        .open_envoy_events
        .iter()
        .filter(|(&ldb, _)| inactive_ldbs.contains(&ldb))
        .map(|(&ldb, &(eid, _, _, sday))| (ldb, eid, sday))
        .collect();
    for (ldb, eid, sday) in dead_ev {
        sink.update_event_end(eid, sday.max(ctx.today - 1))?;
        state.open_envoy_events.remove(&ldb);
    }
    Ok(())
}

// ===========================================================================
// FleetInfoProcessor
// ===========================================================================
fn ship_size<'a>(save: &'a SaveData<'a>, sh: &ShipRec<'a>) -> Option<&'a str> {
    let did = sh.design_id?;
    let stages = save.ship_designs.get(&did)?;
    if stages.is_empty() {
        return None;
    }
    let idx = (sh.growth_stage.max(0) as usize).min(stages.len() - 1);
    let sz = stages[idx];
    if sz.is_empty() { None } else { Some(sz) }
}

pub fn proc_fleet_info(
    state: &mut CampaignState,
    save: &SaveData<'_>,
    ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    let mut new_cmd: FxHashMap<i64, (i64, bool)> = FxHashMap::default();
    let mut compos: FxHashMap<i64, [i64; 7]> = FxHashMap::default();

    let mut fids: Vec<i64> = save.fleets.iter().map(|f| f.id).collect();
    fids.sort_unstable();

    for fid in fids {
        let Some(&owner_cid) = ctx.fleet_owner.get(&fid) else {
            continue;
        };
        let frec = ctx.fleet_map[&fid];
        let mut fleet_name_cached: Option<String> = None;

        for &sh_id in &frec.ships {
            let Some(sh) = save.ships.get(&sh_id) else {
                continue;
            };
            let sz = ship_size(save, sh);
            if let Some(lid) = sh.leader {
                let fname = fleet_name_cached.get_or_insert_with(|| {
                    clausewitz_slice_to_py_json(frec.name_raw, "Unnamed Fleet")
                });
                let (f_db, is_civ) = if let Some((fdb, old_name, civ)) = state.fleets.get_mut(&fid) {
                    if old_name != fname {
                        *old_name = fname.clone();
                        sink.update_fleet_name(*fdb, fname)?;
                    }
                    (*fdb, *civ)
                } else {
                    let civ = sz
                        .map(|s| state.game_meta.is_science_ship(s))
                        .unwrap_or(false);
                    state.ids.fleet += 1;
                    let fdb = state.ids.fleet;
                    sink.insert_fleet(fdb, fid, civ, fname)?;
                    state.fleets.insert(fid, (fdb, fname.clone(), civ));
                    (fdb, civ)
                };
                new_cmd.insert(lid, (f_db, is_civ));
            }
            if let Some(hidx) = sz.and_then(|s| state.game_meta.fleet_composition_hull_idx(s)) {
                compos.entry(owner_cid).or_insert([0; 7])[hidx] += 1;
            }
        }
    }

    for (cid, counts) in compos {
        if let (Some(&cd_id), Some(cs)) = (ctx.country_data_ids.get(&cid), state.countries.get(&cid)) {
            sink.update_country_data_ships(cd_id, cs.db_id, ctx.today, counts)?;
        }
    }

    // Update leader fleet commands
    let lids: Vec<i64> = state.leaders.keys().copied().collect();
    for lid in lids {
        let (l_db, cur_fleet, c_db, c_cid) = {
            let l = &state.leaders[&lid];
            (l.db_id, l.fleet_db_id, l.country_db_id, l.country_ingame_id)
        };
        let new_fl = new_cmd.get(&lid).copied();
        if new_fl.map(|x| x.0) == cur_fleet {
            continue;
        }
        if let Some(&(prev_eid, prev_fdb)) = state.latest_fleet_cmd_events.get(&l_db) {
            if Some(prev_fdb) == new_fl.map(|x| x.0) {
                continue;
            }
            sink.update_event_end(prev_eid, ctx.today - 1)?;
        }
        if let Some((fdb, is_civ)) = new_fl {
            let (is_player, is_real, att) = c_cid
                .and_then(|c| state.countries.get(&c))
                .map(|c| (c.is_player, Some(c.is_real(&state.game_meta)), c.last_attitude))
                .unwrap_or((false, None, "unknown"));
            let has_cd = c_cid
                .map(|c| ctx.country_diplo_mask.contains_key(&c))
                .unwrap_or(false);
            let mask = c_cid
                .and_then(|c| ctx.country_diplo_mask.get(&c).copied())
                .unwrap_or(0);
            let show_tech = is_player
                || (mask & DIPLO_RESEARCH) != 0
                || attitude_reveals_tech(att);
            let show_mil = is_player
                || (mask & (1 << 11)) != 0
                || (mask & DIPLO_DEFENSIVE_PACT) != 0
                || (mask & DIPLO_FEDERATION) != 0
                || attitude_reveals_military(att);
            let known = is_player || (has_cd && ((is_civ && show_tech) || (!is_civ && show_mil)));
            if let Some(eid) = emit_event(
                state,
                sink,
                is_real,
                HistoricalEventRow {
                    id: 0,
                    event_type: "fleet_command",
                    start_date_days: ctx.today,
                    end_date_days: None,
                    is_known: known,
                    country_id: c_db,
                    leader_id: Some(l_db),
                    fleet_id: Some(fdb),
                    war_id: None,
                    combat_id: None,
                    system_id: None,
                    planet_id: None,
                    faction_id: None,
                    description_id: None,
                    target_country_id: None,
                    federation_id: None,
                    storyline_id: None,
                    stage_index: None,
                },
            )? {
                state.latest_fleet_cmd_events.insert(l_db, (eid, fdb));
            }
        } else if cur_fleet.is_some() {
            state.leaders.get_mut(&lid).unwrap().fleet_db_id = None;
            sink.update_leader_fleet(l_db, None)?;
        }
    }
    Ok(())
}

// ===========================================================================
// AnomalyProcessor
// ===========================================================================
pub fn proc_anomalies(
    state: &mut CampaignState,
    save: &SaveData<'_>,
    ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    let mut active: FxHashMap<i64, (&str, Option<i64>)> = FxHashMap::default();
    for (&pid, prec) in &save.planets {
        if let Some(cat) = prec.anomaly {
            if cat != "none" {
                active.insert(pid, (cat, as_game_id(prec.surveyed_by)));
            }
        }
    }

    let mut active_pids: Vec<i64> = active.keys().copied().collect();
    active_pids.sort_unstable();
    for pid in active_pids {
        if state.open_anomalies.contains_key(&pid) {
            continue;
        }
        let (cat, surv_cid) = active[&pid];
        let (Some(cs), Some(ps)) = (
            surv_cid
                .filter(|c| ctx.country_rec_map.contains_key(c))
                .and_then(|c| state.countries.get(&c)),
            state.planets.get(&pid),
        ) else {
            continue;
        };
        let c_db = cs.db_id;
        let c_met = cs.has_met_player();
        let c_real = cs.is_real(&state.game_meta);
        let p_db = ps.db_id;
        let s_db = ps.system_db_id;
        let desc = get_or_add_desc(state, sink, cat)?;
        if let Some(eid) = emit_event(
            state,
            sink,
            Some(c_real),
            HistoricalEventRow {
                id: 0,
                event_type: "discovered_anomaly",
                start_date_days: ctx.today,
                end_date_days: None,
                is_known: c_met,
                country_id: Some(c_db),
                planet_id: Some(p_db),
                system_id: s_db,
                description_id: Some(desc),
                leader_id: None,
                war_id: None,
                combat_id: None,
                faction_id: None,
                target_country_id: None,
                fleet_id: None,
                federation_id: None,
                storyline_id: None,
                stage_index: None,
            },
        )? {
            state.open_anomalies.insert(
                pid,
                OpenAnomaly {
                    event_id: eid,
                    country_db_id: c_db,
                    leader_db_id: None,
                    leader_country_db_id: None,
                    planet_db_id: p_db,
                    system_db_id: s_db,
                    desc_id: desc,
                },
            );
        }
    }

    // Scientists researching anomalies
    let mut fids: Vec<i64> = save.fleets.iter().map(|f| f.id).collect();
    fids.sort_unstable();
    for fid in fids {
        let frec = ctx.fleet_map[&fid];
        if frec.anomaly_order_planets.is_empty() {
            continue;
        }
        let leader = frec
            .ships
            .iter()
            .filter_map(|sh_id| save.ships.get(sh_id)?.leader)
            .find_map(|lid| state.leaders.get(&lid))
            .map(|l| (l.db_id, l.country_db_id));
        if let Some((l_db, lc_db)) = leader {
            for &apid in &frec.anomaly_order_planets {
                if let Some(pid) = as_game_id(Some(apid)) {
                    if active.contains_key(&pid) {
                        if let Some(oa) = state.open_anomalies.get_mut(&pid) {
                            if oa.leader_db_id != Some(l_db) {
                                oa.leader_db_id = Some(l_db);
                                oa.leader_country_db_id = lc_db;
                                sink.update_event_leader(oa.event_id, l_db)?;
                            }
                        }
                    }
                }
            }
        }
    }

    // Closed anomalies
    let closed: Vec<i64> = state
        .open_anomalies
        .keys()
        .copied()
        .filter(|pid| !active.contains_key(pid) && save.planets.contains_key(pid))
        .collect();
    for pid in closed {
        let oa = state.open_anomalies.remove(&pid).unwrap();
        sink.update_event_end(oa.event_id, ctx.today - 1)?;
        if let Some(l_db) = oa.leader_db_id {
            let c_db = oa.leader_country_db_id.unwrap_or(oa.country_db_id);
            let (c_met, c_real) = state
                .countries
                .values()
                .find(|c| c.db_id == c_db)
                .map(|c| (c.has_met_player(), c.is_real(&state.game_meta)))
                .unwrap_or((false, true));
            emit_event(
                state,
                sink,
                Some(c_real),
                HistoricalEventRow {
                    id: 0,
                    event_type: "researched_anomaly",
                    start_date_days: ctx.today,
                    end_date_days: None,
                    is_known: c_met,
                    country_id: Some(c_db),
                    leader_id: Some(l_db),
                    planet_id: Some(oa.planet_db_id),
                    system_id: oa.system_db_id,
                    description_id: Some(oa.desc_id),
                    war_id: None,
                    combat_id: None,
                    faction_id: None,
                    target_country_id: None,
                    fleet_id: None,
                    federation_id: None,
                    storyline_id: None,
                    stage_index: None,
                },
            )?;
        }
    }
    Ok(())
}

// ===========================================================================
// ArchaeologyProcessor & AstralRiftProcessor
// ===========================================================================
pub fn proc_archaeology(
    state: &mut CampaignState,
    save: &SaveData<'_>,
    ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    let mut sites: Vec<&ArchSiteRec<'_>> = save.arch_sites.iter().collect();
    sites.sort_unstable_by_key(|s| s.id);

    for site in sites {
        if site.stype.is_empty() {
            continue;
        }
        let Some(pid) = as_game_id(site.location_id) else {
            continue;
        };
        let Some(ps) = state.planets.get(&pid) else {
            continue;
        };
        let p_db = ps.db_id;
        let s_db = ps.system_db_id;

        let mut chapters: Vec<(i64, i64, i64)> = Vec::new();
        for (i, &(cid_opt, d_opt)) in site.completed.iter().enumerate() {
            let (Some(cid), Some(ds)) = (as_game_id(cid_opt), d_opt) else {
                continue;
            };
            if !ctx.country_rec_map.contains_key(&cid) || !state.countries.contains_key(&cid) {
                continue;
            }
            if let Some(dd) = date_to_days(ds) {
                chapters.push(((i + 1) as i64, cid, dd));
            }
        }
        if chapters.is_empty() {
            continue;
        }

        let fleet_id = as_game_id(site.excavator_fleet);
        let excavating = fleet_id
            .map(|fid| ctx.fleet_map.contains_key(&fid))
            .unwrap_or(false);
        let excavator_db = if excavating {
            fleet_id
                .and_then(|fid| ctx.fleet_map.get(&fid))
                .and_then(|f| {
                    f.ships
                        .iter()
                        .filter_map(|sh| save.ships.get(sh)?.leader)
                        .find_map(|lid| state.leaders.get(&lid))
                        .map(|l| l.db_id)
                })
        } else {
            None
        };
        let stages = state.game_meta.dig_site_stages.get(site.stype).copied();
        let sl_state = if stages
            .map(|n| site.completed.len() as i64 >= n)
            .unwrap_or(false)
        {
            "completed"
        } else if excavating {
            "active"
        } else {
            "paused"
        };
        let min_day = chapters.iter().map(|c| c.2).min().unwrap();
        let last_day = chapters.last().unwrap().2;
        let end_day = if sl_state == "completed" {
            Some(last_day)
        } else {
            None
        };
        let last_c_db = state.countries[&chapters.last().unwrap().1].db_id;

        let need_new = state
            .dig_site_storylines
            .get(&site.id)
            .map(|sl| sl.planet_db_id != Some(p_db))
            .unwrap_or(true);
        let sl_db = if need_new {
            state.ids.storyline += 1;
            let sid = state.ids.storyline;
            sink.insert_storyline(
                sid,
                "dig_site",
                site.id,
                Some(site.stype),
                sl_state,
                None,
                min_day,
                end_day,
                None,
                None,
                Some(last_c_db),
                None,
                excavator_db,
                s_db,
                Some(p_db),
            )?;
            state.dig_site_storylines.insert(
                site.id,
                StorylineStateRec {
                    db_id: sid,
                    title: Some(site.stype.to_string()),
                    state: sl_state,
                    outcome: None,
                    start_date_days: min_day,
                    end_date_days: end_day,
                    progress: None,
                    progress_per_month: None,
                    country_db_id: Some(last_c_db),
                    target_country_db_id: None,
                    leader_db_id: excavator_db,
                    system_db_id: s_db,
                    planet_db_id: Some(p_db),
                    span_event_id: None,
                },
            );
            sid
        } else {
            let sl = state.dig_site_storylines.get_mut(&site.id).unwrap();
            let new_ldr = excavator_db.or(sl.leader_db_id);
            if sl.start_date_days != min_day
                || sl.country_db_id != Some(last_c_db)
                || sl.leader_db_id != new_ldr
                || sl.state != sl_state
                || sl.end_date_days != end_day
            {
                sl.start_date_days = min_day;
                sl.country_db_id = Some(last_c_db);
                sl.leader_db_id = new_ldr;
                sl.state = sl_state;
                sl.end_date_days = end_day;
                sink.update_storyline(
                    sl.db_id,
                    sl_state,
                    None,
                    min_day,
                    end_day,
                    None,
                    None,
                    Some(last_c_db),
                    new_ldr,
                    sl.system_db_id,
                )?;
            }
            sl.db_id
        };

        for (chap, cid, sday) in chapters {
            let key = (pid, chap);
            if let Some(&(eid, cur_sl, cur_st)) = state.known_dig_chapters.get(&key) {
                if cur_sl != Some(sl_db) || cur_st != Some(chap) {
                    sink.update_event_storyline(eid, sl_db, Some(chap))?;
                    state.known_dig_chapters.insert(key, (eid, Some(sl_db), Some(chap)));
                }
            } else {
                let c_db = state.countries[&cid].db_id;
                let c_met = state.countries[&cid].has_met_player();
                let c_real = state.countries[&cid].is_real(&state.game_meta);
                let desc = get_or_add_desc(state, sink, &format!("{}|{}", site.stype, chap))?;
                if let Some(eid) = emit_event(
                    state,
                    sink,
                    Some(c_real),
                    HistoricalEventRow {
                        id: 0,
                        event_type: "excavated_dig_site",
                        start_date_days: sday,
                        end_date_days: None,
                        is_known: c_met,
                        country_id: Some(c_db),
                        leader_id: excavator_db,
                        planet_id: Some(p_db),
                        system_id: s_db,
                        description_id: Some(desc),
                        storyline_id: Some(sl_db),
                        stage_index: Some(chap),
                        war_id: None,
                        combat_id: None,
                        faction_id: None,
                        target_country_id: None,
                        fleet_id: None,
                        federation_id: None,
                    },
                )? {
                    state.known_dig_chapters.insert(key, (eid, Some(sl_db), Some(chap)));
                }
            }
        }
    }
    Ok(())
}

pub fn proc_astral_rifts(
    state: &mut CampaignState,
    save: &SaveData<'_>,
    ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    let mut rifts: Vec<&AstralRiftRec<'_>> = save.astral_rifts.iter().collect();
    rifts.sort_unstable_by_key(|r| r.id);

    for rift in rifts {
        if rift.rtype.is_empty() {
            continue;
        }
        let (Some(cid), Some(sid)) = (as_game_id(rift.explorer), as_game_id(rift.coord_origin)) else {
            continue;
        };
        if !ctx.country_rec_map.contains_key(&cid) {
            continue;
        }
        let (Some(cs), Some(sys)) = (state.countries.get(&cid), state.systems.get(&sid)) else {
            continue;
        };
        let c_db = cs.db_id;
        let c_met = cs.has_met_player();
        let c_real = cs.is_real(&state.game_meta);
        let s_db = sys.db_id;
        let leader_db = as_game_id(rift.leader)
            .and_then(|l| state.leaders.get(&l))
            .map(|l| l.db_id);

        let mut steps: Vec<(i64, &str, i64)> = Vec::new();
        for (i, &(ev_id, d_opt)) in rift.completed.iter().enumerate() {
            if let Some(dd) = d_opt.and_then(date_to_days) {
                steps.push(((i + 1) as i64, ev_id, dd));
            }
        }
        if steps.is_empty() {
            continue;
        }

        let sl_state = match rift.status {
            "in_progress" => "active",
            "finished" => "completed",
            _ => "paused",
        };
        let end_day = if sl_state == "completed" {
            Some(steps.last().unwrap().2)
        } else {
            None
        };
        let start_day = steps[0].2;

        let need_new = state
            .rift_storylines
            .get(&rift.id)
            .map(|sl| sl.system_db_id != Some(s_db))
            .unwrap_or(true);
        let sl_db = if need_new {
            state.ids.storyline += 1;
            let stid = state.ids.storyline;
            sink.insert_storyline(
                stid,
                "astral_rift",
                rift.id,
                Some(rift.rtype),
                sl_state,
                None,
                start_day,
                end_day,
                None,
                None,
                Some(c_db),
                None,
                leader_db,
                Some(s_db),
                None,
            )?;
            state.rift_storylines.insert(
                rift.id,
                StorylineStateRec {
                    db_id: stid,
                    title: Some(rift.rtype.to_string()),
                    state: sl_state,
                    outcome: None,
                    start_date_days: start_day,
                    end_date_days: end_day,
                    progress: None,
                    progress_per_month: None,
                    country_db_id: Some(c_db),
                    target_country_db_id: None,
                    leader_db_id: leader_db,
                    system_db_id: Some(s_db),
                    planet_db_id: None,
                    span_event_id: None,
                },
            );
            stid
        } else {
            let sl = state.rift_storylines.get_mut(&rift.id).unwrap();
            let new_ldr = leader_db.or(sl.leader_db_id);
            if sl.start_date_days != start_day
                || sl.country_db_id != Some(c_db)
                || sl.leader_db_id != new_ldr
                || sl.state != sl_state
                || sl.end_date_days != end_day
            {
                sl.start_date_days = start_day;
                sl.country_db_id = Some(c_db);
                sl.leader_db_id = new_ldr;
                sl.state = sl_state;
                sl.end_date_days = end_day;
                sink.update_storyline(
                    sl.db_id,
                    sl_state,
                    None,
                    start_day,
                    end_day,
                    None,
                    None,
                    Some(c_db),
                    new_ldr,
                    sl.system_db_id,
                )?;
            }
            sl.db_id
        };

        for (pos, ev_str, sday) in steps {
            let key = (sid, ev_str.to_string(), sday);
            if let Some(&(eid, cur_sl, cur_st)) = state.known_rift_steps.get(&key) {
                if cur_sl != Some(sl_db) || cur_st != Some(pos) {
                    sink.update_event_storyline(eid, sl_db, Some(pos))?;
                    state.known_rift_steps.insert(key, (eid, Some(sl_db), Some(pos)));
                }
            } else {
                let desc = get_or_add_desc(state, sink, &format!("{}|{}", rift.rtype, ev_str))?;
                if let Some(eid) = emit_event(
                    state,
                    sink,
                    Some(c_real),
                    HistoricalEventRow {
                        id: 0,
                        event_type: "explored_astral_rift",
                        start_date_days: sday,
                        end_date_days: None,
                        is_known: c_met,
                        country_id: Some(c_db),
                        leader_id: leader_db,
                        system_id: Some(s_db),
                        description_id: Some(desc),
                        storyline_id: Some(sl_db),
                        stage_index: Some(pos),
                        war_id: None,
                        combat_id: None,
                        planet_id: None,
                        faction_id: None,
                        target_country_id: None,
                        fleet_id: None,
                        federation_id: None,
                    },
                )? {
                    state.known_rift_steps.insert(key, (eid, Some(sl_db), Some(pos)));
                }
            }
        }
    }
    Ok(())
}

// ===========================================================================
// SituationProcessor
// ===========================================================================
pub fn proc_situations(
    state: &mut CampaignState,
    save: &SaveData<'_>,
    ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    let today = ctx.today;
    let mut sits: Vec<&SituationRec<'_>> = save.situations.iter().collect();
    sits.sort_unstable_by_key(|s| s.id);
    let mut seen: FxHashSet<i64> = FxHashSet::default();

    for sit in sits {
        let (Some(stage), Some(cid)) = (sit.stage, as_game_id(sit.country)) else {
            continue;
        };
        if sit.stype.is_empty() || state.game_meta.is_hidden_situation(sit.stype) {
            continue;
        }
        let Some(cs) = state.countries.get(&cid) else {
            continue;
        };
        if !cs.is_real(&state.game_meta) {
            continue;
        }
        let c_db = cs.db_id;
        let c_met = cs.has_met_player();
        seen.insert(sit.id);

        let (progress, ppm) = match (sit.stage_durations.first(), sit.stage_durations.last(), sit.progress) {
            (Some(&(Some(s), _)), Some(&(_, Some(e))), Some(p)) if e > s => {
                let share = ((p - s) / (e - s)).clamp(0.0, 1.0);
                let chg = sit.last_month_progress.map(|v| v / (e - s)).unwrap_or(0.0);
                (Some(share), Some(chg))
            }
            _ => (None, None),
        };

        let (sl_db, sl_tgt, sl_sys, sl_pl) = if let Some(sl) = state.open_situations.get_mut(&sit.id) {
            if sl.progress != progress || sl.progress_per_month != ppm {
                sl.progress = progress;
                sl.progress_per_month = ppm;
                sink.update_storyline(
                    sl.db_id,
                    sl.state,
                    None,
                    sl.start_date_days,
                    sl.end_date_days,
                    progress,
                    ppm,
                    sl.country_db_id,
                    sl.leader_db_id,
                    sl.system_db_id,
                )?;
            }
            (sl.db_id, sl.target_country_db_id, sl.system_db_id, sl.planet_db_id)
        } else {
            let tid = as_game_id(sit.target_id);
            let planet_st = if matches!(sit.target_type, Some("colony") | Some("planet")) {
                tid.and_then(|p| state.planets.get(&p))
            } else {
                None
            };
            let p_db = planet_st.map(|p| p.db_id);
            let mut s_db = planet_st.and_then(|p| p.system_db_id);
            if matches!(sit.target_type, Some("galactic_object") | Some("system")) {
                s_db = tid.and_then(|s| state.systems.get(&s)).map(|s| s.db_id);
            }
            let tc_db = if sit.target_type == Some("country") {
                tid.and_then(|c| state.countries.get(&c))
                    .map(|c| c.db_id)
                    .filter(|&id| id != c_db)
            } else {
                None
            };
            state.ids.storyline += 1;
            let sid = state.ids.storyline;
            sink.insert_storyline(
                sid,
                "situation",
                sit.id,
                Some(sit.stype),
                "active",
                None,
                today,
                None,
                progress,
                ppm,
                Some(c_db),
                tc_db,
                None,
                s_db,
                p_db,
            )?;
            let desc = get_or_add_desc(state, sink, sit.stype)?;
            let span_ev = emit_event(
                state,
                sink,
                Some(true),
                HistoricalEventRow {
                    id: 0,
                    event_type: "situation",
                    start_date_days: today,
                    end_date_days: None,
                    is_known: c_met,
                    country_id: Some(c_db),
                    target_country_id: tc_db,
                    system_id: s_db,
                    planet_id: p_db,
                    description_id: Some(desc),
                    storyline_id: Some(sid),
                    leader_id: None,
                    war_id: None,
                    combat_id: None,
                    faction_id: None,
                    fleet_id: None,
                    federation_id: None,
                    stage_index: None,
                },
            )?;
            state.open_situations.insert(
                sit.id,
                StorylineStateRec {
                    db_id: sid,
                    title: Some(sit.stype.to_string()),
                    state: "active",
                    outcome: None,
                    start_date_days: today,
                    end_date_days: None,
                    progress,
                    progress_per_month: ppm,
                    country_db_id: Some(c_db),
                    target_country_db_id: tc_db,
                    leader_db_id: None,
                    system_db_id: s_db,
                    planet_db_id: p_db,
                    span_event_id: span_ev,
                },
            );
            (sid, tc_db, s_db, p_db)
        };

        let index = stage + 1;
        if sit.stage_durations.len() >= 2 && !state.known_situation_stages.contains(&(sl_db, index)) {
            let desc = get_or_add_desc(state, sink, &format!("{}|{}", sit.stype, stage))?;
            emit_event(
                state,
                sink,
                Some(true),
                HistoricalEventRow {
                    id: 0,
                    event_type: "situation_stage",
                    start_date_days: today,
                    end_date_days: None,
                    is_known: c_met,
                    country_id: Some(c_db),
                    target_country_id: sl_tgt,
                    system_id: sl_sys,
                    planet_id: sl_pl,
                    description_id: Some(desc),
                    storyline_id: Some(sl_db),
                    stage_index: Some(index),
                    leader_id: None,
                    war_id: None,
                    combat_id: None,
                    faction_id: None,
                    fleet_id: None,
                    federation_id: None,
                },
            )?;
            state.known_situation_stages.insert((sl_db, index));
        }
    }

    // Close situations that vanished
    let gone: Vec<i64> = state
        .open_situations
        .keys()
        .copied()
        .filter(|id| !seen.contains(id))
        .collect();
    if !gone.is_empty() {
        let prev_day = state.prev_date.unwrap_or(today);
        let months = (today - prev_day) as f64 / 30.0;
        for sid in gone {
            let sl = state.open_situations.remove(&sid).unwrap();
            let outcome = match sl.progress {
                None => "abandoned",
                Some(p) => {
                    let pm = sl.progress_per_month.unwrap_or(0.0);
                    let proj = p + pm * months.clamp(1.0, 3.0);
                    if proj >= 0.95 {
                        "completed"
                    } else if proj <= 0.05 && pm < 0.0 {
                        "failed"
                    } else {
                        "abandoned"
                    }
                }
            };
            sink.update_storyline(
                sl.db_id,
                outcome,
                None,
                sl.start_date_days,
                Some(today),
                sl.progress,
                sl.progress_per_month,
                sl.country_db_id,
                sl.leader_db_id,
                sl.system_db_id,
            )?;
            if let Some(sp_eid) = sl.span_event_id {
                sink.update_event_end(sp_eid, today)?;
            }
        }
    }
    Ok(())
}

// ===========================================================================
// SpecialProject, Relic, Leviathan, Megastructure, Espionage, GalaxyEvents
// ===========================================================================
pub fn proc_special_projects(
    state: &mut CampaignState,
    _save: &SaveData<'_>,
    ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    let mut active: FxHashMap<(i64, String), usize> = FxHashMap::default();
    let mut last_done: FxHashMap<i64, &str> = FxHashMap::default();
    for &cid in &ctx.country_ids_sorted {
        let crec = ctx.country_rec_map[&cid];
        for &sp in &crec.special_projects {
            *active.entry((cid, sp.to_string())).or_insert(0) += 1;
        }
        if let Some(ld) = crec.last_completed_special_project {
            last_done.insert(cid, ld);
        }
    }

    let mut active_keys: Vec<(i64, String)> = active.keys().cloned().collect();
    active_keys.sort();
    for key in active_keys {
        let count = active[&key];
        let (cid, ref pkey) = key;
        let Some(cs) = state.countries.get(&cid) else {
            continue;
        };
        if !cs.is_real(&state.game_meta) {
            continue;
        }
        let c_db = cs.db_id;
        let c_met = cs.has_met_player();
        let existing = state.open_special_projects.get(&key).map(|v| v.len()).unwrap_or(0);
        if count > existing {
            let desc = get_or_add_desc(state, sink, pkey)?;
            for _ in 0..(count - existing) {
                if let Some(eid) = emit_event(
                    state,
                    sink,
                    Some(true),
                    HistoricalEventRow {
                        id: 0,
                        event_type: "special_project",
                        start_date_days: ctx.today,
                        end_date_days: None,
                        is_known: c_met,
                        country_id: Some(c_db),
                        description_id: Some(desc),
                        leader_id: None,
                        war_id: None,
                        combat_id: None,
                        system_id: None,
                        planet_id: None,
                        faction_id: None,
                        target_country_id: None,
                        fleet_id: None,
                        federation_id: None,
                        storyline_id: None,
                        stage_index: None,
                    },
                )? {
                    state.open_special_projects.entry(key.clone()).or_default().push(eid);
                }
            }
        }
    }

    let open_keys: Vec<(i64, String)> = state.open_special_projects.keys().cloned().collect();
    for key in open_keys {
        let cur_cnt = active.get(&key).copied().unwrap_or(0);
        let len = state.open_special_projects[&key].len();
        if len > cur_cnt {
            let to_end = len - cur_cnt;
            let outcome = if last_done.get(&key.0).copied() == Some(key.1.as_str()) {
                "completed"
            } else {
                "ended"
            };
            let desc = get_or_add_desc(state, sink, &format!("{}|{}", key.1, outcome))?;
            let drained: Vec<i64> = state
                .open_special_projects
                .get_mut(&key)
                .unwrap()
                .drain(0..to_end)
                .collect();
            for eid in drained {
                sink.update_event_end_and_desc(eid, ctx.today, desc)?;
            }
            if state.open_special_projects[&key].is_empty() {
                state.open_special_projects.remove(&key);
            }
        }
    }
    Ok(())
}

pub fn proc_relics(
    state: &mut CampaignState,
    _save: &SaveData<'_>,
    ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    for &cid in &ctx.country_ids_sorted {
        let crec = ctx.country_rec_map[&cid];
        if crec.relics.is_empty() {
            continue;
        }
        let c_db = state.countries[&cid].db_id;
        let c_met = state.countries[&cid].has_met_player();
        let c_real = state.countries[&cid].is_real(&state.game_meta);
        for &rel in &crec.relics {
            let key = (cid, rel.to_string());
            if state.known_relics.contains(&key) {
                continue;
            }
            state.known_relics.insert(key);
            let desc = get_or_add_desc(state, sink, rel)?;
            emit_event(
                state,
                sink,
                Some(c_real),
                HistoricalEventRow {
                    id: 0,
                    event_type: "acquired_relic",
                    start_date_days: ctx.today,
                    end_date_days: None,
                    is_known: c_met,
                    country_id: Some(c_db),
                    description_id: Some(desc),
                    leader_id: None,
                    war_id: None,
                    combat_id: None,
                    system_id: None,
                    planet_id: None,
                    faction_id: None,
                    target_country_id: None,
                    fleet_id: None,
                    federation_id: None,
                    storyline_id: None,
                    stage_index: None,
                },
            )?;
        }
    }
    Ok(())
}

pub fn proc_leviathans(
    state: &mut CampaignState,
    save: &SaveData<'_>,
    _ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    let mut kills: Vec<(i64, Option<i64>, i64)> = Vec::new();
    for c in &save.countries {
        for te in &c.timeline_events {
            if te.definition == "timeline_destroyed_leviathan" && !te.data.is_empty() {
                if let (Some(cid), Some(dd)) = (as_game_id(Some(te.data[0])), date_to_days(te.date)) {
                    let tid = as_game_id(te.data.get(1).copied());
                    kills.push((cid, tid, dd));
                }
            }
        }
    }
    kills.sort_unstable_by_key(|&(c, t, d)| (d, c, t.unwrap_or(-1)));
    kills.dedup();

    for (cid, tid, dd) in kills {
        if state.known_leviathans.contains(&(cid, dd)) {
            continue;
        }
        let Some(cs) = state.countries.get(&cid) else {
            continue;
        };
        let c_db = cs.db_id;
        let c_met = cs.has_met_player();
        let c_real = cs.is_real(&state.game_meta);
        let t_db = tid.and_then(|t| state.countries.get(&t)).map(|c| c.db_id);
        state.known_leviathans.insert((cid, dd));
        emit_event(
            state,
            sink,
            Some(c_real),
            HistoricalEventRow {
                id: 0,
                event_type: "destroyed_leviathan",
                start_date_days: dd,
                end_date_days: None,
                is_known: c_met,
                country_id: Some(c_db),
                target_country_id: t_db,
                leader_id: None,
                war_id: None,
                combat_id: None,
                system_id: None,
                planet_id: None,
                faction_id: None,
                description_id: None,
                fleet_id: None,
                federation_id: None,
                storyline_id: None,
                stage_index: None,
            },
        )?;
    }
    Ok(())
}

pub fn proc_megastructures(
    state: &mut CampaignState,
    save: &SaveData<'_>,
    ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    if save.megastructures.is_empty() {
        return Ok(());
    }
    let mut starts: FxHashMap<i64, (i64, i64)> = FxHashMap::default();
    for c in &save.countries {
        for te in &c.timeline_events {
            if matches!(te.definition, "timeline_megastructure" | "timeline_first_megastructure")
                && te.data.len() >= 2
            {
                if let (Some(bid), Some(msid), Some(dd)) = (
                    as_game_id(Some(te.data[0])),
                    as_game_id(Some(te.data[1])),
                    date_to_days(te.date),
                ) {
                    starts
                        .entry(msid)
                        .and_modify(|e| {
                            if dd < e.1 {
                                *e = (bid, dd);
                            }
                        })
                        .or_insert((bid, dd));
                }
            }
        }
    }

    let mut items: Vec<(i64, (i64, i64))> = starts.into_iter().collect();
    items.sort_unstable_by_key(|&(msid, (_, dd))| (dd, msid));

    for (msid, (bid, dd)) in items {
        if state.megastructures.contains_key(&msid) {
            continue;
        }
        let Some(ms) = save.megastructures.get(&msid) else {
            continue;
        };
        let Some((final_type, finished)) = state
            .game_meta
            .megastructure_stage(ms.mtype)
            .map(|(f, done)| (f.to_string(), done))
        else {
            continue;
        };
        let Some(cs) = state.countries.get(&bid) else {
            continue;
        };
        let c_db = cs.db_id;
        let c_met = cs.has_met_player();
        let c_real = cs.is_real(&state.game_meta);
        let sys_db = ms
            .coord_origin
            .and_then(|s| state.systems.get(&s))
            .map(|s| s.db_id);
        let desc = get_or_add_desc(state, sink, &format!("{}|{}", final_type, msid))?;
        if let Some(eid) = emit_event(
            state,
            sink,
            Some(c_real),
            HistoricalEventRow {
                id: 0,
                event_type: "megastructure_construction",
                start_date_days: dd,
                end_date_days: if finished { Some(dd) } else { None },
                is_known: c_met,
                country_id: Some(c_db),
                system_id: sys_db,
                description_id: Some(desc),
                leader_id: None,
                war_id: None,
                combat_id: None,
                planet_id: None,
                faction_id: None,
                target_country_id: None,
                fleet_id: None,
                federation_id: None,
                storyline_id: None,
                stage_index: None,
            },
        )? {
            state
                .megastructures
                .insert(msid, (eid, final_type.to_string(), dd, finished));
        }
    }

    let open_ms: Vec<i64> = state
        .megastructures
        .iter()
        .filter(|(_, v)| !v.3)
        .map(|(&k, _)| k)
        .collect();
    for msid in open_ms {
        let (eid, ref family, sday, _) = state.megastructures[&msid];
        let finished = match save.megastructures.get(&msid) {
            Some(ms) => state
                .game_meta
                .megastructure_stage(ms.mtype)
                .map(|x| x.1)
                .unwrap_or(false),
            None => family == "ring_world_3_intermediate",
        };
        if finished {
            sink.update_event_end(eid, ctx.today.max(sday))?;
            state.megastructures.get_mut(&msid).unwrap().3 = true;
        }
    }
    Ok(())
}

pub fn proc_espionage(
    state: &mut CampaignState,
    save: &SaveData<'_>,
    ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    if save.espionage_ops.is_empty() && state.espionage_running.is_empty() {
        return Ok(());
    }
    let mut ops: Vec<&EspionageOpRec<'_>> = save.espionage_ops.iter().collect();
    ops.sort_unstable_by_key(|o| o.id);
    let mut live_ids: FxHashSet<i64> = FxHashSet::default();

    for op in ops {
        let Some(net) = op.spy_network.and_then(|n| save.spy_networks.get(&n)) else {
            continue;
        };
        let (Some(oid), Some(tid)) = (as_game_id(net.owner), as_game_id(op.target_id)) else {
            continue;
        };
        if op.otype.is_empty() {
            continue;
        }
        if !ctx.country_rec_map.contains_key(&oid) || !ctx.country_rec_map.contains_key(&tid) {
            continue;
        }
        let (Some(oc), Some(tc)) = (state.countries.get(&oid), state.countries.get(&tid)) else {
            continue;
        };
        let o_db = oc.db_id;
        let o_met = oc.has_met_player();
        let o_real = oc.is_real(&state.game_meta);
        let t_db = tc.db_id;
        let leader_db = as_game_id(net.leader)
            .and_then(|l| state.leaders.get(&l))
            .map(|l| l.db_id);
        live_ids.insert(op.id);

        if let Some(running) = state.espionage_running.get_mut(&op.id) {
            if running.2.is_none() && leader_db.is_some() {
                running.2 = leader_db;
                sink.update_event_leader(running.0, leader_db.unwrap())?;
            }
        } else {
            let sday = op
                .log
                .iter()
                .find_map(|&(dt, _)| dt.and_then(date_to_days))
                .unwrap_or(ctx.today);
            let desc = get_or_add_desc(state, sink, &format!("{}|{}", op.otype, op.id))?;
            if let Some(eid) = emit_event(
                state,
                sink,
                Some(o_real),
                HistoricalEventRow {
                    id: 0,
                    event_type: "espionage_operation",
                    start_date_days: sday,
                    end_date_days: None,
                    is_known: o_met,
                    country_id: Some(o_db),
                    target_country_id: Some(t_db),
                    leader_id: leader_db,
                    description_id: Some(desc),
                    war_id: None,
                    combat_id: None,
                    system_id: None,
                    planet_id: None,
                    faction_id: None,
                    fleet_id: None,
                    federation_id: None,
                    storyline_id: None,
                    stage_index: None,
                },
            )? {
                state
                    .espionage_running
                    .insert(op.id, (eid, sday, leader_db, false));
            }
        }

        // Completion days
        let repeatable = matches!(
            op.otype,
            "operation_acquire_asset" | "operation_extort_favors" | "operation_steal_technology"
        );
        let comp_days: Vec<i64> = if op.has_completed_key || repeatable {
            op.completed_dates
                .iter()
                .filter_map(|&d| date_to_days(d))
                .collect()
        } else {
            op.log
                .iter()
                .find_map(|&(dt, info)| {
                    if info.unwrap_or(0.0) >= 10.0 {
                        dt.and_then(date_to_days)
                    } else {
                        None
                    }
                })
                .into_iter()
                .collect()
        };
        for cday in comp_days {
            let ckey = (oid, tid, op.otype.to_string(), cday);
            if state.espionage_completed.contains(&ckey) {
                continue;
            }
            state.espionage_completed.insert(ckey);
            let desc = get_or_add_desc(state, sink, op.otype)?;
            emit_event(
                state,
                sink,
                Some(o_real),
                HistoricalEventRow {
                    id: 0,
                    event_type: "completed_espionage_operation",
                    start_date_days: cday,
                    end_date_days: None,
                    is_known: o_met,
                    country_id: Some(o_db),
                    target_country_id: Some(t_db),
                    leader_id: leader_db,
                    description_id: Some(desc),
                    war_id: None,
                    combat_id: None,
                    system_id: None,
                    planet_id: None,
                    faction_id: None,
                    fleet_id: None,
                    federation_id: None,
                    storyline_id: None,
                    stage_index: None,
                },
            )?;
        }
    }

    let to_close: Vec<i64> = state
        .espionage_running
        .iter()
        .filter(|(&oid, v)| !live_ids.contains(&oid) && !v.3)
        .map(|(&k, _)| k)
        .collect();
    for oid in to_close {
        let entry = state.espionage_running.get_mut(&oid).unwrap();
        sink.update_event_end(entry.0, (ctx.today - 1).max(entry.1))?;
        entry.3 = true;
    }
    Ok(())
}

pub fn proc_galaxy_events(
    state: &mut CampaignState,
    save: &SaveData<'_>,
    ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    let gflags: FxHashMap<&str, Option<i64>> = save.global_flags.iter().copied().collect();
    let event_date = |d: Option<i64>| -> i64 {
        match d {
            Some(v) if v >= 0 && v <= ctx.today => v,
            _ => ctx.today,
        }
    };

    const FALLEN_EMPIRE_TYPES: &[&str] = &["awakened_fallen_empire", "fallen_empire"];

    // Classify an awakened fallen empire identically to `galaxy_events.py::_classify_awakening`
    let classify_awakening = |crec: &CountryRec<'_>| -> (Option<&'static str>, Option<i64>) {
        if let Some(&(_, own_raw)) = crec
            .flags
            .iter()
            .find(|&&(k, _)| k == "sleepers_awake_first_sleeper")
        {
            let own = flag_date_days(own_raw);
            let guard = gflags
                .get("guardians_of_the_galaxy_happened")
                .and_then(|&v| flag_date_days(v));
            let upst = gflags
                .get("sleepers_awake_happened")
                .and_then(|&v| flag_date_days(v));
            if let (Some(o), Some(g)) = (own, guard) {
                if (o - g).abs() <= 1 {
                    return (Some("fallen_empire_awakened_guardian"), Some(o));
                }
            }
            return (Some("fallen_empire_awakened_upstart"), own.or(upst));
        }
        if crec
            .flags
            .iter()
            .any(|&(k, _)| k == "sleepers_awake_ancient_rival")
            && gflags.contains_key("sleepers_awake_rival_waking")
        {
            return (None, None);
        }
        (
            Some("fallen_empire_awakened"),
            crec.last_changed_country_type.and_then(date_to_days),
        )
    };

    // Global flag signals (exact parity with `galaxy_events.py::SIGNALS`)
    // Tuple: (key, global_flag, country_types, all_countries, target_flag_opt)
    const SIGNALS: [(&str, &str, &[&str], bool, Option<&str>); 28] = [
        ("unbidden_arrived", "extradimensional_invasion_happened", &["extradimensional"], false, None),
        ("aberrant_arrived", "extradimensional_second_portal", &["extradimensional_2"], false, None),
        ("vehement_arrived", "extradimensional_third_portal", &["extradimensional_3"], false, None),
        ("unbidden_portal_destroyed", "extradimensional_first_portal_destroyed", &["extradimensional"], false, None),
        ("aberrant_portal_destroyed", "extradimensional_second_portal_destroyed", &["extradimensional_2"], false, None),
        ("vehement_portal_destroyed", "extradimensional_third_portal_destroyed", &["extradimensional_3"], false, None),
        ("extradimensional_defeated", "extradimensional_invasion_defeated", &["extradimensional", "extradimensional_2", "extradimensional_3"], false, None),
        ("prethoryn_arrived", "prethoryn_arrival", &["swarm"], false, None),
        ("prethoryn_defeated", "prethoryn_invasion_defeated", &["swarm"], false, None),
        ("contingency_activated", "ai_invasion_ongoing", &["ai_empire"], false, None),
        ("contingency_defeated", "ai_invasion_defeated", &["ai_empire"], false, None),
        ("synth_queen_arrived", "synth_queen_happened", &["synth_queen_storm", "synth_queen", "awakened_synth_queen"], false, None),
        ("synth_queen_war", "synth_queen_war_started", &["synth_queen_storm", "synth_queen", "awakened_synth_queen"], false, None),
        ("synth_queen_victorious", "synth_queen_victorious", &["synth_queen_storm", "synth_queen", "awakened_synth_queen"], false, None),
        ("synth_queen_defeated", "synth_queen_defeated", &["synth_queen_storm", "synth_queen", "awakened_synth_queen"], false, None),
        ("gray_tempest_arrived", "gray_goo_crisis_active", &["gray_goo"], false, None),
        ("gray_tempest_defeated", "graygoo_defeated", &["gray_goo"], false, None),
        ("voidworm_plague_started", "voidworms_plague_crisis_started", &["voidworms_crisis", "voidworms"], false, None),
        ("voidworm_plague_ended", "voidworms_plague_crisis_ended", &["voidworms", "voidworms_crisis"], false, None),
        ("great_khan_rose", "marauder_crisis_started", &["awakened_marauders"], false, None),
        ("great_khan_defeated", "great_khan_defeated_once", &["awakened_marauders"], false, None),
        ("great_khan_died", "great_khan_dead", &["awakened_marauders"], false, None),
        ("war_in_heaven_started", "war_in_heaven_started", &["awakened_fallen_empire"], true, None),
        ("war_in_heaven_ended", "war_in_heaven_ended", &["awakened_fallen_empire"], true, None),
        ("war_in_heaven_ruled_out", "no_war_in_heaven", FALLEN_EMPIRE_TYPES, true, Some("upstart_awakener")),
        ("ancient_rival_woke", "sleepers_awake_rival_waking", &["awakened_fallen_empire"], true, Some("sleepers_awake_ancient_rival")),
        ("nonaligned_league_formed", "war_in_heaven_nonaligned_league", &[], true, Some("war_in_heaven_league_leader")),
        ("nonaligned_league_war", "war_in_heaven_nonaligned_league_war", &[], true, Some("war_in_heaven_league_leader")),
    ];

    let is_hidden_key = |k: &str| matches!(k, "war_in_heaven_rival_chosen" | "war_in_heaven_ruled_out");

    let pick_carrier = |target: &str, global_days: Option<i64>| -> Option<i64> {
        let mut best: Option<(i64, i64)> = None; // (distance, cid)
        for &cid in &ctx.country_ids_sorted {
            let crec = ctx.country_rec_map[&cid];
            let days = if target == "upstart_awakener" {
                if crec.ctype != Some("awakened_fallen_empire") {
                    continue;
                }
                let (k, d) = classify_awakening(crec);
                if k != Some("fallen_empire_awakened_upstart") {
                    continue;
                }
                d
            } else if let Some(&(_, raw)) = crec.flags.iter().find(|&&(k, _)| k == target) {
                flag_date_days(raw)
            } else {
                continue;
            };
            let dist = match (days, global_days) {
                (Some(d), Some(gd)) => (d - gd).abs(),
                _ => i64::MAX,
            };
            if best.map(|b| (dist, cid) < b).unwrap_or(true) {
                best = Some((dist, cid));
            }
        }
        best.map(|b| b.1)
    };

    for &(key, flag, ctypes, all_c, target_opt) in &SIGNALS {
        if let Some(&fraw) = gflags.get(flag) {
            let once = target_opt.is_some();
            if (!all_c || once) && state.known_galaxy_keys.contains(key) {
                continue;
            }
            let global_days = flag_date_days(fraw);
            let dd = event_date(global_days);
            let targets: Vec<i64> = if let Some(target) = target_opt {
                match pick_carrier(target, global_days) {
                    Some(cid) => vec![cid],
                    None => continue,
                }
            } else {
                let mut matched_cids = Vec::new();
                for &ct in ctypes {
                    for &cid in &ctx.country_ids_sorted {
                        if ctx.country_rec_map[&cid].ctype == Some(ct) {
                            matched_cids.push(cid);
                        }
                    }
                }
                if matched_cids.is_empty() {
                    for &ct in ctypes {
                        if let Some(cs) = state
                            .countries
                            .values()
                            .find(|c| c.country_type.as_deref() == Some(ct))
                        {
                            matched_cids.push(cs.ingame_id);
                            break;
                        }
                    }
                }
                if all_c {
                    matched_cids
                } else {
                    matched_cids.into_iter().take(1).collect()
                }
            };
            let known = !is_hidden_key(key);
            for cid in targets {
                record_galaxy_event(state, sink, key, cid, dd, known)?;
            }
        }
    }

    // Also handle `fallen_empire_lost_war` signal (target = "fallen_empire_lost_war")
    if let Some(&fraw) = gflags.get("fallen_empire_lost_war") {
        if !state.known_galaxy_keys.contains("fallen_empire_lost_war") {
            let global_days = flag_date_days(fraw);
            if let Some(cid) = pick_carrier("fallen_empire_lost_war", global_days) {
                record_galaxy_event(state, sink, "fallen_empire_lost_war", cid, event_date(global_days), true)?;
            }
        }
    }

    // Crisis stages 2, 3, 4
    for stage_key in ["crisis_stage_2", "crisis_stage_3", "crisis_stage_4"] {
        if let Some(&fraw) = gflags.get(stage_key) {
            if state.known_galaxy_keys.contains(stage_key) {
                continue;
            }
            let dd = event_date(flag_date_days(fraw));
            let mut matched = ctx
                .country_ids_sorted
                .iter()
                .copied()
                .find(|&cid| {
                    ctx.country_rec_map[&cid]
                        .ctype
                        .map(|ct| state.game_meta.is_end_game_crisis(ct))
                        .unwrap_or(false)
                });
            if matched.is_none() {
                matched = state
                    .countries
                    .values()
                    .find(|c| {
                        c.country_type
                            .as_deref()
                            .map(|ct| state.game_meta.is_end_game_crisis(ct))
                            .unwrap_or(false)
                    })
                    .map(|c| c.ingame_id);
            }
            if let Some(cid) = matched {
                record_galaxy_event(state, sink, stage_key, cid, dd, true)?;
            }
        }
    }

    // Country flags: declared_crisis, war_in_heaven_rival_chosen, fallen empire awakening
    for &cid in &ctx.country_ids_sorted {
        let crec = ctx.country_rec_map[&cid];
        for &(fk, fraw) in &crec.flags {
            if fk == "declared_crisis" {
                let dd = event_date(flag_date_days(fraw));
                record_galaxy_event(state, sink, "declared_crisis", cid, dd, true)?;
            } else if fk == "sleepers_awake_ancient_rival" {
                let dd = event_date(flag_date_days(fraw));
                record_galaxy_event(state, sink, "war_in_heaven_rival_chosen", cid, dd, false)?;
            }
        }
        if crec.ctype == Some("awakened_fallen_empire") {
            let already_awoke = [
                "fallen_empire_awakened",
                "fallen_empire_awakened_upstart",
                "fallen_empire_awakened_guardian",
            ]
            .iter()
            .any(|k| state.known_galaxy_pairs.contains(&(k.to_string(), cid)));
            if !already_awoke {
                let (key_opt, d_opt) = classify_awakening(crec);
                if let Some(key) = key_opt {
                    record_galaxy_event(state, sink, key, cid, event_date(d_opt), true)?;
                }
            }
        }
    }
    Ok(())
}

fn record_galaxy_event(
    state: &mut CampaignState,
    sink: &mut dyn DbSink,
    key: &str,
    cid: i64,
    date_days: i64,
    is_known: bool,
) -> SqlResult<()> {
    let pair = (key.to_string(), cid);
    if state.known_galaxy_pairs.contains(&pair) {
        return Ok(());
    }
    let Some(cs) = state.countries.get(&cid) else {
        return Ok(());
    };
    let c_db = cs.db_id;
    let c_real = cs.is_real(&state.game_meta);
    state.known_galaxy_keys.insert(key.to_string());
    state.known_galaxy_pairs.insert(pair);
    let desc = get_or_add_desc(state, sink, key)?;
    emit_event(
        state,
        sink,
        Some(c_real),
        HistoricalEventRow {
            id: 0,
            event_type: "galactic_crisis",
            start_date_days: date_days,
            end_date_days: None,
            is_known,
            country_id: Some(c_db),
            description_id: Some(desc),
            leader_id: None,
            war_id: None,
            combat_id: None,
            system_id: None,
            planet_id: None,
            faction_id: None,
            target_country_id: None,
            fleet_id: None,
            federation_id: None,
            storyline_id: None,
            stage_index: None,
        },
    )?;
    Ok(())
}

// ===========================================================================
// WarProcessor & TruceProcessor
// ===========================================================================
pub fn proc_wars(
    state: &mut CampaignState,
    save: &SaveData<'_>,
    ctx: &mut SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    for w in &save.wars {
        let name_json = w.name_raw.map(|r| clausewitz_slice_to_py_json(r, ""));
        let is_new = !state.wars.contains_key(&w.id);
        let war_db = if is_new {
            let sday = w.start_date.and_then(date_to_days).unwrap_or(ctx.today);
            state.ids.war += 1;
            let wid = state.ids.war;
            sink.insert_war(
                wid,
                ctx.game_id,
                w.id,
                name_json.as_deref(),
                sday,
                ctx.today - 1,
                w.attacker_we,
                w.defender_we,
                "in_progress",
            )?;
            state.wars.insert(
                w.id,
                WarState {
                    db_id: wid,
                    ingame_id: w.id,
                    start_date_days: sday,
                    end_date_days: ctx.today - 1,
                    awe: w.attacker_we,
                    dwe: w.defender_we,
                    outcome: "in_progress",
                    participants: Vec::new(),
                    seen_combats: FxHashSet::default(),
                    peace_events_recorded: FxHashSet::default(),
                },
            );
            wid
        } else {
            let ws = state.wars.get_mut(&w.id).unwrap();
            if ws.outcome != "in_progress" {
                continue;
            }
            ws.end_date_days = ctx.today - 1;
            ws.awe = w.attacker_we;
            ws.dwe = w.defender_we;
            let wid = ws.db_id;
            sink.update_war(
                wid,
                name_json.as_deref(),
                ctx.today - 1,
                w.attacker_we,
                w.defender_we,
                "in_progress",
            )?;
            wid
        };

        ctx.active_wars.insert(w.id);

        // Participants
        let atk_set: FxHashSet<i64> = w.attackers.iter().filter_map(|p| p.country).collect();
        for (party, is_atk) in w
            .attackers
            .iter()
            .map(|p| (p, true))
            .chain(w.defenders.iter().map(|p| (p, false)))
        {
            let Some(cid) = party.country else { continue };
            let Some(cs) = state.countries.get(&cid) else {
                continue;
            };
            let c_db = cs.db_id;
            let c_met = cs.has_met_player();
            let c_real = cs.is_real(&state.game_meta);
            let is_attacker = atk_set.contains(&cid) || is_atk;
            let call_type = party.call_type.unwrap_or("unknown");
            let caller_db = party
                .caller
                .and_then(|cc| state.countries.get(&cc))
                .map(|c| c.db_id);

            let existing_idx = state.wars[&w.id]
                .participants
                .iter()
                .position(|p| p.country_db_id == c_db);

            if let Some(idx) = existing_idx {
                if state.wars[&w.id].participants[idx].war_goal.is_none() {
                    if let Some(dg) = w.defender_war_goal {
                        let wpid = state.wars[&w.id].participants[idx].db_id;
                        state.wars.get_mut(&w.id).unwrap().participants[idx].war_goal =
                            Some(dg.to_string());
                        sink.update_war_participant_goal(wpid, dg)?;
                    }
                }
            } else {
                let wg = if is_attacker {
                    w.attacker_war_goal
                } else {
                    w.defender_war_goal
                };
                state.ids.war_participant += 1;
                let wpid = state.ids.war_participant;
                sink.insert_war_participant(wpid, war_db, c_db, caller_db, is_attacker, wg, call_type)?;
                state
                    .wars
                    .get_mut(&w.id)
                    .unwrap()
                    .participants
                    .push(WarParticipantState {
                        db_id: wpid,
                        country_db_id: c_db,
                        country_ingame_id: cid,
                        is_attacker,
                        call_type: call_type.to_string(),
                        war_goal: wg.map(str::to_string),
                    });
                let desc = get_or_add_desc(state, sink, call_type)?;
                emit_event(
                    state,
                    sink,
                    Some(c_real),
                    HistoricalEventRow {
                        id: 0,
                        event_type: "war",
                        start_date_days: ctx.today,
                        end_date_days: Some(ctx.today),
                        is_known: c_met,
                        country_id: Some(c_db),
                        target_country_id: caller_db,
                        leader_id: ctx.rulers.get(&cid).copied(),
                        war_id: Some(war_db),
                        description_id: Some(desc),
                        combat_id: None,
                        system_id: None,
                        planet_id: None,
                        faction_id: None,
                        fleet_id: None,
                        federation_id: None,
                        storyline_id: None,
                        stage_index: None,
                    },
                )?;
            }
        }

        // Battles -> Combat & CombatParticipant
        for b in &w.battles {
            if b.attackers.is_empty() || b.defenders.is_empty() {
                continue;
            }
            let Some(atk_vic) = b.attacker_victory else {
                continue;
            };
            let planet_st = state.planets.get(&b.planet);
            let p_db = planet_st.map(|p| p.db_id);
            let sys_db = match planet_st {
                Some(p) => p.system_db_id,
                None => b
                    .system
                    .and_then(|s| state.systems.get(&s))
                    .map(|s| s.db_id),
            };
            let Some(s_db) = sys_db else { continue };
            let ctype = match b.btype {
                "ships" => "ships",
                "armies" => "armies",
                _ => "other",
            };
            let mut bday = b.date.and_then(date_to_days).unwrap_or(ctx.today);
            if bday < 0 {
                bday = ctx.today;
            }
            if b.attacker_we + b.defender_we <= 0.001 && ctype != "armies" {
                continue;
            }
            let dedup_key = (
                s_db,
                p_db,
                ctype,
                atk_vic,
                b.attacker_we.to_bits(),
                b.defender_we.to_bits(),
            );
            if state.wars[&w.id].seen_combats.contains(&dedup_key) {
                continue;
            }
            state.wars.get_mut(&w.id).unwrap().seen_combats.insert(dedup_key);

            state.ids.combat += 1;
            let cid_db = state.ids.combat;
            sink.insert_combat(
                cid_db,
                s_db,
                p_db,
                war_db,
                bday,
                atk_vic,
                b.attacker_we,
                b.defender_we,
                ctype,
            )?;

            let mut known = false;
            for (&cid, is_a) in b
                .attackers
                .iter()
                .map(|c| (c, true))
                .chain(b.defenders.iter().map(|c| (c, false)))
            {
                if !ctx.country_rec_map.contains_key(&cid) {
                    continue;
                }
                let Some(cs) = state.countries.get(&cid) else {
                    continue;
                };
                known |= cs.has_met_player();
                let c_db = cs.db_id;
                if let Some(wp) = state.wars[&w.id]
                    .participants
                    .iter()
                    .find(|p| p.country_db_id == c_db)
                {
                    let wpid = wp.db_id;
                    state.ids.combat_participant += 1;
                    sink.insert_combat_participant(state.ids.combat_participant, cid_db, wpid, is_a)?;
                }
            }

            let ev_type = if ctype == "armies" {
                "army_combat"
            } else {
                "fleet_combat"
            };
            emit_event(
                state,
                sink,
                None,
                HistoricalEventRow {
                    id: 0,
                    event_type: ev_type,
                    start_date_days: bday,
                    end_date_days: None,
                    is_known: known,
                    combat_id: Some(cid_db),
                    system_id: Some(s_db),
                    planet_id: p_db,
                    war_id: Some(war_db),
                    country_id: None,
                    leader_id: None,
                    faction_id: None,
                    description_id: None,
                    target_country_id: None,
                    fleet_id: None,
                    federation_id: None,
                    storyline_id: None,
                    stage_index: None,
                },
            )?;
        }
    }
    Ok(())
}

fn collect_war_results(save: &SaveData<'_>) -> Vec<(i64, i64, i64)> {
    let mut out = Vec::new();
    for c in &save.countries {
        for te in &c.timeline_events {
            if te.data.len() < 2 {
                continue;
            }
            let won = match te.definition {
                "timeline_war_won" | "timeline_first_war_won" => true,
                "timeline_war_lost" | "timeline_first_war_lost" => false,
                _ => continue,
            };
            if let Some(dd) = date_to_days(te.date) {
                if won {
                    out.push((te.data[0], te.data[1], dd));
                } else {
                    out.push((te.data[1], te.data[0], dd));
                }
            }
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

pub fn proc_truces(
    state: &mut CampaignState,
    save: &SaveData<'_>,
    ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    let unresolved_wids: Vec<i64> = state
        .wars
        .iter()
        .filter(|(&wid, w)| w.outcome == "in_progress" && !ctx.active_wars.contains(&wid))
        .map(|(&wid, _)| wid)
        .collect();
    if unresolved_wids.is_empty() {
        return Ok(());
    }

    let mut remaining: Vec<i64> = unresolved_wids.clone();
    let mut resolved: FxHashSet<i64> = FxHashSet::default();

    // 1. Match truces of type "war"
    for (&tid, cids) in &ctx.truce_countries {
        let Some(trec) = save.truces.get(&tid) else {
            continue;
        };
        if trec.truce_type != "war" {
            continue;
        }
        let tset: FxHashSet<i64> = cids.iter().copied().collect();
        let mut best: Option<(usize, usize, i64)> = None; // (shared, neg_total, wid)
        for &wid in &remaining {
            let ws = &state.wars[&wid];
            let pset: FxHashSet<i64> = ws.participants.iter().map(|p| p.country_ingame_id).collect();
            let atk_ldr = ws
                .participants
                .iter()
                .find(|p| p.is_attacker && p.call_type == "primary")
                .or_else(|| ws.participants.iter().find(|p| p.is_attacker))
                .map(|p| p.country_ingame_id);
            let def_ldr = ws
                .participants
                .iter()
                .find(|p| !p.is_attacker && p.call_type == "primary")
                .or_else(|| ws.participants.iter().find(|p| !p.is_attacker))
                .map(|p| p.country_ingame_id);
            let matches = pset == tset
                || (atk_ldr.map(|a| tset.contains(&a)).unwrap_or(false)
                    && def_ldr.map(|d| tset.contains(&d)).unwrap_or(false));
            if matches {
                let shared = pset.intersection(&tset).count();
                let score = (shared, usize::MAX - pset.len());
                if best.map(|b| score > (b.0, b.1)).unwrap_or(true) {
                    best = Some((score.0, score.1, wid));
                }
            }
        }
        if let Some((_, _, wid)) = best {
            remaining.retain(|&x| x != wid);
            resolved.insert(wid);
            let end_days = trec
                .start_date
                .filter(|&s| s != "none")
                .and_then(date_to_days)
                .unwrap_or(ctx.today - 1);
            finish_war(state, ctx, sink, wid, end_days, "truce")?;
        }
    }

    // 2. Match war results from timeline events
    let mut results = collect_war_results(save);
    results.sort_unstable_by_key(|r| r.2);
    remaining.sort_unstable_by_key(|wid| state.wars[wid].end_date_days);
    for wid in remaining {
        let (last_seen, atks, defs) = {
            let ws = &state.wars[&wid];
            let a: FxHashSet<i64> = ws
                .participants
                .iter()
                .filter(|p| p.is_attacker)
                .map(|p| p.country_ingame_id)
                .collect();
            let d: FxHashSet<i64> = ws
                .participants
                .iter()
                .filter(|p| !p.is_attacker)
                .map(|p| p.country_ingame_id)
                .collect();
            (ws.end_date_days, a, d)
        };
        let mut found = None;
        for (idx, &(winner, loser, dd)) in results.iter().enumerate() {
            if !(last_seen < dd && dd <= ctx.today) {
                continue;
            }
            if atks.contains(&winner) && defs.contains(&loser) {
                found = Some((idx, "attacker_victory", dd));
                break;
            } else if defs.contains(&winner) && atks.contains(&loser) {
                found = Some((idx, "defender_victory", dd));
                break;
            }
        }
        if let Some((idx, outcome, end_days)) = found {
            results.remove(idx);
            resolved.insert(wid);
            finish_war(state, ctx, sink, wid, end_days, outcome)?;
        }
    }

    // 3. Remaining unresolved wars -> resolution_unknown
    for wid in unresolved_wids {
        if !resolved.contains(&wid) {
            let end_days = state.wars[&wid].end_date_days;
            finish_war(state, ctx, sink, wid, end_days, "resolution_unknown")?;
        }
    }
    Ok(())
}

fn finish_war(
    state: &mut CampaignState,
    ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
    wid: i64,
    end_days: i64,
    outcome: &'static str,
) -> SqlResult<()> {
    let (war_db, awe, dwe, parts) = {
        let ws = state.wars.get_mut(&wid).unwrap();
        ws.end_date_days = end_days;
        ws.outcome = outcome;
        (ws.db_id, ws.awe, ws.dwe, ws.participants.clone())
    };
    sink.update_war(war_db, None, end_days, awe, dwe, outcome)?;

    for wp in parts {
        if state.wars[&wid].peace_events_recorded.contains(&wp.country_db_id) {
            continue;
        }
        state
            .wars
            .get_mut(&wid)
            .unwrap()
            .peace_events_recorded
            .insert(wp.country_db_id);
        let (c_met, c_real) = state
            .countries
            .get(&wp.country_ingame_id)
            .map(|c| (c.has_met_player(), c.is_real(&state.game_meta)))
            .unwrap_or((false, true));
        emit_event(
            state,
            sink,
            Some(c_real),
            HistoricalEventRow {
                id: 0,
                event_type: "peace",
                start_date_days: end_days,
                end_date_days: None,
                is_known: c_met,
                war_id: Some(war_db),
                country_id: Some(wp.country_db_id),
                leader_id: ctx.rulers.get(&wp.country_ingame_id).copied(),
                combat_id: None,
                system_id: None,
                planet_id: None,
                faction_id: None,
                description_id: None,
                target_country_id: None,
                fleet_id: None,
                federation_id: None,
                storyline_id: None,
                stage_index: None,
            },
        )?;
    }
    Ok(())
}

// ===========================================================================
// CountryDestroyedProcessor & SubjectProcessor
// ===========================================================================
pub fn proc_country_destroyed(
    state: &mut CampaignState,
    save: &SaveData<'_>,
    ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    let Some(prev_date) = state.prev_date else {
        return Ok(());
    };
    let gone: Vec<i64> = state
        .prev_save_country_ingame_ids
        .iter()
        .copied()
        .filter(|cid| {
            !ctx.country_rec_map.contains_key(cid)
                && state
                    .countries
                    .get(cid)
                    .map(|c| c.is_real(&state.game_meta) && !state.destroyed_countries.contains(&c.db_id))
                    .unwrap_or(false)
        })
        .collect();
    if gone.is_empty() {
        return Ok(());
    }

    let lost_wars = collect_war_results(save);
    for cid in gone {
        let (c_db, c_met) = {
            let cs = &state.countries[&cid];
            (cs.db_id, cs.has_met_player())
        };
        let mut date_days = ctx.today;
        let mut cause = "";
        let mut target_db: Option<i64> = None;

        let best_defeat = lost_wars
            .iter()
            .filter(|&&(_, loser, d)| loser == cid && prev_date - 360 <= d && d <= ctx.today)
            .map(|&(w, _, d)| (d, w))
            .max();
        if let Some((wd, winner)) = best_defeat {
            cause = "war";
            target_db = state.countries.get(&winner).map(|c| c.db_id);
            if wd > prev_date {
                date_days = wd;
            }
        } else if let Some(&(_, overlord_db, _)) = state.open_subjects.get(&cid) {
            cause = "subject";
            target_db = Some(overlord_db);
        }

        let desc = if !cause.is_empty() {
            Some(get_or_add_desc(state, sink, cause)?)
        } else {
            None
        };
        state.destroyed_countries.insert(c_db);
        emit_event(
            state,
            sink,
            Some(true),
            HistoricalEventRow {
                id: 0,
                event_type: "country_destroyed",
                start_date_days: date_days,
                end_date_days: None,
                is_known: c_met,
                country_id: Some(c_db),
                target_country_id: target_db,
                description_id: desc,
                leader_id: None,
                war_id: None,
                combat_id: None,
                system_id: None,
                planet_id: None,
                faction_id: None,
                fleet_id: None,
                federation_id: None,
                storyline_id: None,
                stage_index: None,
            },
        )?;
    }
    Ok(())
}

pub fn proc_subjects(
    state: &mut CampaignState,
    save: &SaveData<'_>,
    ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    let mut presets: FxHashMap<(i64, i64), &str> = FxHashMap::default();
    for ag in &save.agreements {
        if let (Some(o), Some(t), Some(p)) = (as_game_id(ag.owner), as_game_id(ag.target), ag.preset) {
            presets.insert((o, t), p);
        }
    }

    let mut seen_subjects: FxHashSet<i64> = FxHashSet::default();
    for &sub_id in &ctx.country_ids_sorted {
        let crec = ctx.country_rec_map[&sub_id];
        let Some(ov_id) = as_game_id(crec.overlord) else {
            continue;
        };
        if ov_id == sub_id {
            continue;
        }
        let (Some(sub_cs), Some(ov_cs)) = (state.countries.get(&sub_id), state.countries.get(&ov_id)) else {
            continue;
        };
        if !sub_cs.is_real(&state.game_meta) || !ov_cs.is_real(&state.game_meta) {
            continue;
        }
        let sub_db = sub_cs.db_id;
        let ov_db = ov_cs.db_id;
        let known = sub_cs.has_met_player() && ov_cs.has_met_player();
        seen_subjects.insert(sub_id);

        if let Some(&(prev_eid, prev_ov, prev_start)) = state.open_subjects.get(&sub_id) {
            if prev_ov == ov_db {
                continue;
            }
            let mut sday = crec
                .subject_date
                .and_then(date_to_days)
                .filter(|&d| d <= ctx.today)
                .unwrap_or(ctx.today);
            sday = sday.max(prev_start);
            sink.update_event_end(prev_eid, sday)?;
            let desc = match presets.get(&(ov_id, sub_id)) {
                Some(&p) => Some(get_or_add_desc(state, sink, p)?),
                None => None,
            };
            if let Some(eid) = emit_event(
                state,
                sink,
                Some(true),
                HistoricalEventRow {
                    id: 0,
                    event_type: "became_subject",
                    start_date_days: sday,
                    end_date_days: None,
                    is_known: known,
                    country_id: Some(sub_db),
                    target_country_id: Some(ov_db),
                    description_id: desc,
                    leader_id: None,
                    war_id: None,
                    combat_id: None,
                    system_id: None,
                    planet_id: None,
                    faction_id: None,
                    fleet_id: None,
                    federation_id: None,
                    storyline_id: None,
                    stage_index: None,
                },
            )? {
                state.open_subjects.insert(sub_id, (eid, ov_db, sday));
            }
        } else {
            let sday = crec
                .subject_date
                .and_then(date_to_days)
                .filter(|&d| d <= ctx.today)
                .unwrap_or(ctx.today);
            let desc = match presets.get(&(ov_id, sub_id)) {
                Some(&p) => Some(get_or_add_desc(state, sink, p)?),
                None => None,
            };
            if let Some(eid) = emit_event(
                state,
                sink,
                Some(true),
                HistoricalEventRow {
                    id: 0,
                    event_type: "became_subject",
                    start_date_days: sday,
                    end_date_days: None,
                    is_known: known,
                    country_id: Some(sub_db),
                    target_country_id: Some(ov_db),
                    description_id: desc,
                    leader_id: None,
                    war_id: None,
                    combat_id: None,
                    system_id: None,
                    planet_id: None,
                    faction_id: None,
                    fleet_id: None,
                    federation_id: None,
                    storyline_id: None,
                    stage_index: None,
                },
            )? {
                state.open_subjects.insert(sub_id, (eid, ov_db, sday));
            }
        }
    }

    let ended: Vec<i64> = state
        .open_subjects
        .keys()
        .copied()
        .filter(|s| !seen_subjects.contains(s))
        .collect();
    for s in ended {
        let (eid, _, _) = state.open_subjects.remove(&s).unwrap();
        sink.update_event_end(eid, ctx.today)?;
    }
    Ok(())
}

// ===========================================================================
// PopStatsProcessor (Single-pass O(PopGroups) — 50x faster than Python O(C * PG)!)
// ===========================================================================
#[derive(Default, Clone, Copy)]
struct PopAgg {
    pop_count: i64,
    crime: f64,
    happiness: f64,
    power: f64,
}

impl PopAgg {
    #[inline]
    fn add(&mut self, pop_count: i64, size: i64, crime: f64, happiness: f64, power: f64) {
        let frac = pop_count as f64 / size as f64;
        self.pop_count += pop_count;
        self.crime += crime * frac;
        self.happiness += happiness * frac;
        self.power += power * frac;
    }
}

pub fn proc_pop_stats(
    state: &mut CampaignState,
    save: &SaveData<'_>,
    ctx: &SaveContext<'_>,
    sink: &mut dyn DbSink,
) -> SqlResult<()> {
    // Map owned_planet_or_colony_id -> country_ingame_id
    let mut country_by_planet: FxHashMap<i64, i64> = FxHashMap::default();
    for &cid in &ctx.country_ids_sorted {
        for &pid in &ctx.country_rec_map[&cid].owned_planets {
            country_by_planet.insert(pid, cid);
        }
    }

    // Map pop_group_id -> Vec<(job_type, amount)>
    let mut pg_to_jobs: FxHashMap<i64, Vec<(&str, i64)>> = FxHashMap::default();
    for pj in &save.pop_jobs {
        for &(pg_id, amt) in &pj.assignments {
            pg_to_jobs.entry(pg_id).or_default().push((pj.jtype, amt));
        }
    }

    // Map faction_ingame_id -> (approval, support)
    let faction_stats: FxHashMap<i64, (f64, f64)> = save
        .pop_factions
        .iter()
        .map(|f| (f.id, (f.approval, f.support)))
        .collect();

    // Per-country accumulators (single pass over pop_groups!)
    struct CountryPopAcc<'a> {
        species: FxHashMap<i64, PopAgg>,
        faction: FxHashMap<i64, PopAgg>,
        job: FxHashMap<&'a str, PopAgg>,
        stratum: FxHashMap<&'a str, PopAgg>,
        ethos: FxHashMap<&'a str, PopAgg>,
        planet: FxHashMap<i64, PopAgg>,
    }

    let mut per_country: FxHashMap<i64, CountryPopAcc<'_>> = FxHashMap::default();
    for &cid in &ctx.country_ids_sorted {
        if state.countries[&cid].is_real(&state.game_meta) {
            per_country.insert(
                cid,
                CountryPopAcc {
                    species: FxHashMap::default(),
                    faction: FxHashMap::default(),
                    job: FxHashMap::default(),
                    stratum: FxHashMap::default(),
                    ethos: FxHashMap::default(),
                    planet: FxHashMap::default(),
                },
            );
        }
    }

    for pg in &save.pop_groups {
        if pg.size <= 0 {
            continue;
        }
        let Some(&cid) = country_by_planet.get(&pg.planet) else {
            continue;
        };
        let Some(acc) = per_country.get_mut(&cid) else {
            continue;
        };

        let size = pg.size;
        let crime = pg.crime;
        let happiness = pg.happiness * (size as f64);
        let power = pg.power;

        acc.species
            .entry(pg.species)
            .or_default()
            .add(size, size, crime, happiness, power);
        acc.stratum
            .entry(pg.category)
            .or_default()
            .add(size, size, crime, happiness, power);
        acc.planet
            .entry(pg.planet)
            .or_default()
            .add(size, size, crime, happiness, power);

        // Ethics (4.5+ split map or legacy key.ethos.ethic)
        if pg.has_ethos_map {
            let mut used = 0i64;
            let mut any = false;
            for (&eth, &cnt) in pg.ethos_names.iter().zip(pg.ethos_pops.iter()) {
                if cnt > 0 {
                    acc.ethos
                        .entry(eth)
                        .or_default()
                        .add(cnt, size, crime, happiness, power);
                    used += cnt;
                    any = true;
                }
            }
            let rem = size - used;
            if rem > 0 || !any {
                acc.ethos
                    .entry("ethic_no_ethos")
                    .or_default()
                    .add(rem.max(0), size, crime, happiness, power);
            }
        } else {
            let eth = pg.key_ethic.unwrap_or("ethic_no_ethos");
            acc.ethos
                .entry(eth)
                .or_default()
                .add(size, size, crime, happiness, power);
        }

        // Factions
        let unaffil_id = if pg.category == "slave" {
            -2
        } else if ctx.robot_species.contains(&pg.species) {
            -4
        } else if pg.category == "purge" {
            -3
        } else {
            -1
        };

        if pg.has_key_pop_faction {
            let fid = pg.key_pop_faction.unwrap_or(unaffil_id);
            acc.faction
                .entry(fid)
                .or_default()
                .add(size, size, crime, happiness, power);
        } else {
            let mut pairs: Vec<(i64, i64)> = Vec::new();
            let mut sum = 0i64;
            for (&fid, &cnt) in pg.faction_ids.iter().zip(pg.faction_pops.iter()) {
                if fid >= 0 && cnt > 0 {
                    pairs.push((fid, cnt));
                    sum += cnt;
                }
            }
            if sum > size {
                pairs.clear();
                sum = 0;
            }
            let any = !pairs.is_empty();
            for (fid, cnt) in pairs {
                acc.faction
                    .entry(fid)
                    .or_default()
                    .add(cnt, size, crime, happiness, power);
            }
            let rem = size - sum;
            if rem > 0 || !any {
                acc.faction
                    .entry(unaffil_id)
                    .or_default()
                    .add(rem.max(0), size, crime, happiness, power);
            }
        }

        // Jobs
        let mut unemp_frac = 1.0f64;
        if let Some(jobs) = pg_to_jobs.get(&pg.id) {
            for &(jtype, amt) in jobs {
                let frac = amt as f64 / size as f64;
                unemp_frac -= frac;
                let e = acc.job.entry(jtype).or_default();
                e.pop_count += amt;
                e.crime += crime * frac;
                e.happiness += happiness * frac;
                e.power += power * frac;
            }
        }
        let unemp_amt = (size as f64 * unemp_frac) as i64;
        if unemp_amt >= 1 {
            let e = acc.job.entry("unemployed").or_default();
            e.pop_count += unemp_amt;
            e.crime += crime * unemp_frac;
            e.happiness += happiness * unemp_frac;
            e.power += power * unemp_frac;
        }
    }

    // Flush aggregated rows in country order
    for &cid in &ctx.country_ids_sorted {
        let Some(acc) = per_country.remove(&cid) else {
            continue;
        };
        let cd_id = ctx.country_data_ids[&cid];
        let c_db = state.countries[&cid].db_id;

        for (sp_id, st) in acc.species {
            if st.pop_count == 0 {
                continue;
            }
            let Some(&sp_db) = state.species.get(&sp_id) else {
                continue;
            };
            let n = st.pop_count as f64;
            state.ids.popstats_species += 1;
            sink.insert_popstats(
                0,
                state.ids.popstats_species,
                cd_id,
                c_db,
                ctx.today,
                sp_db,
                st.pop_count,
                st.happiness / n,
                st.power / n,
                st.crime / n,
                0.0,
                0.0,
            )?;
        }

        for (fid, st) in acc.faction {
            if st.pop_count == 0 {
                continue;
            }
            let f_db_opt = if fid >= 0 {
                state.real_factions.get(&fid).copied()
            } else {
                state.factions.get(&(fid, c_db)).copied()
            };
            let Some(f_db) = f_db_opt else {
                continue;
            };
            let n = st.pop_count as f64;
            let (appr, supp) = faction_stats.get(&fid).copied().unwrap_or((0.0, 0.0));
            state.ids.popstats_faction += 1;
            sink.insert_popstats(
                1,
                state.ids.popstats_faction,
                cd_id,
                c_db,
                ctx.today,
                f_db,
                st.pop_count,
                st.happiness / n,
                st.power / n,
                st.crime / n,
                appr,
                supp,
            )?;
        }

        for (col_or_pid, st) in acc.planet {
            if st.pop_count == 0 {
                continue;
            }
            let Some(pid) = resolve_colony_to_planet_id(save, col_or_pid) else {
                continue;
            };
            let Some(ps) = state.planets.get(&pid) else {
                continue;
            };
            let (amen, hous, stab) = if pid < 0 {
                save.colonies
                    .get(&(-1 - pid))
                    .map(|c| (c.free_amenities, c.free_housing, c.stability))
                    .unwrap_or((0.0, 0.0, 0.0))
            } else {
                let p = save.planets.get(&pid);
                let c = p.and_then(|x| x.colony_id).and_then(|cid| save.colonies.get(&cid));
                match (p, c) {
                    (Some(pr), Some(cr)) => (
                        if pr.free_amenities != 0.0 { pr.free_amenities } else { cr.free_amenities },
                        if pr.free_housing != 0.0 { pr.free_housing } else { cr.free_housing },
                        if pr.stability != 0.0 { pr.stability } else { cr.stability },
                    ),
                    (Some(pr), None) => (pr.free_amenities, pr.free_housing, pr.stability),
                    _ => (0.0, 0.0, 0.0),
                }
            };
            let n = st.pop_count as f64;
            state.ids.planetstats += 1;
            sink.insert_planetstats(
                state.ids.planetstats,
                cd_id,
                c_db,
                ctx.today,
                ps.db_id,
                st.pop_count,
                st.happiness / n,
                st.power / n,
                st.crime / n,
                amen,
                hous,
                stab,
            )?;
        }

        for (job, st) in acc.job {
            if st.pop_count == 0 {
                continue;
            }
            let desc = get_or_add_desc(state, sink, job)?;
            let n = st.pop_count as f64;
            state.ids.popstats_job += 1;
            sink.insert_popstats(
                2,
                state.ids.popstats_job,
                cd_id,
                c_db,
                ctx.today,
                desc,
                st.pop_count,
                st.happiness / n,
                st.power / n,
                st.crime / n,
                0.0,
                0.0,
            )?;
        }

        for (strat, st) in acc.stratum {
            if st.pop_count == 0 {
                continue;
            }
            let desc = get_or_add_desc(state, sink, strat)?;
            let n = st.pop_count as f64;
            state.ids.popstats_stratum += 1;
            sink.insert_popstats(
                3,
                state.ids.popstats_stratum,
                cd_id,
                c_db,
                ctx.today,
                desc,
                st.pop_count,
                st.happiness / n,
                st.power / n,
                st.crime / n,
                0.0,
                0.0,
            )?;
        }

        for (eth, st) in acc.ethos {
            if st.pop_count == 0 {
                continue;
            }
            let desc = get_or_add_desc(state, sink, eth)?;
            let n = st.pop_count as f64;
            state.ids.popstats_ethos += 1;
            sink.insert_popstats(
                4,
                state.ids.popstats_ethos,
                cd_id,
                c_db,
                ctx.today,
                desc,
                st.pop_count,
                st.happiness / n,
                st.power / n,
                st.crime / n,
                0.0,
                0.0,
            )?;
        }
    }
    Ok(())
}
