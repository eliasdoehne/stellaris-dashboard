//! Serving-layer spike: graph data and ledger rendering straight from the game DB.
pub mod graph;
pub mod jw;
pub mod ledger;
pub mod names;

use rusqlite::{Connection, OpenFlags};

/// Read-only connection with the app's read pragmas.
pub fn open(db: &str) -> rusqlite::Result<Connection> {
    let c = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    // the app's own pragmas: SQLite defaults for cache and mmap (see datamodel._set_sqlite_pragmas)
    Ok(c)
}

#[cfg(feature = "python")]
mod py {
    use pyo3::exceptions::PyRuntimeError;
    use pyo3::prelude::*;
    use pyo3::types::PyBytes;

    use crate::{graph, ledger, names::Renderer};

    fn err(e: rusqlite::Error) -> PyErr {
        PyRuntimeError::new_err(e.to_string())
    }

    struct Inner {
        conn: rusqlite::Connection,
        r: Renderer,
        tpl: ledger::Templates,
    }

    /// One connection + name cache, usable from any Python thread (serialized by a mutex).
    #[pyclass]
    pub struct Spike {
        inner: std::sync::Mutex<Inner>,
    }

    #[pymethods]
    impl Spike {
        #[new]
        fn new(db: &str, mapping: &str, templates: &str) -> PyResult<Self> {
            Ok(Spike { inner: std::sync::Mutex::new(Inner { conn: crate::open(db).map_err(err)?, r: Renderer::from_json_file(mapping), tpl: ledger::Templates::from_json_file(templates) }) })
        }
        fn clear_name_cache(&self) {
            self.inner.lock().unwrap().r.clear_cache();
        }
        fn graph_json<'py>(&self, py: Python<'py>, resolution: usize) -> PyResult<Bound<'py, PyBytes>> {
            let inner = &self.inner;
            let s = py
                .detach(move || {
                    let mut g = inner.lock().unwrap();
                    let Inner { conn, r, .. } = &mut *g;
                    graph::graph_json(conn, r, resolution)
                })
                .map_err(err)?;
            Ok(PyBytes::new(py, s.as_bytes()))
        }
        #[pyo3(signature = (game, types, mode, year=None))]
        fn ledger_html(&self, py: Python<'_>, game: &str, types: Vec<String>, mode: &str, year: Option<i64>) -> PyResult<String> {
            let m = match mode {
                "page" => ledger::Mode::Page,
                "year" => ledger::Mode::Year(year.unwrap_or(2200)),
                _ => ledger::Mode::All,
            };
            let inner = &self.inner;
            py.detach(move || {
                let mut g = inner.lock().unwrap();
                let Inner { conn, r, tpl } = &mut *g;
                ledger::ledger_html(conn, r, tpl, game, &types, m)
            })
            .map_err(err)
        }
    }

    #[pymodule]
    fn serve_spike(m: &Bound<'_, PyModule>) -> PyResult<()> {
        m.add_class::<Spike>()?;
        Ok(())
    }
}
