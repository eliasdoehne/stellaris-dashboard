pub mod convert;
pub mod doc;
pub mod extract;
pub mod file_io;
pub mod parallel_tape;
pub mod parser;
#[cfg(feature = "python")]
pub mod py_bridge;
pub mod scalar;
pub mod simd_scan;
pub mod tape;
pub mod zip_io;

#[cfg(feature = "python")]
mod py_export {
    use pyo3::prelude::*;
    use pyo3::types::{PyAny, PyModule};

    use crate::py_bridge::{parse_file_to_py, parse_str_to_py};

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
        Ok(())
    }
}
