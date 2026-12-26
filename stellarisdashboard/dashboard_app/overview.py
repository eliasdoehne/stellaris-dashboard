"""Flask route for the Overview: an empire's headline numbers as KPI tiles, each with its change
over the selected period, its rank among the known empires and a chart."""
import dataclasses
import json
import logging
import math
from typing import List, Optional, Tuple

import flask
from flask import render_template, request
from sqlalchemy import func, select

from stellarisdashboard import datamodel, visibility
from stellarisdashboard.dashboard_app import flask_app, import_charts, shell, utils, visualization_data
from stellarisdashboard.i18n import N_, gettext as _, ngettext
from stellarisdashboard.visibility import COLONY_DETAILS, CONTACT, ECONOMY, EMPIRE_SIZE, INCOME, MILITARY, TECHNOLOGY

logger = logging.getLogger(__name__)

CD = datamodel.CountryData

CHART_POINTS = 120  # samples per chart at most, picked in SQL
MAX_Y_STEPS = 4

# (URL value, years, label); None covers the whole game
SPANS = [
    ("10", 10, N_("10 years")),
    ("50", 50, N_("50 years")),
    ("all", None, N_("Whole game")),
]
DEFAULT_SPAN = "10"


@dataclasses.dataclass(frozen=True)
class Kpi:
    key: str
    label: str
    column: object  # SQL expression over CountryData
    information: str  # what the player has to see for it, see visibility.py
    plot_id: str  # the graph the tile links to
    style: str = "count"  # count, income, rank or points (whose change is not given in percent)
    higher_is_better: Optional[bool] = True


_POPS = (
    select(func.sum(datamodel.PopStatsBySpecies.pop_count))
    .where(datamodel.PopStatsBySpecies.country_data_id == CD.country_data_id)
    .scalar_subquery()
)
_RESEARCH = CD.net_physics_research + CD.net_society_research + CD.net_engineering_research

# (group heading, tiles); four per group keeps the grid even
GROUPS = [
    (
        N_("Standing"),
        [
            Kpi("victory_rank", N_("Victory rank"), CD.victory_rank, CONTACT, "victory-rank", "rank", False),
            Kpi("economy", N_("Economic power"), CD.economy_power, ECONOMY, "victory-economy-score"),
            Kpi("military", N_("Military strength"), CD.military_power, MILITARY, "military-power"),
            Kpi("techs", N_("Technologies"), CD.tech_count, TECHNOLOGY, "tech-count"),
        ],
    ),
    (
        N_("Monthly income"),
        [
            Kpi("energy", N_("Energy"), CD.net_energy, INCOME, "net-energy-income", "income"),
            Kpi("minerals", N_("Minerals"), CD.net_minerals, INCOME, "net-mineral-income", "income"),
            Kpi("alloys", N_("Alloys"), CD.net_alloys, INCOME, "net-alloys-income", "income"),
            Kpi("research", N_("Research"), _RESEARCH, INCOME, "empire-research-output-comparison", "income"),
        ],
    ),
    (
        N_("Realm"),
        [
            Kpi("pops", N_("Pops"), _POPS, COLONY_DETAILS, "empire-species-distribution"),
            Kpi("systems", N_("Systems"), CD.controlled_systems, CONTACT, "system-count"),
            Kpi("planets", N_("Planets"), CD.owned_planets, ECONOMY, "planet-count"),
            Kpi("empire_size", N_("Empire size"), CD.empire_size, EMPIRE_SIZE, "empire-size", higher_is_better=None),
        ],
    ),
]
KPIS = [kpi for _group, kpis in GROUPS for kpi in kpis]

