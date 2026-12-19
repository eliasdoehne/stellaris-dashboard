//! Native Rust save-to-SQLite importer exposed to Python via PyO3.
//!
//! Provides drop-in schema-compatible campaign ingestion (`CompatSqliteSink`, 43 tables / 45
//! processors) with one-time DB state hydration (`hydrate_from_db`) so existing SQLAlchemy
//! databases can be seamlessly resumed for incremental live saves or pipelined bulk imports.

pub mod clausewitz_json;
pub mod extract_full;
pub mod hydrate;
pub mod proc_core;
pub mod proc_events;
pub mod schema;
pub mod sink;
pub mod state;
pub mod writer_compat;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Instant;

use pyo3::exceptions::{PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList};
use rusqlite::{params, Connection};

use crate::importer::clausewitz_json::date_to_days;
use crate::importer::extract_full::{
    extract_save_direct, extract_save_from_bytes, extract_save_overlapped, OwnedSave,
};
use crate::importer::hydrate::hydrate_from_db;
use crate::importer::proc_core::run_all_processors;
use crate::importer::schema::{COMPAT_INDEXES_SQL, COMPAT_TABLES_SQL};
use crate::importer::state::{CampaignState, GameInfoMetadata};
use crate::importer::writer_compat::CompatSqliteSink;

fn configure_live_conn(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "PRAGMA busy_timeout = 30000;
         PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA cache_size = -64000;
         PRAGMA temp_store = MEMORY;
         PRAGMA foreign_keys = OFF;",
    )
}

fn ensure_compat_schema(conn: &Connection, include_indexes: bool) -> rusqlite::Result<()> {
    conn.execute_batch(COMPAT_TABLES_SQL)?;
    if include_indexes {
        conn.execute_batch(COMPAT_INDEXES_SQL)?;
    }
    Ok(())
}

#[inline]
fn query_data_version(conn: &Connection) -> i64 {
    conn.query_row("PRAGMA data_version;", [], |r| r.get(0))
        .unwrap_or(0)
}

struct SaveImportOutcome {
    save_path: String,
    game_date: Option<String>,
    date_days: Option<i64>,
    imported: bool,
    parse_s: f64,
    import_s: f64,
    error: Option<String>,
}

fn outcome_to_pydict<'py>(py: Python<'py>, o: &SaveImportOutcome) -> PyResult<Bound<'py, PyDict>> {
    let d = PyDict::new(py);
    d.set_item("save_path", &o.save_path)?;
    d.set_item("game_date", o.game_date.as_deref())?;
    d.set_item("date_days", o.date_days)?;
    d.set_item("imported", o.imported)?;
    d.set_item("error", o.error.as_deref())?;
    let timings = PyDict::new(py);
    timings.set_item("parse", o.parse_s)?;
    timings.set_item("import", o.import_s)?;
    d.set_item("timings", timings)?;
    Ok(d)
}

struct InnerImporter {
    conn: Connection,
    state: CampaignState,
    last_data_version: i64,
    dirty: bool,
}

fn build_game_meta(
    dig_site_stages: Option<HashMap<String, i64>>,
    hidden_situations: Option<HashSet<String>>,
    colonizable_planet_classes: Option<HashSet<String>>,
    real_country_types: Option<HashSet<String>>,
    crisis_country_types: Option<HashSet<String>>,
    end_game_crisis_types: Option<HashSet<String>>,
    megastructure_stages: Option<HashMap<String, (String, bool)>>,
    ship_size_hulls: Option<HashMap<String, usize>>,
    science_ship_sizes: Option<HashSet<String>>,
    mp_username: Option<String>,
) -> GameInfoMetadata {
    GameInfoMetadata {
        dig_site_stages: dig_site_stages.unwrap_or_default().into_iter().collect(),
        hidden_situations: hidden_situations.unwrap_or_default().into_iter().collect(),
        colonizable_planet_classes: colonizable_planet_classes
            .unwrap_or_default()
            .into_iter()
            .collect(),
        real_country_types: real_country_types.unwrap_or_default().into_iter().collect(),
        crisis_country_types: crisis_country_types
            .unwrap_or_default()
            .into_iter()
            .collect(),
        end_game_crisis_types: end_game_crisis_types
            .unwrap_or_default()
            .into_iter()
            .collect(),
        megastructure_stages: megastructure_stages
            .unwrap_or_default()
            .into_iter()
            .collect(),
        ship_size_hulls: ship_size_hulls.unwrap_or_default().into_iter().collect(),
        science_ship_sizes: science_ship_sizes.unwrap_or_default().into_iter().collect(),
        mp_username,
    }
}

