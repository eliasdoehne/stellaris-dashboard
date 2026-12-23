"""The data of the graphs page (/timeline/), as JSON for the browser.

A tab is requested as a whole (see get_tab) and is computed from narrow SQL queries on the
sampled gamestates only, a few per tab: one for the country data of all per-country plots, one
for the budget of the perspective country and one for each kind of pop statistics. The result is
one JSON fragment per plot, which is cached on its own (see _FRAGMENTS), so that switching
the perspective only recomputes the plots that depend on it, and a tab that was seen before is
assembled from the cache.

After an import, the values of the earlier gamestates are not computed again: the importer never changes
the rows that belong to a gamestate, except when it replaces the gamestate. _KEPT has the finished values
of each plot, and only those of the new gamestates are read and added. What the importer does change
(names, colors) is read for every fragment; where it decides what the earlier values are, it is
compared (see _KeptPlot.depends_on). A computation from scratch is the same, with nothing kept.

The payload of a plot has the form

    {"id", "title", "style": "line" | "stacked" | "budget", "x_label", "y_label", "y_reversed",
     "x": [days since 2200.01.01, ...],
     "traces": [{"key", "name", "color": "#rrggbb", "y": [number or null, ...]}, ...]}

The payload of a tab also has the options for the perspective, for pages that stay open while the player
meets more empires.

The browser (assets/graphs.js) does the rest: stacking, normalizing, the net result of a budget.
"""

import collections
import dataclasses
import json
import logging
import sqlite3
from typing import Any, Dict, Hashable, Iterable, List, NamedTuple, Optional, Tuple

from stellarisdashboard import activity, config, datamodel, game_info, serving_cache, visibility
from stellarisdashboard.dashboard_app import visualization_data as vd
from stellarisdashboard.i18n import N_, gettext as _

logger = logging.getLogger(__name__)

# The JSON of single plots (a tab is 0.1 to 0.6 MB)
_FRAGMENTS = serving_cache.GameCache(64 * 1024 * 1024, size_of=len)
# The values of single plots that stay when saves are added: (game ID, plot ID, country of the perspective,
# serving_cache.GameState.lasting) -> _KeptPlot
_KEPT = serving_cache.GameCache(32 * 1024 * 1024, size_of=lambda kept: kept.size, outlives_imports=True)

# What the market price graphs show instead of a value for the periods of a market
MARKET_INDICATOR_VALUE = -0.001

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


# ------------------------------------------------------------------------------- the gamestates


def sample_indices(count: int, resolution: int) -> List[int]:
    """The indices of the gamestates to show, from `count` ordered by date, at most about
    `resolution` of them. The gamestates are thinned out evenly, by a power of two, so that the
    chosen ones stay the same while a game grows, until the step doubles. The last is always kept."""
    step = _sample_step(count, resolution)
    return [i for i in range(count) if i % step == 0 or i == count - 1]


