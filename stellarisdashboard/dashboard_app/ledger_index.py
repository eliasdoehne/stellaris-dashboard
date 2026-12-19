"""The ledger index: one light scan of a game's events, from which every view of the ledger is derived.

The ledger counts rows (a storyline, a run of envoy assignments, a mirrored pair of contact events is one
row) for the current level and the next one on every request, which means grouping the whole game again
though the answer only changes when a save is imported. The index does that grouping once per database
state: it keeps the visible events as plain tuples and, per view (the galaxy or one entity, at one level),
the ``ledger_timeline.Rows`` (the same counts the SQL path computes) plus the rows in page order, each with
the ids of its events. Everything a request needs of the whole game is then dictionary lookups, and a row's
ids are the fingerprint of its rendered HTML (see history_ledger).

``LedgerQuery._count_rows`` stays the reference implementation: test/ledger_index_test.py asserts that both
agree on every level, and ``ledger_cache.set_enabled(False)`` bypasses the index.
"""
import collections
import logging
import threading
import time
from typing import Dict, List, NamedTuple, Optional, Tuple

from stellarisdashboard import config, datamodel, ledger_cache
from stellarisdashboard.dashboard_app import event_grouping, event_registry, ledger_timeline as lt
from stellarisdashboard.dashboard_app.event_registry import Category, Tier

logger = logging.getLogger(__name__)

MAX_FOCUS_VIEWS = 96  # focus views (entity, level) kept per game

_BUILD_LOCKS: Dict[str, threading.Lock] = {}
_BUILD_LOCKS_LOCK = threading.Lock()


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


class RowRef(NamedTuple):
    """One ledger row of a view, as listed in its year."""
    key: str  # row_key of the row's first event or storyline
    category: Category
    side_keys: tuple  # a storyline row: the keys of all its sides' storylines
    ids: tuple  # ids of the events of the row (a storyline's events that pass the view's filters)
    start: int  # start_date_days of the row, which orders the rows of a year
    pos: int  # rank of the row's first event: orders rows with the same start, like build_items does
    mirrored: bool  # a contact event of both directions, whose kept event build_items chooses


class View:
    """The rows of one level of the galaxy or of one entity."""

    def __init__(self, rows: lt.Rows, listing: Dict[int, List[RowRef]], seen: "_SeenSource"):
        self.rows = rows
        self.listing = listing  # year -> rows by (start, pos)
        self.seen = seen


class _SeenSource(NamedTuple):
    """What row_keys needs of a view: the keys of the events that pass it, by year."""
    keys_by_year: Dict[int, Dict[Category, list]]  # year -> category -> "e<id>" of events outside storylines
    storyline_cats: Dict[int, set]  # storyline id -> categories of its events


def state_key(session) -> tuple:
    """Changes whenever a save was imported: the number and newest date of the gamestates and the newest
    event and storyline. A few indexed lookups."""
    return tuple(session.connection().exec_driver_sql(
        "SELECT (SELECT count(*) FROM gamestate), (SELECT max(date) FROM gamestate),"
        " (SELECT max(historical_event_id) FROM historical_event), (SELECT max(storyline_id) FROM storyline)"
    ).fetchone())


def cache_key(session) -> tuple:
    """(database state, show_everything, settings): what the index depends on. The settings include the
    languages, which the rows depend on but the index does not; a language change rebuilds it anyway."""
    return state_key(session), datamodel.effective_show_everything(session), ledger_cache.settings_signature()


def current_index(session, game_id: str) -> "LedgerIndex":
    """The index of the game's current database state, built now if there is none."""
    key = cache_key(session)
    index = ledger_cache.get_index(game_id, key)
    if index is not None:
        return index
    with _BUILD_LOCKS_LOCK:
        lock = _BUILD_LOCKS.setdefault(game_id, threading.Lock())
    with lock:  # one build at a time; a request waits for the prewarm already running
        index = ledger_cache.get_index(game_id, key)
        if index is None:
            start = time.perf_counter()
            index = LedgerIndex.build(session, key)
            ledger_cache.put_index(game_id, key, index)
            logger.info(f"Built the ledger index of {game_id}: {len(index.evs)} events in "
                        f"{time.perf_counter() - start:.2f}s")
        return index


