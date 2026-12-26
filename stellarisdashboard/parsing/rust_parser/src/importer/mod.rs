//! Imports save files into the SQLite database of a campaign, for Python (via PyO3).
//!
//! `extract_full` reads a save into typed records, the processors (`proc_*`) compare
//! them with the in-memory `CampaignState` and write the changes with the macros of `sql`. `hydrate`
//! rebuilds the state from an existing database, so an import can continue it.

pub mod clausewitz_json;
pub mod disclosure;
pub mod extract_full;
pub mod hydrate;
pub mod proc_core;
pub mod proc_espionage;
pub mod proc_events;
pub mod proc_system_objects;
pub mod sql;
pub mod state;

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::sync::{mpsc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use pyo3::exceptions::PyRuntimeError;
use pyo3::prelude::*;
use rusqlite::{params, Connection};
use rustc_hash::FxHashSet;

use crate::importer::clausewitz_json::date_to_days;
use crate::importer::extract_full::{extract_save, extract_save_from_text, OwnedSave, SaveData};
use crate::importer::hydrate::hydrate_from_db;
use crate::importer::proc_core::run_all_processors;
use crate::importer::sql::insert;
use crate::importer::state::{CampaignState, GameInfoMetadata};
use crate::zip_io::read_zip_entry;

#[derive(IntoPyObject)]
struct Timings {
    parse: f64,
    import: f64,
}

/// What became of one save, a dict in Python.
#[derive(IntoPyObject)]
struct SaveOutcome {
    game_date: Option<String>,
    /// False if there was an error, or a gamestate of this date exists already
    imported: bool,
    /// The step that failed: "parse" or "import"
    failed_stage: Option<&'static str>,
    error: Option<String>,
    timings: Timings,
}

/// A save that was read by a parser thread.
struct ParsedSave {
    /// `None` for a text
    path: Option<String>,
    /// Bytes of the file
    size: Option<i64>,
    contents: Result<Contents, String>,
    seconds: f64,
}

enum Contents {
    Save(OwnedSave),
    /// The game date of a save that was not read further
    AlreadyImported(String),
}

impl ParsedSave {
    fn read(read: impl FnOnce() -> Result<Contents, String>) -> Self {
        let start = Instant::now();
        let contents = catch_panic(read).and_then(|contents| match contents {
            Contents::Save(save) if date_to_days(save.data().date).is_none() => {
                Err("missing or invalid date".to_string())
            }
            contents => Ok(contents),
        });
        Self {
            path: None,
            size: None,
            contents,
            seconds: start.elapsed().as_secs_f64(),
        }
    }

    fn read_file(path: &str, imported_dates: &FxHashSet<i64>) -> Self {
        let mut size = None;
        let save = Self::read(|| {
            let zip = std::fs::read(path).map_err(|e| format!("could not read the file: {e}"))?;
            size = Some(zip.len() as i64);
            match meta_date(&zip) {
                Some(date) if date_to_days(&date).is_some_and(|days| imported_dates.contains(&days)) => {
                    Ok(Contents::AlreadyImported(date))
                }
                _ => extract_save(&zip).map(Contents::Save),
            }
        });
        Self {
            path: Some(path.to_string()),
            size,
            ..save
        }
    }
}

/// The game date in the small `meta` file of a save.
fn meta_date(zip: &[u8]) -> Option<String> {
    let meta = read_zip_entry(zip, "meta").ok()?;
    let line = meta
        .as_bytes()
        .split(|&b| b == b'\n')
        .find_map(|line| line.strip_prefix(b"date=\""))?;
    let end = line.iter().position(|&b| b == b'"')?;
    String::from_utf8(line[..end].to_vec()).ok()
}

/// Turns a panic into an error, so that one broken save does not end the import of the others.
fn catch_panic<T>(f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|panic| {
        let message = panic
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| panic.downcast_ref::<&str>().copied())
            .unwrap_or("unknown reason");
        Err(format!("the importer panicked: {message}"))
    })
}

/// Tables and indexes of a game database, generated from the Python models by `schema.py`.
pub const SCHEMA_SQL: &str = include_str!("schema.sql");

/// Stored in the `user_version` of the databases. Another one means that the tables are different.
pub fn schema_version() -> i32 {
    (crc32fast::hash(SCHEMA_SQL.as_bytes()) >> 1) as i32
}

