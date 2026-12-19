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

## Left for later

- An authoritative before/after run on a quiet machine with real game files and long campaigns
  (all numbers above were taken while several benchmark processes shared 4 CPUs, and without the
  game's localisation files).
- Python-only startup/memory items: matplotlib and networkx are now imported only for timelapse
  exports (idle RSS 173 → 132 MB on the corpus). Still open: scipy is imported at startup by
  `_force_imports` (keep until the frozen build is checked without it), and the alembic schema
  comparison could be skipped for unchanged databases (~60 ms per DB at startup).
- Ledger: cap appended rows (~2,000) and split very dense years; a `part=main` fragment for region
  swaps.
- Server RSS after visiting all graph tabs (~280–365 MB on 1,500 gamestates) is higher than the
  fragment cache explains; worth a look with a memory profiler.
- Galaxy timelapse export still uses its own NetworkX graph; it could reuse the client-side
  ownership resolver's Python twin.
