"""The ledger index: one light scan of a game's events, from which every view of the ledger is derived.

Which rows a ledger page has, and how many, depends on the grouping of the whole game. The index groups
the visible events once per state of the game (see serving_cache) and keeps, per view (the galaxy or one
entity), the rows of each year by prominence, each with the ids of its events. Every detail level shows the
first rows of that order (see ledger_timeline). The rows are built and rendered by history_ledger.
"""
import collections
import threading
from typing import Dict, List, NamedTuple, Optional, Tuple

from stellarisdashboard import activity, config, datamodel, serving_cache, visibility
from stellarisdashboard.dashboard_app import event_grouping, event_registry
from stellarisdashboard.dashboard_app.event_registry import Category, Tier

DAYS_PER_YEAR = 360

# shown even for countries of other types
_ANY_COUNTRY_EVENT_TYPES = (
    datamodel.HistoricalEventType.pre_ftl_age_change,
    datamodel.HistoricalEventType.galactic_crisis,
)

SINGLE, ENVOY, MIRRORED = 0, 1, 2  # how a type's events form rows

# the council seats of a head of research
_RESEARCH_SEATS = ("councilor_research", "councilor_research_nomadic")

MAX_FOCUS_VIEWS = 96  # views of single entities kept per game

_INDEXES = serving_cache.GameCache(3)  # (game ID, state) -> LedgerIndex


