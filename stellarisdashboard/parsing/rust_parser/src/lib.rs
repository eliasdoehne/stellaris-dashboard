mod importer;
mod scalar;
mod simd_scan;
mod zip_io;

use pyo3::prelude::*;
use pyo3::types::PyModule;

use crate::importer::{schema_version, CampaignImporter, SCHEMA_SQL};

/// A Python module implemented in Rust.
#[pymodule]
fn rust_parser(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<CampaignImporter>()?;
    m.add("SCHEMA_SQL", SCHEMA_SQL)?;
    m.add("SCHEMA_VERSION", schema_version())?;
    Ok(())
}
