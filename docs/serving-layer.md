# Serving layer

How the dashboard turns the game databases into pages. It is a Flask app (`dashboard_app/`) on waitress,
in the dashboard's own process; the browser runs on the same machine, so nothing is compressed and both
sides' CPU and memory count.

| Page | Data | Drawn by |
|---|---|---|
| Graphs | `graph_data.py`: `GET /api/graphs/<game>/<tab>`, one JSON fragment per plot | `assets/graphs.js` (uPlot) |
| Galaxy map | `galaxy_payload.py`: `GET /galaxy/<game>/map.json`, the map at every date | `assets/galaxy_map.js` (canvas) |
| Event ledger | `ledger_index.py` (which rows), `ledger_timeline.py` (the page), `history_ledger.py` (the rows) | Jinja, with htmx fragments |
| Search, previews | `ledger_search.py`, `entity_preview.py` | Jinja fragments |
| Timelapse export | the galaxy map payload | `assets/galaxy_map.js` (encodes the canvas), `assets/webm.js` (the file) |

## One state, one cache

`serving_cache.py` holds everything the pages share:

- `game_state(session, game_id)` identifies all that the pages of a game depend on: the contents of its
  database, the imports of this process, every setting and the language. It is part of every cache key
  and ETag, so a cache never has to be invalidated to be correct.
- `GameCache` is the only cache class: a thread-safe LRU cache with a size limit, which builds an entry once
  for simultaneous requests.
- `game_imported(game_id)` runs after each imported save. It frees the entries of the game and asks the
  `Prewarmer` to render the first ledger page, once the imports have paused for two seconds. A bulk
  import therefore prepares the pages once, not once per save.

Pages and APIs answer with an ETag and `Cache-Control: no-cache` (`utils.with_etag`), so an unchanged page
costs a 304. Scripts and styles have content-hashed URLs that the browser keeps (`static_assets.py`).

`datamodel.GameIndex` lists the games. It reads a database again only when its file or WAL changed.
Databases with another schema than this version's are left out (`stellarisdashboard/schema.py`). There are no
migrations: the importer renames such a database and starts a new one.

The timelapse is encoded with WebCodecs, as fast as the frames can be drawn, and `assets/webm.js` writes the
WebM file with its duration and a seek index. WebCodecs needs a secure context (`localhost` or https). Over
http from another computer, or without a supported codec, a `MediaRecorder` records the map in real time
instead, which needs a visible tab.

The scripts are plain files without a build step. What needs no page (dates, owners, stacking) is in
`assets/logic.js`, which both the pages and the tests in `test/js` load. Run the tests with
`node --test test/js/*.test.js`, or without an installed Node with
`uv run --no-project --with nodejs-wheel node --test test/js/*.test.js`.

## Rules

- **Read columns, not objects.** Queries over all gamestates or events use SQL through the SQLAlchemy connection.
  ORM objects are only loaded for the rows that are shown.
- **`visibility.py` decides what the player may see**: which countries are hidden or listed, and which data of a
  country its relation to the player reveals. Where a page deviates, a comment says "visibility differs".
- **The ledger index decides which events are visible** and which of them share a row. `build_item` makes
  one row of the events that it is given.
- **The payloads do not depend on the date or the view.** The browser resolves owners, stacks and normalizes
  series without asking the server.
- **SQLite is read from Python only.** On Linux and macOS, SQLite's locks belong to the process: a second SQLite
  library in it (`rusqlite` brings its own) drops Python's locks on a database when it closes the same file. The
  Rust importer runs in the import worker process; in the serving process, Rust only computes
  (`compute_galaxy_voronoi`).

## Measuring

- `uv run python tools/perf/serve_bench.py` measures every page and API, cold and warm; `--compare` shows
  two results side by side.
- `node tools/perf/frontend_bench.mjs` measures the pages in headless Chromium.
- `tools/perf/scale_db.py` makes a database with one gamestate per month out of a sparse one, for example
  the test corpus ([test-corpus.md](test-corpus.md)).

For a game with 1,968 saves (a 310 MB database), a graph tab takes 30–75 ms for the first request and 3 ms after
that, the galaxy map 20 ms, and a ledger page 6 ms once its index exists. The index takes about 300 ms, which
the prewarm hides.
