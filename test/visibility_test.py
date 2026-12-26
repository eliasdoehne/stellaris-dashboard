"""The rules of visibility.py for every combination of their inputs, and where the pages apply them differently."""
import datetime
import itertools
import json

import pytest

from stellarisdashboard import config, datamodel, visibility
from stellarisdashboard.dashboard_app import entity_preview, flask_app, galaxy_payload, graph_data, history_ledger, utils
from game_db import write_session
from graph_game import GAME_ID, load_tab, seed_graph_game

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


def test_unknown_empires():
    for real, player, contact, everything in itertools.product(SETTING, FLAG, (None, 0, 9), SETTING):
        expected = real and not player and contact is None and not everything
        assert visibility.is_unknown_empire(real, player, contact, everything) is expected


@pytest.mark.parametrize("intel, levels", [
    (9.9, [0, 0, 0, 0, 0]), (10, [1, 0, 0, 0, 0]), (50, [2, 2, 1, 1, 1]), (98, [3, 3, 3, 3, 3]), (99, [4, 4, 4, 4, 4])])
def test_levels_without_reports(intel, levels):  # the importer has a test with the same numbers
    assert [visibility.level_without_reports(category, intel) for category in visibility.INTEL_CATEGORIES] == levels


def test_hidden_wars():
    assert visibility.is_hidden_war([True, True])
    assert not visibility.is_hidden_war([True, False])
    assert not visibility.is_hidden_war([])


def test_revealed_information():
    v = visibility
    # what the levels from low to high add, per category
    steps = [
        ({v.CONTACT}, {v.ORIGIN}, {v.EMPIRE_SIZE}, set()),
        ({v.RIVALRIES}, {v.PACTS}, set(), set()),
        ({v.ECONOMY}, set(), {v.COLONY_DETAILS}, set()),
        ({v.TECHNOLOGY}, set(), set(), set()),
        ({v.MILITARY}, {v.FLEETS}, set(), set()),
    ]
    for levels in itertools.product(range(v.NONE, v.FULL + 1), repeat=len(steps)):
        expected = {v.INTEL}.union(*(added for level, category in zip(levels, steps) for added in category[:level]))
        assert v.revealed(*levels, False) == v.revealed(*levels, None) == expected
        assert v.revealed(*levels, True) == expected | {v.INCOME}  # which no intel reveals
    assert v.revealed(*[v.FULL] * len(steps), True) == v.EVERYTHING


def test_fully_visible_countries():
    for player, hidden, everything in itertools.product(FLAG, SETTING, SETTING):
        expected = bool(player) or (everything and not hidden)
        assert visibility.is_fully_visible(player, hidden, everything) is expected


