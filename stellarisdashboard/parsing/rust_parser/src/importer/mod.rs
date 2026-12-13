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

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Instant;

use pyo3::exceptions::PyRuntimeError;
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList};
use rusqlite::Connection;

use crate::importer::clausewitz_json::date_to_days;
use crate::importer::extract_full::{extract_save_direct, extract_save_overlapped, OwnedSave};
use crate::importer::hydrate::hydrate_from_db;
use crate::importer::proc_core::run_all_processors;
use crate::importer::schema::{COMPAT_INDEXES_SQL, COMPAT_TABLES_SQL};
use crate::importer::state::CampaignState;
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

struct SaveImportOutcome {
    save_path: String,
    game_date: Option<String>,
    date_days: Option<i64>,
    imported: bool,
    parse_s: f64,
    import_s: f64,
}

fn outcome_to_pydict<'py>(py: Python<'py>, o: &SaveImportOutcome) -> PyResult<Bound<'py, PyDict>> {
    let d = PyDict::new(py);
    d.set_item("save_path", &o.save_path)?;
    d.set_item("game_date", o.game_date.as_deref())?;
    d.set_item("date_days", o.date_days)?;
    d.set_item("imported", o.imported)?;
    let timings = PyDict::new(py);
    timings.set_item("parse", o.parse_s)?;
    timings.set_item("import", o.import_s)?;
    d.set_item("timings", timings)?;
    Ok(d)
}

struct InnerImporter {
    conn: Connection,
    state: CampaignState,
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
    fn new(py: Python<'_>, db_path: String, game_name: String) -> PyResult<Self> {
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
                let state = hydrate_from_db(&conn, &game_name)
                    .map_err(|e| format!("hydrate {:?}: {}", path, e))?;
                Ok(InnerImporter { conn, state })
            })
            .map_err(PyRuntimeError::new_err)?;
        Ok(Self {
            inner: Arc::new(Mutex::new(Some(inner))),
        })
    }

    /// Import a single `.sav` file into the campaign database inside one WAL transaction.
    /// Releases the GIL during disk I/O, unzip, extraction, and SQLite writes.
    #[pyo3(signature = (save_path, overlapped_workers=2))]
    fn import_save<'py>(
        &self,
        py: Python<'py>,
        save_path: String,
        overlapped_workers: usize,
    ) -> PyResult<Bound<'py, PyDict>> {
        let inner_arc = self.inner.clone();
        let outcome = py
            .detach(move || -> Result<SaveImportOutcome, String> {
                let mut guard = inner_arc
                    .lock()
                    .map_err(|_| "CampaignImporter lock poisoned".to_string())?;
                let Some(inner) = guard.as_mut() else {
                    return Err("CampaignImporter is closed".to_string());
                };
                let t0 = Instant::now();
                let zip_bytes = std::fs::read(&save_path)
                    .map_err(|e| format!("read {}: {}", save_path, e))?;
                // Use overlapped streaming inflate for large late-game saves (>4.5 MB zipped),
                // and single-thread zero-merge direct extract for early/mid-game saves.
                let owned = if overlapped_workers >= 2 && zip_bytes.len() >= 4_500_000 {
                    extract_save_overlapped(&zip_bytes, overlapped_workers.min(4), true)?
                } else {
                    extract_save_direct(&zip_bytes, true)?
                };
                let parse_s = t0.elapsed().as_secs_f64();

                let game_date = if owned.data().date.is_empty() {
                    None
                } else {
                    Some(owned.data().date.to_string())
                };
                let date_days = game_date.as_deref().and_then(date_to_days);

                let t1 = Instant::now();
                inner
                    .conn
                    .execute_batch("BEGIN IMMEDIATE;")
                    .map_err(|e| format!("BEGIN IMMEDIATE: {}", e))?;
                let proc_res = {
                    let mut sink = CompatSqliteSink::new(&inner.conn);
                    run_all_processors(&mut inner.state, owned.data(), &mut sink)
                };
                let imported = match proc_res {
                    Ok(imp) => {
                        inner
                            .conn
                            .execute_batch("COMMIT;")
                            .map_err(|e| format!("COMMIT: {}", e))?;
                        imp
                    }
                    Err(e) => {
                        let _ = inner.conn.execute_batch("ROLLBACK;");
                        return Err(format!("import {}: {}", save_path, e));
                    }
                };
                let import_s = t1.elapsed().as_secs_f64();
                drop(owned);
                drop(zip_bytes);

                Ok(SaveImportOutcome {
                    save_path,
                    game_date,
                    date_days,
                    imported,
                    parse_s,
                    import_s,
                })
            })
            .map_err(PyRuntimeError::new_err)?;
        outcome_to_pydict(py, &outcome)
    }

    /// Pipelined bulk import of chronologically ordered save files into the campaign DB.
    /// `workers` threads unzip & extract in parallel into a bounded reorder channel while the
    /// writer thread commits all saves in chronological order.
    #[pyo3(signature = (save_paths, workers=4))]
    fn import_saves_bulk<'py>(
        &self,
        py: Python<'py>,
        save_paths: Vec<String>,
        workers: usize,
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
                run_bulk_into(inner, &save_paths, workers, false)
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
        let guard = self
            .inner
            .lock()
            .map_err(|_| PyRuntimeError::new_err("CampaignImporter lock poisoned"))?;
        let Some(inner) = guard.as_ref() else {
            return Err(PyRuntimeError::new_err("CampaignImporter is closed"));
        };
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
) -> Result<Vec<SaveImportOutcome>, String> {
    if save_paths.is_empty() {
        return Ok(Vec::new());
    }
    let workers = workers.clamp(1, 6);
    let paths: Vec<PathBuf> = save_paths.iter().map(PathBuf::from).collect();
    let next_idx = Arc::new(Mutex::new(0usize));
    let (tx, rx) = mpsc::sync_channel::<(usize, Result<(OwnedSave, f64), String>)>(workers.min(3));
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
                    .and_then(|bytes| extract_save_direct(&bytes, true))
                    .map(|owned| (owned, t0.elapsed().as_secs_f64()));
                if tx.send((idx, res)).is_err() {
                    break;
                }
            });
        }
        drop(tx);

        let mut pending: BTreeMap<usize, (OwnedSave, f64)> = BTreeMap::new();
        let mut expected = 0usize;

        if let Err(e) = inner.conn.execute_batch("BEGIN IMMEDIATE;") {
            writer_err = Some(format!("BEGIN IMMEDIATE: {}", e));
            drop(drop_tx);
            return;
        }

        while let Ok((idx, res)) = rx.recv() {
            match res {
                Ok(pair) => {
                    pending.insert(idx, pair);
                }
                Err(e) => {
                    writer_err = Some(e);
                    break;
                }
            }
            while let Some((owned, parse_s)) = pending.remove(&expected) {
                let game_date = if owned.data().date.is_empty() {
                    None
                } else {
                    Some(owned.data().date.to_string())
                };
                let date_days = game_date.as_deref().and_then(date_to_days);
                let t1 = Instant::now();
                let proc_res = {
                    let mut sink = CompatSqliteSink::new(&inner.conn);
                    run_all_processors(&mut inner.state, owned.data(), &mut sink)
                };
                let import_s = t1.elapsed().as_secs_f64();
                let _ = drop_tx.send(owned);
                match proc_res {
                    Ok(imported) => {
                        outcomes.push(SaveImportOutcome {
                            save_path: save_paths[expected].clone(),
                            game_date,
                            date_days,
                            imported,
                            parse_s,
                            import_s,
                        });
                    }
                    Err(e) => {
                        writer_err = Some(format!("import {}: {}", save_paths[expected], e));
                        break;
                    }
                }
                expected += 1;
            }
            if writer_err.is_some() {
                break;
            }
        }
        drop(drop_tx);

        if writer_err.is_none() {
            if let Err(e) = inner.conn.execute_batch("COMMIT;") {
                writer_err = Some(format!("COMMIT: {}", e));
            }
        } else {
            let _ = inner.conn.execute_batch("ROLLBACK;");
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
    }

    Ok(outcomes)
}

