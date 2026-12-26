//! What the player gets to know of the other countries: their intel, as in the game, decides whether an
//! event is known to them. `visibility.py` has the same rules for the data of countries.

use rusqlite::{Connection, Result as SqlResult};

use crate::importer::clausewitz_json::date_to_days;
use crate::importer::extract_full::IntelRec;
use crate::importer::sql::update;
use crate::importer::state::{CampaignState, CountryState};

/// Levels of intel per category, in the order of the constants below
pub type IntelLevels = [i64; 5];

pub const GOVERNMENT: usize = 0;
pub const DIPLOMACY: usize = 1;
pub const ECONOMY: usize = 2;
pub const TECHNOLOGY: usize = 3;
pub const MILITARY: usize = 4;
const CATEGORY_NAMES: [&str; 5] = ["government", "diplomacy", "economy", "technology", "military"];

const LOW: i64 = 1;
const MEDIUM: i64 = 2;
const FULL: i64 = 4;

pub const NO_INTEL: IntelLevels = [0; 5];
pub const FULL_INTEL: IntelLevels = [FULL; 5];

/// The intel that gives the levels Low, Medium and High of each category. All are Full from 99 on.
const THRESHOLDS: [[f64; 3]; 5] = [
    [10.0, 40.0, 70.0],
    [20.0, 50.0, 80.0],
    [30.0, 60.0, 90.0],
    [30.0, 60.0, 90.0],
    [30.0, 60.0, 90.0],
];

/// The levels that follow from the intel and the reports that are still valid.
pub fn intel_levels(rec: &IntelRec<'_>, today: i64) -> IntelLevels {
    if rec.intel >= 99.0 {
        return FULL_INTEL;
    }
    let mut levels = THRESHOLDS.map(|limits| limits.iter().filter(|&&limit| rec.intel >= limit).count() as i64);
    for report in &rec.reports {
        let category = CATEGORY_NAMES.iter().position(|&name| name == report.category);
        let is_valid = date_to_days(report.end_date).is_some_and(|end| end >= today);
        if let (Some(category), true) = (category, is_valid) {
            levels[category] = levels[category].max(report.level.min(FULL));
        }
    }
    levels
}

enum Disclosure {
    /// Only the country itself knows
    Own,
    /// The country and the target know
    Involved,
    /// Everyone who has met the country
    Contact,
    /// Those who have this level of intel in a category, on the country or on the target
    Intel(usize, i64),
}

/// Like the interface of the game: what no window shows of another country is only known to the country.
fn disclosure(event_type: &str) -> Disclosure {
    use Disclosure::*;
    match event_type {
        "researched_technology" | "tradition" | "ascension_perk" | "edict" | "new_policy" | "changed_policy"
        | "species_rights_reform" | "agenda_preparation" | "agenda_launch" | "councilor" | "new_faction"
        | "faction_leader" | "leader_recruited" | "leader_died" | "leader_left_country" | "leader_changed_ethic"
        | "level_up" | "gained_trait" | "lost_trait" | "discovered_new_system" | "discovered_anomaly"
        | "researched_anomaly" | "excavated_dig_site" | "explored_astral_rift" | "acquired_relic"
        | "first_contact_process" | "first_contact_stage" | "situation" | "situation_stage" | "special_project"
        | "crisis_level_up" => Own,
        // The target is not told of the spies.
        "espionage_operation" | "espionage_operation_chapter" | "spy_network" | "espionage_asset"
        | "intel_report" => Own,
        "first_contact" | "envoy_community" | "envoy_federation" | "envoy_improving_relations"
        | "envoy_harming_relations" => Involved,
        "ruled_empire" | "government_reform" | "capital_relocation" => Intel(GOVERNMENT, LOW),
        "governed_sector" | "governed_planet" => Intel(GOVERNMENT, MEDIUM),
        "sent_rivalry" | "received_rivalry" | "formed_federation" | "founded_federation" | "joined_federation"
        | "left_federation" | "dissolved_federation" | "federation_president" | "federation_level_up"
        | "federation_renamed" => Intel(DIPLOMACY, LOW),
        "defensive_pact" | "non_aggression_pact" | "commercial_pact" | "research_agreement"
        | "migration_treaty" | "embassy" | "closed_borders" | "received_closed_borders" => Intel(DIPLOMACY, MEDIUM),
        "colonization" | "terraforming" | "habitat_ringworld_construction" | "sector_creation" => Intel(ECONOMY, LOW),
        "fleet_command" => Intel(MILITARY, MEDIUM),
        _ => Contact,
    }
}

