"""Espionage and intel in the importer: operations, spy networks, assets, reports, and what the player gets to know."""
import contextlib
import sqlite3

import pytest

from stellarisdashboard.datamodel import date_to_days
from importer_helpers import import_gamestate_dict, import_gamestates

PLAYER, RIVAL, THIRD, STRANGER = 1, 2, 3, 4
NETWORK, OPERATION, ASSET, SPY = 10, 100, 1000, 50
CHAPTERS = {"operation_quick": 1, "operation_long": 3}


def _gamestate(date, *, intel=(), operations=None, networks=None, assets=None, relations=(), **country_data):
    """:param intel: (country, intel, *(category, level, end date of a report)) of the player's intel
    :param relations: (country, other country, name of the relation)"""
    countries = {
        cid: {"type": "default", "name": {"key": f"C{cid}"}, "relations_manager": {"relation": []}}
        for cid in (PLAYER, RIVAL, THIRD, STRANGER)
    }
    met = [(RIVAL, PLAYER, "communications"), (THIRD, PLAYER, "communications")]
    by_pair = {}
    for country, other, relation in (*met, *relations):
        by_pair.setdefault((country, other), {"country": other})[relation] = True
    for (country, _other), relation in by_pair.items():
        countries[country]["relations_manager"]["relation"].append(relation)
    countries[PLAYER]["owned_leaders"] = [SPY]
    countries[PLAYER]["intel_manager"] = {
        "intel": [
            [country, {"intel": value, "stale_intel": {}, "reports": [
                {"category": category, "level": level, "end_date": end} for category, level, end in reports]}]
            for country, value, *reports in intel
        ]
    }
    for cid, data in country_data.items():
        countries[int(cid[1:])].update(data)
    return {
        "date": date,
        "player": [{"name": "p", "country": PLAYER}],
        "country": countries,
        "leaders": {SPY: {"name": {"full_names": {"key": "Spy"}}, "class": "official", "country": PLAYER, "age": 40}},
        "spy_networks": networks if networks is not None else {NETWORK: _network(100)},
        "espionage_operations": {"operations": operations or {}},
        "espionage_assets": assets or {},
    }


def _network(power, owner=PLAYER, target=RIVAL, leader=SPY, **fields):
    return {"owner": owner, "target": target, "leader": leader, "power": power, "formed": "2300.01.05", **fields}


def _operation(kind="operation_long", rolls=("2300.02.01",), completed=(), network=NETWORK, **fields):
    return {
        "type": kind, "spy_network": network, "target": {"type": "country", "id": RIVAL},
        "log": [{"date": date, "info": 3} for date in rolls],
        "completed": [{"date": date} for date in completed], **fields,
    }


@pytest.fixture
def run(tmp_path):
    """Imports the gamestates, and returns a function that queries the database."""
    db = tmp_path / "game.db"

    def do_import(*gamestates):
        import_gamestates(db, gamestates, operation_chapters=CHAPTERS)

        def query(sql):
            with contextlib.closing(sqlite3.connect(db)) as con:
                return con.execute(sql).fetchall()

        return query

    return do_import


EVENTS = """
    SELECT e.start_date_days, e.end_date_days, d.text, e.event_is_known_to_player FROM historical_event e
    LEFT JOIN shared_description d USING (description_id) WHERE e.event_type = '%s'
    ORDER BY e.start_date_days, e.historical_event_id
"""
OPERATIONS = "SELECT state, start_date_days, end_date_days, progress FROM storyline WHERE storyline_type = 'espionage_operation'"


def _day(date):
    return date_to_days(date)


