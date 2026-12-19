#[cfg(test)]
mod convert;
#[cfg(test)]
mod file_io;
#[cfg(test)]
mod parser;

mod importer;
mod py_bridge;
mod scalar;
mod serving;
mod simd_scan;
mod tape;
mod zip_io;

use pyo3::prelude::*;
use pyo3::types::{PyAny, PyModule};

use crate::importer::{import_campaign_to_sqlite, import_save_to_sqlite, CampaignImporter};
use crate::py_bridge::{parse_file_to_py, parse_str_to_py};
use crate::serving::py_api::{
    compute_galaxy_voronoi, compute_graph_batch, load_galaxy_map_raw, GraphPlotBatch,
};

/// Parse a Clausewitz gamestate string and return a Python dictionary.
#[pyfunction]
fn parse_save_from_string(py: Python, gamestate: String) -> PyResult<Py<PyAny>> {
    parse_str_to_py(py, gamestate.as_str())
}

/// Read, unzip, and parse a `.sav` file and return its gamestate as a Python dictionary.
#[pyfunction]
fn parse_save_file(py: Python, save_path: String) -> PyResult<Py<PyAny>> {
    parse_file_to_py(py, save_path.as_str())
}

/// A Python module implemented in Rust.
#[pymodule]
fn rust_parser(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(parse_save_from_string, m)?)?;
    m.add_function(wrap_pyfunction!(parse_save_file, m)?)?;
    m.add_function(wrap_pyfunction!(import_save_to_sqlite, m)?)?;
    m.add_function(wrap_pyfunction!(import_campaign_to_sqlite, m)?)?;
    m.add_function(wrap_pyfunction!(compute_galaxy_voronoi, m)?)?;
    m.add_function(wrap_pyfunction!(load_galaxy_map_raw, m)?)?;
    m.add_function(wrap_pyfunction!(compute_graph_batch, m)?)?;
    m.add_class::<CampaignImporter>()?;
    m.add_class::<GraphPlotBatch>()?;
    Ok(())
}