/// Windows refuses to rename a file while someone has it open, e.g. the dashboard, which checks the
/// version of a changed database, or a virus scanner. They are done soon.
fn rename_when_unused(from: &Path, to: &Path) -> std::io::Result<()> {
    let start = Instant::now();
    loop {
        match std::fs::rename(from, to) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound && start.elapsed() < Duration::from_secs(5) => {
                std::thread::sleep(Duration::from_millis(50));
            }
            result => return result,
        }
    }
}

/// Opens the database of a game, which is created if necessary. A database that was created with
/// another schema is renamed and replaced by a new one.
fn open_database(path: &Path) -> Result<Connection, String> {
    let connect = || -> rusqlite::Result<(Connection, bool)> {
        let conn = Connection::open(path)?;
        conn.busy_timeout(Duration::from_secs(30))?;
        conn.set_prepared_statement_cache_capacity(200); // enough for every statement of the importer
        // In one transaction, so that nobody sees an incomplete database.
        conn.execute_batch("BEGIN IMMEDIATE")?;
        if conn.query_row("SELECT count(*) = 0 FROM sqlite_master", [], |row| row.get(0))? {
            conn.execute_batch(SCHEMA_SQL)?;
            conn.pragma_update(None, "user_version", schema_version())?;
        }
        conn.execute_batch("COMMIT")?;
        let version: i32 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        Ok((conn, version == schema_version()))
    };
    let (mut conn, up_to_date) = connect().map_err(|e| e.to_string())?;
    if !up_to_date {
        // Move the contents of the write-ahead log into the database, then close it.
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
            .map_err(|e| e.to_string())?;
        conn.close().map_err(|(_, e)| e.to_string())?;
        let renamed = (1..)
            .map(|n| path.with_extension(format!("db.outdated{n}")))
            .find(|p| !p.exists())
            .expect("a free file name");
        rename_when_unused(path, &renamed)
            .map_err(|e| format!("could not rename the outdated database: {e}"))?;
        conn = connect().map_err(|e| e.to_string())?.0;
    }
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA cache_size = -64000;
         PRAGMA temp_store = MEMORY;
         PRAGMA foreign_keys = OFF;",
    )
    .map_err(|e| e.to_string())?;
    Ok(conn)
}

/// The open database of a campaign and the state that belongs to it.
struct Campaign {
    conn: Connection,
    state: CampaignState,
    /// SQLite's counter of the commits by other connections when `state` was loaded;
    /// `None` if the state does not match the database anymore.
    data_version: Option<i64>,
}

impl Campaign {
    fn open(db_path: &Path, game_name: String, game_meta: GameInfoMetadata) -> Result<Self, String> {
        if let Some(folder) = db_path.parent() {
            std::fs::create_dir_all(folder).map_err(|e| format!("could not create {folder:?}: {e}"))?;
        }
        let open = || -> Result<Self, String> {
            let mut campaign = Self {
                conn: open_database(db_path)?,
                state: CampaignState::new(game_name, game_meta),
                data_version: None,
            };
            campaign.refresh().map_err(|e| e.to_string())?;
            Ok(campaign)
        };
        open().map_err(|e| format!("could not open the database {db_path:?}: {e}"))
    }

    /// Loads the state again if it does not match the database (after a rollback, or if someone else
    /// wrote to it). Up to date until the end of a transaction if called inside of one.
    fn refresh(&mut self) -> rusqlite::Result<()> {
        let version = self
            .conn
            .query_row("PRAGMA data_version", [], |row| row.get(0))?;
        if self.data_version != Some(version) {
            self.reload()?;
            self.data_version = Some(version);
        }
        Ok(())
    }

    fn reload(&mut self) -> rusqlite::Result<()> {
        self.state = hydrate_from_db(&self.conn, &self.state.game_name, self.state.game_meta.clone())?;
        Ok(())
    }

    /// Imports the saves in one transaction. A save that fails is skipped, an error is returned
    /// only if nothing was imported because the database could not be written.
    fn import_saves(
        &mut self,
        saves: impl Iterator<Item = ParsedSave>,
        replace_existing: bool,
    ) -> Result<Vec<SaveOutcome>, String> {
        let result = (|| -> rusqlite::Result<_> {
            self.conn.execute_batch("BEGIN IMMEDIATE")?;
            self.refresh()?;
            let outcomes = saves
                .map(|save| self.import_save(save, replace_existing))
                .collect::<rusqlite::Result<_>>()?;
            self.conn.execute_batch("COMMIT")?;
            Ok(outcomes)
        })();
        result.map_err(|e| {
            let _ = self.conn.execute_batch("ROLLBACK");
            self.data_version = None;
            format!("could not write the database: {e}")
        })
    }