fn rehydrate_preserving_meta(
    conn: &Connection,
    game_name: &str,
    game_meta: &GameInfoMetadata,
) -> rusqlite::Result<CampaignState> {
    let mut fresh = hydrate_from_db(conn, game_name)?;
    fresh.game_meta = game_meta.clone();
    Ok(fresh)
}

/// Delete an existing gamestate row (and all its cascade-owned snapshot rows) for `(game_id, date_days)`,
/// matching SQLAlchemy's `session.delete(gamestate)` cascade in `datamodel.GameState`.
/// Must be called inside an active transaction (`BEGIN IMMEDIATE`).
fn delete_existing_gamestate(
    conn: &Connection,
    game_id: i64,
    date_days: i64,
) -> rusqlite::Result<bool> {
    let gs_ids: Vec<i64> = {
        let mut stmt =
            conn.prepare_cached("SELECT gamestate_id FROM gamestate WHERE game_id=?1 AND date=?2")?;
        let rows = stmt
            .query_map(params![game_id, date_days], |r| r.get(0))?
            .collect::<Result<Vec<_>, _>>()?;
        rows
    };
    if gs_ids.is_empty() {
        return Ok(false);
    }
    for gs_id in gs_ids {
        conn.execute(
            "DELETE FROM budget_item WHERE country_data_id IN (SELECT country_data_id FROM country_data WHERE game_state_id=?1)",
            params![gs_id],
        )?;
        conn.execute(
            "DELETE FROM internal_market_resource WHERE country_data_id IN (SELECT country_data_id FROM country_data WHERE game_state_id=?1)",
            params![gs_id],
        )?;
        conn.execute(
            "DELETE FROM galactic_market_resource WHERE game_state_id=?1 OR country_data_id IN (SELECT country_data_id FROM country_data WHERE game_state_id=?1)",
            params![gs_id],
        )?;
        conn.execute(
            "DELETE FROM planetstats WHERE countrydata_id IN (SELECT country_data_id FROM country_data WHERE game_state_id=?1)",
            params![gs_id],
        )?;
        conn.execute(
            "DELETE FROM popstats_ethos WHERE country_data_id IN (SELECT country_data_id FROM country_data WHERE game_state_id=?1)",
            params![gs_id],
        )?;
        conn.execute(
            "DELETE FROM popstats_faction WHERE country_data_id IN (SELECT country_data_id FROM country_data WHERE game_state_id=?1)",
            params![gs_id],
        )?;
        conn.execute(
            "DELETE FROM popstats_job WHERE country_data_id IN (SELECT country_data_id FROM country_data WHERE game_state_id=?1)",
            params![gs_id],
        )?;
        conn.execute(
            "DELETE FROM popstats_species WHERE country_data_id IN (SELECT country_data_id FROM country_data WHERE game_state_id=?1)",
            params![gs_id],
        )?;
        conn.execute(
            "DELETE FROM popstats_stratum WHERE country_data_id IN (SELECT country_data_id FROM country_data WHERE game_state_id=?1)",
            params![gs_id],
        )?;
        conn.execute(
            "DELETE FROM country_data WHERE game_state_id=?1",
            params![gs_id],
        )?;
        conn.execute(
            "DELETE FROM gamestate WHERE gamestate_id=?1",
            params![gs_id],
        )?;
    }
    Ok(true)
}

/// Must be called after `BEGIN IMMEDIATE;` (so `PRAGMA data_version` observes all commits by
/// other connections/processes under the write lock). Re-hydrates `CampaignState` transparently
/// if another connection modified the DB or if a prior transaction was rolled back.
fn ensure_state_fresh(inner: &mut InnerImporter) -> Result<(), String> {
    let dv = query_data_version(&inner.conn);
    if inner.dirty || dv != inner.last_data_version {
        inner.conn.flush_prepared_statement_cache();
        let meta = inner.state.game_meta.clone();
        inner.state = rehydrate_preserving_meta(&inner.conn, &inner.state.game_name, &meta)
            .map_err(|e| format!("re-hydrate: {}", e))?;
        inner.last_data_version = dv;
        inner.dirty = false;
    }
    Ok(())
}

