"""The Codex: the place to find and compare a game's empires, leaders, wars and colonies.

Each kind of entity is a table with a row per entity, which links to its ledger page. That page (history_ledger.py)
is the only one that tells the story of a single entity; the numbers in both come from the same functions.
"""
import dataclasses
import logging
from typing import Dict, FrozenSet, List, NamedTuple, Optional, Tuple

import markupsafe
from flask import render_template, request, url_for
from sqlalchemy.orm import joinedload, selectinload

from stellarisdashboard import config, datamodel, game_info, serving_cache, visibility
from stellarisdashboard.dashboard_app import (
    event_registry, flask_app, history_ledger, intelligence, ledger_facts, ledger_index, overview, shell, utils,
)
from stellarisdashboard.i18n import N_, gettext as _, pgettext

logger = logging.getLogger(__name__)

# (kind, label); the first ones as in ledger_timeline.FOCUS_KINDS. Systems are found on the galaxy map and with the search.
KINDS = [
    ("country", N_("Empires")),
    ("leader", N_("Leaders")),
    ("war", N_("Wars")),
    ("planet", N_("Colonies")),
    ("intel", N_("Intelligence")),  # only with a player: what they know of the other empires
]
_NUMBERS = ("systems", "planets", "pops", "techs", "military")  # the overview's numbers in the table of empires
_WITHOUT_FILTER = ("country", "intel")  # tables with a row per empire
_SHOWN_FACTS = 3  # positions and tallies in the row of a leader


class Column(NamedTuple):
    key: str
    label: str
    is_number: bool = False
    largest_first: bool = False  # when first sorted by it


class Cell(NamedTuple):
    sort: object  # None sorts last: the player does not know the value, or there is none
    html: str


@dataclasses.dataclass
class Row:
    cells: Dict[str, Cell]
    is_own: bool
    countries: FrozenSet[int]  # the empires it belongs to, for the filter


_TABLES = serving_cache.GameCache(24)  # (game ID, state, kind) -> (columns, rows)


@flask_app.route("/codex")
@flask_app.route("/codex/<game_id>")
def codex_page(game_id=""):
    game = utils.find_game(game_id)
    game_id = game["game_id"]
    kind = request.args.get("kind")
    if kind not in dict(KINDS):
        kind = KINDS[0][0]
    with datamodel.get_db_session(game_id) as session:
        state = serving_cache.game_state(session, game_id)
        etag = shell.page_etag(game_id, state, request.full_path)
        unchanged = utils.not_modified(etag)
        if unchanged:
            return unchanged
        columns, rows = _TABLES.get_or_build((game_id, state, kind), lambda: _BUILDERS[kind](session, game_id, state))
        empires = {c.country_id: c for c in utils.known_empires(session)}
        player = next((c for c in empires.values() if c.is_player), None)
        requested = request.args.get("country")
        if kind in _WITHOUT_FILTER:
            empire = None
        elif kind == "leader" and requested is None:  # there are too many leaders to start with all of them
            empire = player
        else:  # an unknown id shows all: it may be one of a hidden empire
            empire = empires.get(request.args.get("country", type=int))
        if empire is not None:
            rows = [row for row in rows if empire.country_id in row.countries]
        sort, descending = _sorting(columns)
        if sort is not None:
            rows = _sorted(rows, sort, descending)

        def url(**changes):
            args = dict(kind=kind, country=requested, sort=request.args.get("sort") if sort else None)
            args.update(changes)
            return url_for("codex_page", game_id=game_id, **{k: v for k, v in args.items() if v is not None})

        scopes = [(_("All empires"), None)] if kind not in _WITHOUT_FILTER else []
        if scopes and player is not None:
            scopes.append((pgettext("ledger scope", "Your empire"), player))
        if empire is not None and empire is not player:
            scopes.append((empire.rendered_name, empire))
        body = render_template(
            "codex_page.html",
            game_name=game_id,
            country=game["country_name"],
            current_date=game["game_date"],
            kinds=[(_(label), key == kind, url(kind=key, sort=None, country=None if key in _WITHOUT_FILTER else requested))
                   for key, label in KINDS if key != "intel" or player is not None],
            scopes=[(label, scope is empire, url(country=scope.country_id if scope else "all")) for label, scope in scopes],
            columns=[
                dict(column=c, sorted=("descending" if descending else "ascending") if c.key == sort else None,
                     url=url(sort=c.key if (descending if c.key == sort else not c.largest_first) else f"-{c.key}"))
                for c in columns
            ],
            rows=rows,
        )
    return utils.with_etag(body, etag)


def _sorting(columns) -> Tuple[Optional[str], bool]:
    """The key of the column to sort by and whether from the largest, from the URL ("wars" or "-wars")."""
    sort = request.args.get("sort", "")
    key = sort.removeprefix("-")
    return (key, sort.startswith("-")) if key in {c.key for c in columns} else (None, False)


def _sorted(rows: List[Row], key: str, descending: bool) -> List[Row]:
    known = [row for row in rows if row.cells[key].sort is not None]
    known.sort(key=lambda row: row.cells[key].sort, reverse=descending)
    return known + [row for row in rows if row.cells[key].sort is None]


