"""The rules of visibility.py for every combination of their inputs, and where the pages apply them differently."""
import datetime
import itertools
import json
import sqlite3

import pytest

from stellarisdashboard import config, datamodel, visibility
from stellarisdashboard.dashboard_app import entity_preview, flask_app, galaxy_payload, graph_data, history_ledger, utils, visualization_data
from game_db import write_session
from graph_game import DATES, GAME_ID, load_tab, seed_graph_game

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
        game = datamodel.Game(game_name="visibility", player_country_name="Player", db_galaxy_template="medium",
                              db_galaxy_shape="elliptical", db_difficulty="ensign", db_last_updated=datetime.datetime(2300, 1, 1))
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
            s.add(datamodel.War(war_id=i, game_id=game.game_id, name=f"War of {name}", start_date_days=30, participants=[
                datamodel.WarParticipant(country_id=i, is_attacker=True)]))
        s.commit()

    with datamodel.get_db_session("visibility") as s:
        assert [c.country_name for c in utils.known_empires(s)] == ["Player", "Pact"]
        # a pact reveals the military strength, but in the graphs not without an attitude
        assert [spark["label"] for spark in entity_preview._sparks(s, s.get(datamodel.Country, 3))] == ["Military power"]
    graphs = load_tab("visibility", "Military").decode()
    assert "Pact" not in json.dumps(json.loads(graphs)["plots"])
    # other players are hidden everywhere
    assert "Other" not in graphs
    assert set(galaxy_payload.build_payload("visibility")["countries"]) == {1, 3}
    client = flask_app.test_client()
    assert [client.get(f"/history/visibility?country={i}").status_code for i in (1, 2, 3)] == [200, 404, 200]
    assert client.get("/history/visibility?part=page&country=2").status_code == 404
    # the Codex lists the wars that have a page
    assert [client.get(f"/history/visibility?war={i}").status_code for i in (1, 2, 3)] == [200, 404, 200]
    codex = client.get("/codex/visibility?kind=war").text
    assert [f"War of {name}" in codex for name in ("Player", "Other", "Pact")] == [True, False, True]
    with flask_app.test_request_context(), datamodel.get_db_session("visibility") as s:
        builder = history_ledger.EventTemplateDictBuilder(s, "visibility")
        assert ["href" in builder.get_link(s.get(datamodel.Country, i)) for i in (1, 2, 3)] == [True, False, True]
    assert json.loads(graphs)["perspectives"] == graph_data.perspective_options("visibility") == []
    monkeypatch.setattr(config.CONFIG, "show_everything", True)
    perspectives = [{"value": 1, "label": "Player (1)"}, {"value": 3, "label": "Pact (3)"}]
    assert graph_data.perspective_options("visibility") == perspectives
    assert json.loads(load_tab("visibility", "Military"))["perspectives"] == perspectives
    monkeypatch.setattr(config.CONFIG, "show_everything", False)
    monkeypatch.setattr(config.CONFIG, "hide_other_players", False)
    assert "Other" in load_tab("visibility", "Military").decode()
    assert set(galaxy_payload.build_payload("visibility")["countries"]) == {1, 2, 3}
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


def test_the_perspective_shows_what_the_relation_reveals(tmp_path, monkeypatch):
    """Per date: the relation of the Friendly Federation to the player gets better during the game."""
    monkeypatch.setattr(config.CONFIG, "base_output_path", tmp_path / "out")
    monkeypatch.setattr(config.CONFIG, "show_everything", False)
    monkeypatch.setattr(config.CONFIG, "tab_layout", {"All": list(visualization_data.PLOT_SPECIFICATIONS), config.MARKET_TAB: []})
    datamodel.dispose_engines()
    seed_graph_game()

    attitudes = [None, "unknown", "neutral", "neutral", "cordial", "cordial", "protective", "protective", *["friendly"] * 4]
    db = sqlite3.connect(config.CONFIG.db_path / f"{GAME_ID}.db")
    for date, attitude in zip(DATES, attitudes):
        db.execute(
            "UPDATE country_data SET attitude_towards_player = ?, has_sensor_link_with_player = 0 WHERE date = ?"
            " AND country_id = (SELECT country_id FROM country WHERE country_id_in_game = 1)", (attitude, date))
    db.commit()
    db.close()

    def first_dates(perspective):
        plots = {}
        for tab in ("All", config.MARKET_TAB):
            plots.update({p["id"]: p["x"][0] for p in json.loads(load_tab(GAME_ID, tab, perspective))["plots"]})
        kinds = {vd_type: set() for vd_type in ("PopStatsPlot", "BudgetByItem", "MarketPrice", "ScienceByField", "FleetComposition")}
        for tab in ("All", config.MARKET_TAB):
            for spec in graph_data.tab_specs(tab):
                if graph_data.is_perspective_plot(spec) and spec.plot_id in plots:
                    kinds[type(spec.source).__name__].add(plots[spec.plot_id])
        return {kind: min(dates) for kind, dates in kinds.items()}

    expected = dict(PopStatsPlot=2, BudgetByItem=4, MarketPrice=4, ScienceByField=6, FleetComposition=8)
    assert first_dates(1) == {kind: DATES[k] for kind, k in expected.items()}
    assert set(first_dates(None).values()) == {0}  # the player
    monkeypatch.setattr(config.CONFIG, "show_everything", True)
    assert set(first_dates(1).values()) == {0}
    datamodel.dispose_engines()
