"""The data of the graphs page (/timeline/), as JSON for the browser.

A tab is requested as a whole (see get_tab) and is computed from narrow SQL queries on the
sampled gamestates only, a few per tab: one for the country data of all per-country plots, one
for the budget of the perspective country and one for each kind of pop statistics. The result is
one JSON fragment per plot, which is cached on its own (see _FragmentCache), so that switching
the perspective only recomputes the plots that depend on it, and a tab that was seen before is
assembled from the cache.

The payload of a plot has the form

    {"id", "title", "style": "line" | "stacked" | "budget", "x_label", "y_label", "y_reversed",
     "x": [days since 2200.01.01, ...],
     "traces": [{"key", "name", "color": "#rrggbb", "y": [number or null, ...]}, ...]}

The browser (assets/graphs.js) does the rest: stacking, normalizing, the net result of a budget.
"""

import collections
import dataclasses
import hashlib
import json
import logging
import math
import sqlite3
import sys
import threading
import time
from typing import Any, Dict, Iterable, List, Optional, Tuple

from stellarisdashboard import config, datamodel, game_info, i18n
from stellarisdashboard.country_color_cache import PROCESS_CACHE_TOKEN, color_generation
from stellarisdashboard.dashboard_app import visualization_data as vd
from stellarisdashboard.i18n import N_, gettext as _
from stellarisdashboard.parsing.save_parser import rust_parser

logger = logging.getLogger(__name__)

# POSIX fcntl advisory locks are process+inode scoped, so opening the same live WAL database via
# rusqlite's bundled SQLite inside the same process as Python's sqlite3/SQLAlchemy would drop
# Python's locks on close(). Windows LockFileEx is per-handle, so in-process Rust SQLite reads are
# enabled on Windows only; Linux/macOS use the optimized Python sqlite3 path below.
_USE_RUST_GRAPHS = sys.platform == "win32"

PAYLOAD_VERSION = 1

# Fragments of all games together may take about this many bytes (a tab is 0.1 to 0.6 MB)
CACHE_MAX_BYTES = 64 * 1024 * 1024

# What the market price graphs show instead of a value for the periods of a market
MARKET_INDICATOR_VALUE = -0.001

_REAL_COUNTRY_TYPES = ("default", "fallen_empire", "awakened_fallen_empire")

# Attitudes towards the player that reveal information (see datamodel.Attitude)
_MILITARY_ATTITUDES = frozenset({"friendly", "loyal", "disloyal", "overlord", "is_player"})
_TECHNOLOGY_ATTITUDES = _MILITARY_ATTITUDES | {"protective", "disloyal"}
_ECONOMY_ATTITUDES = _TECHNOLOGY_ATTITUDES | {"cordial", "receptive"}

_CATEGORY_INDEX = {vd.GEOGRAPHY: 0, vd.TECHNOLOGY: 1, vd.ECONOMY: 2, vd.MILITARY: 3}

# legend labels of the research fields and the ship classes, translated when displayed
SCIENCE_LABELS = {
    "Physics": N_("Physics"),
    "Society": N_("Society"),
    "Engineering": N_("Engineering"),
}
FLEET_LABELS = {
    "frigates": N_("Frigates"),
    "corvettes": N_("Corvettes"),
    "destroyers": N_("Destroyers"),
    "cruisers": N_("Cruisers"),
    "battleships": N_("Battleships"),
    "titans": N_("Titans"),
    "colossi": N_("Colossi"),
}
_ALWAYS_TRADEABLE = ("energy", "minerals", "food", "consumer_goods", "alloys")

_UNSET = object()  # a value that was not set (yet) in a series
_NAN = float("nan")

# Counts what was computed, for the tests
STATS = collections.Counter()


def dict_key_to_legend_label(key: str) -> str:
    words = key.split("_")
    if len(words[0]) > 0 and words[0][0].islower():
        words[0] = words[0].capitalize()
    return " ".join(words)


# ------------------------------------------------------------------------------ plots of a tab


def tab_specs(tab: str) -> List[vd.PlotSpecification]:
    """The plots of a graph tab, in the order of the tab layout."""
    if tab == config.MARKET_TAB:
        specs = vd.get_market_graphs(config.CONFIG.market_resources)
    else:
        specs = vd.get_plot_specifications_for_tab_layout().get(tab) or []
    return [spec for spec in specs if spec]


def is_perspective_plot(spec: vd.PlotSpecification) -> bool:
    """Whether the plot shows the data of the perspective country, rather than all countries."""
    return not isinstance(spec.source, vd.CountryMetric)


def tab_names() -> List[str]:
    return list(config.CONFIG.tab_layout)


def resolve_tab(tab: Optional[str]) -> str:
    """The tab of the layout with this name, else the first one."""
    names = tab_names()
    return tab if tab in names else names[0]


# ----------------------------------------------------------------------------------- the cache


class _FragmentCache:
    """The JSON of single plots, up to a limit of bytes, the least recently used go first."""

    def __init__(self, max_bytes: int):
        self.max_bytes = max_bytes
        self.size = 0
        self._entries: "collections.OrderedDict[tuple, bytes]" = collections.OrderedDict()
        self._lock = threading.Lock()

    def get(self, key) -> Optional[bytes]:
        with self._lock:
            value = self._entries.get(key)
            if value is not None:
                self._entries.move_to_end(key)
            return value

    def put(self, key, value: bytes) -> None:
        with self._lock:
            old = self._entries.pop(key, None)
            if old is not None:
                self.size -= len(old)
            self._entries[key] = value
            self.size += len(value)
            while self.size > self.max_bytes and len(self._entries) > 1:
                _key, evicted = self._entries.popitem(last=False)
                self.size -= len(evicted)

    def drop_game(self, game_id: str) -> None:
        with self._lock:
            for key in [key for key in self._entries if key[0] == game_id]:
                self.size -= len(self._entries.pop(key))

    def clear(self) -> None:
        with self._lock:
            self._entries.clear()
            self.size = 0

    def __len__(self):
        return len(self._entries)