# ---- The tables. Without a chosen order, the player's own entities come first.


def _text(value: Optional[str]) -> Cell:
    return Cell(value.casefold() if value else None, markupsafe.escape(value or ""))


def _number(value) -> Cell:
    return Cell(int(value) if value else None, str(value) if value else "")


def _date(days: Optional[int]) -> Cell:
    return Cell(days, datamodel.days_to_date(days) if days is not None else "")


def _link(entity, game_id: str, kind: str) -> Cell:
    name = entity.rendered_name
    if utils.is_hidden_entity(entity):
        return _text(name)
    return Cell(name.casefold(), utils.preformat_history_url(name, game_id=game_id, **{kind: getattr(entity, f"{kind}_id")}))


def _facts(facts: List[Tuple[str, object]]) -> str:
    """Labelled values, one per line."""
    return markupsafe.Markup("").join(
        markupsafe.Markup('<span class="codex-fact">{} <b>{}</b></span>').format(label, value) for label, value in facts)


def _empires(session, game_id: str, state):
    empires = utils.known_empires(session)
    kpis = {kpi.key: kpi for kpi in overview.KPIS}
    values = overview.known_values(session, empires, utils.get_most_recent_date(session))
    index = ledger_index.get_index(session, game_id, state)
    columns = [
        Column("name", _("Empire")),
        Column("type", pgettext("ledger detail", "Country Type")),
        *(Column(key, _(kpis[key].label), True, True) for key in _NUMBERS),
        Column("wars", _("Wars entered"), True, True),
    ]
    rows = []
    for c in empires:
        known = values.get(c.country_id, {})
        wars = dict(ledger_facts.tallies(index, "country", c.country_id)).get(_("Wars entered"))
        cells = dict(name=_link(c, game_id, "country"), type=_text(c.rendered_type), wars=_number(wars))
        for key in _NUMBERS:
            value = known.get(key)
            cells[key] = Cell(value, "" if value is None else overview.format_value(value, kpis[key].style))
        rows.append(Row(cells, bool(c.is_player), frozenset({c.country_id})))
    return columns, rows


def _leaders(session, game_id: str, state):
    """The leaders with events in the ledger."""
    index = ledger_index.get_index(session, game_id, state)
    ids = set(index.events_by("leader"))
    leaders = [
        leader for leader in session.query(datamodel.Leader).options(joinedload(datamodel.Leader.country))
        if leader.leader_id in ids and leader.country is not None and not utils.is_hidden_entity(leader)
        and visibility.is_listed_type(leader.country.country_type, config.CONFIG.show_all_country_types)
    ]
    leaders.sort(key=lambda x: (not x.country.is_player, not x.is_active, -(x.date_hired or 0)))
    careers = ledger_facts.careers(session, index, [x.leader_id for x in leaders])
    columns = [
        Column("name", _("Leader")),
        Column("class", pgettext("ledger detail", "Class")),
        Column("level", pgettext("ledger detail", "Level"), True, True),
        Column("empire", _("Empire")),
        Column("hired", pgettext("ledger detail", "Hired")),
        Column("left", pgettext("ledger detail", "Last active")),
        # Translators: column with the positions that a leader held (ruler, council seats, fleets, sectors)
        Column("positions", _("Positions")),
        # Translators: column with what a leader achieved, e.g. "Anomalies researched 5"
        Column("deeds", _("Achievements"), largest_first=True),
    ]
    rows = []
    for x in leaders:
        held = sorted(careers.get(x.leader_id, ()), key=lambda p: p.weight)
        deeds = ledger_facts.tallies(index, "leader", x.leader_id)
        rows.append(Row({
            "name": _link(x, game_id, "leader"),
            "class": _text(event_registry.leader_class_label(x.leader_class)),
            "level": _number(history_ledger.EventTemplateDictBuilder.leader_level(x)),
            "empire": _link(x.country, game_id, "country"),
            "hired": _date(x.date_hired),
            "left": Cell(float("inf"), _("Active")) if x.is_active else _date(x.last_date),
            "positions": Cell((held[0].weight, held[0].label) if held else None,
                              _facts([(p.label, p.years) for p in held[:_SHOWN_FACTS]])),
            "deeds": Cell(sum(n for _label, n in deeds) or None, _facts(sorted(deeds, key=lambda d: -d[1])[:_SHOWN_FACTS])),
        }, bool(x.country.is_player), frozenset({x.country_id})))
    return columns, rows