@flask_app.route("/overview")
@flask_app.route("/overview/<game_id>")
def overview_page(game_id=""):
    game = utils.find_game(game_id)
    game_id = game["game_id"]
    span = request.args.get("span", DEFAULT_SPAN)
    if span not in {key for key, _years, _label in SPANS}:
        span = DEFAULT_SPAN

    with datamodel.get_db_session(game_id) as session:
        empires = utils.known_empires(session)
        if not empires:
            return render_template(
                "overview_page.html", game_name=game_id, country=game["country_name"],
                current_date=game["game_date"], empire=None, empires=[], spans=[], groups=[],
            )
        empire = _selected_empire(empires)
        groups, last_date = _build_tiles(session, empire, empires, span, game_id)

        def url_args(**changes):
            return {"game_id": game_id, "span": span, "country": None if empire.is_player else empire.country_id, **changes}

        return render_template(
            "overview_page.html",
            game_name=game_id,
            country=game["country_name"],
            current_date=game["game_date"],
            empire=dict(
                name=empire.rendered_name,
                is_player=bool(empire.is_player),
                ledger_url=flask.url_for("history_page", game_id=game_id, country=empire.country_id),
                last_date=datamodel.days_to_date(last_date) if last_date is not None else None,
            ),
            empires=[
                dict(
                    name=c.rendered_name,
                    is_player=bool(c.is_player),
                    is_active=c is empire,
                    url=flask.url_for("overview_page", **url_args(country=None if c.is_player else c.country_id)),
                )
                for c in empires
            ],
            spans=[
                (_(label), key == span, flask.url_for("overview_page", **url_args(span=key)))
                for key, _years, label in SPANS
            ],
            groups=[(_(label), tiles) for (label, _kpis), tiles in zip(GROUPS, groups)],
        )


def _selected_empire(empires):
    """The empire in the URL, or the player's."""
    country_id = request.args.get("country", type=int)
    return next((c for c in empires if c.country_id == country_id), empires[0])


def _row_columns():
    return [kpi.column.label(kpi.key) for kpi in KPIS] + datamodel.INTEL_COLUMNS


def _visible_keys(row, country) -> set:
    """The KPIs of this row the player may see, by the same rules as the graphs."""
    if visibility.is_fully_visible(
        country.is_player, country.is_hidden_country(), datamodel.effective_show_everything(country=country)
    ):
        visible = visibility.EVERYTHING
    else:
        visible = visibility.revealed(*row[-len(datamodel.INTEL_COLUMNS):])
    return {kpi.key for kpi in KPIS if kpi.information in visible}