fn rollback_and_rehydrate(inner: &mut InnerImporter) {
    let _ = inner.conn.execute_batch("ROLLBACK;");
    inner.conn.flush_prepared_statement_cache();
    let meta = inner.state.game_meta.clone();
    match rehydrate_preserving_meta(&inner.conn, &inner.state.game_name, &meta) {
        Ok(fresh) => {
            inner.state = fresh;
            inner.last_data_version = query_data_version(&inner.conn);
            inner.dirty = false;
        }
        Err(_) => {
            inner.dirty = true;
        }
    }
}

enum ImportError {
    Parse(String),
    Import(String),
}

impl From<ImportError> for PyErr {
    fn from(e: ImportError) -> PyErr {
        match e {
            ImportError::Parse(m) => PyValueError::new_err(m),
            ImportError::Import(m) => PyRuntimeError::new_err(m),
        }
    }
}

fn import_owned_save_tx(
    inner: &mut InnerImporter,
    owned: &OwnedSave,
    label: &str,
    parse_s: f64,
    replace_existing: bool,
) -> Result<SaveImportOutcome, ImportError> {
    let game_date = if owned.data().date.is_empty() {
        None
    } else {
        Some(owned.data().date.to_string())
    };
    let date_days = game_date.as_deref().and_then(date_to_days);
    if date_days.is_none() {
        return Err(ImportError::Parse(format!(
            "missing or invalid date in save {}",
            label
        )));
    }

    let t1 = Instant::now();
    inner
        .conn
        .execute_batch("BEGIN IMMEDIATE;")
        .map_err(|e| ImportError::Import(format!("BEGIN IMMEDIATE: {}", e)))?;
    if let Err(e) = ensure_state_fresh(inner) {
        rollback_and_rehydrate(inner);
        return Err(ImportError::Import(e));
    }
    if replace_existing {
        if let (Some(gid), Some(dd)) = (inner.state.game_id, date_days) {
            if inner.state.seen_dates.contains(&dd) {
                match delete_existing_gamestate(&inner.conn, gid, dd) {
                    Ok(true) => {
                        let meta = inner.state.game_meta.clone();
                        match rehydrate_preserving_meta(&inner.conn, &inner.state.game_name, &meta) {
                            Ok(fresh) => inner.state = fresh,
                            Err(e) => {
                                rollback_and_rehydrate(inner);
                                return Err(ImportError::Import(format!(
                                    "re-hydrate after replace: {}",
                                    e
                                )));
                            }
                        }
                    }
                    Ok(false) => {}
                    Err(e) => {
                        rollback_and_rehydrate(inner);
                        return Err(ImportError::Import(format!(
                            "delete_existing_gamestate {}: {}",
                            label, e
                        )));
                    }
                }
            }
        }
    }
    let proc_res = {
        let mut sink = CompatSqliteSink::new(&inner.conn);
        run_all_processors(&mut inner.state, owned.data(), &mut sink)
    };
    let imported = match proc_res {
        Ok(imp) => {
            if let Err(e) = inner.conn.execute_batch("COMMIT;") {
                rollback_and_rehydrate(inner);
                return Err(ImportError::Import(format!("COMMIT: {}", e)));
            }
            inner.last_data_version = query_data_version(&inner.conn);
            inner.dirty = false;
            imp
        }
        Err(e) => {
            rollback_and_rehydrate(inner);
            return Err(ImportError::Import(format!("import {}: {}", label, e)));
        }
    };
    let import_s = t1.elapsed().as_secs_f64();

    Ok(SaveImportOutcome {
        save_path: label.to_string(),
        game_date,
        date_days,
        imported,
        parse_s,
        import_s,
        error: None,
    })
}

/// Stateful native SQLite importer for a single Stellaris campaign.
///
/// Opens (or creates) `db_path` in WAL mode, hydrates persistent in-memory `CampaignState`
/// once from any existing rows, and then ingests saves incrementally (`import_save`) or in a
/// multi-threaded bulk pipeline (`import_saves_bulk`) with the Python GIL released.
#[pyclass]
pub struct CampaignImporter {
    inner: Arc<Mutex<Option<InnerImporter>>>,
}

