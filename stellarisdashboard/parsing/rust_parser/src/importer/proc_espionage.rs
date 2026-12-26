//! Espionage: spy networks, the operations that they run, their assets, and the reports of the player.
//!
//! The save does not say how an operation ended, it is just gone. A successful one costs infiltration, and
//! one that was called off does not, so the level of the network tells them apart.

use rusqlite::{Connection, Result as SqlResult};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::importer::clausewitz_json::*;
use crate::importer::extract_full::*;
use crate::importer::proc_core::{as_game_id, emit_event, get_or_add_desc, sorted_keys, SaveContext};
use crate::importer::proc_events::{insert_storyline, update_storyline};
use crate::importer::sql::*;
use crate::importer::state::*;

/// Without an envoy, or above its maximum, a network loses this many levels at the start of each month.
const MONTHLY_DECAY: f64 = 1.0;
/// A loss of this many levels more than the decay is the price of a finished operation.
const PRICE_OF_SUCCESS: f64 = 0.25;
/// Between saves that are further apart, the network can regain what an operation cost.
const LONG_GAP_DAYS: i64 = 45;

/// The infiltration level that the game shows for the points of a network, before it is rounded down.
/// A level costs 5 points more than the one before.
pub fn infiltration_level(power: f64) -> f64 {
    ((1.0 + 4.0 * power.max(0.0) / 2.5).sqrt() - 1.0) / 2.0
}

/// The day of a date in the save, None if it is not set (the year is 1 then) or in the future.
fn past_day(date: &str, today: i64) -> Option<i64> {
    date_to_days(date).filter(|day| (0..=today).contains(day))
}

/// What happened to a network since the last save.
#[derive(Clone, Copy, Default)]
struct NetworkChange {
    /// It lost as much infiltration as an operation costs, with a spy who could have finished one.
    paid_for_success: bool,
    is_gone: bool,
}

pub fn proc_espionage(
    state: &mut CampaignState,
    save: &SaveData<'_>,
    ctx: &SaveContext<'_>,
    db: &Connection,
) -> SqlResult<()> {
    let changes = proc_spy_networks(state, save, ctx, db)?;
    proc_operations(state, save, ctx, db, &changes)?;
    proc_assets(state, save, ctx, db)?;
    proc_intel_reports(state, ctx, db)
}

/// The database IDs of the owner and the target of a network, if both are in the save.
fn owner_and_target(state: &CampaignState, ctx: &SaveContext<'_>, network: &SpyNetworkRec<'_>) -> Option<(i64, i64)> {
    let find = |id| {
        let id = as_game_id(id).filter(|id| ctx.country_rec_map.contains_key(id))?;
        state.countries.get(&id).map(|country| country.db_id)
    };
    Some((find(network.owner)?, find(network.target)?))
}

fn has_met(state: &CampaignState, ctx: &SaveContext<'_>, network: &SpyNetworkRec<'_>) -> bool {
    let owner = network.owner.filter(|id| ctx.country_rec_map.contains_key(id));
    owner.is_some_and(|id| state.countries[&id].has_met_player())
}

