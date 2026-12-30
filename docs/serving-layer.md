# Serving layer

How the dashboard turns the game databases into pages. It is a Flask app (`dashboard_app/`) on waitress,
in the dashboard's own process; the browser runs on the same machine, so nothing is compressed and both
sides' CPU and memory count.

| Page | Data | Drawn by |
|---|---|---|
| Graphs | `graph_data.py`: `GET /api/graphs/<game>/<tab>`, one JSON fragment per plot | `assets/graphs.js` (uPlot) |
| Galaxy map | `galaxy_payload.py`: `GET /galaxy/<game>/map.json`, the map at every date | `assets/galaxy_map.js` (canvas), `assets/galaxy_geometry.js` (territories, places of the names), `assets/galaxy_art.js` (sprites, haze, nebulae) |
| System panel of the galaxy map | `system_payload.py`: `GET /galaxy/<game>/system/<system>.json`, a system at every date | `assets/galaxy_system.js` (canvas and lists) |
| Event ledger | `ledger_index.py` (which rows), `ledger_timeline.py` (the page), `history_ledger.py` (the rows) | Jinja, with htmx fragments |
| Codex | `codex.py`: a table per kind of entity | Jinja |
| Search, previews | `ledger_search.py`, `entity_preview.py` | Jinja fragments |
| Timelapse export | the galaxy map payload | `assets/galaxy_map.js` (encodes the canvas), `assets/webm.js` (the file) |

## The ledger and the Codex

The Codex is the place to find and compare empires, leaders, wars and colonies. The ledger page of an entity tells
its story, and is the only page about it. What both of them and the hover previews say about an entity comes from
the same functions: the numbers and a leader's career from `ledger_facts.py`, which counts the events in the ledger
index, and the other facts from `history_ledger.EventTemplateDictBuilder`.
What the player's spies know and do comes from `intelligence.py`: the dossier on an empire's page, and the
table of the Codex.

`ledger_index.View` orders the rows of each year by prominence: headlines, then the higher tiers, and within a tier
the kinds of events take turns, the rare ones first. In the galaxy view, the events of other empires rank one tier
lower. A detail level only decides how many rows of that order a year shows (`ledger_timeline.py`):

| Level | Rows of a year |
|---|---|
| Headlines | The headlines. Runs of years without one are a line with the number of their events. |
| Highlights (default) | The headlines, filled up to `YEAR_HIGHLIGHTS` rows. All rows if the whole timeline fits on a page (`PAGE_EVENTS`). |
| Everything | All |

What a level leaves out is always counted where it is missing. Some events belong to more pages than their columns
say (`LedgerIndex.events_by`): a battle to all empires that fought in it, and a technology to the leader who was
head of research when it was completed. Saves do not say who commanded in a battle.

## One state, one cache

`serving_cache.py` holds everything the pages share:

- `game_state(session, game_id)` identifies all that the pages of a game depend on: the contents of its
  database, the imports of this process, every setting and the language. It is part of every cache key
  and ETag, so a cache never has to be invalidated to be correct.
- `GameCache` is the only cache class: a thread-safe LRU cache with a size limit, which builds an entry once
  for simultaneous requests.
- `game_imported(game_id)` runs after each imported save. It frees the entries of the game and asks the
  `Prewarmer` to prepare the ledger pages and the search index, once the imports have paused for two seconds
  (a bulk import prepares them once, not once per save), and only if somebody used them in the last ten
  minutes (`RecentViews`). The game runs on the same computer, so work that nobody may need is not free.

Pages and APIs answer with an ETag and `Cache-Control: no-cache` (`utils.with_etag`), so an unchanged page
costs a 304. Scripts and styles have content-hashed URLs that the browser keeps (`static_assets.py`).

`datamodel.GameIndex` lists the games. It reads a database again only when its file or WAL changed.
Databases with another schema than this version's are left out (`stellarisdashboard/schema.py`). There are no
migrations: the importer renames such a database and starts a new one.

The timelapse is encoded with WebCodecs, as fast as the frames can be drawn, and `assets/webm.js` writes the
WebM file with its duration and a seek index. WebCodecs needs a secure context (`localhost` or https). Over
http from another computer, or without a supported codec, a `MediaRecorder` records the map in real time
instead, which needs a visible tab.