_CACHE = _FragmentCache(CACHE_MAX_BYTES)

# fragment key -> event that is set when its computation is done, so that requests for the same
# plots wait for the one that computes them
_IN_FLIGHT: Dict[tuple, threading.Event] = {}
_IN_FLIGHT_LOCK = threading.Lock()
_IN_FLIGHT_TIMEOUT_SECONDS = 120


def drop_game(game_id: str) -> None:
    """Forget the plots of a game, e.g. after saves were imported that are older than its last one."""
    _CACHE.drop_game(game_id)


def clear_cache() -> None:
    _CACHE.clear()


# ---------------------------------------------------------------------------------- settings


@dataclasses.dataclass(frozen=True)
class GraphSettings:
    """The settings that decide which data the graphs show."""

    show_everything: bool  # also true for observer games
    show_all_country_types: bool
    hide_other_players: bool
    time_resolution: int

    @classmethod
    def current(cls, is_observer: bool) -> "GraphSettings":
        cfg = config.CONFIG
        return cls(
            show_everything=bool(cfg.show_everything or is_observer),
            show_all_country_types=bool(cfg.show_all_country_types),
            hide_other_players=bool(cfg.hide_other_players),
            time_resolution=int(cfg.plot_time_resolution),
        )

    def fingerprint(self) -> str:
        """Identifies everything besides the data that the plots depend on."""
        cfg = config.CONFIG
        parts = (
            dataclasses.astuple(self),
            repr(cfg.market_resources),
            repr(cfg.market_fee),
            i18n.current_locale(),
            cfg.stellaris_language,
            str(cfg.stellaris_install_path),
            id(game_info.get_global_renderer()),
            color_generation(),
            PROCESS_CACHE_TOKEN,
            PAYLOAD_VERSION,
        )
        return hashlib.sha1(repr(parts).encode()).hexdigest()[:16]