#[pymethods]
impl CampaignImporter {
    #[new]
    #[pyo3(signature = (
        db_path,
        game_name,
        dig_site_stages=None,
        hidden_situations=None,
        mp_username=None,
        colonizable_planet_classes=None,
        real_country_types=None,
        crisis_country_types=None,
        end_game_crisis_types=None,
        megastructure_stages=None,
        ship_size_hulls=None,
        science_ship_sizes=None,
    ))]
    #[allow(clippy::too_many_arguments)]
    fn new(
        py: Python<'_>,
        db_path: String,
        game_name: String,
        dig_site_stages: Option<HashMap<String, i64>>,
        hidden_situations: Option<HashSet<String>>,
        mp_username: Option<String>,
        colonizable_planet_classes: Option<HashSet<String>>,
        real_country_types: Option<HashSet<String>>,
        crisis_country_types: Option<HashSet<String>>,
        end_game_crisis_types: Option<HashSet<String>>,
        megastructure_stages: Option<HashMap<String, (String, bool)>>,
        ship_size_hulls: Option<HashMap<String, usize>>,
        science_ship_sizes: Option<HashSet<String>>,
    ) -> PyResult<Self> {
        let meta = build_game_meta(
            dig_site_stages,
            hidden_situations,
            colonizable_planet_classes,
            real_country_types,
            crisis_country_types,
            end_game_crisis_types,
            megastructure_stages,
            ship_size_hulls,
            science_ship_sizes,
            mp_username,
        );
        let inner = py
            .detach(|| -> Result<InnerImporter, String> {
                let path = Path::new(&db_path);
                if let Some(parent) = path.parent() {
                    if !parent.as_os_str().is_empty() {
                        std::fs::create_dir_all(parent)
                            .map_err(|e| format!("create_dir_all {:?}: {}", parent, e))?;
                    }
                }
                let conn =
                    Connection::open(path).map_err(|e| format!("open {:?}: {}", path, e))?;
                configure_live_conn(&conn).map_err(|e| format!("pragma: {}", e))?;
                ensure_compat_schema(&conn, true).map_err(|e| format!("schema: {}", e))?;
                let dv = query_data_version(&conn);
                let state = rehydrate_preserving_meta(&conn, &game_name, &meta)
                    .map_err(|e| format!("hydrate {:?}: {}", path, e))?;
                Ok(InnerImporter {
                    conn,
                    state,
                    last_data_version: dv,
                    dirty: false,
                })
            })
            .map_err(PyRuntimeError::new_err)?;
        Ok(Self {
            inner: Arc::new(Mutex::new(Some(inner))),
        })
    }

    /// Import a single `.sav` file into the campaign database inside one WAL transaction.
    /// Releases the GIL during disk I/O, unzip, extraction, and SQLite writes.
    #[pyo3(signature = (save_path, overlapped_workers=2, replace_existing=false))]
    fn import_save<'py>(
        &self,
        py: Python<'py>,
        save_path: String,
        overlapped_workers: usize,
        replace_existing: bool,
    ) -> PyResult<Bound<'py, PyDict>> {
        let inner_arc = self.inner.clone();
        let outcome = py
            .detach(move || -> Result<SaveImportOutcome, ImportError> {
                let mut guard = inner_arc
                    .lock()
                    .map_err(|_| ImportError::Import("CampaignImporter lock poisoned".to_string()))?;
                let Some(inner) = guard.as_mut() else {
                    return Err(ImportError::Import("CampaignImporter is closed".to_string()));
                };
                let t0 = Instant::now();
                let zip_bytes = std::fs::read(&save_path)
                    .map_err(|e| ImportError::Parse(format!("read {}: {}", save_path, e)))?;
                // Use overlapped streaming inflate for large late-game saves (>4.5 MB zipped),
                // and single-thread zero-merge direct extract for early/mid-game saves.
                let owned = if overlapped_workers >= 2 && zip_bytes.len() >= 4_500_000 {
                    extract_save_overlapped(&zip_bytes, overlapped_workers.min(4), true)
                } else {
                    extract_save_direct(&zip_bytes, true)
                }
                .map_err(ImportError::Parse)?;
                let parse_s = t0.elapsed().as_secs_f64();

                let out =
                    import_owned_save_tx(inner, &owned, &save_path, parse_s, replace_existing)?;
                drop(owned);
                drop(zip_bytes);
                Ok(out)
            })?;
        outcome_to_pydict(py, &outcome)
    }

    /// Import raw uncompressed Clausewitz gamestate text directly into the campaign DB.
    /// Runs the exact same extraction and processor pipeline as `import_save` without ZIP I/O.
    #[pyo3(signature = (gamestate_text, replace_existing=false))]
    fn import_gamestate_str<'py>(
        &self,
        py: Python<'py>,
        gamestate_text: String,
        replace_existing: bool,
    ) -> PyResult<Bound<'py, PyDict>> {
        let inner_arc = self.inner.clone();
        let outcome = py
            .detach(move || -> Result<SaveImportOutcome, ImportError> {
                let mut guard = inner_arc
                    .lock()
                    .map_err(|_| ImportError::Import("CampaignImporter lock poisoned".to_string()))?;
                let Some(inner) = guard.as_mut() else {
                    return Err(ImportError::Import("CampaignImporter is closed".to_string()));
                };
                let t0 = Instant::now();
                let owned = extract_save_from_bytes(gamestate_text.as_bytes())
                    .map_err(ImportError::Parse)?;
                let parse_s = t0.elapsed().as_secs_f64();
                let out =
                    import_owned_save_tx(inner, &owned, "<memory>", parse_s, replace_existing)?;
                drop(owned);
                Ok(out)
            })?;
        outcome_to_pydict(py, &outcome)
    }

    /// Pipelined bulk import of chronologically ordered save files into the campaign DB.
    /// `workers` threads unzip & extract in parallel into a bounded reorder channel while the
    /// writer thread commits all saves in chronological order.
    #[pyo3(signature = (save_paths, workers=4, continue_on_error=false))]
    fn import_saves_bulk<'py>(
        &self,
        py: Python<'py>,
        save_paths: Vec<String>,
        workers: usize,
        continue_on_error: bool,
    ) -> PyResult<Bound<'py, PyList>> {
        let inner_arc = self.inner.clone();
        let outcomes = py
            .detach(move || -> Result<Vec<SaveImportOutcome>, String> {
                let mut guard = inner_arc
                    .lock()
                    .map_err(|_| "CampaignImporter lock poisoned".to_string())?;
                let Some(inner) = guard.as_mut() else {
                    return Err("CampaignImporter is closed".to_string());
                };
                run_bulk_into(inner, &save_paths, workers, false, continue_on_error)
            })
            .map_err(PyRuntimeError::new_err)?;
        let list = PyList::empty(py);
        for o in &outcomes {
            list.append(outcome_to_pydict(py, o)?)?;
        }
        Ok(list)
    }

    /// Number of gamestates currently recorded in this campaign.
    #[getter]
    fn num_imported(&self) -> PyResult<usize> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| PyRuntimeError::new_err("CampaignImporter lock poisoned"))?;
        let Some(inner) = guard.as_mut() else {
            return Err(PyRuntimeError::new_err("CampaignImporter is closed"));
        };
        let dv = query_data_version(&inner.conn);
        if inner.dirty || dv != inner.last_data_version {
            let meta = inner.state.game_meta.clone();
            inner.state = rehydrate_preserving_meta(&inner.conn, &inner.state.game_name, &meta)
                .map_err(|e| PyRuntimeError::new_err(format!("re-hydrate: {}", e)))?;
            inner.last_data_version = dv;
            inner.dirty = false;
        }
        Ok(inner.state.seen_dates.len())
    }

    fn close(&self) {
        if let Ok(mut guard) = self.inner.lock() {
            *guard = None;
        }
    }

    fn __enter__(slf: PyRef<'_, Self>) -> PyRef<'_, Self> {
        slf
    }

    #[pyo3(signature = (_exc_type=None, _exc_val=None, _exc_tb=None))]
    fn __exit__(
        &self,
        _exc_type: Option<&Bound<'_, PyAny>>,
        _exc_val: Option<&Bound<'_, PyAny>>,
        _exc_tb: Option<&Bound<'_, PyAny>>,
    ) {
        self.close();
    }
}

