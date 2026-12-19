# Serving layer in Rust? Spike report

The spike code is in the worktree `/home/user/stellaris-dashboard/.claude/worktrees/agent-a762766d825618fcd`, branch `worktree-agent-a762766d825618fcd`, commit `20e163c`, directory `tools/serve_spike/`. It is not pushed and not wired into the app.

Raw results: `/tmp/claude-0/s/146711788206/scratchpad/explore-rust/results/*.jsonl`.

**Machine:** 4 shared CPUs with about 6 agents running at the same time, so timings are noisy. Each figure is the median of 3 to 5 runs, and implementations were run back to back. Without a Stellaris install, the name renderer has no real localisation; a synthetic map of about 5.8k keys is used.

**Datasets** (game `oracularityofnoerm`):

| Dataset | Gamestates | country_data rows | budget_item rows | Events | DB size |
|---|---|---|---|---|---|
| corpus | 21 | — | — | — | 9 MB |
| scaled | 1517 | 123k | 1.6M | 12.9k | 213 MB |
| endgame | 3601 | 287k | 4.4M | 28.4k | 593 MB |

## Bottom line

- **There is no step-change from the language alone.** The ORM, plotly figure building and Dash cause almost all of today's server time. Well-optimized Python removes about 20× (graphs) and about 10–50× (ledger) of it.
- **Rust then adds only about 2.5–3× on cold graph computation, and about 1–1.4× on ledger pages.** With today's schema, Rust is already at the SQLite floor (it waits on page reads).
- **The client now dominates what the user feels.** Loading plotly.js and drawing the SVG takes about 0.8–1.5 s per tab, whatever the backend.

## 1. Where time goes in today's app

All figures below are on the scaled DB unless noted.

### Graphs

**Cold load** (first request; `PlotDataManager` loads every gamestate): 9.3 s, plus 0.5 s for the first tab.

| Part | Share |
|---|---|
| SQLite execution and fetch (measured wall time in DBAPI cursor calls: 0.96–1.25 s of 9.3 s) | about 10–12% |
| SQLAlchemy ORM hydration (cProfile split) | about 60% |
| Python built-ins (mostly ORM-driven) | 11% |
| Aggregation in visualization_data | 13% |
| datamodel properties | 7% |

- 4,147 SQL calls: lazy N+1 loads of budget and popstats per gamestate.
- On the corpus DB the same load takes 0.2–0.44 s.
- On endgame it was not measured. Extrapolated from scaled, it would be about 22 s. The 4 GB cap leaves room, but it was skipped under the wrap-up limit.

**Warm tab** (data cached in the process): 55–490 ms per tab; all 9 tabs total about 1.5 s.

| Part | Share |
|---|---|
| plotly `go.Figure` validation | about 50% |
| Built-ins and stdlib (copy, encoding) | about 30% |
| JSON | about 3% |
| SQL | 0% |

- Payload: 0.43–3.9 MB per tab, 15 MB for all tabs. Most of it is per-point hover `customdata` strings and figure JSON (the Budget tab alone is 3.9 MB).

**In the browser** (headless Chrome, new context):

| Load | Time |
|---|---|
| Cold, first load after server start | 13.2 s |
| Warm, Budget | 1.67 s |
| Warm, Economy | 1.6 s |
| Warm, Pops | 2.3 s |
| Warm, Science (4 small plots) | 1.4 s |

- Long tasks take 0.8–2.0 s.
- The Science tab is a near-baseline: about 1–1.4 s is just loading the Dash, React and plotly bundles (6.4 MB of JS) and plotly drawing.

### Ledger

Today's ledger is 55–285 ms per request. The full `/history` page is 62 ms warm and 285 ms cold; the year 2263 fragment at the "everything" level is 540 KB and takes 240–280 ms.

| Part | Share |
|---|---|
| SQL | 10–20% |
| SQLAlchemy | about 40% |
| Built-ins | about 20% |
| Jinja | 12–16% |
| Ledger logic | 10–13% |
| gettext | 4–6% |

### Memory, today's app

| State | RSS |
|---|---|
| Idle after warm-up (Dash, plotly, SQLAlchemy imports) | 195 MB |
| Peak after graphs load, scaled | 756–794 MB, retained in the `PlotDataManager` LRU (up to 3 games) |
| Peak after graphs load, endgame (expected) | about 1.8 GB |
| Ledger | +15 MB |