def _sample_step(count: int, resolution: int) -> int:
    step = 1
    while resolution > 0 and -(-count // step) > resolution:
        step *= 2
    return step


# -------------------------------------------------------------------------------- connection


def _connect(game_id: str) -> sqlite3.Connection:
    """A connection of its own, so that the queries do not depend on the sessions of the thread.
    The queries of a request see one snapshot of the database."""
    path = config.CONFIG.db_path / f"{game_id}.db"
    conn = sqlite3.connect(str(path), timeout=30, isolation_level=None)
    conn.execute("PRAGMA query_only=ON")
    conn.execute("PRAGMA cache_size=-4096")
    conn.execute("BEGIN")
    return conn



# ------------------------------------------------------------------------------- the request


@dataclasses.dataclass(slots=True)
class CountryInfo:
    country_id: int
    id_in_game: int
    name: str
    country_type: str
    is_player: bool
    hidden: bool  # see visibility.is_hidden_country
    fully_visible: bool  # see visibility.is_fully_visible
    keep: bool  # whether plots with a trace per country include it


def _country_infos(conn: sqlite3.Connection, show_everything: bool) -> Dict[int, CountryInfo]:
    cfg = config.CONFIG
    infos = {}
    for (cid, id_in_game, name, ctype, is_player, is_other, contact) in conn.execute(
        "SELECT country_id, country_id_in_game, country_name, country_type, is_player, is_other_player,"
        " first_player_contact_date FROM country ORDER BY country_id"
    ):
        hidden = visibility.is_hidden_country(is_player, is_other, contact, show_everything, cfg.hide_other_players)
        infos[cid] = CountryInfo(
            country_id=cid,
            id_in_game=id_in_game,
            name=name,
            country_type=ctype,
            is_player=bool(is_player),
            hidden=hidden,
            fully_visible=visibility.is_fully_visible(is_player, hidden, show_everything),
            keep=visibility.is_plotted_type(ctype, cfg.show_all_country_types),
        )
    return infos


@dataclasses.dataclass(slots=True)
class _KeptTrace:
    values: str  # the JSON of the values, each followed by a comma
    shown: bool  # whether there is a value that makes the trace visible


@dataclasses.dataclass(slots=True)
class _KeptPlot:
    """The values of a plot at the gamestates that are also shown once the game has more of them."""

    gamestates: List[Tuple[int, int]]  # the sampled gamestates it covers, as in _Request.sampled
    # what decides besides the rows of the gamestates which values they have in the plot: by the ID of the
    # country, species, planet, ..., as in _Request.present_facts
    depends_on: Dict[int, tuple]
    x: List[int]
    traces: Dict[Any, _KeptTrace]

    @property
    def size(self) -> int:  # bytes, roughly
        return 100 * len(self.x) + sum(len(trace.values) + 200 for trace in self.traces.values())


_NOTHING_KEPT = _KeptPlot([], {}, [], {})


class _Request:
    """What the computation of the plots of a request shares: the connection with its snapshot,
    the sampled gamestates and the countries.

    The plots are computed for the gamestates of select(): dates, n, index_of and id_list are about those."""

    def __init__(self, game_id: str, conn: sqlite3.Connection, show_everything: bool):
        self.game_id = game_id
        self.conn = conn
        gamestates = conn.execute("SELECT gamestate_id, date FROM gamestate ORDER BY date, gamestate_id").fetchall()
        resolution = int(config.CONFIG.plot_time_resolution)
        self.sampled = [gamestates[i] for i in sample_indices(len(gamestates), resolution)]
        # all but the last one if that is only shown because it is the last
        self.num_lasting = -(-len(gamestates) // _sample_step(len(gamestates), resolution))
        self.countries = _country_infos(conn, show_everything)
        self.kept: Dict[str, _KeptPlot] = {}  # plot ID -> what is kept of it, updated by _build_fragment
        self._colors: Dict[Any, str] = {}
        self._unchanged: Dict[int, bool] = {}

    def select(self, first: int) -> None:
        """Compute the plots for the sampled gamestates from this index on."""
        chosen = self.sampled[first:]
        self.dates = [date for _gs_id, date in chosen]
        self.n = len(chosen)
        self.index_of = {gs_id: i for i, (gs_id, _date) in enumerate(chosen)}
        self.id_list = _sql_list(self.index_of)

    def present_facts(self, spec: vd.PlotSpecification, ids: Iterable[int]) -> Dict[int, tuple]:
        """What a _KeptPlot depends on, as it is now."""
        if isinstance(spec.source, vd.CountryMetric):
            return {c.country_id: (c.id_in_game, c.hidden, c.fully_visible, c.keep) for c in self.countries.values()}
        if isinstance(spec.source, vd.PopStatsPlot):
            return _pop_stats_names(self.conn, spec.source.table, ids)
        return {}

    def is_valid(self, spec: vd.PlotSpecification, kept: _KeptPlot) -> bool:
        """Whether the plot starts with the kept values."""
        count = len(kept.gamestates)
        if count > self.num_lasting or kept.gamestates != self.sampled[:count]:
            return False
        unchanged = self._unchanged.get(id(kept.depends_on))  # the plots of a table share it
        if unchanged is None:
            unchanged = kept.depends_on.items() <= self.present_facts(spec, kept.depends_on).items()
            self._unchanged[id(kept.depends_on)] = unchanged
        return unchanged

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
    """The values of one plot: a list per key, with one value for each selected gamestate, in the
    order in which the keys first had a value other than the default. The keys that are kept of the plot
    are there from the start."""

    __slots__ = ("spec", "default", "count", "values", "present")

    def __init__(self, req: _Request, spec: vd.PlotSpecification, default: float):
        self.spec = spec
        self.default = default
        self.count = count = req.n
        kept = req.kept.get(spec.plot_id, _NOTHING_KEPT)
        self.values: Dict[Any, list] = {key: [_UNSET] * count for key in kept.traces}
        self.present = [False] * count  # the gamestates that the plot has data for

    def add(self, i: int, key, value) -> None:
        values = self.values.get(key)
        if values is None:
            if value == self.default:
                return
            values = self.values[key] = [_UNSET] * self.count
        if values[i] is _UNSET:  # a second value of the key in a gamestate is ignored
            values[i] = value


def _plot_numbers(values: list) -> list:
    """The values for the JSON: two decimals (four below 1) are enough, NaN and infinity become null."""
    return [round(v, 2 if v >= 1 or v <= -1 else 4) if v - v == 0 else None for v in values]


def _json(value) -> str:
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"))


def _build_fragment(req: _Request, series: _Series, label_of, depends_on: Optional[Dict[int, tuple]] = None) -> bytes:
    """The JSON of the plot of a series, which continues what is kept of the plot; empty if it has no data.

    :param depends_on: see _KeptPlot"""
    spec = series.spec
    kept = req.kept.get(spec.plot_id, _NOTHING_KEPT)
    default = series.default
    # a line needs any value, an area one other than zero
    is_visible = (lambda v: v == v) if spec.style == vd.PlotStyle.line else bool
    num_lasting = req.num_lasting - (len(req.sampled) - req.n)
    rows = [i for i, present in enumerate(series.present) if present]
    lasting = [i for i in rows if i < num_lasting]
    others = rows[len(lasting):]  # the last gamestate, if the next save takes its place

    def continued(trace: _KeptTrace, values: list, rows: List[int]) -> _KeptTrace:
        if not rows:
            return trace
        y = [default if (v := values[i]) is _UNSET else v for i in rows]
        return _KeptTrace(
            trace.values + _json(_plot_numbers(y))[1:-1] + ",", trace.shown or any(is_visible(v) for v in y)
        )

    before = _KeptTrace(_json(_plot_numbers([default]))[1:-1] + ",", is_visible(default))  # of a key that is new
    before = _KeptTrace(before.values * len(kept.x), before.shown and bool(kept.x))
    lasting_traces: Dict[Any, _KeptTrace] = {}
    traces = []
    for key, values in series.values.items():
        trace = continued(kept.traces.get(key, before), values, lasting)
        if key in kept.traces or any(values[i] is not _UNSET for i in lasting):
            lasting_traces[key] = trace
        trace = continued(trace, values, others)
        if trace.shown:
            head = _json({"key": key, "name": dict_key_to_legend_label(label_of(key)), "color": req.color(key)})
            traces.append(f'{head[:-1]},"y":[{trace.values[:-1]}]}}')
    req.kept[spec.plot_id] = _KeptPlot(
        req.sampled[: req.num_lasting],
        depends_on or {},
        kept.x + [req.dates[i] for i in lasting],
        lasting_traces,
    )
    if not traces:
        return b""
    head = _json(
        {
            "id": spec.plot_id,
            "title": spec.display_title(),
            "style": spec.style.name,
            "x_label": spec.display_x_axis_label(),
            "y_label": spec.display_y_axis_label(),
            "y_reversed": bool(spec.y_axis_reversed),
            "x": kept.x + [req.dates[i] for i in rows],
        }
    )
    return f'{head[:-1]},"traces":[{",".join(traces)}]}}'.encode("utf-8")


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
    shown = _sql_list(cid for cid, info in req.countries.items() if info.keep and not info.hidden)
    rows = req.conn.execute(
        f"SELECT cd.game_state_id, cd.country_id, {', '.join('cd.' + c for c in visibility.RELATION_COLUMNS)},"
        f" {columns} FROM country_data cd WHERE cd.game_state_id IN ({req.id_list})"
        f" AND +cd.country_id IN ({shown})"  # the + keeps SQLite on the index of game_state_id
        " ORDER BY cd.game_state_id, cd.country_data_id"
    ).fetchall()
    index_of, countries, n = req.index_of, req.countries, req.n
    rows = _sorted_by_gamestate(rows, lambda row: index_of[row[0]])

    first_metric = 2 + len(visibility.RELATION_COLUMNS)
    plots = [
        (_Series(req, spec, _NAN), first_metric + expressions[source.sql], source.category)
        for spec, source in items
    ]
    for row in rows:
        info = countries[row[1]]
        i = index_of[row[0]]
        if info.fully_visible:
            visible = visibility.ALL_CATEGORIES
        else:
            relation = row[2:first_metric]
            if relation[0] is None:  # visibility differs: a pact or federation reveals nothing without an attitude
                relation = (*relation[:4], None, None)
            visible = visibility.revealed_categories(*relation)
            if not visible:
                continue
        key = info.id_in_game
        for series, column, category in plots:
            if category not in visible:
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
    facts = req.present_facts(items[0][0], ())
    return {
        series.spec.plot_id: _build_fragment(req, series, lambda key: req.country_label(by_id_in_game[key]), facts)
        for series, _column, _category in plots
    }


# -------------------------------------------------------------- plots of the perspective country


def _sql_list(ids: Iterable[int]) -> str:
    return ",".join(map(str, ids))


class _PopStatsTable(NamedTuple):
    name: str
    country_data_id: str
    entity_id: str  # what a row is about, a row of the entity table
    entity_table: str
    primary_key: str
    key_columns: Tuple[str, ...]  # of the entity table; they make the key of a trace, see _pop_stats_key


_TEXT = ("shared_description", "description_id", ("text",))
_POP_STATS_TABLES = {
    "species": _PopStatsTable("popstats_species", "country_data_id", "species_id",
                              "species", "species_id", ("species_name", "species_id_in_game")),
    "faction": _PopStatsTable("popstats_faction", "country_data_id", "faction_id",
                              "political_faction", "faction_id", ("faction_name",)),
    "job": _PopStatsTable("popstats_job", "country_data_id", "job_description_id", *_TEXT),
    "stratum": _PopStatsTable("popstats_stratum", "country_data_id", "stratum_description_id", *_TEXT),
    "ethos": _PopStatsTable("popstats_ethos", "country_data_id", "ethos_description_id", *_TEXT),
    "planet": _PopStatsTable("planetstats", "countrydata_id", "planet_id",
                             "planet", "planet_id", ("planet_name", "planet_id_in_game")),
}  # fmt: skip


def _pop_stats_names(conn: sqlite3.Connection, table: str, ids: Iterable[int]) -> Dict[int, tuple]:
    """The key columns of these species, factions, ..."""
    t = _POP_STATS_TABLES[table]
    return {
        row[0]: row[1:]
        for row in conn.execute(
            f"SELECT {t.primary_key}, {', '.join(t.key_columns)} FROM {t.entity_table}"
            f" WHERE {t.primary_key} IN ({_sql_list(ids)})"
        )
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
        return lambda key: _("No Ethos") if key == "ethic_no_ethos" else game_info.lookup_id_name(key, "ethic")
    if table == "faction":
        # what the importer calls the pops without a faction
        labels = {
            "No faction": _("No faction"),
            "No faction (enslaved)": _("No faction (enslaved)"),
            "No faction (purge)": _("No faction (purge)"),
            "No faction (non-sentient robot)": _("No faction (non-sentient robot)"),
        }
        return lambda key: labels.get(key, key)
    return lambda key: key


@dataclasses.dataclass
class _Perspective:
    """The country data rows of the perspective country in the sampled gamestates."""

    country: CountryInfo
    rows: Dict[int, tuple]  # sampled gamestate index -> (country_data_id, ...columns of _PERSPECTIVE_COLUMNS)
    index_of_cd: Dict[int, int]  # country_data_id -> sampled gamestate index
    visible: Dict[int, frozenset]  # sampled gamestate index -> what the player sees, see visibility.py

    def limited_to(self, category: str) -> "_Perspective":
        """Only the gamestates in which the player sees this category of the country's data."""
        return dataclasses.replace(
            self,
            rows={i: row for i, row in self.rows.items() if category in self.visible[i]},
            index_of_cd={cd: i for cd, i in self.index_of_cd.items() if category in self.visible[i]},
        )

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
        "SELECT cd.game_state_id, cd.country_data_id,"
        f" {', '.join('cd.' + c for c in (*_PERSPECTIVE_COLUMNS, *visibility.RELATION_COLUMNS))}"
        f" FROM country_data cd WHERE cd.country_id = ? AND cd.game_state_id IN ({req.id_list})"
        " ORDER BY cd.game_state_id, cd.country_data_id",
        (country.country_id,),
    ).fetchall()
    by_index: Dict[int, tuple] = {}
    index_of_cd: Dict[int, int] = {}
    visible: Dict[int, frozenset] = {}
    first_relation = 2 + len(_PERSPECTIVE_COLUMNS)
    for row in rows:
        i = req.index_of[row[0]]
        if i not in by_index:  # the first row of the country in a gamestate
            by_index[i] = row[1:first_relation]
            index_of_cd[row[1]] = i
            visible[i] = (
                visibility.ALL_CATEGORIES
                if country.fully_visible
                else visibility.revealed_categories(*row[first_relation:])
            )
    # in the order of the gamestates, which decides the order of the traces
    return _Perspective(country, dict(sorted(by_index.items())), index_of_cd, visible)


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
    plots = [(_Series(req, spec, 0.0), 2 + columns.index(source.column)) for spec, source in items]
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
        result[series.spec.plot_id] = _build_fragment(req, series, lambda key: game_info.lookup_key_if_known(key) or key)
    return result


def _pop_stats_plots(req: _Request, persp: _Perspective, table: str, items) -> Dict[str, bytes]:
    columns = sorted({source.column for _spec, source in items})
    t = _POP_STATS_TABLES[table]
    rows = req.conn.execute(
        f"SELECT {t.country_data_id}, {t.entity_id}, {', '.join(columns)} FROM {t.name}"
        f" WHERE {t.country_data_id} IN ({persp.cd_list}) ORDER BY rowid"
    ).fetchall()
    names = _pop_stats_names(req.conn, table, {row[1] for row in rows} - {None})
    index_of_cd = persp.index_of_cd
    rows = _sorted_by_gamestate(rows, lambda row: index_of_cd[row[0]])
    n = req.n
    keys = {entity_id: _pop_stats_key(table, name) for entity_id, name in names.items()}
    plots = [
        (_Series(req, spec, 0.0 if source.zero_default else _NAN), 2 + columns.index(source.column))
        for spec, source in items
    ]
    has_rows = set()
    for row in rows:
        key = keys.get(row[1])
        if key is None:  # about nothing that is in the database
            continue
        i = index_of_cd[row[0]]
        has_rows.add(i)
        for series, column in plots:
            value = row[column]
            if value is not None:
                series.add(i, key, value)
    label_of = _pop_stats_label_function(table)
    # the plots of a table are usually computed together, and then share what they depend on
    shared: Dict[int, Dict[int, tuple]] = {}
    result = {}
    for series, _column in plots:
        for i in has_rows:
            series.present[i] = True
        before = req.kept.get(series.spec.plot_id, _NOTHING_KEPT).depends_on
        depends_on = shared.setdefault(id(before), {**before, **names})
        result[series.spec.plot_id] = _build_fragment(req, series, label_of, depends_on)
    return result


def _research_plots(req: _Request, persp: _Perspective, items) -> Dict[str, bytes]:
    result = {}
    for spec, _source in items:
        series = _Series(req, spec, 0.0)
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
        series = _Series(req, spec, 0.0)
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
        series = _Series(req, spec, _NAN)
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


def _perspective_plots(req: _Request, country: Optional[CountryInfo], items) -> Dict[str, bytes]:
    if country is None:
        return {spec.plot_id: b"" for spec, _source in items}
    persp = _load_perspective(req, country)
    result: Dict[str, bytes] = {}
    by_kind = collections.defaultdict(list)
    for spec, source in items:
        if isinstance(source, vd.PopStatsPlot):
            by_kind[("pop", source.table)].append((spec, source))
        else:
            by_kind[type(source)].append((spec, source))
    for kind, group in by_kind.items():
        if isinstance(kind, tuple):
            result.update(_pop_stats_plots(req, persp.limited_to(visibility.DEMOGRAPHICS), kind[1], group))
        elif kind is vd.BudgetByItem:
            result.update(_budget_plots(req, persp.limited_to(visibility.ECONOMY), group))
        elif kind is vd.ScienceByField:
            result.update(_research_plots(req, persp.limited_to(visibility.TECHNOLOGY), group))
        elif kind is vd.FleetComposition:
            result.update(_fleet_plots(req, persp.limited_to(visibility.MILITARY), group))
        elif kind is vd.MarketPrice:
            result.update(_market_plots(req, persp.limited_to(visibility.ECONOMY), group))
        else:
            logger.warning(f"Unknown source of graphs {kind}")
            result.update({spec.plot_id: b"" for spec, _source in group})
    return result


def _compute_fragments(
    req: _Request, perspective: Optional[int], specs: List[vd.PlotSpecification], lasting_state: Hashable
) -> Dict[str, bytes]:
    """The JSON of the plots (empty for plots without data).

    :param lasting_state: The serving_cache.GameState.lasting of the game"""
    STATS["compute_calls"] += 1
    STATS["computed_plots"] += len(specs)
    country = req.perspective_country(perspective)

    def kept_key(spec) -> tuple:
        perspective_key = None
        if country is not None and is_perspective_plot(spec):
            perspective_key = country.country_id, country.fully_visible
        return req.game_id, spec.plot_id, perspective_key, lasting_state

    by_first = collections.defaultdict(list)  # index of the first gamestate to compute -> plots
    for spec in specs:
        kept = _KEPT.get(kept_key(spec))
        if kept is not None and req.is_valid(spec, kept):
            req.kept[spec.plot_id] = kept
            by_first[len(kept.gamestates)].append(spec)
        else:
            by_first[0].append(spec)
    result: Dict[str, bytes] = {}
    for first, group in by_first.items():
        STATS["computed_values"] += (len(req.sampled) - first) * len(group)
        req.select(first)
        country_items = [(spec, spec.source) for spec in group if not is_perspective_plot(spec)]
        perspective_items = [(spec, spec.source) for spec in group if is_perspective_plot(spec)]
        if country_items:
            result.update(_country_plots(req, country_items))
        if perspective_items:
            result.update(_perspective_plots(req, country, perspective_items))
    for spec in specs:
        if spec.plot_id in req.kept:
            _KEPT.put(kept_key(spec), req.kept[spec.plot_id])
    return result


# ------------------------------------------------------------------------------ the response


def get_tab(game_id: str, tab: str, perspective: Optional[int], state: serving_cache.GameState) -> bytes:
    """The plots of a tab of a game as the JSON document of the graphs API.

    :param tab: A tab of the tab layout
    :param perspective: The in-game ID of the country to show the data of, None for the player
    :param state: The serving_cache.game_state of the game"""
    specs = tab_specs(tab)
    keys = [(game_id, spec.plot_id, perspective if is_perspective_plot(spec) else None, state) for spec in specs]
    conn = _connect(game_id)
    try:
        with _FRAGMENTS.building(game_id):
            fragments = {key: _FRAGMENTS.get(key) for key in keys}
            missing = [(key, spec) for key, spec in zip(keys, specs) if fragments[key] is None]
            if missing:
                with activity.timed(activity.TIMING_GRAPHS, game_id):
                    computed = _compute_fragments(
                        _Request(game_id, conn, state.show_everything),
                        perspective,
                        [spec for _key, spec in missing],
                        state.lasting,
                    )
                for key, spec in missing:
                    fragments[key] = computed[spec.plot_id]
                    _FRAGMENTS.put(key, fragments[key])
        header = {"game": game_id, "tab": tab, "perspective": perspective, "player_key": _player_key(conn)}
        header["perspectives"] = _perspective_options(conn, state.show_everything)
    finally:
        conn.close()
    head = json.dumps(header, ensure_ascii=False, separators=(",", ":")).encode("utf-8")
    return head[:-1] + b',"plots":[' + b",".join(f for f in fragments.values() if f) + b"]}"


def _player_key(conn: sqlite3.Connection) -> Optional[int]:
    """The in-game ID of the player's country, None for observers."""
    row = conn.execute("SELECT country_id_in_game FROM country WHERE is_player ORDER BY country_id LIMIT 1").fetchone()
    return row[0] if row else None


# ----------------------------------------------------------------------- data for the page itself


def perspective_options(game_id: str) -> List[Dict[str, Any]]:
    """The countries that can be chosen as the perspective, as {"value": in-game ID, "label": name}, in the
    order of the database. Empty if the graphs only show the details of the player's country."""
    with datamodel.get_db_session(game_id) as session:
        show_everything = datamodel.effective_show_everything(session)
    conn = _connect(game_id)
    try:
        return _perspective_options(conn, show_everything)
    finally:
        conn.close()


def _perspective_options(conn: sqlite3.Connection, show_everything: bool) -> List[Dict[str, Any]]:
    options = []
    if not visibility.can_choose_perspective(_player_key(conn) is not None, show_everything):
        return options
    for info in _country_infos(conn, show_everything).values():
        # visibility differs: the setting show_all_country_types does not add the other types
        if visibility.is_listed_type(info.country_type, False) and not info.hidden:
            label = f"{game_info.render_name_or_prettify(info.name)} ({info.id_in_game})"
            options.append({"value": info.id_in_game, "label": label})
    return options
