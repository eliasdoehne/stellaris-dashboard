use crate::config::AppConfig;
use rusqlite::Connection;

pub const CRISIS_COUNTRY_TYPES: &[&str] = &[
    "extradimensional",
    "extradimensional_2",
    "extradimensional_3",
    "swarm",
    "ai_empire",
    "synth_queen_storm",
    "synth_queen",
    "awakened_synth_queen",
    "gray_goo",
    "voidworms_crisis",
    "awakened_marauders",
];

pub const REAL_COUNTRY_TYPES: &[&str] = &["default", "fallen_empire", "awakened_fallen_empire"];

pub fn is_real_country(country_type: Option<&str>) -> bool {
    matches!(country_type, Some(t) if REAL_COUNTRY_TYPES.contains(&t))
}

pub fn is_crisis_country(country_type: Option<&str>) -> bool {
    matches!(country_type, Some(t) if CRISIS_COUNTRY_TYPES.contains(&t))
}

pub fn is_observer_game(conn: &Connection) -> bool {
    let player_name: Option<String> = conn
        .query_row("SELECT player_country_name FROM game LIMIT 1", [], |r| r.get(0))
        .ok()
        .flatten();
    if player_name.as_deref() != Some("Observer Mode") {
        return false;
    }
    let has_any: bool = conn
        .query_row("SELECT 1 FROM country LIMIT 1", [], |_| Ok(true))
        .unwrap_or(false);
    if !has_any {
        return false;
    }
    let has_any_player: bool = conn
        .query_row(
            "SELECT 1 FROM country WHERE is_player = 1 OR is_other_player = 1 LIMIT 1",
            [],
            |_| Ok(true),
        )
        .unwrap_or(false);
    !has_any_player
}

pub fn effective_show_everything(conn: &Connection, cfg: &AppConfig) -> bool {
    cfg.show_everything || is_observer_game(conn)
}

pub fn has_met_player(is_player: bool, first_player_contact_date: Option<i64>) -> bool {
    is_player || first_player_contact_date.is_some()
}

pub fn is_hidden_country(
    is_player: bool,
    is_other_player: bool,
    first_player_contact_date: Option<i64>,
    show_everything: bool,
    cfg: &AppConfig,
) -> bool {
    if is_other_player && cfg.hide_other_players {
        return true;
    }
    if !has_met_player(is_player, first_player_contact_date) && !show_everything {
        return true;
    }
    false
}

#[derive(Debug, Clone, Copy)]
pub struct IntelFlags<'a> {
    pub is_player: bool,
    pub attitude: &'a str,
    pub has_sensor_link: bool,
    pub has_research_agreement: bool,
    pub has_migration_treaty: bool,
    pub has_defensive_pact: bool,
    pub has_federation: bool,
}

impl<'a> IntelFlags<'a> {
    pub fn reveals_military(&self) -> bool {
        matches!(
            self.attitude,
            "friendly" | "loyal" | "disloyal" | "overlord" | "is_player"
        )
    }

    pub fn reveals_tech(&self) -> bool {
        self.reveals_military() || matches!(self.attitude, "protective" | "disloyal")
    }

    pub fn reveals_economy(&self) -> bool {
        self.reveals_tech() || matches!(self.attitude, "cordial" | "receptive")
    }

    pub fn reveals_demographic(&self) -> bool {
        self.reveals_economy() || matches!(self.attitude, "neutral" | "wary")
    }

    pub fn show_geography(&self) -> bool {
        self.is_player || self.attitude != "unknown"
    }

    pub fn show_tech(&self) -> bool {
        self.is_player || self.has_research_agreement || self.reveals_tech()
    }

    pub fn show_economic(&self) -> bool {
        self.is_player || self.has_sensor_link || self.reveals_economy()
    }

    pub fn show_demographic(&self) -> bool {
        self.is_player
            || self.reveals_demographic()
            || self.has_sensor_link
            || self.has_migration_treaty
    }

    pub fn show_military(&self) -> bool {
        self.is_player
            || self.has_sensor_link
            || self.reveals_military()
            || self.has_defensive_pact
            || self.has_federation
    }
}