    fn import_save(&mut self, save: ParsedSave, replace_existing: bool) -> rusqlite::Result<SaveOutcome> {
        let start = Instant::now();
        let mut outcome = SaveOutcome {
            game_date: None,
            imported: false,
            failed_stage: None,
            error: None,
            timings: Timings {
                parse: save.seconds,
                import: 0.0,
            },
        };
        match save.contents {
            Err(error) => {
                outcome.failed_stage = Some("parse");
                outcome.error = Some(error);
            }
            Ok(Contents::AlreadyImported(date)) => outcome.game_date = Some(date),
            Ok(Contents::Save(save)) => {
                outcome.game_date = Some(save.data().date.to_string());
                self.conn.execute_batch("SAVEPOINT save")?;
                let result = catch_panic(|| {
                    self.process(save.data(), replace_existing)
                        .map_err(|e| e.to_string())
                });
                match result {
                    Ok(imported) => outcome.imported = imported,
                    Err(error) => {
                        self.conn.execute_batch("ROLLBACK TO save")?;
                        self.reload()?;
                        outcome.failed_stage = Some("import");
                        outcome.error = Some(error);
                    }
                }
                self.conn.execute_batch("RELEASE save")?;
            }
        }
        outcome.timings.import = start.elapsed().as_secs_f64();
        if let (Some(path), true) = (save.path, outcome.imported || outcome.error.is_some()) {
            self.record_import(&path, save.size, &outcome)?;
        }
        Ok(outcome)
    }

    /// Keeps how an import went, for the Activity page.
    fn record_import(&self, path: &str, size: Option<i64>, outcome: &SaveOutcome) -> rusqlite::Result<()> {
        // with what this transaction has written so far, but without the write-ahead log
        let db_size: i64 = self.conn.query_row(
            "SELECT page_count * page_size FROM pragma_page_count(), pragma_page_size()",
            [],
            |row| row.get(0),
        )?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        insert!(&self.conn, save_import {
            finished_at: now.as_secs_f64(),
            save_path: path,
            date: outcome.game_date.as_deref().and_then(date_to_days),
            save_size: size,
            db_size: db_size,
            parse_seconds: outcome.timings.parse,
            import_seconds: outcome.timings.import,
            failed_stage: outcome.failed_stage,
            error: outcome.error,
        })
    }

    fn process(&mut self, save: &SaveData<'_>, replace_existing: bool) -> rusqlite::Result<bool> {
        if let (true, Some(game_id), Some(date)) =
            (replace_existing, self.state.game_id, date_to_days(save.date))
        {
            if self.state.seen_dates.contains(&date) {
                delete_gamestate(&self.conn, game_id, date)?;
                self.reload()?;
            }
        }
        run_all_processors(&mut self.state, save, &self.conn)
    }
}

/// Deletes the gamestate of a date with the statistics that belong to it.
fn delete_gamestate(conn: &Connection, game_id: i64, date: i64) -> rusqlite::Result<()> {
    const GAMESTATE: &str = "SELECT gamestate_id FROM gamestate WHERE game_id=?1 AND date=?2";
    for (table, column) in [
        ("budget_item", "country_data_id"),
        ("internal_market_resource", "country_data_id"),
        ("galactic_market_resource", "country_data_id"),
        ("planetstats", "countrydata_id"),
        ("popstats_ethos", "country_data_id"),
        ("popstats_faction", "country_data_id"),
        ("popstats_job", "country_data_id"),
        ("popstats_species", "country_data_id"),
        ("popstats_stratum", "country_data_id"),
    ] {
        conn.execute(
            &format!(
                "DELETE FROM {table} WHERE {column} IN \
                 (SELECT country_data_id FROM country_data WHERE game_state_id IN ({GAMESTATE}))"
            ),
            params![game_id, date],
        )?;
    }
    for table in ["galactic_market_resource", "country_data"] {
        conn.execute(
            &format!("DELETE FROM {table} WHERE game_state_id IN ({GAMESTATE})"),
            params![game_id, date],
        )?;
    }
    conn.execute(
        "DELETE FROM gamestate WHERE game_id=?1 AND date=?2",
        params![game_id, date],
    )?;
    Ok(())
}