fn run_bulk_into(
    inner: &mut InnerImporter,
    save_paths: &[String],
    workers: usize,
    is_fresh_bulk: bool,
    continue_on_error: bool,
) -> Result<Vec<SaveImportOutcome>, String> {
    if save_paths.is_empty() {
        return Ok(Vec::new());
    }
    let workers = workers.clamp(1, 6);
    let paths: Vec<PathBuf> = save_paths.iter().map(PathBuf::from).collect();
    let next_idx = Arc::new(Mutex::new(0usize));
    let (tx, rx) =
        mpsc::sync_channel::<(usize, f64, Result<OwnedSave, String>)>(workers.min(3));
    let (drop_tx, drop_rx) = mpsc::sync_channel::<OwnedSave>(2);

    let mut outcomes: Vec<SaveImportOutcome> = Vec::with_capacity(paths.len());
    let mut writer_err: Option<String> = None;

    if is_fresh_bulk {
        let _ = inner.conn.execute_batch("PRAGMA synchronous = OFF;");
    }

    std::thread::scope(|scope| {
        scope.spawn(move || {
            while let Ok(old) = drop_rx.recv() {
                drop(old);
            }
        });
        for _ in 0..workers {
            let next_idx = next_idx.clone();
            let tx = tx.clone();
            let paths = &paths;
            scope.spawn(move || loop {
                let idx = {
                    let mut g = next_idx.lock().unwrap();
                    let cur = *g;
                    if cur >= paths.len() {
                        break;
                    }
                    *g += 1;
                    cur
                };
                let t0 = Instant::now();
                let res = std::fs::read(&paths[idx])
                    .map_err(|e| format!("read {:?}: {}", paths[idx], e))
                    .and_then(|bytes| extract_save_direct(&bytes, true));
                let parse_s = t0.elapsed().as_secs_f64();
                if tx.send((idx, parse_s, res)).is_err() {
                    break;
                }
            });
        }
        drop(tx);

        let mut pending: BTreeMap<usize, (f64, Result<OwnedSave, String>)> = BTreeMap::new();
        let mut expected = 0usize;

        if let Err(e) = inner.conn.execute_batch("BEGIN IMMEDIATE;") {
            writer_err = Some(format!("BEGIN IMMEDIATE: {}", e));
            drop(rx);
            drop(drop_tx);
            return;
        }
        if let Err(e) = ensure_state_fresh(inner) {
            writer_err = Some(e);
            rollback_and_rehydrate(inner);
            drop(rx);
            drop(drop_tx);
            return;
        }

        while let Ok((idx, parse_s, res)) = rx.recv() {
            if !continue_on_error {
                if let Err(e) = res {
                    writer_err = Some(e);
                    break;
                }
                pending.insert(idx, (parse_s, res));
            } else {
                pending.insert(idx, (parse_s, res));
            }

            while let Some((ps, item)) = pending.remove(&expected) {
                match item {
                    Err(e) => {
                        outcomes.push(SaveImportOutcome {
                            save_path: save_paths[expected].clone(),
                            game_date: None,
                            date_days: None,
                            imported: false,
                            parse_s: ps,
                            import_s: 0.0,
                            error: Some(e),
                        });
                        expected += 1;
                    }
                    Ok(owned) => {
                        let game_date = if owned.data().date.is_empty() {
                            None
                        } else {
                            Some(owned.data().date.to_string())
                        };
                        let date_days = game_date.as_deref().and_then(date_to_days);
                        if date_days.is_none() {
                            let msg = format!(
                                "missing or invalid date in save {}",
                                save_paths[expected]
                            );
                            let _ = drop_tx.send(owned);
                            if continue_on_error {
                                outcomes.push(SaveImportOutcome {
                                    save_path: save_paths[expected].clone(),
                                    game_date,
                                    date_days: None,
                                    imported: false,
                                    parse_s: ps,
                                    import_s: 0.0,
                                    error: Some(msg),
                                });
                                expected += 1;
                                continue;
                            } else {
                                writer_err = Some(msg);
                                break;
                            }
                        }
                        let t1 = Instant::now();
                        if continue_on_error {
                            if let Err(e) = inner.conn.execute_batch("SAVEPOINT sp_save;") {
                                writer_err = Some(format!("SAVEPOINT: {}", e));
                                let _ = drop_tx.send(owned);
                                break;
                            }
                        }
                        let proc_res = {
                            let mut sink = CompatSqliteSink::new(&inner.conn);
                            run_all_processors(&mut inner.state, owned.data(), &mut sink)
                        };
                        let import_s = t1.elapsed().as_secs_f64();
                        let _ = drop_tx.send(owned);
                        match proc_res {
                            Ok(imported) => {
                                if continue_on_error {
                                    if let Err(e) =
                                        inner.conn.execute_batch("RELEASE SAVEPOINT sp_save;")
                                    {
                                        writer_err = Some(format!("RELEASE SAVEPOINT: {}", e));
                                        break;
                                    }
                                }
                                outcomes.push(SaveImportOutcome {
                                    save_path: save_paths[expected].clone(),
                                    game_date,
                                    date_days,
                                    imported,
                                    parse_s: ps,
                                    import_s,
                                    error: None,
                                });
                            }
                            Err(e) => {
                                let msg = format!("import {}: {}", save_paths[expected], e);
                                if continue_on_error {
                                    let _ = inner.conn.execute_batch(
                                        "ROLLBACK TO SAVEPOINT sp_save; RELEASE SAVEPOINT sp_save;",
                                    );
                                    let meta = inner.state.game_meta.clone();
                                    match rehydrate_preserving_meta(
                                        &inner.conn,
                                        &inner.state.game_name,
                                        &meta,
                                    ) {
                                        Ok(fresh) => inner.state = fresh,
                                        Err(he) => {
                                            writer_err =
                                                Some(format!("{} (re-hydrate failed: {})", msg, he));
                                            break;
                                        }
                                    }
                                    outcomes.push(SaveImportOutcome {
                                        save_path: save_paths[expected].clone(),
                                        game_date,
                                        date_days,
                                        imported: false,
                                        parse_s: ps,
                                        import_s,
                                        error: Some(msg),
                                    });
                                } else {
                                    writer_err = Some(msg);
                                    break;
                                }
                            }
                        }
                        expected += 1;
                    }
                }
            }
            if writer_err.is_some() {
                break;
            }
        }

        // Always drop `rx` BEFORE `thread::scope` waits for workers so any worker blocked in
        // `tx.send(...)` receives `SendError` and exits immediately instead of deadlocking!
        drop(rx);
        drop(drop_tx);

        if writer_err.is_none() {
            if let Err(e) = inner.conn.execute_batch("COMMIT;") {
                writer_err = Some(format!("COMMIT: {}", e));
                rollback_and_rehydrate(inner);
            } else {
                inner.last_data_version = query_data_version(&inner.conn);
                inner.dirty = false;
            }
        } else {
            rollback_and_rehydrate(inner);
        }
    });

    if let Some(e) = writer_err {
        if is_fresh_bulk {
            let _ = inner.conn.execute_batch("PRAGMA synchronous = NORMAL;");
        }
        return Err(e);
    }

    if is_fresh_bulk {
        inner
            .conn
            .execute_batch(COMPAT_INDEXES_SQL)
            .map_err(|e| format!("create deferred indexes: {}", e))?;
        inner
            .conn
            .execute_batch("PRAGMA synchronous = NORMAL; PRAGMA wal_checkpoint(TRUNCATE);")
            .map_err(|e| format!("restore durability: {}", e))?;
        inner.last_data_version = query_data_version(&inner.conn);
    }

    Ok(outcomes)
}