/// (owner, target) -> what happened to the network
fn proc_spy_networks(
    state: &mut CampaignState,
    save: &SaveData<'_>,
    ctx: &SaveContext<'_>,
    db: &Connection,
) -> SqlResult<FxHashMap<(i64, i64), NetworkChange>> {
    let mut changes = FxHashMap::default();
    let months = state.prev_date.map_or(0, |previous| ctx.today.div_euclid(30) - previous.div_euclid(30));
    let price = months as f64 * MONTHLY_DECAY + PRICE_OF_SUCCESS;
    for id in sorted_keys(&save.spy_networks) {
        let rec = &save.spy_networks[&id];
        let known = state.spy_networks.get(&id).cloned();
        if !rec.is_in_use() && known.is_none() {
            continue;
        }
        let Some((owner, target)) = owner_and_target(state, ctx, rec) else {
            continue;
        };
        let level = infiltration_level(rec.power);
        let leader = as_game_id(rec.leader).and_then(|l| state.leaders.get(&l)).map(|l| l.db_id);
        let mut network = match known {
            Some(old) => {
                let paid = infiltration_level(old.progress) - level >= price && old.leader_db_id.is_some();
                let change = NetworkChange { paid_for_success: paid, is_gone: !rec.is_in_use() };
                changes.insert((owner, target), change);
                old
            }
            None => {
                // The date of the first formation stays when a network has faded.
                let faded = state.faded_spy_networks.get(&id).copied();
                let formed = rec.formed.and_then(|date| past_day(date, ctx.today));
                let formed = formed.filter(|&day| faded.is_none_or(|faded| faded < day));
                let start = formed.unwrap_or(ctx.today);
                state.ids.spy_network += 1;
                let db_id = state.ids.spy_network;
                insert!(db, spy_network {
                    spy_network_id: db_id,
                    spy_network_id_in_game: id,
                    country_id: owner,
                    target_country_id: target,
                    leader_id: leader,
                    progress: rec.power,
                    infiltration: level as i64,
                    start_date_days: start,
                })?;
                let event_id = emit_event(state, db, None, HistoricalEventRow {
                    event_type: "spy_network",
                    start_date_days: start,
                    is_known: has_met(state, ctx, rec),
                    country_id: Some(owner),
                    target_country_id: Some(target),
                    leader_id: leader,
                    ..Default::default()
                })?;
                SpyNetworkState {
                    db_id,
                    event_id,
                    leader_db_id: leader,
                    progress: rec.power,
                    start_date_days: start,
                }
            }
        };
        if !rec.is_in_use() {
            continue; // it is closed below
        }
        if (network.progress, network.leader_db_id) != (rec.power, leader) {
            network.progress = rec.power;
            network.leader_db_id = leader;
            update!(db, spy_network where spy_network_id = network.db_id, {
                leader_id: leader,
                progress: rec.power,
                infiltration: level as i64,
            })?;
        }
        state.spy_networks.insert(id, network);
    }

    for id in sorted_keys(&state.spy_networks) {
        let rec = save.spy_networks.get(&id);
        if rec.is_some_and(|rec| rec.is_in_use() && owner_and_target(state, ctx, rec).is_some()) {
            continue;
        }
        let network = state.spy_networks.remove(&id).unwrap();
        let end = (ctx.today - 1).max(network.start_date_days);
        update!(db, spy_network where spy_network_id = network.db_id, {
            leader_id: None::<i64>,
            progress: 0.0,
            infiltration: 0,
            end_date_days: end,
        })?;
        if let Some(event) = network.event_id {
            end_event(db, event, end)?;
        }
        state.faded_spy_networks.insert(id, end);
    }
    Ok(changes)
}

fn proc_operations(
    state: &mut CampaignState,
    save: &SaveData<'_>,
    ctx: &SaveContext<'_>,
    db: &Connection,
    changes: &FxHashMap<(i64, i64), NetworkChange>,
) -> SqlResult<()> {
    let change_of = |operation: &StorylineStateRec| {
        let pair = operation.country_db_id.zip(operation.target_country_db_id);
        pair.and_then(|pair| changes.get(&pair)).copied()
    };
    let mut recs: Vec<&EspionageOpRec<'_>> = save.espionage_ops.iter().collect();
    recs.sort_unstable_by_key(|op| op.id);
    let mut present: FxHashSet<i64> = FxHashSet::default();

    for op in recs {
        let network = op.spy_network.and_then(|id| save.spy_networks.get(&id));
        let Some((network, (owner, target))) =
            network.and_then(|network| Some((network, owner_and_target(state, ctx, network)?)))
        else {
            continue;
        };
        if op.otype.is_empty() {
            continue;
        }
        present.insert(op.id);
        let is_known = has_met(state, ctx, network);
        let leader = as_game_id(network.leader).and_then(|l| state.leaders.get(&l)).map(|l| l.db_id);
        let mut days: Vec<i64> = op.completed_dates.iter().filter_map(|&date| past_day(date, ctx.today)).collect();
        days.sort_unstable();
        let chapters = state.game_meta.operation_chapters.get(op.otype).copied();

        let is_new = !state.operations.contains_key(&op.id);
        let mut operation = match state.operations.get(&op.id) {
            Some(known) if known.end_date_days.is_some() => continue, // its last event is still open
            Some(known) => known.clone(),
            None => {
                let first_roll = op.log_dates.iter().filter_map(|&date| past_day(date, ctx.today)).min();
                let start = days.first().copied().into_iter().chain(first_roll).min();
                state.ids.storyline += 1;
                let mut operation = StorylineStateRec {
                    db_id: state.ids.storyline,
                    state: "active",
                    start_date_days: start.unwrap_or(ctx.today).min(ctx.today),
                    country_db_id: Some(owner),
                    target_country_db_id: Some(target),
                    leader_db_id: leader,
                    ..Default::default()
                };
                insert_storyline(db, "espionage_operation", op.id, Some(op.otype), &operation)?;
                let description = get_or_add_desc(state, db, op.otype)?;
                operation.span_event_id = emit_event(state, db, None, HistoricalEventRow {
                    event_type: "espionage_operation",
                    start_date_days: operation.start_date_days,
                    is_known,
                    country_id: Some(owner),
                    target_country_id: Some(target),
                    leader_id: leader,
                    description_id: Some(description),
                    storyline_id: Some(operation.db_id),
                    ..Default::default()
                })?;
                operation
            }
        };

        let before = operation.clone();
        operation.leader_db_id = leader.or(operation.leader_db_id);
        if chapters.is_some_and(|chapters| chapters > 0) {
            operation.progress = chapters.map(|n| (days.len() as f64 / n as f64).min(1.0));
        }
        let known_chapters = state.operation_chapters.get(&operation.db_id).copied().unwrap_or(0);
        if chapters != Some(1) {
            add_chapters(state, db, &operation, op.otype, &days)?;
        }
        let has_paid = change_of(&operation).is_some_and(|change| change.paid_for_success);
        let is_finished = match chapters {
            Some(chapters) => days.len() as i64 >= chapters,
            // the price is paid with the last chapter
            None => has_paid && !is_new && days.len() as i64 > known_chapters,
        };
        if let (true, Some(&day)) = (is_finished, days.last()) {
            finish(state, db, &mut operation, op.otype, "completed", day)?;
        }
        if operation != before {
            update_storyline(db, &operation)?;
        }
        state.operations.insert(op.id, operation);
    }

    let is_long_gap = state.prev_date.is_none_or(|previous| ctx.today - previous > LONG_GAP_DAYS);
    let mut gone: Vec<i64> = state
        .operations
        .iter()
        .filter(|(id, operation)| operation.end_date_days.is_none() && !present.contains(id))
        .map(|(&id, _)| id)
        .collect();
    gone.sort_unstable();
    for id in gone {
        let mut operation = state.operations[&id].clone();
        let change = change_of(&operation).unwrap_or(NetworkChange { paid_for_success: false, is_gone: true });
        let outcome = if change.paid_for_success && !change.is_gone {
            "completed"
        } else if change.is_gone || !is_long_gap {
            "abandoned"
        } else {
            "ended"
        };
        let otype: String = db
            .prepare_cached("SELECT title FROM storyline WHERE storyline_id = ?1")?
            .query_row([operation.db_id], |row| row.get(0))?;
        finish(state, db, &mut operation, &otype, outcome, ctx.today - 1)?;
        update_storyline(db, &operation)?;
        state.operations.insert(id, operation);
    }
    Ok(())
}