def year_of(days) -> int:
    # events from before the game started (leaders hired earlier) count as its first year
    return max(int(days // DAYS_PER_YEAR) + 2200, 2200)


def row_key(event_id: int, storyline_id: Optional[int]) -> str:
    """Identifies a ledger row across levels: its storyline, or its (first) event."""
    return f"s{storyline_id}" if storyline_id is not None else f"e{event_id}"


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
    rank: int  # position in the order of the events: (start, event type name, id)
    category: Category
    kind: int  # SINGLE, ENVOY or MIRRORED
    combat_id: Optional[int]


class Battle(NamedTuple):
    """Who won and who lost a combat, as country ids."""
    winners: frozenset
    losers: frozenset


class RowRef(NamedTuple):
    """One ledger row of a view, as listed in its year."""
    key: str  # row_key of the row's first event or storyline
    category: Category
    tier: int
    side_keys: tuple  # a storyline row: the keys of all its sides' storylines
    ids: tuple  # ids of the events of the row (a storyline's events that pass the view's filters)
    start: int  # start_date_days of the row, which orders the rows of a year
    pos: int  # rank of the row's first event: orders rows with the same start
    kind: int  # SINGLE (also storylines), ENVOY or MIRRORED: how the events form the row
    type: str  # name of the event type or the storyline type


class View:
    """The rows of the galaxy or of one entity: per year, the most prominent first.

    Headlines come first, then the higher tiers. Within a tier the kinds of events take turns, those that are
    rare on this page first, so that the top of a year is varied instead of ten policies in a row."""

    def __init__(self, rows: Dict[int, List[Tuple[RowRef, int]]]):
        """rows: year -> (row, rank); the rank is the tier in this view, see LedgerIndex._build_view."""
        kinds = collections.Counter(ref.type for refs in rows.values() for ref, _rank in refs)
        self.years: Dict[int, List[RowRef]] = {}
        for year, refs in rows.items():
            turn = collections.Counter()
            ranked = []
            for ref, rank in sorted(refs, key=lambda r: (r[0].start, r[0].pos)):
                ranked.append(((ref.tier < Tier.HEADLINE, -rank, turn[(rank, ref.type)], kinds[ref.type], ref.pos), ref))
                turn[(rank, ref.type)] += 1
            ranked.sort(key=lambda r: r[0])
            self.years[year] = [ref for _key, ref in ranked]
        self.totals = collections.Counter(
            (year, ref.category) for year, refs in self.years.items() for ref in refs)
        self.headlines = collections.Counter(
            (year, ref.category) for year, refs in self.years.items() for ref in refs if ref.tier >= Tier.HEADLINE)


def get_index(session, game_id: str, state) -> "LedgerIndex":
    """The index of a state of the game (see serving_cache.game_state), built now if there is none."""

    def build():
        with activity.timed(activity.TIMING_LEDGER, game_id):
            return LedgerIndex.build(session)

    return _INDEXES.get_or_build((game_id, state), build)


def _shown_event_types() -> Dict[str, tuple]:
    """event type name -> (type, category, tier, kind) for the types the ledger shows."""
    info = {}
    for t in datamodel.HistoricalEventType:
        d = event_registry.REGISTRY.get(t.name)
        if d is not None:
            kind = ENVOY if t in datamodel.ENVOY_EVENT_TYPES else MIRRORED if t in event_grouping.MIRRORED_CONTACT_TYPES else SINGLE
            info[t.name] = (t, d.category, int(d.tier), kind)
    return info


def end_of_term(e: _Ev) -> Optional[int]:
    """The last day of a position of a leader, None while they hold it. It ends with the leader at the latest."""
    if e.end_date_days is None and e.leader is not None and e.leader.is_active is False:
        return e.leader.last_date
    return e.end_date_days


class LedgerIndex:
    def __init__(self, evs, storylines, players, battles, research_seats):
        self.evs: List[_Ev] = evs
        self.storylines: Dict[int, _Storyline] = storylines
        self.players = players
        self.battles: Dict[int, Battle] = battles  # combat id -> its sides
        self._research_seats: frozenset = research_seats  # their description ids
        self._by_entity: Dict[str, Dict[int, List[_Ev]]] = {}
        self._views: "collections.OrderedDict[Optional[tuple], View]" = collections.OrderedDict()
        self._lock = threading.Lock()

    # ---- building

    @classmethod
    def build(cls, session) -> "LedgerIndex":
        run = session.connection().exec_driver_sql
        show_everything = datamodel.effective_show_everything(session)
        c = config.CONFIG
        leaders = {lid: _Leader(None if a is None else bool(a), ld) for lid, a, ld in run("SELECT leader_id, is_active, last_date FROM leader")}
        players, hidden, unlisted = set(), set(), set()
        for cid, ctype, is_player, is_other, contact in run(
            "SELECT country_id, country_type, is_player, is_other_player, first_player_contact_date FROM country"
        ):
            if is_player:
                players.add(cid)
            if visibility.is_hidden_country(is_player, is_other, contact, show_everything, c.hide_other_players):
                hidden.add(cid)
            if not visibility.is_ledger_type(ctype, c.show_all_country_types):
                unlisted.add(cid)
        sides = collections.defaultdict(lambda: (set(), set()))  # combat id -> (winners, losers)
        for combat, cid, attacks, attacker_victory in run(
            "SELECT cp.combat_id, wp.country_id, cp.is_attacker, c.attacker_victory FROM combat_participant cp"
            " JOIN war_participant wp ON cp.war_participant_id = wp.warparticipant_id"
            " JOIN combat c ON cp.combat_id = c.combat_id"
        ):
            sides[combat][bool(attacks) != bool(attacker_victory)].add(cid)
        battles = {combat: Battle(frozenset(won), frozenset(lost)) for combat, (won, lost) in sides.items()}
        hidden_combats = set()
        if show_everything and hidden:
            hidden_combats = {combat for combat, b in battles.items() if not hidden.isdisjoint(b.winners | b.losers)}
        storylines = {r[0]: _Storyline(r[0], datamodel.StorylineType[r[1]], *r[2:]) for r in run(
            "SELECT storyline_id, storyline_type, start_date_days, end_date_days, country_id, target_country_id"
            " FROM storyline")}
        research_seats = frozenset(i for i, in run(
            "SELECT description_id FROM shared_description WHERE text IN (%s)" % ", ".join(map(repr, _RESEARCH_SEATS))))
        info = _shown_event_types()
        any_types = {t.name for t in _ANY_COUNTRY_EVENT_TYPES}
        evs = []
        for (hid, et, country, target, did, start, end, lid, sid, combat, known, war, system, planet) in run(
            "SELECT historical_event_id, event_type, country_id, target_country_id, description_id, start_date_days,"
            " end_date_days, leader_id, storyline_id, combat_id, event_is_known_to_player, war_id, system_id, planet_id"
            " FROM historical_event"
        ):
            ti = info.get(et)
            if ti is None:
                continue
            # Which events the ledger shows. visibility differs: those that the player knows of are shown even if
            # the country is hidden.
            if not known and (
                    not show_everything or country in hidden or target in hidden or combat in hidden_combats):
                continue
            if country in unlisted and et not in any_types:  # visibility differs: with the crises, unlike the lists
                continue
            leader = None
            if lid is not None:
                leader = leaders.get(lid) or _Leader(None, None)
            evs.append((start, et, hid, ti[0], country, target, did, end, leader, sid, lid, war, system, planet, ti, combat))
        evs.sort(key=lambda e: (e[0], e[1], e[2]))
        ordered = [
            _Ev(hid, t, country, target, did, start, end, leader, sid, lid, war, system, planet, ti[2], rank, ti[1], ti[3],
                combat)
            for rank, (start, _, hid, t, country, target, did, end, leader, sid, lid, war, system, planet, ti, combat)
            in enumerate(evs)
        ]
        return cls(ordered, storylines, frozenset(players), battles, research_seats)

    def events_by(self, kind: str) -> Dict[int, List[_Ev]]:
        """entity id -> its events, for a kind of ledger_timeline.FOCUS_KINDS. The events of a country are those it
        does, those done to it and its battles. Those of a leader include the technologies that their empire completed
        while they were its head of research."""
        by_entity = self._by_entity.get(kind)
        if by_entity is None:
            by_entity = collections.defaultdict(list)
            for e in self.evs:
                for entity_id in self._countries_of(e) if kind == "country" else (getattr(e, f"{kind}_id"),):
                    if entity_id is not None:
                        by_entity[entity_id].append(e)
            if kind == "leader":
                self._add_technologies(by_entity)
            self._by_entity[kind] = by_entity = dict(by_entity)
        return by_entity

    def _add_technologies(self, by_leader) -> None:
        technologies = collections.defaultdict(list)
        for e in self.evs:
            if e.event_type == datamodel.HistoricalEventType.researched_technology and e.end_date_days is not None:
                technologies[e.country_id].append(e)
        seats = [e for e in self.evs if e.event_type == datamodel.HistoricalEventType.councilor
                 and e.description_id in self._research_seats and e.leader_id is not None]
        for seat in seats:
            end = end_of_term(seat)
            end = float("inf") if end is None else end
            by_leader[seat.leader_id] += [
                e for e in technologies[seat.country_id] if seat.start_date_days <= e.end_date_days <= end]
        for leader_id in {seat.leader_id for seat in seats}:  # terms can overlap
            by_leader[leader_id] = sorted(set(by_leader[leader_id]), key=lambda e: e.rank)

    def _countries_of(self, e: _Ev) -> set:
        countries = {e.country_id, e.target_country_id}
        battle = self.battles.get(e.combat_id)
        return countries if battle is None else countries | battle.winners | battle.losers

    def _build_view(self, focus) -> View:
        """The rows of the galaxy (focus None) or of an entity (focus: (kind, id))."""
        if focus is not None:
            kind, entity_id = focus
            evs = self.events_by(kind).get(entity_id, ())
            others = frozenset()
        else:
            # the galaxy ranks the events of other empires one tier lower, and leaves out their trivia
            others = {e.historical_event_id for e in self.evs if self.players.isdisjoint(self._countries_of(e))}
            evs = [e for e in self.evs if e.tier > Tier.TRIVIA or e.historical_event_id not in others]

        years = collections.defaultdict(list)
        singles = {}
        story_events = {}  # storyline id -> [first start, [event ids], first rank]
        envoys = []
        refs = []  # (year, event ids, first event) of the rows outside storylines
        for e in evs:
            if e.storyline_id is not None:
                entry = story_events.get(e.storyline_id)
                if entry is None:
                    story_events[e.storyline_id] = [e.start_date_days, [e.historical_event_id], e.rank]
                else:
                    entry[1].append(e.historical_event_id)
                continue
            year = year_of(e.start_date_days)
            kind = e.kind
            if kind == ENVOY:
                envoys.append(e)
                continue
            if kind == MIRRORED and e.country_id is not None and e.target_country_id is not None:
                k = (e.event_type, min(e.country_id, e.target_country_id), max(e.country_id, e.target_country_id),
                     e.start_date_days)
                pair = singles.get(k)
                if pair is not None:
                    pair.append(e.historical_event_id)
                    continue
                singles[k] = ids = [e.historical_event_id]
                refs.append((year, ids, e))
            else:
                refs.append((year, (e.historical_event_id,), e))
        for group in event_grouping.group_envoy_assignments(envoys):
            refs.append((year_of(group[0].start_date_days), [e.historical_event_id for e in group], group[0]))

        def add(year, ref):
            years[year].append((ref, ref.tier - others.issuperset(ref.ids)))

        for year, ids, first in refs:
            add(year, RowRef("e%d" % first.historical_event_id, first.category, first.tier, (), tuple(ids),
                             first.start_date_days, first.rank, first.kind, first.event_type.name))
        ordered = [self.storylines[sid] for sid, entry in
                   sorted(story_events.items(), key=lambda r: (r[1][0], r[0])) if sid in self.storylines]
        for sides in event_grouping.group_storylines(ordered):
            start = min(s.start_date_days for s in sides)
            descriptor = event_registry.STORYLINE_REGISTRY[str(sides[0].storyline_type)]
            ids = sorted(i for s in sides for i in story_events[s.storyline_id][1])
            pos = min(story_events[s.storyline_id][2] for s in sides)
            side_keys = tuple("s%d" % s.storyline_id for s in sides)
            add(year_of(start), RowRef(side_keys[0], descriptor.category, int(descriptor.tier), side_keys, tuple(ids),
                                       start, pos, SINGLE, sides[0].storyline_type.name))
        return View(years)

    # ---- views

    def view(self, focus) -> View:
        """The rows of the galaxy (focus None) or of an entity (focus: (kind, id))."""
        with self._lock:
            view = self._views.get(focus)
            if view is not None:
                if focus is not None:
                    self._views.move_to_end(focus)
                return view
        view = self._build_view(focus)
        with self._lock:
            self._views[focus] = view
            entities = [k for k in self._views if k is not None]
            for old in entities[:-MAX_FOCUS_VIEWS]:
                del self._views[old]
        return view