def _wars(session, game_id: str, state):
    index = ledger_index.get_index(session, game_id, state)
    wars = session.query(datamodel.War).options(
        selectinload(datamodel.War.participants).joinedload(datamodel.WarParticipant.country))
    columns = [
        Column("name", _("War")),
        Column("start", pgettext("ledger detail", "Start date"), largest_first=True),
        Column("end", pgettext("ledger detail", "End date"), largest_first=True),
        Column("attackers", pgettext("ledger detail", "Attackers")),
        Column("defenders", pgettext("ledger detail", "Defenders")),
        Column("outcome", pgettext("ledger detail", "Outcome")),
        Column("battles", _("Battles"), True, True),
    ]

    def side(participants) -> Cell:
        links = [_link(p.country, game_id, "country") for p in participants if p.country is not None]
        return Cell(links[0].sort if links else None, markupsafe.Markup("<br>").join(link.html for link in links))

    rows = []
    for w in sorted(wars, key=lambda w: -(w.start_date_days or 0)):
        if utils.is_hidden_entity(w):
            continue
        is_over = w.outcome != datamodel.WarOutcome.in_progress
        battles = dict(ledger_facts.tallies(index, "war", w.war_id)).get(_("Battles"))
        rows.append(Row(dict(
            name=_link(w, game_id, "war"),
            start=_date(w.start_date_days),
            end=_date(w.end_date_days) if is_over else Cell(None, ""),
            attackers=side(w.attackers),
            defenders=side(w.defenders),
            outcome=_text(str(w.outcome)),
            battles=_number(battles),
        ), any(p.country is not None and p.country.is_player for p in w.participants),
            frozenset(p.country_id for p in w.participants)))
    return columns, rows


def _colonies(session, game_id: str, state):
    """The planets whose colonization is in the ledger."""
    index = ledger_index.get_index(session, game_id, state)
    colonized = {}
    for e in index.evs:
        if e.event_type == datamodel.HistoricalEventType.colonization and e.planet_id is not None:
            colonized.setdefault(e.planet_id, e.start_date_days)
    planets = [
        p for p in session.query(datamodel.Planet).options(
            joinedload(datamodel.Planet.system).joinedload(datamodel.System.country))
        if p.planet_id in colonized
    ]
    columns = [
        Column("name", _("Planet")),
        Column("class", pgettext("ledger detail", "Planet Class")),
        Column("system", pgettext("ledger detail", "System")),
        Column("owner", pgettext("ledger detail", "Owner")),
        Column("colonized", pgettext("ledger detail", "Colonised")),
    ]
    rows = []
    for p in planets:
        owner = p.system.country if p.system is not None else None
        if owner is not None and owner.is_hidden_country():
            owner = None
        rows.append(Row({
            "name": _link(p, game_id, "planet"),
            "class": _text(game_info.lookup_id_name(p.planet_class, remove_prefix="pc") if p.planet_class else None),
            "system": _link(p.system, game_id, "system") if p.system is not None else _text(None),
            "owner": _link(owner, game_id, "country") if owner is not None else _text(None),
            "colonized": _date(colonized[p.planet_id]),
        }, owner is not None and bool(owner.is_player), frozenset({owner.country_id}) if owner is not None else frozenset()))
    rows.sort(key=lambda r: (not r.is_own, r.cells["colonized"].sort))
    return columns, rows


def _level(category: str, known: intelligence.Knowledge) -> Cell:
    """A level of intel, and whether it is due to a report."""
    level = known.levels[category]
    title = ""
    if category in known.report_ends:
        title = _("Report until %(date)s", date=datamodel.days_to_date(known.report_ends[category]))
    return Cell(level, markupsafe.Markup('<span class="intel-level intel-level-{}" title="{}">{}{}</span>').format(
        level, title, datamodel.intel_level_name(level), "*" if title else ""))


def _intelligence(session, game_id: str, state):
    """What the player knows of the other empires, and what their spies do there."""
    empires = [c for c in utils.known_empires(session) if not c.is_player]
    known = intelligence.knowledge(session, [c.country_id for c in empires])
    columns = [
        Column("name", _("Empire")),
        Column("intel", _("Intel"), True, True),
        *(Column(c, datamodel.intel_category_name(c), largest_first=True) for c in visibility.INTEL_CATEGORIES),
        Column("infiltration", _("Infiltration"), True, True),
        Column("envoy", _("Spymaster")),
        Column("assets", _("Assets"), True, True),
        Column("operations", _("Operations"), True, True),
    ]
    rows = []
    for c in empires:
        k = known.get(c.country_id)
        if k is None or k.intel is None:
            continue
        current = k.active_operation
        rows.append(Row(dict(
            name=_link(c, game_id, "country"),
            intel=Cell(k.intel, str(int(k.intel))),
            **{category: _level(category, k) for category in visibility.INTEL_CATEGORIES},
            infiltration=Cell(k.infiltration, "" if k.infiltration is None else str(k.infiltration)),
            envoy=_link(k.envoy, game_id, "leader") if k.envoy is not None else _text(None),
            assets=_number(len(k.assets)),
            operations=Cell(len(k.operations), markupsafe.Markup('{}<span class="codex-fact">{}</span>').format(
                len(k.operations), current.rendered_title)) if current is not None else _number(len(k.operations)),
        ), False, frozenset({c.country_id})))
    rows.sort(key=lambda r: -r.cells["intel"].sort)
    return columns, rows


_BUILDERS = {"country": _empires, "leader": _leaders, "war": _wars, "planet": _colonies, "intel": _intelligence}
