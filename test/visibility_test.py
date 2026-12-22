"""The rules of visibility.py for every combination of their inputs, and where the pages apply them differently."""
import datetime
import itertools

import pytest

from stellarisdashboard import config, datamodel, visibility
from stellarisdashboard.dashboard_app import entity_preview, galaxy_payload, graph_data, utils
from game_db import write_session
from graph_game import load_tab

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


def test_where_the_pages_differ(tmp_path, monkeypatch):
    """The present behaviour of the pages that do not follow the common rule."""
    monkeypatch.setattr(config.CONFIG, "base_output_path", tmp_path / "out")
    datamodel.dispose_engines()
    friendly = datamodel.Attitude.friendly
    with write_session("visibility") as s:
        game = datamodel.Game(game_name="visibility", player_country_name="Player", db_last_updated=datetime.datetime(2300, 1, 1))
        s.add(game)
        s.flush()
        s.add_all(datamodel.GameState(gamestate_id=i, game_id=game.game_id, date=30 * i) for i in (1, 2))
        for i, (name, other, attitude) in enumerate([("Player", False, None), ("Other", True, friendly), ("Pact", False, None)], 1):
            s.add(datamodel.Country(
                country_id=i, game_id=game.game_id, country_name=name, country_id_in_game=i, country_type="default",
                is_player=i == 1, is_other_player=other, first_player_contact_date=0))
            s.add(datamodel.System(system_id=i, system_id_in_game=i, name=f"S{i}", coordinate_x=i * i, coordinate_y=i, country_id=i))
            s.flush()
            s.add_all(datamodel.CountryData(
                country_id=i, game_state_id=k, date=30 * k, military_power=5.0 * k, attitude_towards_player=attitude,
                has_defensive_pact_with_player=True) for k in (1, 2))
            s.add(datamodel.SystemOwnership(system_id=i, start_date_days=0, end_date_days=60, owner_country_id=i))
        s.commit()

    with datamodel.get_db_session("visibility") as s:
        assert [c.country_name for c in utils.known_empires(s)] == ["Player", "Pact"]
        # a pact reveals the military strength, but in the graphs not without an attitude
        assert [spark["label"] for spark in entity_preview._sparks(s, s.get(datamodel.Country, 3))] == ["Military power"]
    graphs = load_tab("visibility", "Military").decode()
    assert "Pact" not in graphs
    # other players are hidden, but not on the map and not in the graphs if their relation reveals the data
    assert "Other" in graphs
    assert set(galaxy_payload.build_payload("visibility")["countries"]) == {1, 2, 3}
    assert [name for _key, name in graph_data.perspective_options("visibility")] == ["Player (1)", "Pact (3)"]
    datamodel.dispose_engines()