### What sets the ceiling

SQLite is 10–20% of server time today. So anything that removes the ORM and plotly gives about 5–20×, in any language.

## 2. Spike: same output, three implementations

**Graph spec:** all 67 series of the graph tabs, read from the DB into one compact columnar JSON.
- Per-country plots, total science, science by field, fleet composition, 18 budget plots, species/job/ethos/strata/faction pop stats, and 8 planet-stat plots.
- Uses the app's 500-point downsampling rule.
- Not covered: market plots, visibility rules, per-plot dates.

**Ledger spec:**
- One page of years (until at least 120 events), one year, or all events.
- Every entity name is resolved (country, target, leader, system, planet, war, description) with a simplified port of NameRenderer.
- Output is an HTML fragment with links.
- Not covered: storyline, envoy and first-contact grouping; focus filters; counts; gettext; page layout.

**Parity:** Python and Rust graph JSON is numerically identical (67/67 plots), and the ledger HTML is byte-identical on corpus, scaled and endgame.

**What each column means:**
- **opt-Py:** stdlib sqlite3, column queries with the filter in SQL, dict pivot, then `json.dumps` (orjson in brackets).
- **Rust/PyO3:** the same code called from Python (shape A).
- **Rust bin:** a standalone process.
- **Cold:** new connection and empty name cache. **Warm:** reused.

Times are in ms (cold / warm).

| Path | Dataset | Current Py | opt-Py | Rust/PyO3 | Rust bin | Payload |
|---|---|---|---|---|---|---|
| graphs, all plots | corpus | 205 load + 15–100 per tab | 14 / 12 (orjson 12 / 10) | 9 / 4 | 7 / 5 | 0.19 MB |
| graphs, all plots | scaled | 9,300 load + 55–490 per tab (1.5 s for all tabs) | 490 / 430 (orjson 360 / 350) | 143 / 143 | 147 / 139 | 4.7–5.1 MB (today: 15 MB) |
| graphs, all plots | endgame | about 22,000 (extrapolated) | 880 / 860 (orjson 750 / 790) | 320 / 300 | 320 / 360 | 4.9–5.4 MB |
| graphs, full resolution, no downsampling | scaled | — | 800 (orjson 600) | 170–190 | 180–200 | 14 MB |
| graphs, SQL only (fetch every row and column) | scaled | 960–1,250 inside the ORM | 350–420 (tuples) | — | 134 (floor) | — |
| graphs, SQL only (fetch every row and column) | endgame | — | 950–1,030 | — | 365 (floor) | — |
| ledger page, notable | scaled | 62 warm, 285 cold (full page) | 4.2 / 1.5 | 4.1 / 1.3 | 3.9 / 1.7 | 51 KB |
| ledger page, notable | endgame | — | 7.0 / 2.4 | 5.2 / 1.8 | 4.2 / 1.8 | 66 KB |
| ledger page, everything | scaled | 105 (first page); year 2263 fragment 240–280 | 10 / 6.5 | 9 / 5 | 8.6 / 7 | 220 KB |
| ledger, all events (stress test) | scaled | — | 95 / 80 | 58 / 53 | 47 / 39 | 5.2 MB |
| ledger, all events (stress test) | endgame | — | 255 / 197 | 106 / 88 | 77 / 73 | 11.6 MB |

