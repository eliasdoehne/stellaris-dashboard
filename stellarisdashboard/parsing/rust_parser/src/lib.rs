mod importer;
mod scalar;
mod simd_scan;
mod voronoi;
mod zip_io;

use pyo3::prelude::*;
use pyo3::types::PyModule;

use crate::importer::{schema_version, CampaignImporter, SCHEMA_SQL};

/// Voronoi cells of the galaxy's systems: (flat vertices, vertex ids per system, flat ridges); see `voronoi`.
#[pyfunction]
fn compute_galaxy_voronoi(
    py: Python<'_>,
    points: Vec<(f64, f64)>,
) -> (Vec<f64>, Vec<Vec<usize>>, Vec<i32>) {
    let result = py.detach(move || voronoi::build_voronoi(&points));
    (result.verts, result.terr, result.ridges)
}

/// A Python module implemented in Rust.
#[pymodule]
fn rust_parser(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(compute_galaxy_voronoi, m)?)?;
    m.add_class::<CampaignImporter>()?;
    m.add("SCHEMA_SQL", SCHEMA_SQL)?;
    m.add("SCHEMA_VERSION", schema_version())?;
    Ok(())
}
