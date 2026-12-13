import copy

from stellarisdashboard import datamodel
from test.importer_helpers import import_gamestate_dict, open_session

ARKSHIP_PLANET_CLASS = "pc_ark"
ARKSHIP_ID = -1 - 1  # colony_id=1 -> -1 - 1 = -2

# Minimal 4.5 gamestate with one real planet (colony 0) and one nomad arkship colony (colony 1)
GAMESTATE = {
    "date": "2300.01.01",
    "galactic_object": {10: {"planet": [3]}, 11: {}},
    "planets": {
        "planet": {
            3: {"planet_class": "pc_continental", "name": {"key": "Earth"}, "colony": 0}
        }
    },
    "colony": {
        0: {"carrier": {"type": "planet", "reference": 3}, "stability": 50.0},
        1: {
            "carrier": {"type": "ship", "reference": 12},
            "stability": 61.5,
            "free_amenities": 2.0,
            "free_housing": 3.0,
        },
    },
    "ships": {
        12: {"fleet": 20, "coordinate": {"origin": 11, "x": 1.0, "y": 2.0}, "colonize_date": "2250.03.04"}
    },
    "fleet": {20: {"name": {"key": "Ark One"}, "ships": [12]}},
    "species_db": {0: {"name": {"key": "Nomad"}, "class": "HUM"}},
    "country": {0: {"type": "default", "name": {"key": "Nomads"}, "owned_planets": [0, 1], "capital": 1}},
    "player": [{"name": "p", "country": 0}],
    "pop_groups": {
        100: {
            "planet": 1,
            "size": 10,
            "happiness": 0.5,
            "crime": 1.0,
            "power": 2.0,
            "key": {"species": 0, "category": "worker"},
        },
    },
}


def _planets_by_id(session):
    return {p.planet_id_in_game: p for p in session.query(datamodel.Planet).all()}


def _arkship_rows(session):
    return session.query(datamodel.Planet).filter(datamodel.Planet.planet_id_in_game < 0).all()


def _capital_relocations(session):
    return (
        session.query(datamodel.HistoricalEvent)
        .filter_by(event_type=datamodel.HistoricalEventType.capital_relocation)
        .all()
    )


def test_arkship_planet_created_and_updated_not_duplicated(tmp_path):
    db = tmp_path / "arkship.db"
    import_gamestate_dict(db, GAMESTATE, game_id="arkship_test")
    with open_session(db) as session:
        planets = _planets_by_id(session)
        assert set(planets) == {3, ARKSHIP_ID}
        ark = planets[ARKSHIP_ID]
        assert ark.planet_class == ARKSHIP_PLANET_CLASS
        assert ark.system.system_id_in_game == 11
        assert ark.colonized_date == datamodel.date_to_days("2250.03.04")
        assert ark.planet_name == '{"key": "Ark One"}'
        assert planets[3].system is not None

    second = copy.deepcopy(GAMESTATE)
    second["date"] = "2300.02.01"
    second["fleet"][20]["name"] = {"key": "Ark Prime"}
    import_gamestate_dict(db, second, game_id="arkship_test")
    with open_session(db) as session:
        rows = _arkship_rows(session)
        assert len(rows) == 1
        assert rows[0].planet_name == '{"key": "Ark Prime"}'
        assert session.query(datamodel.Planet).count() == 2


