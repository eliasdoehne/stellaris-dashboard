# Serving layer performance: findings and design (December 2026)

Notes from a performance pass over everything that reads the game databases and shows them in
the browser: what was slow, what was changed, what a Rust port of the serving layer would and
would not buy, and what is left. The importer (save file → SQLite) was out of scope.

## Test data

- `uv run tools/corpus/fetch.py --build-db`: the corpus (two observer games, 21 saves each, sampled
  every ~10 years). Too sparse for per-gamestate costs.
- `uv run python tools/perf/scale_db.py SRC DST --monthly`: one gamestate per in-game month between
  the first and last real save (~1,500 gamestates, ~120k `country_data` rows, ~220 MB).
- `... --years 300 --scale-events`: an endgame-sized database (3,601 gamestates, ~300k
  `country_data`, ~5M `budget_item`, ~2.3× the events, ~600–700 MB).
- Benchmarks: `tools/perf/serve_bench.py` (every read endpoint in-process: cold/warm, bytes, RSS)
  and `tools/perf/frontend_bench.mjs` (headless Chromium: time until ready, transfer, long tasks,
  JS heap, server RSS, interactions). Both have a `--compare a.json b.json` mode.

The server and the browser run on the same machine for real users, so CPU and memory saved on
either side count, and per-request compression is a net loss (it is not used).

## Where the time went (before)

| Path | Before | Cause |
|---|---|---|
| Graphs, first tab of a ~1,500-gamestate game | 9–12.5 s server, ~760–800 MB RSS kept | every gamestate loaded through the ORM, one lazy query per gamestate and plot family (~4,100 queries), all plots of all tabs built at once |
| Graphs, perspective switch | 10–13 s | all plot data thrown away and rebuilt |
| Graphs, warm tab | 59–490 ms | building plotly `go.Figure` objects (~50 %) and 0.4–3.9 MB of JSON per tab |
| Graphs in the browser | 0.9–1.5 s per tab, 6.3 MB of JS | Dash + plotly.js (4.8 MB) and SVG drawing |
| Galaxy map | ~2 s until the map shows, ~250 ms per slider move | deck.gl (1.47 MB) first WebGL render; one server request per slider move; 788-query N+1 for hyperlanes |
| Event ledger page | 70–290 ms server | row counts and grouping recomputed per request, ~150 lazy ORM loads, Jinja per event |
| Ledger filter change | ~200 ms | htmx whole-page swap and history snapshot (85–105 ms in the browser alone) |
| Leaving a large ledger page | 0.4–1.3 s, one long task | htmx history snapshot + per-element cleanup |
| Every page | 15 requests per full load | static assets served `no-cache`, revalidated each time |
| Every page / every 4 s poll | O(number of games) DB queries | game list rebuilt by opening every database when a 5 s TTL expired |

## What changed

| Area | Change | Result (measured during development; machine was shared, so indicative) |
|---|---|---|
| Graphs | Dash/plotly replaced by a Jinja page, `GET /api/graphs/<game>/<tab>` (compact columnar JSON, ETag/304, per-plot fragment cache bounded at 64 MB, per-key locks, stable power-of-two sampling) and uPlot (51 KB) | page until all charts drawn 0.9–1.5 s → 0.16–0.42 s; JS 6.3 MB → 175 KB; browser heap 31–86 → 10 MB; server RSS ~800 → ~280–365 MB after all tabs; warm tab 3–4 ms; perspective switch ~77 ms |
| Galaxy map | one cached `map.json` per game (ETag), owners resolved in the browser, Canvas2D renderer instead of deck.gl | first map 2–3.7 s → 0.18–0.28 s; slider ~285 → ~48 ms with no request; 2.15 MB → 255 KB per cold load |
| Event ledger, server | per-game ledger index built once per DB state (pre-warmed after imports), rendered-row HTML cache (32 MB cap), ETag/304, failing rows render a fallback instead of a 500 | default page 70 → 6 ms (1 ms on 304); "everything" 160 → 8 ms; preview 24–96 → 1 ms; output byte-identical on 320 pages |
| Event ledger, client | filter changes swap only the ledger region (fetch + replace + pushState), no htmx history snapshots, native teardown, `content-visibility` on years, preview fetch starts on pointer-over | leaving a big page ~400 → ~55 ms; filter change ~190 → ~130 ms incl. server |
| Static assets | content-hashed URLs with `immutable`, global JS/CSS bundled into `app.js`/`app.css`, htmx settle delay 0 | requests per full load 15 → 3 |
| Game list | stat-keyed `GameIndex` (scan at most every 250 ms, push invalidation after imports) | 20 games: 17 → 3.5 ms per page, chip poll 15 → 0.3 ms (204 when unchanged) |
| Overview | `country_data(country_id, date)` index, two-step sparkline sampling | ~17 → ~13 ms on 1,500 gamestates |
| Startup memory | matplotlib/networkx imported only for timelapse exports; Dash/plotly gone | idle RSS after warm-up ~190 → 132 MB |