/// Whether the player's intel is enough to know of the event. They must also have met the countries.
pub fn is_disclosed(state: &CampaignState, event_type: &str, country: Option<i64>, target: Option<i64>) -> bool {
    let is_player = |id: Option<i64>| id.is_some() && id == state.player_db_id;
    match disclosure(event_type) {
        Disclosure::Contact => true,
        Disclosure::Own => is_player(country),
        Disclosure::Involved => is_player(country) || is_player(target),
        Disclosure::Intel(category, level) => [country, target]
            .into_iter()
            .flatten()
            .any(|id| state.intel.get(&id).is_some_and(|levels| levels[category] >= level)),
    }
}

/// The lasting states that the player finds out about when their intel becomes sufficient.
const LASTING_STATES: &str = "'ruled_empire','federation_president','sent_rivalry','received_rivalry',\
    'defensive_pact','non_aggression_pact','commercial_pact','research_agreement','migration_treaty','embassy',\
    'closed_borders','received_closed_borders','fleet_command'";

/// Makes the events known that began when the player had less intel on the country or had not met it, and still last.
pub fn disclose_lasting_events(state: &CampaignState, db: &Connection, country: i64) -> SqlResult<()> {
    let has_met = |id: i64| {
        let is_met = |c: &CountryState| c.db_id == id && c.has_met_player();
        state.countries.values().any(is_met)
    };
    let sql = format!(
        "SELECT historical_event_id, event_type, country_id, target_country_id FROM historical_event \
         WHERE (country_id = ?1 OR target_country_id = ?1) AND end_date_days IS NULL \
         AND NOT event_is_known_to_player AND event_type IN ({LASTING_STATES}) \
         AND NOT EXISTS (SELECT 1 FROM fleet f WHERE f.fleet_id = historical_event.fleet_id AND f.is_civilian_fleet)"
    );
    let mut statement = db.prepare_cached(&sql)?;
    let mut rows = statement.query([country])?;
    while let Some(row) = rows.next()? {
        let (id, event_type): (i64, String) = (row.get(0)?, row.get(1)?);
        let (country, target): (Option<i64>, Option<i64>) = (row.get(2)?, row.get(3)?);
        if [country, target].into_iter().flatten().all(has_met) && is_disclosed(state, &event_type, country, target) {
            update!(db, historical_event where historical_event_id = id, { event_is_known_to_player: true })?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::importer::extract_full::IntelReportRec;

    #[test]
    fn levels_follow_from_intel_and_valid_reports() {
        let levels = |intel, reports: &[(&'static str, i64, &'static str)]| {
            let reports = reports
                .iter()
                .map(|&(category, level, end_date)| IntelReportRec { category, level, end_date })
                .collect();
            intel_levels(&IntelRec { country: 1, intel, reports }, date_to_days("2300.01.01").unwrap())
        };
        assert_eq!(levels(9.9, &[]), NO_INTEL);
        assert_eq!(levels(10.0, &[]), [1, 0, 0, 0, 0]);
        assert_eq!(levels(50.0, &[]), [2, 2, 1, 1, 1]);
        assert_eq!(levels(98.0, &[]), [3, 3, 3, 3, 3]);
        assert_eq!(levels(99.0, &[]), FULL_INTEL);
        assert_eq!(levels(10.0, &[("military", 2, "2300.05.01")]), [1, 0, 0, 0, 2]);
        assert_eq!(levels(10.0, &[("military", 2, "2299.12.30")]), [1, 0, 0, 0, 0]);
        assert_eq!(levels(60.0, &[("economy", 1, "2300.05.01"), ("other", 3, "2300.05.01")]), [2, 2, 2, 2, 2]);
    }
}