def test_an_operation_is_a_chain_of_chapters(run):
    query = run(
        _gamestate("2300.03.01", operations={OPERATION: _operation()}),
        _gamestate("2300.05.01", operations={OPERATION: _operation(completed=["2300.04.10"])}),
        _gamestate("2300.06.01", operations={OPERATION: _operation(completed=["2300.04.10", "garbage", "2300.05.20"])}),
    )
    assert query(OPERATIONS) == [("active", _day("2300.02.01"), None, pytest.approx(2 / 3))]
    assert query(EVENTS % "espionage_operation") == [(_day("2300.02.01"), None, "operation_long", 1)]
    assert query(EVENTS % "espionage_operation_chapter") == [
        (_day("2300.04.10"), None, "operation_long|1", 1),
        (_day("2300.05.20"), None, "operation_long|2", 1),
    ]
    assert query("SELECT DISTINCT country_id, target_country_id, leader_id FROM historical_event"
                 " WHERE event_type LIKE 'espionage%'") == [(1, 2, 1)]


@pytest.mark.parametrize("before, after, next_date, outcome", [
    (1000, 700, "2300.04.01", "completed"),  # a success costs infiltration
    (1000, 1010, "2300.04.01", "abandoned"),
    (1000, 1010, "2300.09.01", "ended"),  # the network can have regained the price
    (1000, 700, "2300.09.01", "ended"),  # so much can be lost without an envoy, too
    (1000, 300, "2300.09.01", "completed"),
    (1000, 905, "2300.04.01", "abandoned"),  # the envoy left, and the network decayed by a level
    (1000, 0, "2300.04.01", "abandoned"),  # the network is gone
])
def test_the_infiltration_tells_how_an_operation_ended(run, before, after, next_date, outcome):
    query = run(
        _gamestate("2300.03.01", networks={NETWORK: _network(before)}, operations={OPERATION: _operation(completed=["2300.02.20", "2300.02.25"])}),
        _gamestate(next_date, networks={NETWORK: _network(after, leader=SPY if after else None)}),
    )
    end = _day(next_date) - 1
    assert query(OPERATIONS) == [(outcome, _day("2300.02.01"), end, pytest.approx(1 if outcome == "completed" else 2 / 3))]
    assert query(EVENTS % "espionage_operation")[0][1] == end
    # the last chapter is not in any save
    chapters = [text for _start, _end, text, _known in query(EVENTS % "espionage_operation_chapter")]
    assert chapters == ["operation_long|1", "operation_long|2", *(["operation_long|3"] if outcome == "completed" else [])]


@pytest.mark.parametrize("kind", ["operation_long", "operation_modded"])
def test_a_running_operation_is_not_finished_by_a_loss_of_infiltration(run, kind):
    """The loss is the price of the one before it, or the decay without an envoy."""
    query = run(
        _gamestate("2300.03.01", networks={NETWORK: _network(1000)}, operations={OPERATION: _operation()}),
        _gamestate("2300.04.01", networks={NETWORK: _network(700)}, operations={OPERATION + 1: _operation(kind, ["2300.03.20"], ["2300.03.25"])}),
        _gamestate("2300.05.01", networks={NETWORK: _network(620, leader=None)},
                   operations={OPERATION + 1: _operation(kind, ["2300.03.20"], ["2300.03.25", "2300.04.20"])}),
    )
    assert [row[:3] for row in query(OPERATIONS)] == [
        ("completed", _day("2300.02.01"), _day("2300.04.01") - 1), ("active", _day("2300.03.20"), None)]


@pytest.mark.parametrize("chapters", [None, 0])
def test_an_operation_with_an_unknown_number_of_chapters(tmp_path, chapters):
    """It is finished by a chapter that costs infiltration."""
    db = tmp_path / "game.db"
    import_gamestates(db, [
        _gamestate("2300.03.01", networks={NETWORK: _network(1000)}, operations={OPERATION: _operation("operation_modded")}),
        _gamestate("2300.04.01", networks={NETWORK: _network(700)},
                   operations={OPERATION: _operation("operation_modded", completed=["2300.03.20"])}),
    ], operation_chapters={} if chapters is None else {"operation_modded": chapters})
    with contextlib.closing(sqlite3.connect(db)) as con:
        assert con.execute(OPERATIONS).fetchall() == [("completed", _day("2300.02.01"), _day("2300.03.20"), 1.0)]