## Would a Rust serving layer help?

A spike implemented the two heaviest paths three ways (today's code, well-written Python with plain
`sqlite3` and column queries, Rust via PyO3 and as a standalone axum server) with byte/number
parity checked:

| Path (~1,500 gamestates) | Today | Good Python | Rust |
|---|---|---|---|
| All graph series, first load | 9.3 s | 0.49 s | 0.14 s |
| All graph series, endgame (3,600) | ~22 s (extrapolated) | 0.88 s | 0.32 s |
| Ledger page | 62 ms warm / 285 ms cold | 1.5–4 ms | 1.3–4 ms |
| Peak RSS | 756–794 MB | 86–125 MB | 30–77 MB |

Unlike the importer (where Python parsing itself was the bottleneck), the serving cost was the
ORM, plotly figure building and Dash, which Python can drop as well. After that, what is left is
SQLite page reads and the browser. Rust adds ~3× on uncached graph computation, ~1–1.4× on ledger
pages and a 15–35 MB smaller interpreter baseline.

If it is ever worth it, the best shape is a PyO3 function in the existing native module (keeps
Flask, templates, i18n and packaging) for graph series computation. Better still is to have the
importer precompute the series at import time, which makes the language question moot. A
standalone Rust HTTP server was estimated at 8–14 weeks (templates, gettext catalogs, game
localisation, settings, activity/import coupling) for 1–5 ms per request; not recommended.

All changes listed above are language-neutral (query shapes, caching keyed on DB state,
ETags, compact payloads, client-side rendering) and carry over to any backend.

## Consolidated Rust Serving Engine (December 2026)

Combining PR #278's full-featured Flask + Jinja + uPlot + Canvas2D + `LedgerIndex` + `StaticAssets`
app with the native Rust serving modules (`stellarisdashboard/parsing/rust_parser/src/serving/`)
inside the existing PyO3 workspace crate (Shape A — no extra process, packaging, or i18n
duplication):

- **Native Rust graph engine (`serving/graphs.rs`, `serving/jw.rs`)**: runs all SQLite reads,
  power-of-two sampling, visibility checks, series pivoting, and compact JSON fragment encoding
  off the GIL via `rusqlite` + `itoa` + `ryu`. Python resolves only the small set of unique trace
  keys through `game_info`, `i18n`, and `CountryColors`, keeping `_FragmentCache`, single-flight
  locking, and ETag/304 parity across all golden scenarios in `test/data/graph_golden.json.gz`.
  Because POSIX `fcntl` advisory locks are process+inode scoped (closing a `rusqlite` descriptor
  from a bundled SQLite copy would drop Python `sqlite3`/SQLAlchemy locks on the same live WAL
  database), in-process Rust SQLite graph reads are enabled on Windows only (`LockFileEx` is
  per-handle), while Linux and macOS use PR #278's optimized single-`libsqlite3` Python path.
- **Native Rust Voronoi & Python-SQL galaxy payload (`serving/voronoi.rs`, `galaxy_payload.py`)**:
  reads galaxy rows through Python's single SQLite connection (`exec_driver_sql`, POSIX-safe on
  all OSes with zero `rusqlite` in the galaxy path) and computes Voronoi polygons and border ridges
  in pure Rust via `delaunator`, replacing `scipy.spatial.Voronoi` and SQLAlchemy/NetworkX galaxy
  loading for both `/galaxy/<game>/map.json` and `GalaxyMapData._prepare_system_shapes()`
  (timelapse export), omitting dead `(-1, -1)` outer-outer ridges.
- **Dropped `scipy` and eager `numpy` startup imports**: removed `scipy` from `pyproject.toml` /
  `uv.lock`, deleted `_force_imports.py`, and replaced the lone `np.array(...).T` in
  `timelapse_exporter.py` with `list(zip(*...))`. Verified with a Windows PyInstaller build,
  `ModuleGraph` reachability check (`matplotlib`, `networkx`, and `rust_parser` reachable; `scipy`
  absent), and boot smoke test.