/// One-shot convenience function: import a single `.sav` file into `db_path` (creating or resuming it).
#[pyfunction]
#[pyo3(signature = (
    db_path,
    game_name,
    save_path,
    overlapped_workers=2,
    replace_existing=false,
    dig_site_stages=None,
    hidden_situations=None,
    mp_username=None,
    colonizable_planet_classes=None,
    real_country_types=None,
    crisis_country_types=None,
    end_game_crisis_types=None,
    megastructure_stages=None,
    ship_size_hulls=None,
    science_ship_sizes=None,
))]
#[allow(clippy::too_many_arguments)]
pub fn import_save_to_sqlite<'py>(
    py: Python<'py>,
    db_path: String,
    game_name: String,
    save_path: String,
    overlapped_workers: usize,
    replace_existing: bool,
    dig_site_stages: Option<HashMap<String, i64>>,
    hidden_situations: Option<HashSet<String>>,
    mp_username: Option<String>,
    colonizable_planet_classes: Option<HashSet<String>>,
    real_country_types: Option<HashSet<String>>,
    crisis_country_types: Option<HashSet<String>>,
    end_game_crisis_types: Option<HashSet<String>>,
    megastructure_stages: Option<HashMap<String, (String, bool)>>,
    ship_size_hulls: Option<HashMap<String, usize>>,
    science_ship_sizes: Option<HashSet<String>>,
) -> PyResult<Bound<'py, PyDict>> {
    let imp = CampaignImporter::new(
        py,
        db_path,
        game_name,
        dig_site_stages,
        hidden_situations,
        mp_username,
        colonizable_planet_classes,
        real_country_types,
        crisis_country_types,
        end_game_crisis_types,
        megastructure_stages,
        ship_size_hulls,
        science_ship_sizes,
    )?;
    let res = imp.import_save(py, save_path, overlapped_workers, replace_existing);
    imp.close();
    res
}

