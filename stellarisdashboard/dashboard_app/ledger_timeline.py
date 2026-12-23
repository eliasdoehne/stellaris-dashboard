"""The event ledger as one filterable timeline: which events to show, paged by year.

Filters come from the URL: a detail level, categories, an optional focus entity (empire, leader, war, system
or planet) and a window of years.

The rows of each year are ordered by prominence (see ledger_index.View), and a level is how many of them it
shows:

- Headlines: only the headlines. Years without one are summed up in a line between the others.
- Highlights, the default: the headlines, filled up to YEAR_HIGHLIGHTS rows per year. A timeline that fits on
  one page (PAGE_EVENTS rows) is shown completely.
- Everything.

Whatever a level leaves out is counted where it is missing, and expands there.

Everything is counted in rows, as shown: a storyline (with both sides of a first contact), a run of envoy
assignments or a mirrored pair of contact events is one row. Each row is listed once, in the year it started,
with all its events.
"""
import collections
import dataclasses
import functools
from typing import Optional

import sqlalchemy
from flask import request, url_for
from sqlalchemy.orm import joinedload, selectinload

from stellarisdashboard import datamodel
from stellarisdashboard.dashboard_app import ledger_index
from stellarisdashboard.dashboard_app.event_registry import Category
from stellarisdashboard.i18n import N_

HE = datamodel.HistoricalEvent

HEADLINES, HIGHLIGHTS, EVERYTHING = "headlines", "highlights", "everything"
# (key, label); the labels are translated where they are shown
LEVELS = [
    # Translators: detail levels of the event ledger, from the fewest events to all of them
    (HEADLINES, N_("Headlines")),
    # Translators: detail level of the event ledger: the most important events of every year
    (HIGHLIGHTS, N_("Highlights")),
    (EVERYTHING, N_("Everything")),
]
DEFAULT_LEVEL = HIGHLIGHTS
_LEVEL_KEYS = [key for key, _ in LEVELS]
_OLD_LEVELS = {"notable": HIGHLIGHTS, "detailed": EVERYTHING}  # in bookmarks

# a page holds whole years until it has at least this many rows; a timeline of at most this many is not shortened
PAGE_EVENTS = 120
# the highlights of a year have at least this many rows, if it has as many
YEAR_HIGHLIGHTS = 8

# the labels are translated where they are shown
FOCUS_KINDS = {
    # Translators: what kind of thing an event ledger page is about, shown above its name
    "country": (datamodel.Country, N_("Empire")),
    "leader": (datamodel.Leader, N_("Leader")),
    "war": (datamodel.War, N_("War")),
    "system": (datamodel.System, N_("System")),
    "planet": (datamodel.Planet, N_("Planet")),
}


def focus_kind(entity) -> Optional[str]:
    """The key of FOCUS_KINDS for an entity, None if it has no ledger page."""
    return next((kind for kind, (model, _label) in FOCUS_KINDS.items() if isinstance(entity, model)), None)


# ids per IN (...) query, well below SQLite's limit on query parameters
_MAX_IDS = 5000


@dataclasses.dataclass
class LedgerParams:
    game_id: str = ""
    level: str = DEFAULT_LEVEL
    categories: frozenset = frozenset(Category)
    newest_first: bool = True
    before: Optional[int] = None  # newest first: show years < before
    after: Optional[int] = None  # oldest first: show years > after
    year: Optional[int] = None  # a single year
    # htmx fragments: "year" is one year's section, "page" the next page's sections
    part: Optional[str] = None
    base: Optional[str] = None  # the level of the page a year section was expanded from
    focus_kind: Optional[str] = None
    focus_id: Optional[int] = None
    focus_player: bool = False

    @classmethod
    def from_request(cls, game_id: str) -> "LedgerParams":
        args = request.args
        params = cls(game_id=game_id)
        params.level = _level(args.get("level")) or DEFAULT_LEVEL
        cats = args.getlist("cat")
        if cats:
            by_value = {c.name.lower(): c for c in Category}
            selected = frozenset(by_value[c] for c in cats if c in by_value)
            if selected:
                params.categories = selected
        params.newest_first = args.get("order") != "oldest"
        params.before = _int_arg("before")
        params.after = _int_arg("after")
        params.year = _int_arg("year", bits=32)  # SQL compares years in days, which must fit 64 bits
        if args.get("part") in ("year", "page"):
            params.part = args["part"]
        params.base = _level(args.get("base"))
        for kind in FOCUS_KINDS:
            focus_id = _int_arg(kind)
            if focus_id is not None:
                params.focus_kind, params.focus_id = kind, focus_id
                break
        params.focus_player = params.focus_kind is None and args.get("focus") == "player"
        return params

    def toggled_categories(self, category) -> frozenset:
        """The categories with one switched on or off; never none at all."""
        toggled = self.categories ^ {category}
        return toggled or self.categories

    @property
    def focus(self) -> Optional[tuple]:
        return (self.focus_kind, self.focus_id) if self.focus_kind else None

    @property
    def base_level(self) -> str:
        return self.base or self.level

    def url(self, **changes) -> str:
        """The ledger URL for these params with some changed; paging resets unless given."""
        values = dict(level=self.level, categories=self.categories, newest_first=self.newest_first,
                      focus_kind=self.focus_kind, focus_id=self.focus_id, focus_player=self.focus_player)
        values.update(changes)
        args = {}
        if values["focus_kind"]:
            args[values["focus_kind"]] = values["focus_id"]
        elif values["focus_player"]:
            args["focus"] = "player"
        if values["level"] != DEFAULT_LEVEL:
            args["level"] = values["level"]
        if values["categories"] != frozenset(Category):
            args["cat"] = sorted(c.name.lower() for c in values["categories"])
        if not values["newest_first"]:
            args["order"] = "oldest"
        for key in ("before", "after", "year", "part", "base"):
            if values.get(key) is not None:
                args[key] = values[key]
        return url_for("history_page", game_id=self.game_id, **args)