def test_dates_that_are_not_set(run):
    query = run(_gamestate("2300.03.01", networks={NETWORK: _network(5, formed="1.01.01")},
                           operations={OPERATION: _operation(rolls=["1.01.01"], completed=["1.01.01"])}))
    today = _day("2300.03.01")
    assert query("SELECT start_date_days FROM spy_network") == [(today,)]
    assert query(OPERATIONS) == [("active", today, None, 0.0)]


def test_a_finished_operation_can_remain_in_the_save(run):
    done = {OPERATION: _operation("operation_quick", completed=["2300.02.20"])}
    query = run(*(_gamestate(date, operations=done) for date in ("2300.03.01", "2300.04.01")), _gamestate("2300.05.01"))
    assert query(OPERATIONS) == [("completed", _day("2300.02.01"), _day("2300.02.20"), 1.0)]
    assert query(EVENTS % "espionage_operation_chapter") == []  # its only chapter is the operation


def test_spy_networks(run):
    unused = {11: _network(0, target=THIRD, leader=None)}
    query = run(
        _gamestate("2300.02.01", networks={NETWORK: _network(5), **unused}),
        _gamestate("2300.03.01", networks={NETWORK: _network(15), **unused}),
        _gamestate("2300.04.01", networks={NETWORK: _network(0, leader=None), **unused}),
        _gamestate("2300.05.01", networks={NETWORK: _network(5), **unused}),
    )
    assert query("SELECT infiltration, start_date_days, end_date_days, leader_id FROM spy_network") == [
        (0, _day("2300.01.05"), _day("2300.04.01") - 1, None),
        (1, _day("2300.05.01"), None, 1),  # it was formed again
    ]
    assert query(EVENTS % "spy_network") == [
        (_day("2300.01.05"), _day("2300.04.01") - 1, None, 1), (_day("2300.05.01"), None, None, 1)]
    assert query(f"SELECT infiltration FROM country_data WHERE country_id = {RIVAL} ORDER BY date") == [(1,), (2,), (None,), (1,)]


def test_assets(run):
    assets = {ASSET: {"type": "asset_a", "name": {"full_names": {"key": "Agent"}}}, ASSET + 1: {"type": "asset_b"}}
    waiting = {NETWORK: _network(50, stored_assets=[ASSET, ASSET + 1])}
    query = run(
        _gamestate("2300.02.01", networks=waiting, assets=assets),
        _gamestate("2300.03.01", networks={NETWORK: _network(50, stored_assets=[ASSET])}, assets=assets,
                   operations={OPERATION: _operation(assigned_assets=[ASSET + 1])}),
    )
    rows = "SELECT asset_type, name IS NULL, country_id, target_country_id, end_date_days, operation_id FROM espionage_asset"
    assert query(rows) == [("asset_a", 0, PLAYER, RIVAL, None, None), ("asset_b", 1, PLAYER, RIVAL, None, 1)]
    run(_gamestate("2300.04.01", networks={NETWORK: _network(50, stored_assets=[ASSET])}, assets=assets))
    end = _day("2300.04.01") - 1
    assert query(rows) == [("asset_a", 0, PLAYER, RIVAL, None, None), ("asset_b", 1, PLAYER, RIVAL, end, None)]
    assert [(start, end) for start, end, _text, _known in query(EVENTS % "espionage_asset")] == [
        (_day("2300.02.01"), None), (_day("2300.02.01"), end)]


