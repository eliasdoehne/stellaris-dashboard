//! Thin PyO3 bindings for the native Rust serving-layer acceleration routines.

use pyo3::exceptions::{PyRuntimeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyDict, PyList};
use rustc_hash::FxHashMap;

use crate::serving::galaxy::load_galaxy_map_raw as load_galaxy_raw_rs;
use crate::serving::graphs::{
    compute_graph_batch as compute_batch_rs, GraphSettings, PlotBatch, PlotMeta, PlotSourceSpec,
    PlotSpecInput, TraceMetadata,
};
use crate::serving::voronoi::build_voronoi;

/// Compute Voronoi territory polygons and border ridges for negated `(x, y)` galaxy coordinates.
///
/// Returns `(verts_flat, terr_polys, ridges_flat)` where `ridges_flat` omits dead `(-1, -1)` edges.
#[pyfunction]
pub fn compute_galaxy_voronoi(
    py: Python<'_>,
    points: Vec<(f64, f64)>,
) -> PyResult<(Vec<f64>, Vec<Vec<usize>>, Vec<i32>)> {
    let result = py.detach(move || build_voronoi(&points));
    Ok((result.verts, result.terr, result.ridges))
}

/// Load galaxy geometry, Voronoi polygons/ridges, deduplicated hyperlanes, ownership intervals,
/// and visible country rows straight from SQLite with the GIL released.
#[pyfunction]
pub fn load_galaxy_map_raw<'py>(
    py: Python<'py>,
    db_path: String,
    show_everything: bool,
) -> PyResult<Bound<'py, PyDict>> {
    let raw = py
        .detach(move || load_galaxy_raw_rs(&db_path, show_everything))
        .map_err(PyRuntimeError::new_err)?;
    let d = PyDict::new(py);
    d.set_item("raw_names", raw.raw_names)?;
    d.set_item("sysids", raw.sysids)?;
    d.set_item("xy", raw.xy)?;
    d.set_item("verts", raw.verts)?;
    d.set_item("terr", raw.terr)?;
    d.set_item("ridges", raw.ridges)?;
    d.set_item("lanes", raw.lanes)?;
    d.set_item("own", raw.own)?;
    d.set_item("cur", raw.cur)?;
    d.set_item("visible_countries", raw.visible_countries)?;
    Ok(d)
}

/// Handle to a computed batch of graph plot series held in Rust memory.
#[pyclass]
pub struct GraphPlotBatch {
    inner: PlotBatch,
}

#[pymethods]
impl GraphPlotBatch {
    /// Return unique trace keys requiring Python-side name, i18n, and color resolution.
    fn needed_keys<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        let keys = self.inner.needed_keys();
        let d = PyDict::new(py);
        d.set_item("countries", keys.countries)?;
        d.set_item("species", keys.species)?;
        d.set_item("planets", keys.planets)?;
        d.set_item("factions", keys.factions)?;
        d.set_item("strings", keys.strings)?;
        Ok(d)
    }

    /// Encode all plots in this batch to compact UTF-8 JSON fragments (GIL released during encoding).
    fn encode_fragments<'py>(
        &self,
        py: Python<'py>,
        plot_meta: &Bound<'py, PyDict>,
        countries: &Bound<'py, PyDict>,
        species: &Bound<'py, PyDict>,
        planets: &Bound<'py, PyDict>,
        factions: &Bound<'py, PyDict>,
        strings: &Bound<'py, PyDict>,
    ) -> PyResult<Bound<'py, PyDict>> {
        let mut pmeta: FxHashMap<String, PlotMeta> = FxHashMap::default();
        for (k, v) in plot_meta.iter() {
            let plot_id: String = k.extract()?;
            let tup: (String, String, String, String, bool) = v.extract()?;
            pmeta.insert(
                plot_id,
                PlotMeta {
                    title: tup.0,
                    style: tup.1,
                    x_label: tup.2,
                    y_label: tup.3,
                    y_reversed: tup.4,
                },
            );
        }

        let mut tmeta = TraceMetadata::default();
        for (k, v) in countries.iter() {
            tmeta.countries.insert(k.extract()?, v.extract()?);
        }
        for (k, v) in species.iter() {
            tmeta.species.insert(k.extract()?, v.extract()?);
        }
        for (k, v) in planets.iter() {
            tmeta.planets.insert(k.extract()?, v.extract()?);
        }
        for (k, v) in factions.iter() {
            tmeta.factions.insert(k.extract()?, v.extract()?);
        }
        for (k, v) in strings.iter() {
            tmeta.strings.insert(k.extract()?, v.extract()?);
        }

        let encoded = py.detach(|| self.inner.encode_fragments(&pmeta, &tmeta));
        let out = PyDict::new(py);
        for (plot_id, bytes) in encoded {
            out.set_item(plot_id, PyBytes::new(py, &bytes))?;
        }
        Ok(out)
    }
}