def _series(session, country, since: int) -> list:
    """Up to CHART_POINTS rows of the country's data since the given day, evenly spread.

    Two steps: pick the sampled rows from the (country_id, date) index alone, then compute the
    columns (including the per-row pop sum) for those few rows only."""
    dates = (
        session.query(CD.country_data_id, CD.date)
        .filter(CD.country_id == country.country_id, CD.date >= since)
        .order_by(CD.date, CD.country_data_id)
        .all()
    )
    if not dates:
        return []
    first, last = dates[0][1], dates[-1][1]
    bucket = max(1, math.ceil((last - first + 1) / CHART_POINTS))
    # the last row of each bucket, as the max() of an aggregate query would pick
    picked = {}
    for country_data_id, date in dates:
        picked[(date - first) // bucket] = country_data_id
    return (
        session.query(CD.date.label("date"), *_row_columns())
        .filter(CD.country_data_id.in_(list(picked.values())))
        .order_by(CD.date)
        .all()
    )


def known_values(session, empires, date: int) -> dict:
    """country id -> KPI key -> value on the given date, where the player knows it."""
    by_id = {c.country_id: c for c in empires}
    rows = session.query(CD.country_id, *_row_columns()).filter(CD.date == date, CD.country_id.in_(list(by_id)))
    result = {}
    for row in rows:
        visible = _visible_keys(row, by_id[row.country_id])
        result[row.country_id] = {
            kpi.key: getattr(row, kpi.key) for kpi in KPIS
            if kpi.key in visible and getattr(row, kpi.key) is not None
        }
    return result


def _ranks(session, empire, empires, date: int, values: dict) -> dict:
    """Per KPI: (rank of the empire, number of empires whose value is known) on the given date."""
    known = {kpi.key: [] for kpi in KPIS}
    for numbers in known_values(session, empires, date).values():
        for key, value in numbers.items():
            known[key].append(value)
    ranks = {}
    for kpi in KPIS:
        value = values.get(kpi.key)
        if value is None or kpi.style == "rank" or len(known[kpi.key]) < 2:
            continue
        ranks[kpi.key] = (1 + sum(v > value for v in known[kpi.key]), len(known[kpi.key]))
    return ranks


def _build_tiles(session, empire, empires, span, game_id) -> Tuple[list, Optional[int]]:
    years = {key: years for key, years, _label in SPANS}[span]
    latest = session.query(func.max(CD.date)).filter(CD.country_id == empire.country_id).scalar()
    since = latest - 360 * years if years and latest is not None else -(2 ** 62)
    rows = _series(session, empire, since) if latest is not None else []

    points = {kpi.key: [] for kpi in KPIS}
    visible = frozenset()
    for row in rows:
        visible = _visible_keys(row, empire)
        for kpi in KPIS:
            value = getattr(row, kpi.key) if kpi.key in visible else None
            if kpi.style == "rank" and not value:
                value = None  # the importer writes 0 for a country without a rank
            points[kpi.key].append((row.date, value))

    # ranks only for values known on the latest date, so they compare like with like
    current = {key: series[-1][1] for key, series in points.items() if series and series[-1][1] is not None}
    ranks = _ranks(session, empire, empires, latest, current) if latest is not None else {}
    graph_tabs = graph_tab_of_plots()
    groups = []
    for _label, kpis in GROUPS:
        tiles = []
        for kpi in kpis:
            series = points[kpi.key]
            tab = graph_tabs.get(kpi.plot_id)
            url = shell.section_url("graphs", game_id, tab) if tab else None
            needs = _needed_intel(kpi.information) if kpi.key not in visible else None  # on the latest date
            tiles.append(dict(tile(kpi, series, ranks.get(kpi.key), url), needs=needs))
        groups.append(tiles)
    return groups, latest


def graph_tab_of_plots() -> dict:
    tabs = {}
    for tab, specs in visualization_data.get_plot_specifications_for_tab_layout().items():
        for spec in specs:
            if spec:
                tabs.setdefault(spec.plot_id, tab)
    return tabs


def _needed_intel(information: str) -> Optional[str]:
    """What the player has to know of an empire to see the information, None if no intel reveals it."""
    if information not in visibility.REQUIRED_INTEL:
        return None
    category, level = visibility.REQUIRED_INTEL[information]
    # Translators: in an overview tile without a value: the intel on the empire that would reveal it, e.g.
    # "Needs intel: Economy, High"
    return _("Needs intel: %(category)s, %(level)s",
             category=datamodel.intel_category_name(category), level=datamodel.intel_level_name(level))


def _last_value(series):
    return next(((d, v) for d, v in reversed(series) if v is not None), None)


def _first_value(series):
    return next(((d, v) for d, v in series if v is not None), None)


def tile(kpi: Kpi, series, rank=None, href=None) -> dict:
    """:param series: (date, value) pairs, None where the player does not know the value"""
    last = _last_value(series)
    first = _first_value(series)
    result = dict(key=kpi.key, label=_(kpi.label), href=href, value=None, delta=None, rank=None, chart=None, stale=None)
    if last is None:
        return result
    result["value"] = format_value(last[1], kpi.style)
    if first is not None and first[0] < last[0]:
        result["delta"] = format_delta(kpi, first[1], last[1])
        result["delta"]["since"] = datamodel.days_to_date(first[0])[:4]
    if last[0] < series[-1][0]:
        result["stale"] = datamodel.days_to_date(last[0])
    if rank:
        # Translators: an empire's place among the empires whose value the player knows, e.g. "#3 of 12"
        result["rank"] = _("#%(rank)s of %(total)s", rank=rank[0], total=rank[1])
    result["chart"] = tile_chart(series, kpi.style)
    return result


def _compact(value: float) -> str:
    v = abs(value)
    if v >= 1e8:
        return f"{v / 1e6:.0f}M"
    if v >= 1e6:
        return f"{v / 1e6:.1f}M"
    if v >= 1e5:
        return f"{v / 1e3:.0f}K"
    if v >= 1e4:
        return f"{v / 1e3:.1f}K"
    if v >= 100 or v == int(v):
        return f"{v:,.0f}"
    return f"{v:.1f}"


def format_value(value: float, style: str) -> str:
    """A tile's headline number: compact (12.9K), signed for incomes, #n for ranks."""
    if style == "rank":
        return f"#{int(value)}"
    text = _compact(value)
    if text in {"0", "0.0"}:
        return "0"
    if value < 0:
        return "−" + text
    return ("+" + text) if style == "income" else text


def format_delta(kpi: Kpi, old: float, new: float) -> dict:
    """The change from old to new: text, arrow (up or down) and tone (good, bad or neutral)."""
    if kpi.style == "rank":
        change = old - new  # a smaller rank is better
        # Translators: change of the victory rank in the overview, shown after an up or down arrow
        text = ngettext("%(num)s place", "%(num)s places", int(abs(change)))
    elif kpi.style in ("income", "points") or old <= 0:
        change = new - old
        text = _compact(change)
    else:
        change = new - old
        percent = 100 * change / old
        text = f"{abs(percent):.1f}%" if abs(percent) < 10 else f"{abs(percent):,.0f}%"
    if change == 0 or text in {"0", "0.0", "0.0%"}:
        return dict(text="±0", arrow="", tone="neutral")
    up = change > 0
    better = up if kpi.style == "rank" else (up == kpi.higher_is_better if kpi.higher_is_better is not None else None)
    sign = "" if kpi.style == "rank" else ("+" if up else "−")
    return dict(
        text=sign + text,
        arrow="up" if up else "down",
        tone="neutral" if better is None else ("good" if better else "bad"),
    )


def _tick_texts(ticks: List[float], style: str) -> List[str]:
    if style == "rank":
        return [f"#{t}" for t in ticks]
    highest = max(abs(t) for t in ticks)
    unit, suffix = (1e6, "M") if highest >= 1e6 else (1e3, "K") if highest >= 1e5 else (1, "")
    precision = (ticks[1] - ticks[0]) / unit / 100
    decimals = next(n for n in range(20) if all(abs(round(t / unit, n) - t / unit) < precision for t in ticks))
    return [f"{t / unit:,.{decimals}f}{suffix}".replace("-", "−") if t else "0" for t in ticks]


def y_axis(values: List[float], style: str) -> Tuple[float, float, List[float]]:
    """The lowest and highest value of the axis around the values, and its round ticks. Ranks are 1 or more."""
    lowest, highest = min(values), max(values)
    # an axis of tiny changes of a large value would need ticks with many digits
    margin = max(lowest == highest, 0.01 * max(abs(lowest), abs(highest)) - (highest - lowest) / 2)
    lo, hi = lowest - margin, highest + margin
    if lo < 0 <= lowest:
        lo = 0
    step = import_charts.round_step((hi - lo) / MAX_Y_STEPS)
    if all(v == int(v) for v in values):
        step = math.ceil(step)
    ticks = [i * step for i in range(math.floor(lo / step + 1e-9), math.ceil(hi / step - 1e-9) + 1)]
    if style == "rank":
        ticks = [t for t in ticks if t >= 1]  # there is no rank 0
        return min(max(lo, 1), ticks[0]), ticks[-1], ticks
    return ticks[0], ticks[-1], ticks


def tile_chart(series: List[Tuple[int, Optional[float]]], style: str) -> Optional[dict]:
    """The chart of a tile in percent of the plot; gaps where the value isn't known. The best rank is on top."""
    known = [v for _d, v in series if v is not None]
    if len(known) < 2:
        return None
    first, last, x_ticks = import_charts.x_axis(series[0][0], series[-1][0])
    lo, hi, y_ticks = y_axis(known, style)

    def x_of(day):
        return 100 * (day - first) / (last - first) if last > first else 50.0

    def y_of(value):
        frac = (value - lo) / (hi - lo)
        return 100 * (frac if style == "rank" else 1 - frac)

    path, pen_down, points = [], False, []
    for d, v in series:
        if v is None:
            pen_down = False
            continue
        x, y = round(x_of(d), 2), round(y_of(v), 2)
        path.append(f"L{x} {y}" if pen_down else f"M{x} {y}h0")  # h0: a dot, if the next value is not known
        pen_down = True
        points.append([x, y, f"{datamodel.days_to_date(d)} · {format_value(v, style)}"])
    return dict(
        path=" ".join(path),
        zero=y_of(0) if lo < 0 < hi else None,
        end=points[-1][:2],
        y_ticks=[(y_of(t), text) for t, text in zip(y_ticks, _tick_texts(y_ticks, style))],
        x_ticks=[(x_of(day), text) for day, text in x_ticks],
        points=json.dumps(points),
    )