def test_the_intel_of_every_date_is_kept(run):
    report = ("economy", 3, "2300.02.15")
    query = run(
        _gamestate("2300.02.01", intel=[(RIVAL, 45, report, report), (STRANGER, 80)]),
        _gamestate("2300.03.01", intel=[(RIVAL, 45, report), (THIRD, 100)], c2={"overlord": PLAYER}),
    )
    levels = "government_intel, diplomacy_intel, economy_intel, technology_intel, military_intel"
    rows = query(f"SELECT country_id, intel, {levels}, is_subject_of_player FROM country_data ORDER BY date, country_id")
    assert rows == [
        (PLAYER, None, 4, 4, 4, 4, 4, 0),
        (RIVAL, 45, 2, 1, 3, 1, 1, 0),
        (THIRD, None, 0, 0, 0, 0, 0, 0),
        (STRANGER, None, 0, 0, 0, 0, 0, 0),  # not met
        (PLAYER, None, 4, 4, 4, 4, 4, 0),
        (RIVAL, 45, 2, 1, 1, 1, 1, 1),
        (THIRD, 100, 4, 4, 4, 4, 4, 0),
        (STRANGER, None, 0, 0, 0, 0, 0, 0),
    ]
    assert query(EVENTS % "intel_report") == [(_day("2300.02.01"), _day("2300.02.15"), "economy|3", 1)]


def test_the_player_only_learns_of_their_own_espionage(run):
    """Neither of the operations of others against the player, nor with full intel."""
    networks = {
        NETWORK: _network(50),
        11: _network(50, owner=RIVAL, target=PLAYER, leader=None, stored_assets=[ASSET]),
        12: _network(50, owner=RIVAL, target=THIRD, leader=None),
    }
    query = run(_gamestate(
        "2300.03.01", networks=networks, intel=[(RIVAL, 100)], assets={ASSET: {"type": "asset_a"}},
        operations={
            OPERATION: _operation(completed=["2300.02.10"]),
            OPERATION + 1: _operation(completed=["2300.02.10"], network=11),
            OPERATION + 2: _operation(completed=["2300.02.10"], network=12),
        },
    ))
    known = query("SELECT event_type, country_id, event_is_known_to_player, COUNT(*) FROM historical_event"
                  " WHERE event_type LIKE 'espionage%' OR event_type = 'spy_network' GROUP BY 1, 2, 3 ORDER BY 1, 2")
    assert known == [
        ("espionage_asset", RIVAL, 0, 1),
        ("espionage_operation", PLAYER, 1, 1),
        ("espionage_operation", RIVAL, 0, 2),
        ("espionage_operation_chapter", PLAYER, 1, 1),
        ("espionage_operation_chapter", RIVAL, 0, 2),
        ("spy_network", PLAYER, 1, 1),
        ("spy_network", RIVAL, 0, 2),
    ]


def test_a_pact_becomes_known_with_the_intel(run):
    pact = (RIVAL, THIRD, "defensive_pact")
    known = "SELECT event_is_known_to_player, end_date_days FROM historical_event WHERE event_type = 'defensive_pact'"
    query = run(
        _gamestate("2300.01.01", relations=[pact], intel=[(RIVAL, 49)]), _gamestate("2300.02.01", relations=[pact], intel=[(RIVAL, 49)]))
    assert query(known) and {row[0] for row in query(known)} == {0}
    run(_gamestate("2300.03.01", relations=[pact], intel=[(RIVAL, 50)]))
    assert {row[0] for row in query(known)} == {1}
    # what they know, they remember
    run(_gamestate("2300.04.01", intel=[(RIVAL, 10)]))
    assert {row[0] for row in query(known)} == {1} and None not in {row[1] for row in query(known)}


def test_a_pact_becomes_known_with_the_contact(run):
    pact = (RIVAL, STRANGER, "defensive_pact")
    known = "SELECT DISTINCT event_is_known_to_player FROM historical_event WHERE event_type = 'defensive_pact'"
    query = run(*(_gamestate(date, relations=[pact], intel=[(RIVAL, 60)]) for date in ("2300.01.01", "2300.02.01")))
    assert query(known) == [(0,)]
    run(_gamestate("2300.03.01", relations=[pact, (STRANGER, PLAYER, "communications")], intel=[(RIVAL, 60), (STRANGER, 0)]))
    assert query(known) == [(1,)]