/// Compute a batch of graph plots from SQLite in Rust with the GIL released.
///
/// Each item of `specs` is a dict with keys:
/// - `plot_id`: str
/// - `style`: "line" | "stacked" | "budget"
/// - `kind`: "country" | "budget" | "pop" | "science" | "fleet" | "market"
/// plus kind-specific fields (`sql`/`category`, `column`, `table`/`column`/`zero_default`,
/// or `resource_name`/`base_price`/`resource_index`).
#[pyfunction]
#[pyo3(signature = (
    db_path,
    show_everything,
    show_all_country_types,
    hide_other_players,
    time_resolution,
    market_fee_schedule,
    configured_market_base_prices,
    perspective,
    specs
))]
#[allow(clippy::too_many_arguments)]
pub fn compute_graph_batch(
    py: Python<'_>,
    db_path: String,
    show_everything: bool,
    show_all_country_types: bool,
    hide_other_players: bool,
    time_resolution: i64,
    market_fee_schedule: Vec<(i64, f64)>,
    configured_market_base_prices: &Bound<'_, PyDict>,
    perspective: Option<i64>,
    specs: &Bound<'_, PyList>,
) -> PyResult<GraphPlotBatch> {
    let mut cfg_prices: FxHashMap<String, Option<f64>> = FxHashMap::default();
    for (k, v) in configured_market_base_prices.iter() {
        cfg_prices.insert(k.extract()?, v.extract()?);
    }

    let mut parsed_specs: Vec<PlotSpecInput> = Vec::with_capacity(specs.len());
    for item in specs.iter() {
        let d = item.cast::<PyDict>()?;
        let plot_id: String = d
            .get_item("plot_id")?
            .ok_or_else(|| PyValueError::new_err("missing plot_id"))?
            .extract()?;
        let style: String = d
            .get_item("style")?
            .ok_or_else(|| PyValueError::new_err("missing style"))?
            .extract()?;
        let kind: String = d
            .get_item("kind")?
            .ok_or_else(|| PyValueError::new_err("missing kind"))?
            .extract()?;
        let source = match kind.as_str() {
            "country" => PlotSourceSpec::CountryMetric {
                sql: d
                    .get_item("sql")?
                    .ok_or_else(|| PyValueError::new_err("missing sql"))?
                    .extract()?,
                category: d
                    .get_item("category")?
                    .ok_or_else(|| PyValueError::new_err("missing category"))?
                    .extract()?,
            },
            "budget" => PlotSourceSpec::BudgetByItem {
                column: d
                    .get_item("column")?
                    .ok_or_else(|| PyValueError::new_err("missing column"))?
                    .extract()?,
            },
            "pop" => PlotSourceSpec::PopStats {
                table: d
                    .get_item("table")?
                    .ok_or_else(|| PyValueError::new_err("missing table"))?
                    .extract()?,
                column: d
                    .get_item("column")?
                    .ok_or_else(|| PyValueError::new_err("missing column"))?
                    .extract()?,
                zero_default: d
                    .get_item("zero_default")?
                    .ok_or_else(|| PyValueError::new_err("missing zero_default"))?
                    .extract()?,
            },
            "science" => PlotSourceSpec::ScienceByField,
            "fleet" => PlotSourceSpec::FleetComposition,
            "market" => PlotSourceSpec::MarketPrice {
                resource_name: d
                    .get_item("resource_name")?
                    .ok_or_else(|| PyValueError::new_err("missing resource_name"))?
                    .extract()?,
                base_price: d
                    .get_item("base_price")?
                    .ok_or_else(|| PyValueError::new_err("missing base_price"))?
                    .extract()?,
                resource_index: d
                    .get_item("resource_index")?
                    .ok_or_else(|| PyValueError::new_err("missing resource_index"))?
                    .extract()?,
            },
            other => {
                return Err(PyValueError::new_err(format!(
                    "unknown plot source kind: {other}"
                )));
            }
        };
        parsed_specs.push(PlotSpecInput {
            plot_id,
            style,
            source,
        });
    }

    let settings = GraphSettings {
        show_everything,
        show_all_country_types,
        hide_other_players,
        time_resolution: if time_resolution > 0 {
            time_resolution as usize
        } else {
            0
        },
        market_fee_schedule,
        configured_market_base_prices: cfg_prices,
    };

    let inner = py
        .detach(move || compute_batch_rs(&db_path, &settings, perspective, &parsed_specs))
        .map_err(PyRuntimeError::new_err)?;
    Ok(GraphPlotBatch { inner })
}