- **Review hardening & bug fixes**: serialized `GameIndex` refreshes with `_refresh_lock` (so
  concurrent callers wait after cold starts or `invalidate()` instead of reading stale data) and
  stat-keyed failure backoff (`_FAILURE_BACKOFF_SECONDS = 10.0`); added per-process
  `PROCESS_CACHE_TOKEN`, `PAYLOAD_VERSION`, `stellaris_install_path`, and renderer identity to
  both graph and galaxy ETags (`galaxy_payload.visibility_hash()` and `GraphSettings.fingerprint()`);
  mapped `GraphError::Unsupported` to `NotImplementedError` for complete Python fallback and
  parametrized `test/graph_data_test.py` across both engines; made `_Request` gamestate loading
  lazy, returned `data_version` from the Rust graph snapshot, and preserved first-SQL-row-wins
  merge order on colliding rendered names; guarded `<3`-vertex degenerate polygons in timelapse
  export; ignored non-primary mouse buttons and guarded empty `fitView()` in `galaxy_map.js`;
  redirected `compare_backends.py` child `stderr` to a temp file and guarded Unix-only
  `import resource` in `tools/perf/serve_bench.py`.

### 4-way real-HTTP benchmark (Windows 11, quiet machine, warm OS file cache)

Measured with `tools/perf/compare_backends.py` over loopback HTTP (`TCP_NODELAY`, persistent
keep-alive, real child PID WorkingSet RSS) across 4 local campaigns:
`gundersenresearchsociety_509756073` (325.6 MB, 1,968 saves, 2.3M `budget_item`),
`unitednationsofearth3_769114477` (227.3 MB, 1,440 saves),
`oracularityofnoerm_-240218793` (154.4 MB, 992 saves), and
`federatedtheianpreservers2_1811767534` (12.9 MB, 174 saves). 0 HTTP errors on all four backends.

| Metric | `master` (Waitress + Dash) | PR #278 (pure-Python API) | Consolidated (PR #278 + Rust PyO3) | Standalone Rust (`axum`) |
|---|---:|---:|---:|---:|
| Startup / ready | 4,829 ms | 12,968 ms* | **3,681 ms** | 512 ms |
| Base RSS | 262.3 MB | 218.2 MB | **162.0 MB** | 44.9 MB |
| Peak RSS (all 4 DBs) | 857.0 MB | 332.7 MB | **245.9 MB** | 144.1 MB |
| Cold graphs sum (9 tabs × 4 DBs) | 32,667.6 ms | 3,371.9 ms | **1,263.4 ms** | 1,736.6 ms |
| Cold galaxy payload sum (4 DBs) | 1,351.4 ms | 3,119.1 ms | **76.5 ms** | 51.5 ms |
| Warm ledger notable sum (4 DBs) | 384.1 ms | 30.0 ms | **34.7 ms** | 134.7 ms |
| Warm overview (10y) sum (4 DBs) | 89.6 ms | 45.5 ms | **51.5 ms** | 8.1 ms |
| `gundersen` Budget cold / warm | 7,564.3 / 147.4 ms | 52.2 / 2.3 ms | **25.6 / 2.5 ms** | 15.8 / 0.3 ms |
| `gundersen` Economy cold / warm | 817.6 / 819.5 ms | 187.3 / 3.1 ms | **48.1 / 3.8 ms** | 180.7 / 0.6 ms |
| `gundersen` Budget persp=alt cold | — | 164.8 ms | **46.7 ms** | 34.0 ms |
| `gundersen` galaxy payload cold | 182.6 ms | 2,862.9 ms | **18.3 ms** | 11.5 ms |

*PR #278's first run included the one-off creation of `ix_country_data_country_id_date` across
the local databases; subsequent runs start in ~2.6–3 s.

## Left for later

- An authoritative before/after run with synthetic 3,600-save endgame databases (`scale_db.py`)
  and Linux headless Chromium frontend timings.
- The alembic schema comparison could still be skipped for unchanged databases (~60 ms per DB at
  startup).
- Ledger: cap appended rows (~2,000) and split very dense years; a `part=main` fragment for region
  swaps.
- Galaxy timelapse export still uses its own NetworkX graph for rendering (though its Voronoi step
  now uses Rust and `scipy` is gone); it could reuse the client-side ownership resolver's Python twin.
