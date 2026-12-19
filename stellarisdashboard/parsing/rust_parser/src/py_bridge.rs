//! Fast, 100% safe PyO3 bridge converting our zero-copy `Tape` directly into Python objects
//! (`dict`, `list`, `int`, `float`, `str`, `tuple`) with full `nom` semantic parity.
//!
//! Optimizations:
//! - Releases the Python GIL during file I/O, deflate inflation, CRC32 check, and tape parsing.
//! - Interns short map keys & repeated string values (`<= 48` bytes, capped to avoid cache bloat),
//!   avoiding millions of duplicate `PyUnicode` allocations and reducing peak Python RSS.
//! - Pre-sizes Python lists via `PyList::new` instead of incremental `append` reallocations.

use std::path::Path;

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::{PyAny, PyDict, PyList, PyString};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::scalar::{parse_i64_ascii, Scalar};
use crate::tape::{parse_tape, parse_tape_str, Tag, Tape, TapeView};
use crate::zip_io::load_save_fast;

const MAX_INTERN_LEN: usize = 48;
const MAX_INTERN_ENTRIES: usize = 65_536;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum DictKeyId<'a> {
    Int(i64),
    Bytes(&'a [u8]),
}

struct PyConverter<'py, 'a> {
    py: Python<'py>,
    view: TapeView<'a>,
    str_cache: FxHashMap<&'a [u8], Py<PyString>>,
}

impl<'py, 'a> PyConverter<'py, 'a> {
    fn new(py: Python<'py>, view: TapeView<'a>) -> Self {
        Self {
            py,
            view,
            str_cache: FxHashMap::with_capacity_and_hasher(4096, Default::default()),
        }
    }

    #[inline]
    fn intern_str(&mut self, s: &'a str) -> Bound<'py, PyString> {
        let b = s.as_bytes();
        if b.len() <= MAX_INTERN_LEN {
            if let Some(cached) = self.str_cache.get(b) {
                return cached.bind(self.py).clone();
            }
            let py_s = PyString::new(self.py, s);
            if self.str_cache.len() < MAX_INTERN_ENTRIES {
                self.str_cache.insert(b, py_s.clone().unbind());
            }
            return py_s;
        }
        PyString::new(self.py, s)
    }

    fn convert_node(&mut self, idx: usize) -> PyResult<Bound<'py, PyAny>> {
        let e = self.view.entry(idx);
        match e.tag() {
            Tag::MapOpen => self.convert_map(idx),
            Tag::ListOpen => self.convert_list(idx),
            Tag::ValQuoted => {
                let s = self.view.str_of(e);
                Ok(self.intern_str(s).into_any())
            }
            Tag::ValUnquoted => match self.view.scalar_at(idx).unwrap() {
                Scalar::Int(i) => Ok(i.into_pyobject(self.py)?.into_any()),
                Scalar::Float(f) => Ok(f.into_pyobject(self.py)?.into_any()),
                Scalar::Str(s) => Ok(self.intern_str(s).into_any()),
            },
            Tag::ValColor => {
                let color = self
                    .view
                    .color_at(idx)
                    .ok_or_else(|| PyValueError::new_err("Invalid color literal in tape"))?;
                Ok(color.into_pyobject(self.py)?.into_any())
            }
            Tag::KeyQuoted | Tag::KeyUnquoted => {
                Err(PyValueError::new_err("Unexpected key token in value position"))
            }
        }
    }

