"""The ledger index: one light scan of a game's events, from which every view of the ledger is derived.

Which rows a ledger page has, and how many, depends on the grouping of the whole game. The index groups
the visible events once per state of the game (see serving_cache) and keeps, per view (the galaxy or one
entity, at one level), the row counts and the rows in page order, each with the ids of its events. The
rows are built and rendered from those events by history_ledger.
"""
import collections
import dataclasses
import logging
import threading
import time
from typing import Dict, List, NamedTuple, Optional

from stellarisdashboard import config, datamodel, game_info, serving_cache
from stellarisdashboard.dashboard_app import event_grouping, event_registry
from stellarisdashboard.dashboard_app.event_registry import Category, Tier

logger = logging.getLogger(__name__)

DAYS_PER_YEAR = 360

# shown even for countries of other types
_ANY_COUNTRY_EVENT_TYPES = (
    datamodel.HistoricalEventType.pre_ftl_age_change,
    datamodel.HistoricalEventType.galactic_crisis,
)

_SINGLE, _ENVOY, _MIRRORED = 0, 1, 2  # how a type's events form rows

MAX_FOCUS_VIEWS = 96  # focus views (entity, level) kept per game

_INDEXES = serving_cache.GameCache(3)  # (game ID, state) -> LedgerIndex