/// Imports the saves of one campaign into its database, which is created if necessary.
#[pyclass]
pub struct CampaignImporter {
    campaign: Mutex<Option<Campaign>>,
}

impl CampaignImporter {
    /// Runs `f` on the open campaign without holding the GIL.
    fn with_campaign<T: Send>(
        &self,
        py: Python<'_>,
        f: impl FnOnce(&mut Campaign) -> Result<T, String> + Send,
    ) -> PyResult<T> {
        py.detach(|| {
            let mut campaign = self.campaign.lock().map_err(|e| e.to_string())?;
            f(campaign.as_mut().ok_or("the importer is closed")?)
        })
        .map_err(PyRuntimeError::new_err)
    }
}

#[pymethods]
impl CampaignImporter {
    /// `metadata` is a `game_info.ImporterMetadata`.
    #[new]
    fn new(
        py: Python<'_>,
        db_path: String,
        game_name: String,
        metadata: GameInfoMetadata,
    ) -> PyResult<Self> {
        let campaign = py
            .detach(|| Campaign::open(Path::new(&db_path), game_name, metadata))
            .map_err(PyRuntimeError::new_err)?;
        Ok(Self {
            campaign: Mutex::new(Some(campaign)),
        })
    }

    /// Imports the save files in the given order, in one transaction, and returns the outcome of each.
    /// Up to `threads` saves are read at the same time.
    #[pyo3(signature = (save_paths, threads=1, replace_existing=false))]
    fn import_saves(
        &self,
        py: Python<'_>,
        save_paths: Vec<String>,
        threads: usize,
        replace_existing: bool,
    ) -> PyResult<Vec<SaveOutcome>> {
        self.with_campaign(py, |campaign| {
            campaign.refresh().map_err(|e| e.to_string())?;
            let imported_dates = match replace_existing {
                true => FxHashSet::default(),
                false => campaign.state.seen_dates.clone(),
            };
            let threads = threads.clamp(1, save_paths.len().max(1));
            std::thread::scope(|scope| {
                // The threads take turns. Each waits until its save is wanted before it reads the
                // next one, which limits the number of saves in memory.
                let parsers: Vec<_> = (0..threads)
                    .map(|first| {
                        let (sender, receiver) = mpsc::sync_channel(0);
                        let paths = save_paths.iter().skip(first).step_by(threads);
                        let imported_dates = &imported_dates;
                        scope.spawn(move || {
                            for path in paths {
                                if sender.send(ParsedSave::read_file(path, imported_dates)).is_err() {
                                    return; // the import was aborted
                                }
                            }
                        });
                        receiver
                    })
                    .collect();
                let saves = (0..save_paths.len())
                    .map(|i| parsers[i % threads].recv().expect("a parser thread ended early"));
                campaign.import_saves(saves, replace_existing)
            })
        })
    }

    /// Imports the text of a gamestate, for tests.
    #[pyo3(signature = (gamestate, replace_existing=false))]
    fn import_gamestate_str(
        &self,
        py: Python<'_>,
        gamestate: String,
        replace_existing: bool,
    ) -> PyResult<SaveOutcome> {
        self.with_campaign(py, |campaign| {
            let save = ParsedSave::read(|| {
                extract_save_from_text(gamestate.as_bytes()).map(Contents::Save)
            });
            let mut outcomes = campaign.import_saves(std::iter::once(save), replace_existing)?;
            Ok(outcomes.remove(0))
        })
    }

    fn close(&self, py: Python<'_>) {
        py.detach(|| {
            if let Ok(mut campaign) = self.campaign.lock() {
                *campaign = None;
            }
        })
    }

    fn __enter__(slf: PyRef<'_, Self>) -> PyRef<'_, Self> {
        slf
    }

    fn __exit__(
        &self,
        py: Python<'_>,
        _exc_type: &Bound<'_, PyAny>,
        _exc_val: &Bound<'_, PyAny>,
        _exc_tb: &Bound<'_, PyAny>,
    ) {
        self.close(py);
    }
}