    fn convert_list(&mut self, list_idx: usize) -> PyResult<Bound<'py, PyAny>> {
        let open = self.view.entry(list_idx);
        let end = open.end_idx();
        if list_idx + 1 == end {
            return Ok(PyList::empty(self.py).into_any());
        }
        let mut items: Vec<Bound<'py, PyAny>> = Vec::new();
        let mut cur = list_idx + 1;
        while cur < end {
            items.push(self.convert_node(cur)?);
            cur = self.view.next_after(cur);
        }
        Ok(PyList::new(self.py, items)?.into_any())
    }

    fn convert_map(&mut self, map_idx: usize) -> PyResult<Bound<'py, PyAny>> {
        let open = self.view.entry(map_idx);
        let end = open.end_idx();
        let dict = PyDict::new(self.py);
        // Allocated lazily only when a map actually contains a repeated key.
        let mut handled_nested_lists: Option<FxHashSet<DictKeyId<'a>>> = None;

        let mut cur = map_idx + 1;
        while cur < end {
            let ke = self.view.entry(cur);
            let key_bytes = self.view.bytes_of(ke);
            let key_str = self.view.str_of(ke);
            let val_idx = cur + 1;
            let py_val = self.convert_node(val_idx)?;
            cur = self.view.next_after(val_idx);

            // Match `parser.rs::value_to_pyobject`: attempt integer conversion for dict keys.
            // Note: keys that parse to the same i64 (e.g. `1` and `01`) share the same Python int
            // dict key and deterministically merge into a list rather than overwriting arbitrarily.
            let (py_key, key_id): (Bound<'py, PyAny>, DictKeyId<'a>) =
                if let Some(int_k) = parse_i64_ascii(key_bytes) {
                    (int_k.into_pyobject(self.py)?.into_any(), DictKeyId::Int(int_k))
                } else {
                    (self.intern_str(key_str).into_any(), DictKeyId::Bytes(key_bytes))
                };

            if let Some(existing) = dict.get_item(&py_key)? {
                // Repeated-key list-merging semantics matching `parser.rs::parse_map_inner`
                if let Ok(existing_list) = existing.cast::<PyList>() {
                    let is_new_list = py_val.is_instance_of::<PyList>();
                    let handled = handled_nested_lists.get_or_insert_with(FxHashSet::default);
                    if is_new_list && !handled.contains(&key_id) {
                        handled.insert(key_id);
                        let outer =
                            PyList::new(self.py, [existing_list.clone().into_any(), py_val])?;
                        dict.set_item(&py_key, outer)?;
                    } else {
                        existing_list.append(py_val)?;
                    }
                } else {
                    let list = PyList::new(self.py, [existing, py_val])?;
                    dict.set_item(&py_key, list)?;
                }
            } else {
                dict.set_item(&py_key, py_val)?;
            }
        }
        Ok(dict.into_any())
    }
}

/// Convert a parsed `Tape` into a Python `dict`.
pub fn tape_to_pyobject<'py>(py: Python<'py>, tape: &Tape) -> PyResult<Bound<'py, PyAny>> {
    if tape.entries.is_empty() {
        return Ok(PyDict::new(py).into_any());
    }
    let mut conv = PyConverter::new(py, tape.view());
    conv.convert_node(0)
}

/// Parse a Clausewitz gamestate string via `Tape` into a Python `dict`.
pub fn parse_str_to_py<'py>(py: Python<'py>, gamestate: &str) -> PyResult<Py<PyAny>> {
    let trimmed = gamestate.trim();
    if trimmed.is_empty() {
        return Err(PyValueError::new_err("Failed to parse string: empty input"));
    }
    let tape = py
        .detach(|| parse_tape_str(trimmed))
        .map_err(|msg| PyValueError::new_err(format!("Failed to parse string: {msg}")))?;
    Ok(tape_to_pyobject(py, &tape)?.unbind())
}

/// Unzip and parse a `.sav` file via fast `zip_io` + `Tape` into a Python `dict`,
/// releasing the GIL during file I/O, inflation, CRC32 verification, and parsing.
pub fn parse_file_to_py<'py>(py: Python<'py>, save_path: &str) -> PyResult<Py<PyAny>> {
    let tape = py
        .detach(|| -> Result<Tape, String> {
            let (meta_raw, gs_raw) = load_save_fast(Path::new(save_path))?;
            if meta_raw.as_bytes().iter().all(|b| b.is_ascii_whitespace()) {
                return Err("Failed to parse meta: empty input".to_string());
            }
            let _meta = parse_tape(meta_raw).map_err(|e| format!("Failed to parse meta: {e}"))?;
            if gs_raw.as_bytes().iter().all(|b| b.is_ascii_whitespace()) {
                return Err("Failed to parse gamestate: empty input".to_string());
            }
            parse_tape(gs_raw).map_err(|e| format!("Failed to parse gamestate: {e}"))
        })
        .map_err(|msg| PyValueError::new_err(format!("Failed to parse {save_path}: {msg}")))?;
    Ok(tape_to_pyobject(py, &tape)?.unbind())
}