def test_arkship_system_follows_ship_and_is_kept_in_transit(tmp_path):
    db = tmp_path / "arkship.db"
    import_gamestate_dict(db, GAMESTATE, game_id="arkship_test")

    moved = copy.deepcopy(GAMESTATE)
    moved["date"] = "2300.02.01"
    moved["ships"][12]["coordinate"]["origin"] = 10
    import_gamestate_dict(db, moved, game_id="arkship_test")
    with open_session(db) as session:
        assert _planets_by_id(session)[ARKSHIP_ID].system.system_id_in_game == 10

    # origin is not a system while in transit, or the ship / coordinate is missing or odd
    day = 1
    for odd in (4294967295, 999, "x"):
        day += 1
        step = copy.deepcopy(moved)
        step["date"] = f"2300.03.{day:02d}"
        step["ships"][12]["coordinate"]["origin"] = odd
        import_gamestate_dict(db, step, game_id="arkship_test")
        with open_session(db) as session:
            assert _planets_by_id(session)[ARKSHIP_ID].system.system_id_in_game == 10

    for odd in ({}, "x", {12: "x"}):
        day += 1
        broken = copy.deepcopy(moved)
        broken["date"] = f"2300.04.{day:02d}"
        if isinstance(odd, dict) and 12 in odd:
            broken["ships"] = odd
        elif isinstance(odd, dict):
            broken["ships"][12].pop("coordinate")
        else:
            broken["ships"][12]["coordinate"] = odd
        import_gamestate_dict(db, broken, game_id="arkship_test")
        with open_session(db) as session:
            assert _planets_by_id(session)[ARKSHIP_ID].system.system_id_in_game == 10


def test_arkship_without_known_system_has_none(tmp_path):
    db = tmp_path / "arkship.db"
    gamestate = copy.deepcopy(GAMESTATE)
    gamestate["ships"] = {}
    import_gamestate_dict(db, gamestate, game_id="arkship_test")
    with open_session(db) as session:
        ark = _planets_by_id(session)[ARKSHIP_ID]
        assert ark.system is None
        assert ark.colonized_date is None


def test_arkship_pseudo_planet_is_dropped_with_its_colony(tmp_path):
    db = tmp_path / "arkship.db"
    import_gamestate_dict(db, GAMESTATE, game_id="arkship_test")
    gone = copy.deepcopy(GAMESTATE)
    gone["date"] = "2300.02.01"
    del gone["colony"][1]
    import_gamestate_dict(db, gone, game_id="arkship_test")
    with open_session(db) as session:
        # the old row is kept for history, and left alone
        assert _planets_by_id(session)[ARKSHIP_ID].planet_class == ARKSHIP_PLANET_CLASS


def test_arkship_is_capital_without_spurious_relocations(tmp_path):
    db = tmp_path / "arkship.db"
    for date in ("2300.01.01", "2300.02.01", "2300.03.01"):
        gs = copy.deepcopy(GAMESTATE)
        gs["date"] = date
        import_gamestate_dict(db, gs, game_id="arkship_test")
    with open_session(db) as session:
        country = session.query(datamodel.Country).filter_by(country_id_in_game=0).one()
        assert country.capital is _planets_by_id(session)[ARKSHIP_ID]
        assert _capital_relocations(session) == []


def test_relocating_capital_to_arkship_adds_one_event_in_the_ships_system(tmp_path):
    db = tmp_path / "arkship.db"
    first = copy.deepcopy(GAMESTATE)
    first["country"][0]["capital"] = 0  # colony 0 -> planet 3
    import_gamestate_dict(db, first, game_id="arkship_test")

    for date in ("2300.02.01", "2300.03.01"):
        second = copy.deepcopy(GAMESTATE)
        second["date"] = date
        second["country"][0]["capital"] = 1  # colony 1 -> arkship
        import_gamestate_dict(db, second, game_id="arkship_test")

    with open_session(db) as session:
        events = _capital_relocations(session)
        assert len(events) == 1
        assert events[0].planet is _planets_by_id(session)[ARKSHIP_ID]
        assert events[0].system.system_id_in_game == 11


def test_arkship_planet_stats(tmp_path):
    db = tmp_path / "arkship.db"
    import_gamestate_dict(db, GAMESTATE, game_id="arkship_test")
    with open_session(db) as session:
        (stats,) = session.query(datamodel.PlanetStats).all()
        assert stats.planet is _planets_by_id(session)[ARKSHIP_ID]
        assert stats.pop_count == 10
        assert stats.stability == 61.5
        assert stats.free_amenities == 2.0
        assert stats.free_housing == 3.0
