//! Writes rows into the game database (tables of `schema.sql`) with cached prepared statements.
//!
//! `insert!` and `update!` name every column next to its value. A column that is left out is NULL in a
//! new row, and keeps its value in an update.

use rusqlite::{Connection, Result as SqlResult, ToSql};

pub fn execute(db: &Connection, sql: &str, params: &[&dyn ToSql]) -> SqlResult<()> {
    db.prepare_cached(sql)?.execute(params).map(|_| ())
}

/// `insert!(db, table { column: value, ... })?;`
macro_rules! insert {
    ($db:expr, $table:ident { $first:ident: $first_value:expr $(, $column:ident: $value:expr)* $(,)? }) => {
        $crate::importer::sql::execute(
            $db,
            concat!(
                "INSERT INTO ", stringify!($table), " (", stringify!($first) $(, ",", stringify!($column))*,
                ") VALUES (?" $(, $crate::importer::sql::placeholder!($column))*, ")"
            ),
            rusqlite::params![$first_value $(, $value)*],
        )
    };
}

/// `update!(db, table where key_column = id, { column: value, ... })?;`
macro_rules! update {
    ($db:expr, $table:ident where $key:ident = $id:expr,
     { $first:ident: $first_value:expr $(, $column:ident: $value:expr)* $(,)? }) => {
        $crate::importer::sql::execute(
            $db,
            concat!(
                "UPDATE ", stringify!($table), " SET ", stringify!($first), "=?"
                $(, ",", stringify!($column), "=?")*, " WHERE ", stringify!($key), "=?"
            ),
            rusqlite::params![$first_value $(, $value)*, $id],
        )
    };
}

macro_rules! placeholder {
    ($column:ident) => {
        ",?"
    };
}

pub(crate) use {insert, placeholder, update};

#[derive(Default)]
pub struct HistoricalEventRow<'a> {
    pub id: i64,
    pub event_type: &'a str,
    pub start_date_days: i64,
    pub end_date_days: Option<i64>,
    pub is_known: bool,
    pub country_id: Option<i64>,
    pub leader_id: Option<i64>,
    pub war_id: Option<i64>,
    pub combat_id: Option<i64>,
    pub system_id: Option<i64>,
    pub planet_id: Option<i64>,
    pub faction_id: Option<i64>,
    pub description_id: Option<i64>,
    pub target_country_id: Option<i64>,
    pub fleet_id: Option<i64>,
    pub federation_id: Option<i64>,
    pub storyline_id: Option<i64>,
    pub stage_index: Option<i64>,
}

pub fn insert_event(db: &Connection, row: &HistoricalEventRow<'_>) -> SqlResult<()> {
    insert!(db, historical_event {
        historical_event_id: row.id,
        event_type: row.event_type,
        start_date_days: row.start_date_days,
        end_date_days: row.end_date_days,
        event_is_known_to_player: row.is_known,
        country_id: row.country_id,
        leader_id: row.leader_id,
        war_id: row.war_id,
        combat_id: row.combat_id,
        system_id: row.system_id,
        planet_id: row.planet_id,
        faction_id: row.faction_id,
        description_id: row.description_id,
        target_country_id: row.target_country_id,
        fleet_id: row.fleet_id,
        federation_id: row.federation_id,
        storyline_id: row.storyline_id,
        stage_index: row.stage_index,
    })
}

/// Ends an event that the player may have found out about since it began.
pub fn end_disclosed_event(db: &Connection, id: i64, end_date: i64, is_known: bool) -> SqlResult<()> {
    let sql = "UPDATE historical_event SET end_date_days=?1, \
               event_is_known_to_player=(event_is_known_to_player OR ?2) WHERE historical_event_id=?3";
    execute(db, sql, rusqlite::params![end_date, is_known, id])
}

pub fn end_event(db: &Connection, id: i64, end_date: i64) -> SqlResult<()> {
    update!(db, historical_event where historical_event_id = id, { end_date_days: end_date })
}