def rank_type_info() -> Dict[str, tuple]:
    """event type name -> (type, category, tier) for the types the ledger shows."""
    info = {}
    for t in datamodel.HistoricalEventType:
        d = event_registry.REGISTRY.get(t.name)
        if d is not None:
            info[t.name] = (t, d.category, int(d.tier))
    return info


class LedgerIndex:
    def __init__(self, key, evs, storylines, players):
        self.key = key
        self.evs: List[_Ev] = evs
        self.storylines: Dict[int, lt._Storyline] = storylines
        self.players = players
        self._info = rank_type_info()
        self._views: "collections.OrderedDict[tuple, View]" = collections.OrderedDict()
        self._lock = threading.Lock()
        for level, _, tier in lt.LEVELS:
            self._views[(None, level)] = self._build_view(tier, None)

    # ---- building

    @classmethod
    def build(cls, session, key) -> "LedgerIndex":
        con = session.connection()
        show_everything = key[1]
        c = config.CONFIG
        run = lambda sql: con.exec_driver_sql(sql)
        leaders = {lid: _Leader(a, ld) for lid, a, ld in run("SELECT leader_id, is_active, last_date FROM leader")}
        countries = {cid: (ct, bool(p), bool(op))
                     for cid, ct, p, op in run("SELECT country_id, country_type, is_player, is_other_player FROM country")}
        players = frozenset(cid for cid, v in countries.items() if v[1])
        others = {cid for cid, v in countries.items() if v[2]}
        real_types = lt._REAL_COUNTRY_TYPES + tuple(datamodel.CRISIS_COUNTRY_TYPES)
        special = {cid for cid, v in countries.items() if v[0] is None or v[0] not in real_types}
        other_combats = set()
        if show_everything and c.hide_other_players and others:
            other_combats = {cid for (cid,) in run(
                "SELECT cp.combat_id FROM combat_participant cp"
                " JOIN war_participant wp ON cp.war_participant_id = wp.warparticipant_id"
                " WHERE wp.country_id IN (SELECT country_id FROM country WHERE is_other_player)")}
        storylines = {r[0]: lt._Storyline(r[0], datamodel.StorylineType[r[1]], *r[2:]) for r in run(
            "SELECT storyline_id, storyline_type, start_date_days, end_date_days, country_id, target_country_id"
            " FROM storyline")}
        info = rank_type_info()
        any_types = {t.name for t in lt._ANY_COUNTRY_EVENT_TYPES}
        hide_others = show_everything and c.hide_other_players and others
        all_types = not c.show_all_country_types
        evs = []
        for (hid, et, country, target, did, start, end, lid, sid, combat, known, war, system, planet) in run(
            "SELECT historical_event_id, event_type, country_id, target_country_id, description_id, start_date_days,"
            " end_date_days, leader_id, storyline_id, combat_id, event_is_known_to_player, war_id, system_id, planet_id"
            " FROM historical_event"
        ):
            ti = info.get(et)
            if ti is None:
                continue
            # the rules of LedgerQuery._visible
            if not show_everything:
                if not known:
                    continue
            elif hide_others:
                if not (known or country is None or (
                        country not in others and (target is None or target not in others)
                        and (combat is None or combat not in other_combats))):
                    continue
            if all_types and not (country is None or country not in special or et in any_types):
                continue
            leader = None
            if lid is not None:
                leader = leaders.get(lid) or _Leader(None, None)
            evs.append((start, et, hid, ti[0], country, target, did, end, leader, sid, lid, war, system, planet, ti[2]))
        evs.sort(key=lambda e: (e[0], e[1], e[2]))
        ordered = [
            _Ev(hid, t, country, target, did, start, end, leader, sid, lid, war, system, planet, tier, rank)
            for rank, (start, _, hid, t, country, target, did, end, leader, sid, lid, war, system, planet, tier)
            in enumerate(evs)
        ]
        return cls(key, ordered, storylines, players)

    def _category(self, e: _Ev) -> Category:
        return self._info[e.event_type.name][1]

    def _build_view(self, min_tier: int, focus) -> View:
        """The rows of a level of the galaxy (focus None) or of an entity (focus: (kind, id)), grouped as
        LedgerQuery._count_rows and build_items group them."""
        info = self._info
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

        rows = lt.Rows()
        listing = collections.defaultdict(list)
        keys_by_year = collections.defaultdict(lambda: collections.defaultdict(list))
        story_cats = collections.defaultdict(set)
        singles = {}
        story_events = {}  # storyline id -> [first start, [event ids], first rank]
        envoys = []
        mirrored_types = event_grouping.MIRRORED_CONTACT_TYPES
        envoy_types = datamodel.ENVOY_EVENT_TYPES
        year_of = lt.year_of
        refs = []  # (year, ref) of single events, in rank order
        for e in self.evs:
            if not passes(e):
                continue
            category = info[e.event_type.name][1]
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
            if e.event_type in envoy_types:
                envoys.append(e)
                continue
            if e.event_type in mirrored_types and e.country_id is not None and e.target_country_id is not None:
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
            category = info[first.event_type.name][1]
            ids = tuple(x.historical_event_id for x in group.events)
            listing[year].append(RowRef("e%d" % first.historical_event_id, category, (), ids, first.start_date_days,
                                        first.rank, False))
            rows.counts[(year, category)] += 1
            rows.envoy_events[year].update((i, category) for i in ids)
        for refs_of_year in listing.values():
            refs_of_year.sort(key=lambda r: (r.start, r.pos))
        return View(rows, dict(listing), _SeenSource(
            {y: dict(by_cat) for y, by_cat in keys_by_year.items()}, dict(story_cats)))

    # ---- views

    def view(self, focus, level: str) -> View:
        """The rows of a level of the galaxy (focus None) or of an entity (focus: (kind, id))."""
        key = (focus, level)
        with self._lock:
            view = self._views.get(key)
            if view is not None:
                if focus is not None:
                    self._views.move_to_end(key)
                return view
        view = self._build_view(lt._LEVEL_TIERS[level], focus)
        with self._lock:
            self._views[key] = view
            focus_keys = [k for k in self._views if k[0] is not None]
            for old in focus_keys[:-MAX_FOCUS_VIEWS]:
                del self._views[old]
        return view

    def row_keys(self, focus, level: str, year: int, categories, storyline_ids) -> set:
        """The keys of the rows the level shows in this year in these categories (see
        LedgerQuery.row_keys): single events dated in the year and the listed storylines."""
        seen = self.view(focus, level).seen
        keys = set()
        for category, ids in seen.keys_by_year.get(year, {}).items():
            if category in categories:
                keys.update(ids)
        for sid in storyline_ids:
            if seen.storyline_cats.get(sid, ()) and not seen.storyline_cats[sid].isdisjoint(categories):
                keys.add("s%d" % sid)
        return keys


def prewarm(game_id: str) -> None:
    """Build the game's index, rows of its default views and search index in the background after an import."""
    from stellarisdashboard.dashboard_app import history_ledger, ledger_search

    with datamodel.get_db_session(game_id) as session:
        current_index(session, game_id)
    try:
        ledger_search.get_index(game_id)
    except Exception:
        logger.exception(f"Failed to build the search index of {game_id}")
    history_ledger.prewarm_game(game_id)


ledger_cache.register_prewarm(prewarm)