def test_where_the_pages_differ(tmp_path, monkeypatch):
    """The pages follow the common rules, except where the comments in the code say so."""
    monkeypatch.setattr(config.CONFIG, "base_output_path", tmp_path / "out")
    datamodel.dispose_engines()
    with write_session("visibility") as s:
        game = datamodel.Game(game_name="visibility", player_country_name="Player", db_galaxy_template="medium",
                              db_galaxy_shape="elliptical", db_difficulty="ensign", db_last_updated=datetime.datetime(2300, 1, 1))
        s.add(game)
        s.flush()
        s.add_all(datamodel.GameState(gamestate_id=i, game_id=game.game_id, date=30 * i) for i in (1, 2))
        for i, (name, other, intel) in enumerate([("Player", False, 0), ("Other", True, 4), ("Known", False, 1), ("Vague", False, 0)], 1):
            s.add(datamodel.Country(
                country_id=i, game_id=game.game_id, country_name=name, country_id_in_game=i, country_type="default",
                is_player=i == 1, is_other_player=other, first_player_contact_date=0))
            s.add(datamodel.System(system_id=i, system_id_in_game=i, name=f"S{i}", coordinate_x=i * i, coordinate_y=i, country_id=i))
            s.flush()
            s.add_all(datamodel.CountryData(
                country_id=i, game_state_id=k, date=30 * k, military_power=5.0 * k, military_intel=intel) for k in (1, 2))
            s.add(datamodel.SystemOwnership(system_id=i, start_date_days=0, end_date_days=60, owner_country_id=i))
            s.add(datamodel.War(war_id=i, game_id=game.game_id, name=f"War of {name}", start_date_days=30, participants=[
                datamodel.WarParticipant(country_id=i, is_attacker=True)]))
        s.commit()

    with datamodel.get_db_session("visibility") as s:
        assert [c.country_name for c in utils.known_empires(s)] == ["Player", "Known", "Vague"]
        sparks = [entity_preview._sparks(s, s.get(datamodel.Country, i)) for i in (3, 4)]
        assert [[spark["label"] for spark in of_country] for of_country in sparks] == [["Military power"], []]
    graphs = load_tab("visibility", "Military").decode()
    lines = {trace["name"] for plot in json.loads(graphs)["plots"] for trace in plot["traces"]}
    assert lines == {"Player (1)", "Known (3)"}
    # other players are hidden everywhere
    assert "Other" not in graphs
    assert set(galaxy_payload.build_payload("visibility")["countries"]) == {1, 3, 4}
    client = flask_app.test_client()
    assert [client.get(f"/history/visibility?country={i}").status_code for i in (1, 2, 3)] == [200, 404, 200]
    assert client.get("/history/visibility?part=page&country=2").status_code == 404
    # the Codex lists the wars that have a page
    assert [client.get(f"/history/visibility?war={i}").status_code for i in (1, 2, 3)] == [200, 404, 200]
    codex = client.get("/codex/visibility?kind=war").text
    assert [f"War of {name}" in codex for name in ("Player", "Other", "Known")] == [True, False, True]
    with flask_app.test_request_context(), datamodel.get_db_session("visibility") as s:
        builder = history_ledger.EventTemplateDictBuilder(s, "visibility")
        assert ["href" in builder.get_link(s.get(datamodel.Country, i)) for i in (1, 2, 3)] == [True, False, True]
        # whatever the intel on another player
        assert s.get(datamodel.Country, 2).revealed() == frozenset()
        assert s.get(datamodel.Country, 3).revealed() == {visibility.INTEL, visibility.MILITARY}
    assert json.loads(graphs)["perspectives"] == graph_data.perspective_options("visibility") == []
    monkeypatch.setattr(config.CONFIG, "show_everything", True)
    perspectives = [{"value": 1, "label": "Player (1)"}, {"value": 3, "label": "Known (3)"}, {"value": 4, "label": "Vague (4)"}]
    assert graph_data.perspective_options("visibility") == perspectives
    assert json.loads(load_tab("visibility", "Military"))["perspectives"] == perspectives
    monkeypatch.setattr(config.CONFIG, "show_everything", False)
    monkeypatch.setattr(config.CONFIG, "hide_other_players", False)
    assert "Other" in load_tab("visibility", "Military").decode()
    assert set(galaxy_payload.build_payload("visibility")["countries"]) == {1, 2, 3, 4}
    datamodel.dispose_engines()


@pytest.mark.parametrize("observer, show_everything, can_choose", [
    (False, False, False), (False, True, True), (True, False, True)])
def test_details_of_other_empires_are_only_shown_with_spoilers(tmp_path, monkeypatch, observer, show_everything, can_choose):
    monkeypatch.setattr(config.CONFIG, "base_output_path", tmp_path / "out")
    monkeypatch.setattr(config.CONFIG, "show_everything", show_everything)
    monkeypatch.setattr(config.CONFIG, "tab_layout", {"Research": ["research_output_by_category_graph"], config.MARKET_TAB: []})
    datamodel.dispose_engines()
    seed_graph_game(observer=observer)
    client = flask_app.test_client()
    page = client.get(f"/timeline/?game_name={GAME_ID}&perspective=1").text
    assert ('id="graphs-perspective-control" hidden' in page) is not can_choose
    own, other = (client.get(f"/api/graphs/{GAME_ID}/Research{query}").get_json() for query in ("", "?perspective=1"))
    assert other["perspective"] == (1 if can_choose else None)
    assert bool(other["perspectives"]) is can_choose
    assert (other["plots"] != own["plots"]) is can_choose
    # an empire that nobody can choose
    assert client.get(f"/api/graphs/{GAME_ID}/Research?perspective=999").get_json()["perspective"] is None
    datamodel.dispose_engines()
