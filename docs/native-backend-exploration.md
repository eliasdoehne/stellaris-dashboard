# Exploration: moving the import out of Python

*Exploratory, not for merging (2026-12-13). Code: `prototypes/native-import/`.*

The question: would a native backend (Rust, Go, ...) pay off, removing the Rust → Python
conversion of the parsed save and the Python import code with it?

## What was measured

One corpus game (`unitednationsofearth2`, 13 saves of 29–65 MB gamestate, Stellaris 4.5.2), one
pinned core, averages per save. Another benchmark was running on other cores at the time, so
treat differences under ~10% as noise.

| Stage | Today | Measured alternative |
|---|---|---|
| Unzip | 0.07 s | |
| nom parse (native, no Python) | 1.11 s | |
| Conversion to Python objects | ~0.47 s | |
| **`parse_save_file` total** | **1.64 s** | in-house prototype parser (branch `ccr-e1c741ee-k1l8sj`): **0.26 s** for the same full Python dict |
| Timeline / database stage | 2.36 s | |
| … of which in processors | 1.62 s | |
| … of which outside processors (session, flushes, commit, GC) | 0.74 s | |
| Slice: country, fleet owners, system owners, diplomacy, sensor links, country data, budget items | 86 ms (48 ms without the system ownership history, which the prototype does not write) | native: **13 ms**, rows identical |
| Peak memory of the process | 1,061 MiB (`bench.py`) | 533 MiB (native, nom tree) |

The native prototype parses with our current nom grammar (copied without the Python
conversion) and writes `game`, `gamestate`, `country`, `country_data`, `budget_item` and
`shared_description` with rusqlite into the dashboard's own schema. `compare.py` checks its
rows against the database built by the Python import of the same saves: 133 countries, 1,055
`country_data` and 17,015 `budget_item` rows, all identical.

## What it shows

1. **The Python boundary is not the main parse cost.** Converting to Python is about 0.47 s of
   1.64 s; the nom parser itself is 1.1 s even with no Python involved. A better parser that
   still builds Python objects (0.26 s) is faster than nom without them. The parser rewrite
   pays off either way and does not depend on this decision.
2. **The import logic is where a native backend would win.** On the slice, the native code is
   4–7× faster than the Python processors, and the 0.74 s per save of ORM/GC overhead outside
   the processors would mostly disappear. Extrapolated (one slice, so a rough figure) the
   database stage would go from 2.4 s to roughly 0.3–0.6 s per save.

Projected time per save, all stages:

| Setup | Per save | vs today |
|---|---|---|
| Today | ~4.0 s | |
| New parser, Python import as is | ~2.6 s | 1.5× |
| New parser + Python import writing with SQLAlchemy Core/raw SQL (estimate from the earlier evaluation) | ~1.2 s | ~3× |
| Native import (new parser in Rust, native processors) | ~0.5–0.8 s | ~5–8× |

## Options

**A. Native import engine, Python dashboard (hybrid).** A Rust crate parses the save and runs
the processors, writing SQLite directly. Python keeps the dashboard, settings, i18n and the
schema (SQLAlchemy models with their automatic migration); it calls the engine through pyo3 or
runs it as a binary. The SQLite schema becomes the contract between the two.

- Work: port ~8,400 lines (`timeline.py` 6,700, `stored_rows`/`import_context`/`save_format`/
  `galaxy_events` ~1,100, and the parts of `game_info` the import uses: planet classes,
  situation types, dig site stages, federation name rendering), plus the processor tests.
  The slice above (6 of 46 processors, about 600 lines of Python) became ~500 lines of Rust.
  Several weeks, not days.
- Verification exists already: `tools/perf/compare_db.py` and the corpus can show a native
  import produces the same database as the Python one, save by save.
- It is hard to do incrementally: as long as one processor stays in Python, every save still
  needs the full Python dict. Practically it is a port behind a switch, verified on the
  corpus, then a cut-over.
- Two definitions of the schema (models in Python, SQL in Rust) can drift. A test that
  imports a few saves both ways and compares, plus a check of the Rust column lists against
  the SQLAlchemy metadata, would catch it.
- Side benefits: no GIL contention during imports (the import worker processes could become
  threads or go away), half the memory, deterministic imports.
- Cost that recurs: the most frequent maintenance, adapting the import to a new game patch,
  would then be Rust work, and the processor logic gets harder to change casually.

**B. Everything native, including the web app.** Replaces Dash/Flask/plotly (8,300 lines of
`dashboard_app`, 20 templates, the gettext catalogues of 9 languages) with a native server and
a JavaScript frontend. The read path is SQLite queries and was not shown to be a bottleneck, so
this buys mainly distribution (one binary instead of a PyInstaller bundle) at the cost of a
rewrite of the UI. Not worth it for performance.

**C. Stay in Python.** Ship the new parser, then move the hot write paths to SQLAlchemy Core.
Cheapest, ~3× overall, keeps everything as it is.

**Rust or Go?** Rust for A: the parser is Rust already, pyo3 makes the hybrid easy, and
rusqlite's bundled SQLite builds on all three platforms. Go would mean rewriting the parser,
an awkward cgo bridge to Python, and either cgo SQLite or a slower pure-Go one. For B, Go
would be viable, but there is no reason to change languages with the Rust code in place.

## Suggested order

1. Ship a new parser (0.26 s or better instead of 1.64 s): independent of everything else.
2. Update the corpus to 4.6 before any port, since the port should target the current format.
3. Then decide on A with the numbers from step 1: if ~2.4 s per save for the database stage
   still matters (first import of a long campaign, the import page), A is the way to 5–8×;
   C is the cheaper middle ground.

## Reproducing

```
cd prototypes/native-import && cargo build --release
# database with the dashboard's schema, e.g. the schema of a db built by tools/perf/bench.py
./target/release/native-import <db> <game id> corpus/<version>/saves/<game id>/*.sav
python compare.py <python-built db> <db>
```
