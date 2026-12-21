"""Which ledger events share a row: repeated envoy assignments per (country, target, activity), and both sides of a first contact."""
import collections
from typing import List, Optional, Sequence

from stellarisdashboard import datamodel

# The AI rotates its envoys between jobs about once a year, so a job lapses for up to a year between
# assignments; longer gaps start a new entry.
ENVOY_MAX_GAP_DAYS = 400


def envoy_end_days(event) -> Optional[int]:
    """The end of an envoy assignment, None while it is ongoing. That of a departed leader is over."""
    if event.end_date_days is not None:
        return event.end_date_days
    leader = event.leader
    if leader is not None and leader.is_active is False and leader.last_date is not None:
        return max(event.start_date_days, leader.last_date - 1)
    return None


def envoy_group_end(events: Sequence) -> Optional[int]:
    """The end of a group of envoy assignments, None while one of them is ongoing."""
    ends = [envoy_end_days(event) for event in events]
    return None if None in ends else max(ends)


def group_envoy_assignments(events: Sequence) -> List[list]:
    """Group chronologically sorted envoy assignments: those with the same country, target and activity merge
    while they overlap or follow within ENVOY_MAX_GAP_DAYS, whichever envoy holds them. Groups are ordered by
    their first event."""
    groups = []
    latest = {}
    for event in events:
        key = (event.event_type, event.country_id, event.target_country_id, event.description_id)
        group = latest.get(key)
        if group is not None:
            end = envoy_group_end(group)
            if end is not None and event.start_date_days > end + ENVOY_MAX_GAP_DAYS:
                group = None
        if group is None:
            latest[key] = group = []
            groups.append(group)
        group.append(event)
    return groups


# Both empires of a first contact are recorded: each side's own process (storyline) with its stages,
# and the communications relation once per direction. The ledger shows each contact once.
MIRRORED_CONTACT_TYPES = frozenset(
    {datamodel.HistoricalEventType.first_contact, datamodel.HistoricalEventType.first_contact_process}
)
# best first: once one side makes contact the game aborts the other side's process
STATE_RANK = [
    datamodel.StorylineState.completed,
    datamodel.StorylineState.active,
    datamodel.StorylineState.paused,
    datamodel.StorylineState.failed,
    datamodel.StorylineState.abandoned,
]


def contact_pair(record) -> frozenset:
    """The two countries of a contact event or storyline, in either direction."""
    return frozenset((record.country_id, record.target_country_id))


def spans_overlap(a, b) -> bool:
    a_end = float("inf") if a.end_date_days is None else a.end_date_days
    b_end = float("inf") if b.end_date_days is None else b.end_date_days
    return a.start_date_days <= b_end and b.start_date_days <= a_end


def combined_contact_state(states):
    """The state of a first contact as a whole: made if either side made it."""
    return min(states, key=STATE_RANK.index)


def group_storylines(storylines: Sequence) -> List[list]:
    """Which of these storylines share a ledger row: each has its own, except both sides of a first contact."""
    rows, contacts = [], collections.defaultdict(list)
    for storyline in storylines:
        row = None
        if storyline.storyline_type == datamodel.StorylineType.first_contact:
            pair_rows = contacts[contact_pair(storyline)]
            row = next((sides for sides in pair_rows if _is_other_side(storyline, sides)), None)
            if row is None:
                pair_rows.append(row := [])
                rows.append(row)
        else:
            rows.append(row := [])
        row.append(storyline)
    return rows


def _is_other_side(storyline, sides) -> bool:
    return all(s.country_id != storyline.country_id for s in sides) and any(spans_overlap(s, storyline) for s in sides)


def label_contact_stages(stages: list) -> list:
    """(sort key, stage dict, country) of both sides, sorted: each stage names its side, except stages both
    sides reached on the same day, shown once. Lines from both sides lose their index if they have a detail."""
    countries = collections.defaultdict(set)
    for key, stage, country in stages:
        countries[(key, stage.get("detail"))].add(country)
    result, shown = [], set()
    for key, stage, country in stages:
        shared = (key, stage.get("detail"))
        if len(countries[shared]) > 1:
            if shared in shown:
                continue
            shown.add(shared)
        elif country is not None:
            stage = dict(stage, country=country)
        result.append((key, stage, country))
    # each side numbers its own stages, so a mix of both has no meaningful numbers
    if len({stage["country"] for _, stage, _ in result if "country" in stage}) > 1:
        result = [
            (key, {k: v for k, v in stage.items() if k != "index" or not stage.get("detail")}, country)
            for key, stage, country in result
        ]
    return result


def shown_contact(events: Sequence):
    """Which of the mirrored contact events (A->B and B->A of the same type on the same day) is shown: the
    finished process, else the player's side."""

    def rank(event):
        status = event.db_description.text if event.db_description is not None else None
        return status != "finished", not (event.country is not None and event.country.is_player)

    return min(events, key=rank)