def _level(key: Optional[str]) -> Optional[str]:
    key = _OLD_LEVELS.get(key, key)
    return key if key in _LEVEL_KEYS else None


def _int_arg(name, bits: int = 64) -> Optional[int]:
    """A URL argument as a signed integer; None if missing, malformed or too large for SQLite."""
    try:
        value = int(request.args[name])
    except (KeyError, ValueError):
        return None
    return value if -(2 ** (bits - 1)) <= value < 2 ** (bits - 1) else None


def _load_related(session, events) -> list:
    """The entities that the rows of these events show, with one query per table. While they are referenced,
    the session finds them when a relationship is read, instead of querying each of them."""
    related = []

    def load(model, ids, *options) -> list:
        primary_key = sqlalchemy.inspect(model).primary_key[0]
        found, missing = [], []
        for i in sorted(set(ids) - {None}):
            entity = session.identity_map.get(session.identity_key(model, i))
            missing.append(i) if entity is None else found.append(entity)
        for start in range(0, len(missing), _MAX_IDS):
            chunk = missing[start:start + _MAX_IDS]
            found.extend(session.query(model).options(*options).filter(primary_key.in_(chunk)))
        related.extend(found)
        return found

    storylines = load(datamodel.Storyline, (e.storyline_id for e in events))
    shown = [*events, *storylines]  # both have a country, target country, leader, system and planet
    combats = load(
        datamodel.Combat, (e.combat_id for e in events),
        selectinload(datamodel.Combat.participants).joinedload(datamodel.CombatParticipant.war_participant),
    )
    federations = load(datamodel.Federation, (e.federation_id for e in events),
                       selectinload(datamodel.Federation.memberships))
    load(datamodel.PoliticalFaction, (e.faction_id for e in events),
         joinedload(datamodel.PoliticalFaction.db_faction_type))
    load(datamodel.War, (e.war_id for e in events))
    load(datamodel.Fleet, (e.fleet_id for e in events))
    load(datamodel.SharedDescription, (e.description_id for e in events))
    load(datamodel.Leader, (x.leader_id for x in shown))
    planets = {p.planet_id: p for p in load(datamodel.Planet, (x.planet_id for x in shown))}
    # an event without a system shows its planet's
    systems = {planets[e.planet_id].system_id for e in events if e.system_id is None and e.planet_id in planets}
    load(datamodel.System, systems.union(x.system_id for x in shown))
    countries = {c for x in shown for c in (x.country_id, x.target_country_id)}
    countries.update(p.war_participant.country_id for combat in combats for p in combat.participants
                     if p.war_participant is not None)
    countries.update(m.country_id for federation in federations for m in federation.memberships)
    reformed = {e.country_id for e in events if e.event_type == datamodel.HistoricalEventType.government_reform}
    load(datamodel.Country, reformed, selectinload(datamodel.Country.governments))
    load(datamodel.Country, countries)
    return related


