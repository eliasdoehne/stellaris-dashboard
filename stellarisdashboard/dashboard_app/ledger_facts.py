"""What the events of an entity add up to: how many of a kind it has, and the career of a leader.

The ledger page of an entity, its hover preview and the Codex show the same numbers from here. They are counted
from the events that the ledger shows (see ledger_index), so they never tell more than the ledger does.
"""
import collections
from typing import Dict, Iterable, List, NamedTuple, Optional, Tuple

from sqlalchemy.orm import joinedload

from stellarisdashboard import datamodel
from stellarisdashboard.dashboard_app import utils
from stellarisdashboard.dashboard_app.ledger_index import LedgerIndex, end_of_term, year_of
from stellarisdashboard.datamodel import HistoricalEventType as ET, StorylineType as ST
from stellarisdashboard.i18n import N_, gettext as _, pgettext

# kind of entity -> (label, type of the events or storylines); the labels are translated where they are shown
TALLIES = {
    "leader": [
        # Translators: a number about a leader's career, shown above or in front of the number. Keep it short.
        (N_("Anomalies researched"), ET.researched_anomaly),
        # Translators: a number about a leader's career: the technologies that were completed while they were the head
        # of research on the council
        (N_("Technologies as head of research"), ET.researched_technology),
        # Translators: a number about a leader's career: the archaeological dig sites they worked on
        (N_("Excavations"), ST.dig_site),
        (N_("Astral rifts explored"), ST.astral_rift),
        (N_("First contacts"), ST.first_contact),
        # Translators: a number about an empire or an envoy: the operations of their spies
        (N_("Espionage operations"), ST.espionage_operation),
        # Translators: a number about a ruler's reign or an empire: the wars that the empire took part in
        (N_("Wars entered"), ET.war),
        (N_("Peace agreements"), ET.peace),
        (N_("Government reforms"), ET.government_reform),
        (N_("Traditions adopted"), ET.tradition),
        (N_("Ascension perks"), ET.ascension_perk),
        (N_("Colonies founded"), ET.colonization),
    ],
    "country": [
        (N_("Wars entered"), ET.war),
        (N_("Systems conquered"), ET.conquered_system),
        (N_("Systems lost"), ET.lost_system),
        (N_("Colonies founded"), ET.colonization),
        (N_("Espionage operations"), ST.espionage_operation),
        # Translators: a number about an empire: the people and things that helped its spies in other empires
        (N_("Espionage assets"), ET.espionage_asset),
    ],
}

_NO_BATTLE = (frozenset(), frozenset())


def tallies(index: LedgerIndex, kind: str, entity_id: int, attackers: frozenset = frozenset()) -> List[Tuple[str, int]]:
    """(label, number) pairs for an entity, without those that are zero. attackers: the countries that attacked in
    a war."""
    events = index.events_by(kind).get(entity_id, ())
    if kind == "country":
        done = [e for e in events if e.country_id == entity_id]  # and not done to it
    else:
        done = events
    counts = collections.Counter(e.event_type for e in done if e.storyline_id is None)
    storylines = {e.storyline_id for e in done} & index.storylines.keys()
    counts.update(index.storylines[i].storyline_type for i in storylines)
    result = [(_(label), counts[event_type]) for label, event_type in TALLIES.get(kind, ())]

    battles = [index.battles.get(e.combat_id, _NO_BATTLE) for e in events if e.combat_id is not None]
    if kind == "country":
        result += [
            (_("Battles won"), sum(entity_id in winners for winners, _losers in battles)),
            (_("Battles lost"), sum(entity_id in losers for _winners, losers in battles)),
        ]
    elif kind != "leader":
        result.append((_("Battles"), len(battles)))
    if kind == "war":
        won = sum(bool(winners) and winners <= attackers for winners, _losers in battles)
        lost = sum(bool(winners) and winners.isdisjoint(attackers) for winners, _losers in battles)
        result += [(_("Won by the attackers"), won), (_("Won by the defenders"), lost)]
    return [(label, n) for label, n in result if n]


class Position(NamedTuple):
    """A position that a leader held, once or several times."""
    label: str
    weight: int  # the most important positions first
    spans: List[Tuple[int, Optional[int]]]  # first and last year, None while it is held

    @property
    def years(self) -> str:
        return ", ".join(_years_label(first, last) for first, last in self.spans)


_POSITION_WEIGHTS = {
    ET.ruled_empire: 0, ET.councilor: 1, ET.governed_sector: 2, ET.governed_planet: 2, ET.fleet_command: 3,
}


_GOVERNOR_TYPES = (ET.governed_sector, ET.governed_planet)


def careers(session, index: LedgerIndex, leader_ids: Iterable[int]) -> Dict[int, List[Position]]:
    """leader id -> the positions they held, in the order in which they first did."""
    events_by_leader = index.events_by("leader")
    spans = {
        e.historical_event_id: e for i in leader_ids for e in events_by_leader.get(i, ())
        if e.event_type in _POSITION_WEIGHTS
    }
    HE = datamodel.HistoricalEvent
    ids = list(spans)
    labels = {}
    for start in range(0, len(ids), 5000):
        for event in session.query(HE).filter(HE.historical_event_id.in_(ids[start:start + 5000])).options(
            joinedload(HE.db_description), joinedload(HE.fleet), joinedload(HE.planet)
        ):
            labels[event.historical_event_id] = _position_label(event)
    today = utils.get_most_recent_date(session)
    result = collections.defaultdict(dict)
    for i, e in spans.items():  # chronological per leader
        position = result[e.leader_id].setdefault(
            labels[i], Position(labels[i], _POSITION_WEIGHTS[e.event_type], []))
        end = end_of_term(e)
        # each import moves the end of a governor's term up to the day before the save
        if e.event_type in _GOVERNOR_TYPES and end is not None and end >= today - 1 and (
                e.leader is None or e.leader.is_active is not False):
            end = None
        first, last = year_of(e.start_date_days), None if end is None else year_of(end)
        if position.spans and (position.spans[-1][1] is None or first <= position.spans[-1][1]):
            previous_first, previous_last = position.spans.pop()
            first = previous_first
            last = None if last is None or previous_last is None else max(last, previous_last)
        position.spans.append((first, last))
    return {i: list(positions.values()) for i, positions in result.items()}


def _position_label(event: datamodel.HistoricalEvent) -> str:
    if event.event_type == ET.ruled_empire:
        return pgettext("leader position", "Ruler")
    if event.event_type == ET.councilor:
        return event.description
    if event.event_type == ET.fleet_command:
        if event.fleet.is_civilian_fleet:
            # Translators: a position in a leader's career: the science ship they commanded, e.g. "Science ship ISS Beagle"
            return _("Science ship %(ship)s", ship=event.fleet.rendered_name)
        # Translators: a position in a leader's career: the fleet they commanded, e.g. "Commander of 1st Fleet"
        return _("Commander of %(fleet)s", fleet=event.fleet.rendered_name)
    place = event.description if event.event_type == ET.governed_sector else event.planet.rendered_name
    # Translators: a position in a leader's career; %(place)s is the name of a sector or a planet
    return _("Governor of %(place)s", place=place)


def _years_label(first: int, last: Optional[int]) -> str:
    if last is None:
        return _("since %(start)s", start=first)
    return str(first) if first == last else _("%(first)s–%(last)s", first=first, last=last)