The scripts are plain files without a build step. What needs no page (dates, owners, stacking, when to
refresh) is in `assets/logic.js`, and the geometry of the galaxy map in `assets/galaxy_geometry.js`. Both the pages
and the tests in `test/js` load them. Run the tests with
`node --test test/js/*.test.js`, or without an installed Node with
`uv run --no-project --with nodejs-wheel node --test test/js/*.test.js`.

## After an import

Only the graphs keep something of the state before (`graph_data._KEPT`): the finished values of each plot at the
gamestates that stay in it. The next request reads the new gamestates and appends their values; a request without
anything kept runs the same code for all gamestates. This is correct because the importer never changes the rows
of an earlier gamestate, unless it replaces the gamestate. What is kept is not used if

- a save may have replaced a gamestate (`game_imported(may_replace=True)`), or a setting or the language changed:
  `GameState.lasting` is part of the key;
- the sampled gamestates are not a continuation of the kept ones: the sampling step doubled, or a save from before
  the latest date was added. The last gamestate, which is shown even if it is not a multiple of the step, is never
  kept;
- the importer changed something that decides what earlier values mean (`_KeptPlot.depends_on`): whether a country is
  visible, or the name of a species, faction or planet, which is the key of its trace.

Names, colors and the order of the plots are not kept. A new query for the graphs may only read rows that belong to
a gamestate, or has to add what else it reads to `depends_on`. `test/graph_append_test.py` compares both ways.

The other pages are computed again: the map and the overview take about 12 ms, and a ledger row can change with any
import (a name, a link, an event that ended), which is as expensive to find out as to render the row.

Open pages refresh themselves. The status chip in the topbar polls every four seconds and has the number of the
game's latest import. When it changes, `assets/live.js` dispatches `dashboard:imported` on the document: once per
poll at most, every 15 seconds during a bulk import, and not before a hidden tab is visible again. Each page
listens for it and asks for its own data:

| Page | After an import |
|---|---|
| Graphs | New data in the same charts, with their zoom, pointer and hidden traces. Only a chart whose traces changed is replaced. |
| Galaxy map | The slider follows if it was at the latest date. An open system panel gets the new details. Not during a timelapse export, but after it. |
| Overview | The content is replaced. |
| Event ledger | Refreshed in place if the reader is at its top and uses nothing of it. Otherwise nothing moves, and a button offers the new events if the rows of the page changed (`data-rows`). |
| Search, previews | What the page remembers is dropped. |

## Rules

- **Read columns, not objects.** Queries over all gamestates or events use SQL through the SQLAlchemy connection.
  ORM objects are only loaded for the rows that are shown.
- **`visibility.py` decides what the player may see**: which countries are hidden or listed, and which data of a
  country the player's intel on it reveals. The importer stores the levels of intel per country and date
  (`country_data`). Where a page deviates, a comment says "visibility differs".
- **The importer decides which events the player knows of** (`importer/disclosure.rs`), when they happen, with the
  same levels. Pacts and other lasting states become known later if the intel rises while they last.
- **The ledger index decides which events are visible** and which of them share a row. `build_item` makes
  one row of the events that it is given.
- **The payloads do not depend on the date or the view.** The browser resolves owners, stacks and normalizes
  series without asking the server.
- **SQLite is read from Python only.** On Linux and macOS, SQLite's locks belong to the process: a second SQLite
  library in it (`rusqlite` brings its own) drops Python's locks on a database when it closes the same file. The
  Rust importer runs in the import worker process.

## Measuring

- `uv run python tools/perf/serve_bench.py` measures every page and API, cold and warm; `--compare` shows
  two results side by side.
- `node tools/perf/frontend_bench.mjs` measures the pages in headless Chromium.
- `tools/perf/scale_db.py` makes a database with one gamestate per month out of a sparse one, for example
  the test corpus ([test-corpus.md](test-corpus.md)).

For a game with 1,968 saves (a 310 MB database), a graph tab takes 30–75 ms for the first request and 3 ms after
that, the galaxy map 20 ms, and a ledger page 6 ms once its index exists. The index takes about 300 ms, which
the prewarm hides from those who use the ledger. After an import, a graph tab that was viewed before takes 4 to
12 ms (with 1,801 gamestates).