class LedgerQuery:
    """The rows of a ledger page, for a state of the game (see serving_cache.game_state)."""

    def __init__(self, session, game_id: str, params: LedgerParams, state):
        self.session = session
        self.game_id = game_id
        self.params = params
        self.state = state
        if params.focus_player:
            player = session.query(datamodel.Country.country_id).filter(datamodel.Country.is_player).first()
            if player:
                params.focus_kind, params.focus_id = "country", player[0]
        self._related = []  # see events_of
        self.focus = None
        if params.focus_kind:
            model, _ = FOCUS_KINDS[params.focus_kind]
            self.focus = session.get(model, params.focus_id)
        self.index = ledger_index.get_index(session, game_id, state)

    @functools.cached_property
    def view(self) -> ledger_index.View:
        return self.index.view(self.params.focus)

    @functools.cached_property
    def totals(self) -> dict:
        """year -> its rows in the selected categories, for the years that have any."""
        return self._per_year(self.view.totals)

    @functools.cached_property
    def headlines(self) -> dict:
        return self._per_year(self.view.headlines)

    def _per_year(self, counts) -> dict:
        years = collections.Counter()
        for (year, category), n in counts.items():
            if category in self.params.categories:
                years[year] += n
        return dict(years)

    def category_counts(self) -> dict:
        counts = collections.Counter()
        for (_, category), n in self.view.totals.items():
            counts[category] += n
        return counts

    def has_levels(self) -> bool:
        """Whether there is anything to choose from: the default level does not show a short timeline completely."""
        return sum(self.view.totals.values()) > PAGE_EVENTS or self.params.level == HEADLINES

    def shown_count(self, year: int, level: Optional[str] = None) -> int:
        """How many rows of a year a level shows: the first ones by prominence."""
        level = level or self.params.level
        total, headlines = self.totals.get(year, 0), self.headlines.get(year, 0)
        if level == HEADLINES:
            return headlines
        if level == EVERYTHING or sum(self.totals.values()) <= PAGE_EVENTS:
            return total
        return min(total, max(headlines, YEAR_HIGHLIGHTS))

    def window(self) -> list:
        """The years on this page, also those without a row at this level."""
        p = self.params
        if p.year is not None:
            return [p.year]
        years = sorted(self.totals, reverse=p.newest_first)
        if p.newest_first and p.before is not None:
            years = [y for y in years if y < p.before]
        if not p.newest_first and p.after is not None:
            years = [y for y in years if y > p.after]
        page, total = [], 0
        for y in years:
            page.append(y)
            total += self.shown_count(y)
            if total >= PAGE_EVENTS:
                break
        return page

    def prominent(self, year: int, level: Optional[str] = None) -> list:
        """The rows that a level shows of a year in the selected categories, the most prominent first."""
        rows = [r for r in self.view.years.get(year, ()) if r.category in self.params.categories]
        return rows[:self.shown_count(year, level)]

    def listing(self, years: list) -> dict:
        """year -> the rows listed in that year, in page order."""
        newest = self.params.newest_first
        return {
            year: sorted(self.prominent(year), key=lambda r: (-r.start if newest else r.start, r.pos))
            for year in years
        }

    def next_level(self, year: int) -> Optional[str]:
        """The first level that shows more of a year than this one."""
        shown = self.shown_count(year)
        deeper = _LEVEL_KEYS[_LEVEL_KEYS.index(self.params.level) + 1:]
        return next((level for level in deeper if self.shown_count(year, level) > shown), None)

    def shown_before(self, year: int) -> int:
        """How many rows of a year were shown before it was expanded in place to this level."""
        shown = self.shown_count(year)
        passed = _LEVEL_KEYS[_LEVEL_KEYS.index(self.params.base_level):_LEVEL_KEYS.index(self.params.level)]
        return max((n for n in (self.shown_count(year, level) for level in passed) if n < shown), default=shown)

    def more(self, year: int) -> Optional[dict]:
        """What the next level adds to a year: its key, and the rows per category, most first."""
        level = self.next_level(year)
        if level is None:
            return None
        added = self.prominent(year, level)[self.shown_count(year):]
        return dict(level=level, count=len(added), categories=collections.Counter(r.category for r in added).most_common())

    def events_of(self, refs) -> dict:
        """row -> its events, chronologically; storylines and envoy assignments come with all of their events, also
        those of other years. What the rows show of other tables is loaded with them."""
        row_of = {i: ref for ref in refs for i in ref.ids}
        ids = sorted(row_of)
        events = []
        for start in range(0, len(ids), _MAX_IDS):
            events.extend(self.session.query(HE).filter(HE.historical_event_id.in_(ids[start:start + _MAX_IDS])))
        # the session only holds weak references
        self._related += _load_related(self.session, events)
        events.sort(key=lambda e: (e.start_date_days, e.event_type.name, e.historical_event_id))
        result = collections.defaultdict(list)
        for event in events:
            result[row_of[event.historical_event_id]].append(event)
        return result

    def decades(self) -> list:
        """(decade, number of rows at the level of everything) pairs in display order, for the jump list."""
        counts = collections.Counter()
        for year, n in self.totals.items():
            counts[year // 10 * 10] += n
        return sorted(counts.items(), reverse=self.params.newest_first)