def year_of(days) -> int:
    # events from before the game started (leaders hired earlier) count as its first year
    return max(int(days // DAYS_PER_YEAR) + 2200, 2200)


def row_key(event_id: int, storyline_id: Optional[int]) -> str:
    """Identifies a ledger row across levels: its storyline, or its (first) event."""
    return f"s{storyline_id}" if storyline_id is not None else f"e{event_id}"


@dataclasses.dataclass
class Rows:
    """The rows one level shows in the whole game: how many per (year, category), and the storylines
    listed in each year (with the category of their row)."""
    counts: collections.Counter = dataclasses.field(default_factory=collections.Counter)
    storylines: dict = dataclasses.field(default_factory=lambda: collections.defaultdict(dict))

    def year_counts(self, categories) -> dict:
        counts = collections.Counter()
        for (year, category), n in self.counts.items():
            if category in categories:
                counts[year] += n
        return dict(counts)


class _Storyline(NamedTuple):
    storyline_id: int
    storyline_type: datamodel.StorylineType
    start_date_days: int
    end_date_days: Optional[int]
    country_id: Optional[int]
    target_country_id: Optional[int]


class _Leader(NamedTuple):
    is_active: Optional[bool]
    last_date: Optional[int]


class _Ev(NamedTuple):
    """A visible event: what the grouping and the focus filters read of it."""
    historical_event_id: int
    event_type: datamodel.HistoricalEventType
    country_id: Optional[int]
    target_country_id: Optional[int]
    description_id: Optional[int]
    start_date_days: int
    end_date_days: Optional[int]
    leader: Optional[_Leader]
    storyline_id: Optional[int]
    leader_id: Optional[int]
    war_id: Optional[int]
    system_id: Optional[int]
    planet_id: Optional[int]
    tier: int
    rank: int  # position in the order build_items meets events: (start, event type name, id)
    category: Category
    kind: int  # _SINGLE, _ENVOY or _MIRRORED


class RowRef(NamedTuple):
    """One ledger row of a view, as listed in its year."""
    key: str  # row_key of the row's first event or storyline
    category: Category
    side_keys: tuple  # a storyline row: the keys of all its sides' storylines
    ids: tuple  # ids of the events of the row (a storyline's events that pass the view's filters)
    start: int  # start_date_days of the row, which orders the rows of a year
    pos: int  # rank of the row's first event: orders rows with the same start, like build_items does
    mirrored: bool  # a contact event of both directions, whose kept event build_items chooses

    @property
    def item_keys(self) -> set:
        """The keys that build_items may give the row."""
        return {self.key, *self.side_keys, *(row_key(i, None) for i in self.ids if self.mirrored)}


class View:
    """The rows of one level of the galaxy or of one entity."""

    def __init__(self, rows: Rows, listing: Dict[int, List[RowRef]], seen: "_SeenSource"):
        self.rows = rows
        self.listing = listing  # year -> rows by (start, pos)
        self.seen = seen


class _SeenSource(NamedTuple):
    """What row_keys needs of a view: the keys of the events that pass it, by year."""
    keys_by_year: Dict[int, Dict[Category, list]]  # year -> category -> "e<id>" of events outside storylines
    storyline_cats: Dict[int, set]  # storyline id -> categories of its events


def get_index(session, game_id: str, state) -> "LedgerIndex":
    """The index of a state of the game (see serving_cache.game_state), built now if there is none."""

    def build():
        start = time.perf_counter()
        index = LedgerIndex.build(session)
        logger.info(f"Built the ledger index of {game_id}: {len(index.evs)} events in "
                    f"{time.perf_counter() - start:.2f}s")
        return index

    return _INDEXES.get_or_build((game_id, state), build)


def _shown_event_types() -> Dict[str, tuple]:
    """event type name -> (type, category, tier, kind) for the types the ledger shows."""
    info = {}
    for t in datamodel.HistoricalEventType:
        d = event_registry.REGISTRY.get(t.name)
        if d is not None:
            kind = _ENVOY if t in datamodel.ENVOY_EVENT_TYPES else _MIRRORED if t in event_grouping.MIRRORED_CONTACT_TYPES else _SINGLE
            info[t.name] = (t, d.category, int(d.tier), kind)
    return info


class LedgerIndex:
    def __init__(self, evs, storylines, players):
        self.evs: List[_Ev] = evs
        self.storylines: Dict[int, _Storyline] = storylines
        self.players = players
        self._views: "collections.OrderedDict[tuple, View]" = collections.OrderedDict()
        self._lock = threading.Lock()

    # ---- building

    @classmethod
    def build(cls, session) -> "LedgerIndex":
        run = session.connection().exec_driver_sql
        show_everything = datamodel.effective_show_everything(session)
        c = config.CONFIG
        leaders = {lid: _Leader(a, ld) for lid, a, ld in run("SELECT leader_id, is_active, last_date FROM leader")}
        countries = {cid: (ct, bool(p), bool(op))
                     for cid, ct, p, op in run("SELECT country_id, country_type, is_player, is_other_player FROM country")}
        players = frozenset(cid for cid, v in countries.items() if v[1])
        others = {cid for cid, v in countries.items() if v[2]}
        shown_types = game_info.real_country_types() | game_info.crisis_country_types()
        special = {cid for cid, v in countries.items() if v[0] not in shown_types}
        other_combats = set()
        if show_everything and c.hide_other_players and others:
            other_combats = {cid for (cid,) in run(
                "SELECT cp.combat_id FROM combat_participant cp"
                " JOIN war_participant wp ON cp.war_participant_id = wp.warparticipant_id"
                " WHERE wp.country_id IN (SELECT country_id FROM country WHERE is_other_player)")}
        storylines = {r[0]: _Storyline(r[0], datamodel.StorylineType[r[1]], *r[2:]) for r in run(
            "SELECT storyline_id, storyline_type, start_date_days, end_date_days, country_id, target_country_id"
            " FROM storyline")}
        info = _shown_event_types()
        any_types = {t.name for t in _ANY_COUNTRY_EVENT_TYPES}
        hide_others = show_everything and c.hide_other_players and others
        only_shown_types = not c.show_all_country_types
        evs = []
        for (hid, et, country, target, did, start, end, lid, sid, combat, known, war, system, planet) in run(
            "SELECT historical_event_id, event_type, country_id, target_country_id, description_id, start_date_days,"
            " end_date_days, leader_id, storyline_id, combat_id, event_is_known_to_player, war_id, system_id, planet_id"
            " FROM historical_event"
        ):
            ti = info.get(et)
            if ti is None:
                continue
            # which events the ledger shows
            if not show_everything:
                if not known:
                    continue
            elif hide_others:
                if not (known or country is None or (
                        country not in others and (target is None or target not in others)
                        and (combat is None or combat not in other_combats))):
                    continue
            if only_shown_types and not (country is None or country not in special or et in any_types):
                continue
            leader = None
            if lid is not None:
                leader = leaders.get(lid) or _Leader(None, None)
            evs.append((start, et, hid, ti[0], country, target, did, end, leader, sid, lid, war, system, planet, ti))
        evs.sort(key=lambda e: (e[0], e[1], e[2]))
        ordered = [
            _Ev(hid, t, country, target, did, start, end, leader, sid, lid, war, system, planet, ti[2], rank, ti[1], ti[3])
            for rank, (start, _, hid, t, country, target, did, end, leader, sid, lid, war, system, planet, ti)
            in enumerate(evs)
        ]
        return cls(ordered, storylines, players)

    def _build_view(self, min_tier: int, focus) -> View:
        """The rows of a level of the galaxy (focus None) or of an entity (focus: (kind, id)), grouped as
        EventTemplateDictBuilder.build_items groups them."""
        players = self.players
        if focus is None:
            others_tier = min(min_tier + 1, int(Tier.HEADLINE))

            def passes(e):
                return e.tier >= others_tier or (
                    e.tier >= min_tier and (e.country_id in players or e.target_country_id in players))
        else:
            kind, entity_id = focus
            attr = {"leader": "leader_id", "war": "war_id", "system": "system_id", "planet": "planet_id"}.get(kind)
            if attr is not None:
                def passes(e):
                    return e.tier >= min_tier and getattr(e, attr) == entity_id
            else:
                def passes(e):
                    return e.tier >= min_tier and (e.country_id == entity_id or e.target_country_id == entity_id)

        rows = Rows()
        listing = collections.defaultdict(list)
        keys_by_year = collections.defaultdict(lambda: collections.defaultdict(list))
        story_cats = collections.defaultdict(set)
        singles = {}
        story_events = {}  # storyline id -> [first start, [event ids], first rank]
        envoys = []
        refs = []  # (year, ref) of single events, in rank order
        for e in self.evs:
            if not passes(e):
                continue
            category = e.category
            if e.storyline_id is not None:
                entry = story_events.get(e.storyline_id)
                if entry is None:
                    story_events[e.storyline_id] = [e.start_date_days, [e.historical_event_id], e.rank]
                else:
                    entry[1].append(e.historical_event_id)
                story_cats[e.storyline_id].add(category)
                continue
            year = year_of(e.start_date_days)
            keys_by_year[year][category].append("e%d" % e.historical_event_id)
            kind = e.kind
            if kind == _ENVOY:
                envoys.append(e)
                continue
            if kind == _MIRRORED and e.country_id is not None and e.target_country_id is not None:
                k = (e.event_type, min(e.country_id, e.target_country_id), max(e.country_id, e.target_country_id),
                     e.start_date_days)
                pair = singles.get(k)
                if pair is not None:
                    pair.append(e.historical_event_id)
                    continue
                singles[k] = ids = [e.historical_event_id]
                refs.append((year, category, ids, e, True))
            else:
                refs.append((year, category, (e.historical_event_id,), e, False))
        for year, category, ids, e, mirrored in refs:
            listing[year].append(RowRef("e%d" % e.historical_event_id, category, (), tuple(ids), e.start_date_days,
                                        e.rank, mirrored))
            rows.counts[(year, category)] += 1

        # storylines in the order build_items meets them, so both sides of a first contact merge alike
        ordered = [self.storylines[sid] for sid, entry in
                   sorted(story_events.items(), key=lambda r: (r[1][0], r[0])) if sid in self.storylines]
        for sides in event_grouping.storyline_rows(ordered):
            start = min(s.start_date_days for s in sides)
            year = year_of(start)
            category = event_registry.STORYLINE_REGISTRY[str(sides[0].storyline_type)].category
            ids = sorted(i for s in sides for i in story_events[s.storyline_id][1])
            pos = min(story_events[s.storyline_id][2] for s in sides)
            side_keys = tuple("s%d" % s.storyline_id for s in sides)
            listing[year].append(RowRef(side_keys[0], category, side_keys, tuple(ids), start, pos, False))
            rows.counts[(year, category)] += 1
            rows.storylines[year].update((s.storyline_id, category) for s in sides)

        # envoy assignments, merged like build_items merges them
        for group in event_grouping.group_envoy_assignments(envoys):
            first = group.events[0]
            year = year_of(first.start_date_days)
            category = first.category
            ids = tuple(x.historical_event_id for x in group.events)
            listing[year].append(RowRef("e%d" % first.historical_event_id, category, (), ids, first.start_date_days,
                                        first.rank, False))
            rows.counts[(year, category)] += 1
        for refs_of_year in listing.values():
            refs_of_year.sort(key=lambda r: (r.start, r.pos))
        return View(rows, dict(listing), _SeenSource(
            {y: dict(by_cat) for y, by_cat in keys_by_year.items()}, dict(story_cats)))

    # ---- views

    def view(self, focus, min_tier: Tier) -> View:
        """The rows of a level of the galaxy (focus None) or of an entity (focus: (kind, id))."""
        key = (focus, int(min_tier))
        with self._lock:
            view = self._views.get(key)
            if view is not None:
                if focus is not None:
                    self._views.move_to_end(key)
                return view
        view = self._build_view(int(min_tier), focus)
        with self._lock:
            self._views[key] = view
            focus_keys = [k for k in self._views if k[0] is not None]
            for old in focus_keys[:-MAX_FOCUS_VIEWS]:
                del self._views[old]
        return view

    def row_keys(self, focus, min_tier: Tier, year: int, categories, storyline_ids) -> set:
        """The keys of the rows the level shows in this year in these categories (see
        LedgerQuery.row_keys): single events dated in the year and the listed storylines."""
        seen = self.view(focus, min_tier).seen
        keys = set()
        for category, ids in seen.keys_by_year.get(year, {}).items():
            if category in categories:
                keys.update(ids)
        for sid in storyline_ids:
            if seen.storyline_cats.get(sid, ()) and not seen.storyline_cats[sid].isdisjoint(categories):
                keys.add("s%d" % sid)
        return keys