def sample_indices(count: int, resolution: int) -> List[int]:
    """The indices of the gamestates to show, from `count` ordered by date, at most about
    `resolution` of them. The gamestates are thinned out evenly, by a power of two, so that the
    chosen ones stay the same while a game grows, until the step doubles. The last is always kept."""
    if resolution <= 0 or count <= resolution:
        return list(range(count))
    step = 1
    while -(-count // step) > resolution:
        step *= 2
    return [i for i in range(count) if i % step == 0 or i == count - 1]


# -------------------------------------------------------------------------------- connection


def _is_observer_game(game_id: str) -> bool:
    with datamodel.get_db_session(game_id) as session:  # this also sets the database up
        return datamodel.is_observer_game(session)


def _connect(game_id: str) -> sqlite3.Connection:
    """A connection of its own, so that the queries do not depend on the sessions of the thread.
    The queries of a request see one snapshot of the database."""
    path = config.CONFIG.db_path / f"{game_id}.db"
    conn = sqlite3.connect(str(path), timeout=30, isolation_level=None)
    conn.execute("PRAGMA query_only=ON")
    conn.execute("PRAGMA cache_size=-4096")
    conn.execute("BEGIN")
    return conn


def _data_version(conn: sqlite3.Connection) -> Tuple[int, int]:
    """Changes when gamestates were added (or removed)."""
    return conn.execute("SELECT max(gamestate_id), count(*) FROM gamestate").fetchone()


# ------------------------------------------------------------------------------- the request


@dataclasses.dataclass(slots=True)
class CountryInfo:
    country_id: int
    id_in_game: int
    name: str
    country_type: str
    is_player: bool
    is_other_player: bool
    has_met_player: bool
    hidden: bool  # is_hidden_country: not shown unless a treaty or the like reveals it
    override: bool  # everything is shown, because of show_everything
    keep: bool  # whether plots with a trace per country include it

    @property
    def is_real_country(self) -> bool:
        return self.country_type in _REAL_COUNTRY_TYPES


def _country_infos(conn: sqlite3.Connection, settings: GraphSettings) -> Dict[int, CountryInfo]:
    infos = {}
    for (cid, id_in_game, name, ctype, is_player, is_other, contact) in conn.execute(
        "SELECT country_id, country_id_in_game, country_name, country_type, is_player, is_other_player,"
        " first_player_contact_date FROM country ORDER BY country_id"
    ):
        has_met = bool(is_player) or contact is not None
        hidden = (bool(is_other) and settings.hide_other_players) or (
            not has_met and not settings.show_everything
        )
        infos[cid] = CountryInfo(
            country_id=cid,
            id_in_game=id_in_game,
            name=name,
            country_type=ctype,
            is_player=bool(is_player),
            is_other_player=bool(is_other),
            has_met_player=has_met,
            hidden=hidden,
            override=settings.show_everything and not hidden,
            keep=settings.show_all_country_types or ctype == "default",
        )
    return infos


class _Request:
    """What the computation of the plots of a request shares: the connection with its snapshot,
    the sampled gamestates and the countries."""

    def __init__(self, game_id: str, conn: sqlite3.Connection, settings: GraphSettings):
        self.game_id = game_id
        self.conn = conn
        self.settings = settings
        self.rust_version: Optional[Tuple[Optional[int], int]] = None
        self._gs_loaded = False
        self._total_gamestates = 0
        self._ids: List[int] = []
        self._dates: List[int] = []
        self._n = 0
        self._index_of: Dict[int, int] = {}
        self._id_list = ""
        self._countries: Optional[Dict[int, CountryInfo]] = None
        self._labels: Dict[Any, str] = {}
        self._colors: Dict[Any, str] = {}

    def _ensure_gamestates(self) -> None:
        if self._gs_loaded:
            return
        gamestates = self.conn.execute("SELECT gamestate_id, date FROM gamestate ORDER BY date, gamestate_id").fetchall()
        self._total_gamestates = len(gamestates)
        chosen = [gamestates[i] for i in sample_indices(len(gamestates), self.settings.time_resolution)]
        self._ids = [gs_id for gs_id, _date in chosen]
        self._dates = [date for _gs_id, date in chosen]
        self._n = len(chosen)
        self._index_of = {gs_id: i for i, gs_id in enumerate(self._ids)}
        self._id_list = ",".join(map(str, self._ids))
        self._gs_loaded = True

    @property
    def total_gamestates(self) -> int:
        self._ensure_gamestates()
        return self._total_gamestates

    @property
    def ids(self) -> List[int]:
        self._ensure_gamestates()
        return self._ids

    @property
    def dates(self) -> List[int]:
        self._ensure_gamestates()
        return self._dates

    @property
    def n(self) -> int:
        self._ensure_gamestates()
        return self._n

    @property
    def index_of(self) -> Dict[int, int]:
        self._ensure_gamestates()
        return self._index_of

    @property
    def id_list(self) -> str:
        self._ensure_gamestates()
        return self._id_list

    @property
    def countries(self) -> Dict[int, CountryInfo]:
        if self._countries is None:
            self._countries = _country_infos(self.conn, self.settings)
        return self._countries

    def perspective_country(self, perspective: Optional[int]) -> Optional[CountryInfo]:
        """The country whose data the plots of the perspective show, None if the player is not to see it."""
        for info in self.countries.values():
            if info.hidden:
                continue
            if (perspective is None and info.is_player) or info.id_in_game == perspective:
                return info
        return None

    def country_label(self, info: CountryInfo) -> str:
        # names are not unique (e.g. mirrored empires), the ID tells them apart
        return f"{game_info.render_name_or_prettify(info.name)} ({info.id_in_game})"

    def color(self, key) -> str:
        color = self._colors.get(key)
        if color is None:
            r, g, b = vd.get_color_vals(self.game_id, key)
            color = self._colors[key] = f"#{int(r + 0.5):02x}{int(g + 0.5):02x}{int(b + 0.5):02x}"
        return color


# ---------------------------------------------------------------------------- series building


class _Series:
    """The values of one plot: a list per key, with one value for each sampled gamestate, in the
    order in which the keys first had a value other than the default."""

    __slots__ = ("spec", "default", "count", "values", "present")

    def __init__(self, spec: vd.PlotSpecification, count: int, default: float):
        self.spec = spec
        self.default = default
        self.count = count
        self.values: Dict[Any, list] = {}
        self.present = [False] * count  # the gamestates that the plot has data for

    def add(self, i: int, key, value) -> None:
        values = self.values.get(key)
        if values is None:
            if value == self.default:
                return
            values = self.values[key] = [_UNSET] * self.count
        if values[i] is _UNSET:  # a second value of the key in a gamestate is ignored
            values[i] = value


def _plot_number(v) -> Optional[float]:
    """A value for the JSON: two decimals (four below 1) are more than is shown, but not many more."""
    if type(v) is int:
        return v
    if v != v or v in (math.inf, -math.inf):
        return None
    r = round(v, 2) if (v >= 1 or v <= -1) else round(v, 4)
    return int(r) if r == int(r) else r


def _build_fragment(req: _Request, series: _Series, label_of) -> bytes:
    """The JSON of the plot of a series; empty if the plot has no data."""
    spec = series.spec
    rows = [i for i, present in enumerate(series.present) if present]
    if not rows:
        return b""
    is_line = spec.style == vd.PlotStyle.line
    default = series.default
    traces = []
    for key, values in series.values.items():
        y = [default if (v := values[i]) is _UNSET else v for i in rows]
        if is_line:
            if all(v != v for v in y):  # no value at all
                continue
        elif not any(y):
            continue
        traces.append(
            {
                "key": key,
                "name": dict_key_to_legend_label(label_of(key)),
                "color": req.color(key),
                "y": [_plot_number(v) for v in y],
            }
        )
    if not traces:
        return b""
    plot = {
        "id": spec.plot_id,
        "title": spec.display_title(),
        "style": spec.style.name,
        "x_label": spec.display_x_axis_label(),
        "y_label": spec.display_y_axis_label(),
        "y_reversed": bool(spec.y_axis_reversed),
        "x": [req.dates[i] for i in rows],
        "traces": traces,
    }
    return json.dumps(plot, ensure_ascii=False, separators=(",", ":")).encode("utf-8")


def _sorted_by_gamestate(rows: list, index_of_row) -> list:
    """The rows in the order of the gamestates, the order within a gamestate kept."""
    previous = -1
    for row in rows:
        i = index_of_row(row)
        if i < previous:
            return sorted(rows, key=index_of_row)
        previous = i
    return rows


# ----------------------------------------------------------------- plots with a trace per country


def _country_plots(req: _Request, items: List[Tuple[vd.PlotSpecification, vd.CountryMetric]]) -> Dict[str, bytes]:
    """Plots of values of all countries, shown for the countries whose data is visible to the player."""
    expressions: Dict[str, int] = {}
    for _spec, source in items:
        expressions.setdefault(source.sql, len(expressions))
    columns = ", ".join(f"{sql} AS m{i}" for sql, i in expressions.items())
    rows = req.conn.execute(
        "SELECT cd.game_state_id, cd.country_id, cd.attitude_towards_player,"
        " cd.has_research_agreement_with_player, cd.has_sensor_link_with_player,"
        " cd.has_defensive_pact_with_player, cd.has_federation_with_player, "
        f"{columns} FROM country_data cd WHERE cd.game_state_id IN ({req.id_list})"
        " ORDER BY cd.game_state_id, cd.country_data_id"
    ).fetchall()
    index_of, countries, n = req.index_of, req.countries, req.n
    rows = _sorted_by_gamestate(rows, lambda row: index_of[row[0]])

    plots = [
        (_Series(spec, n, _NAN), 7 + expressions[source.sql], _CATEGORY_INDEX[source.category])
        for spec, source in items
    ]
    military, technology, economy = _MILITARY_ATTITUDES, _TECHNOLOGY_ATTITUDES, _ECONOMY_ATTITUDES
    for row in rows:
        info = countries.get(row[1])
        if info is None or not info.keep:
            continue
        i = index_of[row[0]]
        if info.override or info.is_player:
            visible = (True, True, True, True)
        else:
            # what the attitude and the treaties with the player reveal; without an attitude only
            # what comes first in the checks of datamodel.CountryData.show_*_info does
            attitude, research, sensor_link, pact, federation = row[2], row[3], row[4], row[5], row[6]
            visible = (
                attitude is not None and attitude != "unknown",
                bool(research) or attitude in technology,
                bool(sensor_link) or attitude in economy,
                bool(sensor_link) or (attitude is not None and (attitude in military or bool(pact) or bool(federation))),
            )
        key = info.id_in_game
        for series, column, category in plots:
            if not visible[category]:
                continue
            value = row[column]
            if value is None:
                continue
            series.present[i] = True
            values = series.values.get(key)
            if values is None:
                values = series.values[key] = [_UNSET] * n
            if values[i] is _UNSET:
                values[i] = value

    by_id_in_game = {c.id_in_game: c for c in countries.values()}
    return {
        series.spec.plot_id: _build_fragment(req, series, lambda key: req.country_label(by_id_in_game[key]))
        for series, _column, _category in plots
    }


# -------------------------------------------------------------- plots of the perspective country


def _sql_list(ids: Iterable[int]) -> str:
    return ",".join(map(str, ids))


_POP_STATS_QUERIES = {
    # table: (query: country data id, the columns of the key, then the values; number of key columns)
    "species": (
        "SELECT p.country_data_id, k.species_name, k.species_id_in_game, {values} FROM popstats_species p"
        " JOIN species k ON k.species_id = p.species_id WHERE p.country_data_id IN ({cds}) ORDER BY p.rowid",
        2,
    ),
    "faction": (
        "SELECT p.country_data_id, k.faction_name, {values} FROM popstats_faction p"
        " JOIN political_faction k ON k.faction_id = p.faction_id WHERE p.country_data_id IN ({cds})"
        " ORDER BY p.rowid",
        1,
    ),
    "job": (
        "SELECT p.country_data_id, k.text, {values} FROM popstats_job p"
        " JOIN shared_description k ON k.description_id = p.job_description_id WHERE p.country_data_id IN ({cds})"
        " ORDER BY p.rowid",
        1,
    ),
    "stratum": (
        "SELECT p.country_data_id, k.text, {values} FROM popstats_stratum p"
        " JOIN shared_description k ON k.description_id = p.stratum_description_id"
        " WHERE p.country_data_id IN ({cds}) ORDER BY p.rowid",
        1,
    ),
    "ethos": (
        "SELECT p.country_data_id, k.text, {values} FROM popstats_ethos p"
        " JOIN shared_description k ON k.description_id = p.ethos_description_id"
        " WHERE p.country_data_id IN ({cds}) ORDER BY p.rowid",
        1,
    ),
    "planet": (
        "SELECT p.countrydata_id, k.planet_name, k.planet_id_in_game, {values} FROM planetstats p"
        " JOIN planet k ON k.planet_id = p.planet_id WHERE p.countrydata_id IN ({cds}) ORDER BY p.rowid",
        2,
    ),
}


def _pop_stats_key(table: str, key_columns: tuple) -> str:
    if table == "species":
        return f"{game_info.render_name(key_columns[0])} ({key_columns[1]})"
    if table == "faction":
        return game_info.render_name_or_prettify(key_columns[0])
    if table == "planet":
        return f"{game_info.render_name(key_columns[0])} ({key_columns[1]})"
    return key_columns[0]


def _pop_stats_label_function(table: str):
    if table == "job":
        return lambda key: game_info.lookup_id_name(key, loc_prefix="job_")
    if table == "stratum":
        return lambda key: game_info.lookup_id_name(key, loc_prefix="pop_cat_")
    if table == "ethos":
        return lambda key: game_info.lookup_id_name(key, "ethic")
    return lambda key: key


@dataclasses.dataclass
class _Perspective:
    """The country data rows of the perspective country in the sampled gamestates."""

    country: CountryInfo
    rows: Dict[int, tuple]  # sampled gamestate index -> (country_data_id, ...columns of _PERSPECTIVE_COLUMNS)
    index_of_cd: Dict[int, int]  # country_data_id -> sampled gamestate index

    @property
    def cd_list(self) -> str:
        return _sql_list(self.index_of_cd)


_PERSPECTIVE_COLUMNS = (
    "net_physics_research", "net_society_research", "net_engineering_research",
    "ship_count_frigate", "ship_count_corvette", "ship_count_destroyer", "ship_count_cruiser",
    "ship_count_battleship", "ship_count_titan", "ship_count_colossus", "has_galactic_market_access",
)  # fmt: skip
_PC = {name: 1 + i for i, name in enumerate(_PERSPECTIVE_COLUMNS)}


def _load_perspective(req: _Request, country: CountryInfo) -> _Perspective:
    rows = req.conn.execute(
        f"SELECT cd.game_state_id, cd.country_data_id, {', '.join('cd.' + c for c in _PERSPECTIVE_COLUMNS)}"
        f" FROM country_data cd WHERE cd.country_id = ? AND cd.game_state_id IN ({req.id_list})"
        " ORDER BY cd.game_state_id, cd.country_data_id",
        (country.country_id,),
    ).fetchall()
    by_index: Dict[int, tuple] = {}
    index_of_cd: Dict[int, int] = {}
    for row in rows:
        i = req.index_of[row[0]]
        if i not in by_index:  # the first row of the country in a gamestate
            by_index[i] = row[1:]
            index_of_cd[row[1]] = i
    return _Perspective(country, by_index, index_of_cd)


def _budget_plots(req: _Request, persp: _Perspective, items) -> Dict[str, bytes]:
    columns = sorted({source.column for _spec, source in items})
    rows = req.conn.execute(
        f"SELECT bi.country_data_id, sd.text, {', '.join('bi.' + c for c in columns)} FROM budget_item bi"
        " JOIN shared_description sd ON sd.description_id = bi.budget_item_description_id"
        f" WHERE bi.country_data_id IN ({persp.cd_list}) ORDER BY bi.country_data_id, bi.budget_item_id"
    ).fetchall()
    index_of_cd = persp.index_of_cd
    rows = _sorted_by_gamestate(rows, lambda row: index_of_cd[row[0]])
    n = req.n
    plots = [(_Series(spec, n, 0.0), 2 + columns.index(source.column)) for spec, source in items]
    has_items = set()
    for row in rows:
        i = index_of_cd[row[0]]
        has_items.add(i)
        key = row[1]
        for series, column in plots:
            value = row[column]
            if not value:  # missing or zero: the item does not take part
                continue
            values = series.values.get(key)
            if values is None:
                values = series.values[key] = [_UNSET] * n
            if values[i] is _UNSET:
                values[i] = value
    result = {}
    for series, _column in plots:
        for i in has_items:  # the gamestates without any budget item are left out
            series.present[i] = True
        result[series.spec.plot_id] = _build_fragment(req, series, lambda key: key)
    return result


def _pop_stats_plots(req: _Request, persp: _Perspective, table: str, items) -> Dict[str, bytes]:
    columns = sorted({source.column for _spec, source in items})
    template, key_width = _POP_STATS_QUERIES[table]
    rows = req.conn.execute(
        template.format(values=", ".join("p." + c for c in columns), cds=persp.cd_list)
    ).fetchall()
    index_of_cd = persp.index_of_cd
    rows = _sorted_by_gamestate(rows, lambda row: index_of_cd[row[0]])
    n = req.n
    keys: Dict[tuple, str] = {}
    plots = [
        (_Series(spec, n, 0.0 if source.zero_default else _NAN), 1 + key_width + columns.index(source.column))
        for spec, source in items
    ]
    has_rows = set()
    for row in rows:
        i = index_of_cd[row[0]]
        has_rows.add(i)
        key_columns = row[1 : 1 + key_width]
        key = keys.get(key_columns)
        if key is None:
            key = keys[key_columns] = _pop_stats_key(table, key_columns)
        for series, column in plots:
            value = row[column]
            if value is not None:
                series.add(i, key, value)
    label_of = _pop_stats_label_function(table)
    result = {}
    for series, _column in plots:
        for i in has_rows:
            series.present[i] = True
        result[series.spec.plot_id] = _build_fragment(req, series, label_of)
    return result


def _research_plots(req: _Request, persp: _Perspective, items) -> Dict[str, bytes]:
    result = {}
    for spec, _source in items:
        series = _Series(spec, req.n, 0.0)
        for i, row in persp.rows.items():
            series.present[i] = True
            series.add(i, "Physics", row[_PC["net_physics_research"]])
            series.add(i, "Society", row[_PC["net_society_research"]])
            series.add(i, "Engineering", row[_PC["net_engineering_research"]])
        result[spec.plot_id] = _build_fragment(req, series, lambda key: _(SCIENCE_LABELS[key]))
    return result


def _fleet_plots(req: _Request, persp: _Perspective, items) -> Dict[str, bytes]:
    result = {}
    for spec, _source in items:
        series = _Series(spec, req.n, 0.0)
        for i, row in persp.rows.items():
            series.present[i] = True
            for key, column, factor in (
                ("frigates", "ship_count_frigate", 1),
                ("corvettes", "ship_count_corvette", 1),
                ("destroyers", "ship_count_destroyer", 2),
                ("cruisers", "ship_count_cruiser", 4),
                ("battleships", "ship_count_battleship", 8),
                ("titans", "ship_count_titan", 16),
                ("colossi", "ship_count_colossus", 32),
            ):
                series.add(i, key, (row[_PC[column]] or 0) * factor)
        result[spec.plot_id] = _build_fragment(req, series, lambda key: _(FLEET_LABELS[key]))
    return result


def _market_fee_function():
    """The market fee at a date in days, from the fee changes of the settings."""
    fees = sorted(config.CONFIG.market_fee, key=lambda f: f["date"])
    changes = [(datamodel.date_to_days(fee["date"]), fee["fee"]) for fee in fees]

    def fee_at(day: int) -> float:
        current = 0.3  # default
        for start, fee in changes:
            if start > day:
                break
            current = fee
        return current

    return fee_at


def _market_label(source: vd.MarketPrice):
    resource = game_info.lookup_id_name(source.resource_name, remove_prefix="sr")
    name = source.resource_name

    def label(key: str) -> str:
        if key == f"{name}_base_price":
            # Translators: legend label of the market price graph, price without market fee
            return _("%(resource)s base price", resource=resource)
        if key == f"{name}_buy_price":
            # Translators: legend label of the market price graph, price to buy the resource (includes the market fee)
            return _("%(resource)s buy price", resource=resource)
        if key == f"{name}_sell_price":
            # Translators: legend label of the market price graph, price to sell the resource (after the market fee)
            return _("%(resource)s sell price", resource=resource)
        if key == _GALACTIC_MARKET_KEY:
            # Translators: legend label of the market price graph, marks the period in which the player could trade on the galactic market
            return _("Traded on galactic market")
        if key == _INTERNAL_MARKET_KEY:
            # Translators: legend label of the market price graph, marks the period in which the player could only trade on their internal market
            return _("Traded on internal market")
        return key

    return label


_GALACTIC_MARKET_KEY = "traded_on_galactic_market"
_INTERNAL_MARKET_KEY = "traded_on_internal_market"


def _market_plots(req: _Request, persp: _Perspective, items) -> Dict[str, bytes]:
    access = {i: bool(row[_PC["has_galactic_market_access"]]) for i, row in persp.rows.items()}
    galactic: Dict[Tuple[int, int], Tuple[Any, Any]] = {}
    if any(access.values()):
        for gs_id, resource_index, availability, fluctuation in req.conn.execute(
            "SELECT game_state_id, resource_index, availability, fluctuation FROM galactic_market_resource"
            f" WHERE game_state_id IN ({req.id_list}) ORDER BY galactic_market_resource_id"
        ):
            galactic.setdefault((req.index_of[gs_id], resource_index), (availability, fluctuation))
    internal: Dict[Tuple[int, str], Any] = {}
    internal_cds = [cd for cd, i in persp.index_of_cd.items() if not access[i]]
    if internal_cds:
        for cd_id, text, fluctuation in req.conn.execute(
            "SELECT m.country_data_id, sd.text, m.fluctuation FROM internal_market_resource m"
            " JOIN shared_description sd ON sd.description_id = m.resource_name_id"
            f" WHERE m.country_data_id IN ({_sql_list(internal_cds)}) ORDER BY m.internal_market_resource_id"
        ):
            internal.setdefault((persp.index_of_cd[cd_id], text), fluctuation)
    fee_at = _market_fee_function()
    configured = {r["name"]: r for r in config.CONFIG.market_resources}
    n = req.n
    result = {}
    for spec, source in items:
        series = _Series(spec, n, _NAN)
        name = source.resource_name
        for i in persp.rows:
            series.present[i] = True
            fee = fee_at(req.dates[i])
            if access[i]:
                resource = galactic.get((i, source.resource_index))
                if resource is None or resource[0] == 0 or resource[1] is None:
                    continue
                base_price, fluctuation = source.base_price, resource[1]
                indicators = ((_GALACTIC_MARKET_KEY, MARKET_INDICATOR_VALUE), (_INTERNAL_MARKET_KEY, _NAN))
            else:
                resource_config = configured.get(name)
                if resource_config is None or resource_config["base_price"] is None:
                    continue
                fluctuation = 0.0 if name in _ALWAYS_TRADEABLE else None
                fluctuation = internal.get((i, name), fluctuation)
                if fluctuation is None:
                    continue
                base_price = resource_config["base_price"]
                indicators = ((_GALACTIC_MARKET_KEY, _NAN), (_INTERNAL_MARKET_KEY, MARKET_INDICATOR_VALUE))
            price = base_price * (1 + fluctuation / 100)
            buy, sell = price * (1 + fee), price * (1 - fee)
            series.add(i, f"{name}_base_price", price)
            if buy != sell:
                series.add(i, f"{name}_buy_price", buy)
                series.add(i, f"{name}_sell_price", sell)
            for key, value in indicators:
                series.add(i, key, value)
        result[spec.plot_id] = _build_fragment(req, series, _market_label(source))
    return result


def _perspective_plots(req: _Request, perspective: Optional[int], items) -> Dict[str, bytes]:
    country = req.perspective_country(perspective)
    if country is None:
        return {spec.plot_id: b"" for spec, _source in items}
    persp = _load_perspective(req, country)
    if not persp.rows:
        return {spec.plot_id: b"" for spec, _source in items}
    result: Dict[str, bytes] = {}
    by_kind = collections.defaultdict(list)
    for spec, source in items:
        if isinstance(source, vd.PopStatsPlot):
            by_kind[("pop", source.table)].append((spec, source))
        else:
            by_kind[type(source)].append((spec, source))
    for kind, group in by_kind.items():
        if isinstance(kind, tuple):
            result.update(_pop_stats_plots(req, persp, kind[1], group))
        elif kind is vd.BudgetByItem:
            result.update(_budget_plots(req, persp, group))
        elif kind is vd.ScienceByField:
            result.update(_research_plots(req, persp, group))
        elif kind is vd.FleetComposition:
            result.update(_fleet_plots(req, persp, group))
        elif kind is vd.MarketPrice:
            result.update(_market_plots(req, persp, group))
        else:
            logger.warning(f"Unknown source of graphs {kind}")
            result.update({spec.plot_id: b"" for spec, _source in group})
    return result


def _spec_to_rust(spec: vd.PlotSpecification) -> Optional[dict]:
    source = spec.source
    base = {"plot_id": spec.plot_id, "style": spec.style.name}
    if isinstance(source, vd.CountryMetric):
        return {**base, "kind": "country", "sql": source.sql, "category": _CATEGORY_INDEX[source.category]}
    if isinstance(source, vd.BudgetByItem):
        return {**base, "kind": "budget", "column": source.column}
    if isinstance(source, vd.PopStatsPlot):
        return {
            **base,
            "kind": "pop",
            "table": source.table,
            "column": source.column,
            "zero_default": bool(source.zero_default),
        }
    if isinstance(source, vd.ScienceByField):
        return {**base, "kind": "science"}
    if isinstance(source, vd.FleetComposition):
        return {**base, "kind": "fleet"}
    if isinstance(source, vd.MarketPrice):
        return {
            **base,
            "kind": "market",
            "resource_name": source.resource_name,
            "base_price": float(source.base_price),
            "resource_index": int(source.resource_index),
        }
    return None


def _color_hex(color_cache: Dict[Any, str], game_id: str, key: Any) -> str:
    color = color_cache.get(key)
    if color is None:
        r, g, b = vd.get_color_vals(game_id, key)
        color = color_cache[key] = f"#{int(r + 0.5):02x}{int(g + 0.5):02x}{int(b + 0.5):02x}"
    return color


def _compute_fragments_rust(
    game_id: str,
    settings: GraphSettings,
    perspective: Optional[int],
    specs: List[vd.PlotSpecification],
) -> Tuple[Dict[str, bytes], Tuple[Optional[int], int]]:
    rust_specs = []
    market_sources: Dict[str, vd.MarketPrice] = {}
    for spec in specs:
        item = _spec_to_rust(spec)
        if item is None:
            raise NotImplementedError(f"Unsupported plot source for Rust engine: {type(spec.source)}")
        rust_specs.append(item)
        if isinstance(spec.source, vd.MarketPrice):
            market_sources[f"market:{spec.source.resource_name}"] = spec.source

    db_path = str(config.CONFIG.db_path / f"{game_id}.db")
    fees = sorted(config.CONFIG.market_fee, key=lambda f: f["date"])
    fee_schedule = [(datamodel.date_to_days(fee["date"]), float(fee["fee"])) for fee in fees]
    cfg_prices = {
        r["name"]: (float(r["base_price"]) if r["base_price"] is not None else None)
        for r in config.CONFIG.market_resources
    }
    batch = rust_parser.compute_graph_batch(
        db_path,
        settings.show_everything,
        settings.show_all_country_types,
        settings.hide_other_players,
        settings.time_resolution,
        fee_schedule,
        cfg_prices,
        perspective,
        rust_specs,
    )
    needed = batch.needed_keys()
    color_cache: Dict[Any, str] = {}

    countries = {}
    for ig, raw_name in needed["countries"]:
        label = dict_key_to_legend_label(f"{game_info.render_name_or_prettify(raw_name)} ({ig})")
        countries[ig] = (label, _color_hex(color_cache, game_id, ig))

    species = {}
    for raw_name, ig in needed["species"]:
        rkey = f"{game_info.render_name(raw_name)} ({ig})"
        species[(raw_name, ig)] = (rkey, dict_key_to_legend_label(rkey), _color_hex(color_cache, game_id, rkey))

    planets = {}
    for raw_name, ig in needed["planets"]:
        rkey = f"{game_info.render_name(raw_name)} ({ig})"
        planets[(raw_name, ig)] = (rkey, dict_key_to_legend_label(rkey), _color_hex(color_cache, game_id, rkey))

    factions = {}
    for raw_name in needed["factions"]:
        rkey = game_info.render_name_or_prettify(raw_name)
        factions[raw_name] = (rkey, dict_key_to_legend_label(rkey), _color_hex(color_cache, game_id, rkey))

    pop_labels = {
        "job": _pop_stats_label_function("job"),
        "stratum": _pop_stats_label_function("stratum"),
        "ethos": _pop_stats_label_function("ethos"),
    }
    market_labels = {kind: _market_label(src) for kind, src in market_sources.items()}
    strings = {}
    for plot_kind, key in needed["strings"]:
        if plot_kind in pop_labels:
            raw_label = pop_labels[plot_kind](key)
        elif plot_kind == "science":
            raw_label = _(SCIENCE_LABELS[key])
        elif plot_kind == "fleet":
            raw_label = _(FLEET_LABELS[key])
        elif plot_kind in market_labels:
            raw_label = market_labels[plot_kind](key)
        else:
            raw_label = key
        strings[(plot_kind, key)] = (dict_key_to_legend_label(raw_label), _color_hex(color_cache, game_id, key))

    plot_meta = {
        spec.plot_id: (
            spec.display_title(),
            spec.style.name,
            spec.display_x_axis_label(),
            spec.display_y_axis_label(),
            bool(spec.y_axis_reversed),
        )
        for spec in specs
    }
    return batch.encode_fragments(plot_meta, countries, species, planets, factions, strings), tuple(batch.data_version)


def _compute_fragments(req: _Request, perspective: Optional[int], specs: List[vd.PlotSpecification]) -> Dict[str, bytes]:
    """The JSON of the plots (empty for plots without data)."""
    STATS["compute_calls"] += 1
    STATS["computed_plots"] += len(specs)
    started = time.perf_counter()
    if _USE_RUST_GRAPHS:
        try:
            result, rust_version = _compute_fragments_rust(req.game_id, req.settings, perspective, specs)
            req.rust_version = rust_version
            logger.debug(f"Computed {len(specs)} plots of {req.game_id} (Rust) in {time.perf_counter() - started:.3f} seconds")
            return result
        except NotImplementedError as exc:
            logger.debug(f"Falling back to Python graph computation for {req.game_id}: {exc}")
    country_items = [(spec, spec.source) for spec in specs if isinstance(spec.source, vd.CountryMetric)]
    perspective_items = [(spec, spec.source) for spec in specs if not isinstance(spec.source, vd.CountryMetric)]
    result: Dict[str, bytes] = {}
    if country_items:
        result.update(_country_plots(req, country_items))
    if perspective_items:
        result.update(_perspective_plots(req, perspective, perspective_items))
    logger.debug(f"Computed {len(specs)} plots of {req.game_id} in {time.perf_counter() - started:.3f} seconds")
    return result


# ------------------------------------------------------------------------------ the response


@dataclasses.dataclass
class TabResult:
    etag: str
    body: Optional[bytes]  # None if the client has the current version


def _fragment_key(game_id, spec, perspective, version, fingerprint) -> tuple:
    return (game_id, spec.plot_id, perspective if is_perspective_plot(spec) else None, version, fingerprint)


def get_tab(game_id: str, tab: str, perspective: Optional[int] = None, known_etag: Optional[str] = None) -> TabResult:
    """The plots of a tab of a game as the JSON document of the graphs API. With the ETag of a
    version the client has, the body is only returned if there is a newer one.

    :param tab: A tab of the tab layout
    :param perspective: The in-game ID of the country to show the data of, None for the player"""
    specs = tab_specs(tab)
    observer = _is_observer_game(game_id)
    conn = _connect(game_id)
    try:
        settings = GraphSettings.current(observer)
        version = tuple(_data_version(conn))
        fingerprint = settings.fingerprint()
        keys = [_fragment_key(game_id, spec, perspective, version, fingerprint) for spec in specs]
        etag = hashlib.sha1(repr((tab, perspective, keys)).encode()).hexdigest()[:24]
        if known_etag is not None and known_etag == etag:
            return TabResult(etag, None)
        fragments = _get_fragments(game_id, conn, settings, perspective, specs, keys)
        player_key = _player_key(conn)
    finally:
        conn.close()
    header = {
        "v": PAYLOAD_VERSION,
        "game": game_id,
        "tab": tab,
        "perspective": perspective,
        "player_key": player_key,
    }
    head = json.dumps(header, ensure_ascii=False, separators=(",", ":")).encode("utf-8")
    body = head[:-1] + b',"plots":[' + b",".join(f for f in fragments if f) + b"]}"
    return TabResult(etag, body)


def _player_key(conn: sqlite3.Connection) -> Optional[int]:
    """The in-game ID of the player's country, None for observers."""
    row = conn.execute("SELECT country_id_in_game FROM country WHERE is_player ORDER BY country_id LIMIT 1").fetchone()
    return row[0] if row else None


def _get_fragments(game_id, conn, settings, perspective, specs, keys) -> List[bytes]:
    """The fragments of the plots, from the cache or computed. Requests that need the same
    fragments at the same time compute them once."""
    fragments: List[Optional[bytes]] = [_CACHE.get(key) for key in keys]
    for _attempt in range(3):
        missing = [i for i, fragment in enumerate(fragments) if fragment is None]
        if not missing:
            break
        mine, waiting = [], []
        with _IN_FLIGHT_LOCK:
            for i in missing:
                event = _IN_FLIGHT.get(keys[i])
                if event is None:
                    _IN_FLIGHT[keys[i]] = threading.Event()
                    mine.append(i)
                else:
                    waiting.append((i, event))
        try:
            if mine:
                req = _Request(game_id, conn, settings)
                computed = _compute_fragments(req, perspective, [specs[i] for i in mine])
                for i in mine:
                    fragments[i] = computed.get(specs[i].plot_id, b"")
                    cache_key = keys[i]
                    if req.rust_version is not None and req.rust_version != cache_key[3]:
                        # An import landed between reading `version` and opening Rust's snapshot:
                        # cache under Rust's snapshot version instead of poisoning the old key.
                        cache_key = (cache_key[0], cache_key[1], cache_key[2], req.rust_version, cache_key[4])
                    _CACHE.put(cache_key, fragments[i])
        finally:
            with _IN_FLIGHT_LOCK:
                for i in mine:
                    _IN_FLIGHT.pop(keys[i]).set()
        for i, event in waiting:
            event.wait(_IN_FLIGHT_TIMEOUT_SECONDS)
            fragments[i] = _CACHE.get(keys[i])
        # whatever is still missing (evicted, or the other request failed) is computed on the next round
    return [f if f is not None else b"" for f in fragments]


# ----------------------------------------------------------------------- data for the page itself


def perspective_options(game_id: str) -> List[Tuple[int, str]]:
    """The countries that can be chosen as the perspective, as (in-game ID, name): the real countries
    that the player is allowed to see, in the order of the database."""
    observer = _is_observer_game(game_id)
    conn = _connect(game_id)
    try:
        settings = GraphSettings.current(observer)
        infos = _country_infos(conn, settings)
    finally:
        conn.close()
    options = []
    for info in infos.values():
        if info.is_real_country and not info.hidden:
            options.append((info.id_in_game, f"{game_info.render_name_or_prettify(info.name)} ({info.id_in_game})"))
    return options
