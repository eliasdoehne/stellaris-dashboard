"""The rules of visibility.py for every combination of their inputs."""
import itertools

import pytest

from stellarisdashboard import datamodel, visibility

FLAG = (None, False, True)  # of a column that may be missing
SETTING = (False, True)


def test_hidden_countries():
    for player, other, contact, everything, hide_others in itertools.product(FLAG, FLAG, (None, 0, 9), SETTING, SETTING):
        met = player or contact is not None
        expected = bool(other and hide_others) or not (met or everything)
        assert visibility.is_hidden_country(player, other, contact, everything, hide_others) is expected


@pytest.mark.parametrize(
    "country_type, listed, plotted, in_ledger",
    [
        ("default", True, True, True),
        ("fallen_empire", True, False, True),
        ("awakened_fallen_empire", True, False, True),
        ("swarm", False, False, True),
        ("primitive", False, False, False),
        ("faction", False, False, False),
    ],
)
def test_country_types(country_type, listed, plotted, in_ledger):
    rules = (visibility.is_listed_type, visibility.is_plotted_type, visibility.is_ledger_type)
    assert [rule(country_type, False) for rule in rules] == [listed, plotted, in_ledger]
    assert [rule(country_type, True) for rule in rules] == [True, True, True]


def test_hidden_wars():
    assert visibility.is_hidden_war([True, True])
    assert not visibility.is_hidden_war([True, False])
    assert not visibility.is_hidden_war([])


def test_revealed_categories():
    geography, technology, economy, demographics, military = (
        visibility.GEOGRAPHY, visibility.TECHNOLOGY, visibility.ECONOMY, visibility.DEMOGRAPHICS, visibility.MILITARY)
    by_attitude = {
        None: set(),
        "unknown": set(),
        **dict.fromkeys(("neutral", "wary"), {geography, demographics}),
        **dict.fromkeys(("cordial", "receptive"), {geography, demographics, economy}),
        "protective": {geography, demographics, economy, technology},
        **dict.fromkeys(("friendly", "loyal", "disloyal", "overlord", "is_player"), visibility.ALL_CATEGORIES),
    }
    by_treaty = [{technology}, {economy, demographics, military}, {demographics}, {military}, {military}]
    for attitude in (None, *(a.name for a in datamodel.Attitude)):
        for treaties in itertools.product(FLAG, repeat=len(by_treaty)):
            expected = set(by_attitude.get(attitude, {geography}))
            expected.update(*(revealed for treaty, revealed in zip(treaties, by_treaty) if treaty))
            assert visibility.revealed_categories(attitude, *treaties) == expected


def test_fully_visible_countries():
    for player, hidden, everything in itertools.product(FLAG, SETTING, SETTING):
        expected = bool(player) or (everything and not hidden)
        assert visibility.is_fully_visible(player, hidden, everything) is expected