/// Adds the events of the chapters that were finished on these days and are not known yet.
fn add_chapters(
    state: &mut CampaignState,
    db: &Connection,
    operation: &StorylineStateRec,
    otype: &str,
    days: &[i64],
) -> SqlResult<()> {
    let known = state.operation_chapters.get(&operation.db_id).copied().unwrap_or(0);
    let is_known = is_known_country(state, operation.country_db_id);
    for (index, &day) in (1..).zip(days).filter(|&(index, _)| index > known) {
        let description = get_or_add_desc(state, db, &format!("{otype}|{index}"))?;
        emit_event(state, db, None, HistoricalEventRow {
            event_type: "espionage_operation_chapter",
            start_date_days: day,
            is_known,
            country_id: operation.country_db_id,
            target_country_id: operation.target_country_db_id,
            leader_id: operation.leader_db_id,
            description_id: Some(description),
            storyline_id: Some(operation.db_id),
            stage_index: Some(index),
            ..Default::default()
        })?;
        state.operation_chapters.insert(operation.db_id, index);
    }
    Ok(())
}

/// Ends the operation. A successful one that lacks only its last chapter gets it.
fn finish(
    state: &mut CampaignState,
    db: &Connection,
    operation: &mut StorylineStateRec,
    otype: &str,
    outcome: &'static str,
    day: i64,
) -> SqlResult<()> {
    let day = day.max(operation.start_date_days);
    operation.state = outcome;
    operation.end_date_days = Some(day);
    if outcome == "completed" {
        operation.progress = Some(1.0);
        let chapters = state.game_meta.operation_chapters.get(otype).copied().unwrap_or(0);
        let known = state.operation_chapters.get(&operation.db_id).copied().unwrap_or(0);
        if chapters > 1 && known == chapters - 1 {
            add_chapters(state, db, operation, otype, &vec![day; chapters as usize])?;
        }
    }
    match operation.span_event_id {
        Some(event) => end_event(db, event, day),
        None => Ok(()),
    }
}

fn is_known_country(state: &CampaignState, db_id: Option<i64>) -> bool {
    // Espionage is only disclosed to the player's own country, whose events are always known.
    db_id.is_some() && db_id == state.player_db_id
}