/// One-shot pipelined bulk campaign import.
/// When `db_path` does not yet exist (or has no `game` row) and `save_paths.len() >= 4`,
/// defers the 70 secondary indexes until after the bulk transaction for maximum throughput.
#[pyfunction]
#[pyo3(signature = (
    db_path,
    game_name,
    save_paths,
    workers=4,
    continue_on_error=false,
    dig_site_stages=None,
    hidden_situations=None,
    mp_username=None,
    colonizable_planet_classes=None,
    real_country_types=None,
    crisis_country_types=None,
    end_game_crisis_types=None,
    megastructure_stages=None,
    ship_size_hulls=None,
    science_ship_sizes=None,
))]
#[allow(clippy::too_many_arguments)]
pub fn import_campaign_to_sqlite<'py>(
    py: Python<'py>,
    db_path: String,
    game_name: String,
    save_paths: Vec<String>,
    workers: usize,
    continue_on_error: bool,
    dig_site_stages: Option<HashMap<String, i64>>,
    hidden_situations: Option<HashSet<String>>,
    mp_username: Option<String>,
    colonizable_planet_classes: Option<HashSet<String>>,
    real_country_types: Option<HashSet<String>>,
    crisis_country_types: Option<HashSet<String>>,
    end_game_crisis_types: Option<HashSet<String>>,
    megastructure_stages: Option<HashMap<String, (String, bool)>>,
    ship_size_hulls: Option<HashMap<String, usize>>,
    science_ship_sizes: Option<HashSet<String>>,
) -> PyResult<Bound<'py, PyList>> {
    let meta = build_game_meta(
        dig_site_stages,
        hidden_situations,
        colonizable_planet_classes,
        real_country_types,
        crisis_country_types,
        end_game_crisis_types,
        megastructure_stages,
        ship_size_hulls,
        science_ship_sizes,
        mp_username,
    );
    let outcomes = py
        .detach(|| -> Result<Vec<SaveImportOutcome>, String> {
            let path = Path::new(&db_path);
            if let Some(parent) = path.parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent)
                        .map_err(|e| format!("create_dir_all {:?}: {}", parent, e))?;
                }
            }
            let existed = path.exists()
                && std::fs::metadata(path)
                    .map(|m| m.len() > 0)
                    .unwrap_or(false);
            let defer_idx = !existed && save_paths.len() >= 4;

            let conn = Connection::open(path).map_err(|e| format!("open {:?}: {}", path, e))?;
            if defer_idx {
                conn.execute_batch(
                    "PRAGMA page_size = 8192;
                     PRAGMA busy_timeout = 30000;
                     PRAGMA journal_mode = WAL;
                     PRAGMA synchronous = OFF;
                     PRAGMA cache_size = -64000;
                     PRAGMA temp_store = MEMORY;
                     PRAGMA foreign_keys = OFF;",
                )
                .map_err(|e| format!("pragma: {}", e))?;
            } else {
                configure_live_conn(&conn).map_err(|e| format!("pragma: {}", e))?;
            }
            ensure_compat_schema(&conn, !defer_idx).map_err(|e| format!("schema: {}", e))?;
            let dv = query_data_version(&conn);
            let state = rehydrate_preserving_meta(&conn, &game_name, &meta)
                .map_err(|e| format!("hydrate {:?}: {}", path, e))?;
            let mut inner = InnerImporter {
                conn,
                state,
                last_data_version: dv,
                dirty: false,
            };
            run_bulk_into(&mut inner, &save_paths, workers, defer_idx, continue_on_error)
        })
        .map_err(PyRuntimeError::new_err)?;

    let list = PyList::empty(py);
    for o in &outcomes {
        list.append(outcome_to_pydict(py, o)?)?;
    }
    Ok(list)
}