/// One-shot convenience function: import a single `.sav` file into `db_path` (creating or resuming it).
#[pyfunction]
#[pyo3(signature = (db_path, game_name, save_path, overlapped_workers=2))]
pub fn import_save_to_sqlite<'py>(
    py: Python<'py>,
    db_path: String,
    game_name: String,
    save_path: String,
    overlapped_workers: usize,
) -> PyResult<Bound<'py, PyDict>> {
    let imp = CampaignImporter::new(py, db_path, game_name)?;
    let res = imp.import_save(py, save_path, overlapped_workers);
    imp.close();
    res
}

/// One-shot pipelined bulk campaign import.
/// When `db_path` does not yet exist (or has no `game` row) and `save_paths.len() >= 4`,
/// defers the 70 secondary indexes until after the bulk transaction for maximum throughput.
#[pyfunction]
#[pyo3(signature = (db_path, game_name, save_paths, workers=4))]
pub fn import_campaign_to_sqlite<'py>(
    py: Python<'py>,
    db_path: String,
    game_name: String,
    save_paths: Vec<String>,
    workers: usize,
) -> PyResult<Bound<'py, PyList>> {
    let outcomes = py
        .detach(|| -> Result<Vec<SaveImportOutcome>, String> {
            let path = Path::new(&db_path);
            if let Some(parent) = path.parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent)
                        .map_err(|e| format!("create_dir_all {:?}: {}", parent, e))?;
                }
            }
            let existed = path.exists() && std::fs::metadata(path).map(|m| m.len() > 0).unwrap_or(false);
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
            let state = hydrate_from_db(&conn, &game_name)
                .map_err(|e| format!("hydrate {:?}: {}", path, e))?;
            let mut inner = InnerImporter { conn, state };
            run_bulk_into(&mut inner, &save_paths, workers, defer_idx)
        })
        .map_err(PyRuntimeError::new_err)?;

    let list = PyList::empty(py);
    for o in &outcomes {
        list.append(outcome_to_pydict(py, o)?)?;
    }
    Ok(list)
}