fn proc_assets(
    state: &mut CampaignState,
    save: &SaveData<'_>,
    ctx: &SaveContext<'_>,
    db: &Connection,
) -> SqlResult<()> {
    // asset -> (its network, the operation that it is assigned to)
    let mut present: FxHashMap<i64, (&SpyNetworkRec<'_>, Option<i64>)> = FxHashMap::default();
    for network in save.spy_networks.values() {
        present.extend(network.stored_assets.iter().map(|&asset| (asset, (network, None))));
    }
    for op in &save.espionage_ops {
        let operation = state.operations.get(&op.id).map(|operation| operation.db_id);
        if let Some(network) = op.spy_network.and_then(|id| save.spy_networks.get(&id)) {
            present.extend(op.assigned_assets.iter().map(|&asset| (asset, (network, operation))));
        }
    }

    for id in sorted_keys(&present) {
        let (network, operation) = present[&id];
        let pair = owner_and_target(state, ctx, network);
        let (Some((owner, target)), Some(rec)) = (pair, save.espionage_assets.get(&id)) else {
            present.remove(&id);
            continue;
        };
        if let Some(asset) = state.espionage_assets.get_mut(&id) {
            if asset.operation_db_id != operation {
                asset.operation_db_id = operation;
                update!(db, espionage_asset where espionage_asset_id = asset.db_id, { operation_id: operation })?;
            }
            continue;
        }
        let name = rec.name_raw.map(|name| clausewitz_slice_to_py_json(name, ""));
        state.ids.espionage_asset += 1;
        let db_id = state.ids.espionage_asset;
        insert!(db, espionage_asset {
            espionage_asset_id: db_id,
            espionage_asset_id_in_game: id,
            country_id: owner,
            target_country_id: target,
            asset_type: rec.atype,
            name: name,
            start_date_days: ctx.today,
            operation_id: operation,
        })?;
        let description = get_or_add_desc(state, db, &format!("{}|{}", rec.atype, name.unwrap_or_default()))?;
        let event_id = emit_event(state, db, None, HistoricalEventRow {
            event_type: "espionage_asset",
            start_date_days: ctx.today,
            is_known: has_met(state, ctx, network),
            country_id: Some(owner),
            target_country_id: Some(target),
            description_id: Some(description),
            ..Default::default()
        })?;
        state.espionage_assets.insert(id, EspionageAssetState {
            db_id,
            event_id,
            operation_db_id: operation,
            start_date_days: ctx.today,
        });
    }

    for id in sorted_keys(&state.espionage_assets) {
        if present.contains_key(&id) {
            continue;
        }
        let asset = state.espionage_assets.remove(&id).unwrap();
        let end = (ctx.today - 1).max(asset.start_date_days);
        update!(db, espionage_asset where espionage_asset_id = asset.db_id, {
            end_date_days: end,
            operation_id: None::<i64>,
        })?;
        if let Some(event) = asset.event_id {
            end_event(db, event, end)?;
        }
    }
    Ok(())
}

/// The reports on other countries that the player has. The save can have the same one twice.
fn proc_intel_reports(state: &mut CampaignState, ctx: &SaveContext<'_>, db: &Connection) -> SqlResult<()> {
    let Some(player) = ctx.player_country_id.and_then(|id| ctx.country_rec_map.get(&id)) else {
        return Ok(());
    };
    let player_db_id = state.countries[&player.id].db_id;
    for rec in &player.intel {
        let Some(target) = state.countries.get(&rec.country) else {
            continue;
        };
        let (target_db_id, is_known) = (target.db_id, target.has_met_player());
        for report in &rec.reports {
            let Some(end) = date_to_days(report.end_date).filter(|&end| end >= ctx.today) else {
                continue;
            };
            let description = get_or_add_desc(state, db, &format!("{}|{}", report.category, report.level))?;
            if !state.known_reports.insert((target_db_id, description, end)) {
                continue;
            }
            emit_event(state, db, None, HistoricalEventRow {
                event_type: "intel_report",
                start_date_days: ctx.today,
                end_date_days: Some(end),
                is_known,
                country_id: Some(player_db_id),
                target_country_id: Some(target_db_id),
                description_id: Some(description),
                ..Default::default()
            })?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::infiltration_level;

    #[test]
    fn infiltration_follows_from_the_points() {
        assert_eq!(infiltration_level(0.0), 0.0);
        assert_eq!(infiltration_level(5.0), 1.0);
        assert_eq!(infiltration_level(15.0), 2.0);
        assert_eq!(infiltration_level(6375.0), 50.0);
    }
}