def test_commanders_and_governors_become_known_with_the_intel(run):
    def gamestate(date, intel):
        gs = _gamestate(date, intel=[(RIVAL, intel)])
        gs["leaders"] |= {
            leader: {"name": {"full_names": {"key": "L"}}, "class": kind, "country": RIVAL, "age": 40}
            for leader, kind in ((51, "commander"), (52, "scientist"), (53, "official"))}
        gs["country"][RIVAL] |= {
            "owned_leaders": [51, 52, 53], "fleets_manager": {"owned_fleets": [{"fleet": 200}, {"fleet": 201}]}, "sectors": {"owned": [7]}}
        gs["fleet"] = {200: {"name": {"key": "F"}, "ships": [20]}, 201: {"name": {"key": "Sci"}, "ships": [21]}}
        gs["ships"] = {20: {"fleet": 200, "leader": 51, "ship_design_implementation": {"design": 5}},
                       21: {"fleet": 201, "leader": 52, "ship_design_implementation": {"design": 6}}}
        gs["ship_design"] = {5: {"growth_stages": [{"ship_size": "corvette"}]}, 6: {"growth_stages": [{"ship_size": "science"}]}}
        gs["galactic_object"] = {0: {"coordinate": {"x": 1, "y": 2}, "star_class": "sc_g", "name": {"key": "Sys"}, "planet": [2]}}
        gs["planets"] = {"planet": {2: {"name": {"key": "P"}, "planet_class": "pc_ocean", "governor": 53}}}
        gs["sectors"] = {7: {"name": {"key": "Sector"}, "local_capital": 2, "systems": [0]}}
        return gs

    known = ("SELECT event_type, is_civilian_fleet, event_is_known_to_player FROM historical_event LEFT JOIN fleet USING (fleet_id)"
             " WHERE event_type IN ('fleet_command', 'governed_sector') ORDER BY 1, 2")
    query = run(gamestate("2300.01.01", 30), gamestate("2300.02.01", 30))
    assert query(known) == [("fleet_command", 0, 0), ("fleet_command", 1, 0), ("governed_sector", None, 0)]
    run(gamestate("2300.03.01", 60))
    assert query(known) == [("fleet_command", 0, 1), ("fleet_command", 1, 0), ("governed_sector", None, 1)]


def test_an_import_continued_from_the_database_gives_the_same_result(tmp_path):
    assets = {ASSET: {"type": "asset_a"}}
    stored = dict(stored_assets=[ASSET])
    pact = [(RIVAL, THIRD, "defensive_pact")]
    gamestates = [
        _gamestate("2300.02.01", networks={NETWORK: _network(900, **stored)}, assets=assets, operations={OPERATION: _operation()},
                   intel=[(RIVAL, 20, ("military", 2, "2300.06.01"))], relations=pact),
        _gamestate("2300.03.01", networks={NETWORK: _network(1000, **stored)}, assets=assets,
                   operations={OPERATION: _operation(completed=["2300.02.10", "2300.02.20"])},
                   intel=[(RIVAL, 20, ("military", 2, "2300.06.01"))], relations=pact),
        _gamestate("2300.04.01", networks={NETWORK: _network(700)}, intel=[(RIVAL, 60)], relations=pact),
        _gamestate("2300.05.01", networks={NETWORK: _network(0, leader=None)}, intel=[(RIVAL, 60)]),
        _gamestate("2300.06.01", networks={NETWORK: _network(5)}, intel=[(RIVAL, 10)]),
    ]
    import_gamestates(tmp_path / "continuous.db", gamestates, operation_chapters=CHAPTERS)
    for gamestate in gamestates:
        import_gamestate_dict(tmp_path / "continued.db", gamestate, operation_chapters=CHAPTERS)

    def content(name):
        with contextlib.closing(sqlite3.connect(tmp_path / name)) as con:
            con.execute("UPDATE game SET db_last_updated = NULL")
            return list(con.iterdump())

    assert content("continuous.db") == content("continued.db")
    assert any("'completed'" in line and "'espionage_operation'" in line for line in content("continued.db"))