**Over HTTP, scaled** (median ms; the Flask servers use the werkzeug dev server, like the app's default):

| Endpoint | opt-Py in Flask | A: Flask + PyO3 | B: axum |
|---|---|---|---|
| graph, compute (nocache) | 780–1,060 | 146 | 143 |
| graph, cached bytes | 4.2 | 6.8 | 6.0 |
| graph, 304 via ETag | 1.0 | 4.0 | 0.12 |
| ledger page, notable | 2.7 | 2.1 | 1.9 |
| ledger page, everything | 9.0 | 5.1 | 6.5 |
| ledger, all events | 163 | 62 | 69 |

**Browser, spike graphs page** (plotly.js drawing the compact JSON client-side; scaled; shared browser context):

| Tab | Page ready |
|---|---|
| Budget | 1.2–1.6 s |
| Science | 0.8–0.9 s |

- Of that, about 0.6–0.9 s is plotly.min.js (4.6 MB) parse and execute.
- Drawing a tab takes 0.2–0.6 s; fetching and parsing the cached 4.7 MB JSON takes about 50 ms.
- Long tasks take 0.6–1.2 s.
- Shape A and shape B draw the same page within noise.
- Compared with Dash today (1.4–2.3 s warm, 13 s cold), this is roughly 1.3–1.7× warm and about 10× cold. The rest is client-side.

## Memory (RSS)

| Implementation | Idle | Peak while serving scaled | Peak while serving endgame |
|---|---|---|---|
| Current app (Flask, Dash, SQLAlchemy) | 195 MB | 756–794 MB, retained | about 1.8 GB (expected) |
| opt-Py (bare process) | 15 MB | 86–125 MB (graphs), about 50 MB (ledger, all events) | 205–228 MB |
| opt-Py in Flask | 35 MB | 93 MB | — |
| A: Flask + PyO3 | 35 MB | 51–77 MB | about 143 MB (in-process bench) |
| B: axum binary | 3–8.5 MB | 30–43 MB | 16 MB (graph), 71 MB (ledger, all events) |

- Most of the memory win is algorithmic: no ORM object graph, and caching about 5 MB of JSON bytes instead of the `PlotDataManager` lists.
- Rust removes the remaining 15–35 MB interpreter baseline and a few tens of MB of peak.
- Note: enabling SQLite `mmap` inflates RSS by the mapped file pages. Both spikes use the app's defaults (no mmap, default cache).

## 3. Which gains come from the language, and which would also work in Python

These are algorithmic and language-independent; they would also apply on top of a Rust port:
1. **No ORM.** Use column SELECTs and stream rows. Most of the 9.3 s goes away, and memory drops from about 750 MB to about 90 MB.
2. **One pass over each table for all plots.** Today it is 4k lazy queries.
3. **Filter in SQL.** Only default countries and the player; this cut Python-opt's row cost by about 25%.
4. **Compact columnar JSON.** It replaces plotly `Figure` objects, per-point hover strings and per-tab duplicated x values: 15 MB becomes 4.7 MB for all plots, and plotly validation (about 50% of a warm tab) disappears.
5. **Cache the response bytes,** keyed by DB file and WAL modification time, with an ETag. A repeat request then takes 1–7 ms (304: 0.1–4 ms) in either language.
6. **Name cache and a single joined ledger query** with string building, instead of ORM objects and Jinja per event.

Further algorithmic gains not tried; they lower the SQLite floor for both languages:
- Precompute per-plot series, written by the Rust importer at import time (for example one blob or row set per game, appended per gamestate). The graph endpoint would then be about 5 ms in either language.
- Store budget, popstats and country_data clustered by country (WITHOUT ROWID tables, or a covering index). The floor today is random page access: country_data 58 ms and budget_item 42 ms of Rust's 134 ms on scaled.

What Rust itself adds over good Python:
- **Graph compute:** 2.5–3.5× (scaled 350–490 ms down to 125–145 ms; endgame 750–880 ms down to 300–360 ms). Python's remaining cost is creating row tuples and running the dict pivot over about 150k–400k rows.
- **After precomputation, this gain mostly disappears** for graphs.
- **Ledger:** about 1.0–1.4× on real page sizes (1–9 ms in both), and about 2–2.5× only on multi-MB stress outputs.
- **Memory:** a smaller baseline, as in the memory table.

## 4. Deployment shapes

### A: PyO3 functions in the rust_parser crate (or a sibling crate), called from Flask

- **Speed:** HTTP latency equals axum within about 1 ms on the measured endpoints. It gets about 100% of the Rust gain. The GIL is released during computation.
- **Effort:** about 1–2 weeks for the graph-data module (about 600–900 Rust lines including market and visibility rules) plus a JS client for compact JSON. The ledger is more:
  - About 2–4 weeks if ported: build_items grouping, the event_registry sentences (1.4k lines), and NameRenderer (about 300 lines). Templates and i18n stay in Python/Jinja.
- **Packaging:** none new. It reuses the maturin build and the already-bundled native module in pyinstaller.
- **Risks:** two implementations of name rendering (Python and Rust) while both exist; must keep parity tests (the spike shows byte-parity testing is easy).
- **Maintainability:** good. One process; Rust only for hot paths.

### B: standalone Rust server (axum + rusqlite) replacing Flask; Python only for import and monitoring

- **Speed:** the same as A per request, plus 3–5 ms lower overhead per request. Idle RSS is 3–8 MB.
- **Effort:** must re-implement all serving code: about 9–12k Python lines plus 1.4k lines of templates.
  - Templates: minijinja can take most Jinja2 templates nearly unchanged.
  - i18n: gettext from .po (about 1.07k messages × 10 languages); a small .po parser and pgettext/ngettext helpers.
  - Localisation loading in game_info, settings (config.py has 1.1k lines of validation), and the activity/import pages.
  - Dash must be replaced by a hand-written page (needed anyway).
  - Estimate: 8–14 weeks.
- **Packaging:** a second executable, or the server embedded via PyO3 in a thread. Pyinstaller still needed for the importer and monitor unless that is also ported. Process orchestration and a two-process lifecycle.
- **Risks:** feature drift, double maintenance during migration. A large rewrite for about 1–5 ms per request once the algorithmic fixes are in.
- **Maintainability:** poor for a single maintainer, until everything is ported.

### C: hybrid; Rust serves JSON data endpoints on its own port or thread, Python serves pages

- **Speed:** the same as A for data.
- **Effort:** about the same as A, plus a second server (CORS or proxy, port config, lifecycle).
- **Gain over A:** none measurable (0–4 ms).
- **Verdict:** A gives the same result with less machinery.

## 5. Recommendation

1. **Do the algorithmic rewrite first.** It is where the big win is: 10–20× on the server, about 8× less memory.
   - Replace Dash with a static graphs page that fetches one compact JSON per game (or per tab), cached by DB mtime with an ETag, and draws client-side.
   - Replace the ORM on the graph and ledger read paths with column queries.
   - This takes cold graphs from 9.3 s to about 0.4 s on scaled (and from about 22 s to about 0.8 s on endgame), and server RSS from about 800 MB to about 100 MB.
   - It works in Python and carries over unchanged to Rust.
2. **Then, if cold graph compute still matters,** move that one function to Rust in the existing crate (shape A): about 2.5–3× more (0.4 s → 0.14 s scaled; 0.8 s → 0.3 s endgame). It is low-risk, about 1–2 weeks, and needs no new packaging.
   - Better still: have the Rust importer precompute or append the plot series at import time. The endpoint then becomes a blob read (milliseconds), which makes the Rust-vs-Python question moot for graphs.
3. **Do not port the ledger to Rust now.** On real page sizes, optimized Python is within 1–3 ms of Rust; the win comes from dropping ORM and Jinja per event.
4. **Do not do shape B.** It is 2–3 months of rewrite (templates, i18n, settings, game_info) for at most a few ms per request beyond A, and the client dominates afterwards.
5. **Next bottleneck is the client.** plotly.js is 4.6 MB and draws SVG. Its load and parse takes 0.6–0.9 s per page in headless Chrome, and drawing takes 0.2–0.6 s per tab. Ways to fix it:
   - A lighter or canvas chart library (for example uPlot), or plotly partial bundles with `scattergl`.
   - Rounding values (to roughly 4 significant digits) to shrink the JSON.
   - Loading the tab's series lazily.
   - Because the server runs on the same machine as the browser, client CPU savings matter as much as server savings.

**Compared with the importer port:** the importer's step-change came from replacing Python parsing and object building of save data, where Python was the floor. In serving, the floor was the ORM, plotly and Dash. Removing them is available in Python, and after that the floor is SQLite and the browser.

## Files

- **Worktree** `tools/serve_spike/`:
  - `src/graph.rs`, `src/ledger.rs`, `src/names.rs`, `src/jw.rs`
  - `src/lib.rs` (PyO3 module behind the `python` feature)
  - `src/bin/spike_server.rs` (axum, behind the `server` feature)
  - `src/bin/spike_bench.rs`
  - `src/graphs_page.html`
  - `spike_py.py` (the optimized Python)
  - `serve_flask_spike.py`
  - `make_fixtures.py`
  - `bench_current.py`, `bench_spike.py`, `http_bench.py`, `run_spikes.sh`, `serve_current.py`
  - `browser/measure.js` (puppeteer-core with the system Chrome)
- **Build:** `cargo build --release -j 2 --bin spike_bench`; `--features server --bin spike_server`; `PYO3_PYTHON=.venv/bin/python cargo build --release --lib --features python` (then copy `libserve_spike.so` to `serve_spike.so`).
