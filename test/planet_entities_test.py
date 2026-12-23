"""PlanetProcessor's districts, buildings, deposits and modifiers over a sequence of saves."""

import sqlalchemy

from stellarisdashboard import datamodel
from importer_helpers import import_gamestates, open_session


def _districts(*specs):
    return {i: {"type": t, "level": level} for i, (t, level) in enumerate(specs)}


def _planet(name, districts=(), buildings=(), deposits=(), timed=(), permanent=()):
    return {
        "planet_class": "pc_continental",
        "name": {"key": name},
        "districts": list(districts),
        "buildings_cache": list(buildings),
        "deposits": list(deposits),
        "timed_modifier": {"items": [{"modifier": m, "days": days} for m, days in timed]},
        "planet_modifier": list(permanent),
    }


def _gamestate(date, planets, districts, systems):
    return {
        "date": date,
        "galaxy": {},
        "country": {},
        "galactic_object": {sid: {"planet": pids} for sid, pids in systems.items()},
        "planets": {"planet": planets},
        "districts": districts,
        "buildings": {
            100: {"type": "building_capital"},
            101: {"type": "building_research_lab_1"},
            102: {"type": "building_research_lab_1"},
            103: {"type": "building_foundry_1"},
        },
        "deposit": {
            200: {"type": "d_energy_1"},
            201: {"type": "d_minerals_2"},
            202: {"type": "d_minerals_2"},
        },
    }


# planet 2 is listed in two systems; planet 3 is colonized in the second save
SAVES = [
    _gamestate(
        "2300.01.01",
        {
            1: _planet(
                "One",
                districts=[0, 1],
                buildings=[100],
                deposits=[200],
                timed=[("m_a", 100)],
                permanent=["pm_x"],
            ),
            2: _planet("Two", districts=[2], timed=[("m_b", 50)]),
        },
        _districts(("district_city", 2), ("district_generator", 1), ("district_mining", 1)),
        {10: [1, 2], 11: [2]},
    ),
    _gamestate(
        "2300.02.01",
        {
            # generator removed, city grows, farming new; a lab added
            1: _planet(
                "One",
                districts=[0, 3],
                buildings=[100, 101],
                deposits=[200],
                timed=[("m_a", 70)],
                permanent=["pm_x"],
            ),
            # m_b removed
            2: _planet("Two", districts=[2]),
            3: _planet("Three", districts=[4], deposits=[201, 202], timed=[("m_c", 30)]),
        },
        _districts(
            ("district_city", 3),
            ("district_generator", 1),
            ("district_mining", 1),
            ("district_farming", 2),
            ("district_city", 1),
        ),
        {10: [1, 2], 11: [2, 3]},
    ),
    _gamestate(
        "2300.03.01",
        {
            # m_a removed and m_d new on the same planet; the lab count doubles
            1: _planet(
                "One",
                districts=[0, 3],
                buildings=[100, 101, 102],
                deposits=[],
                timed=[("m_d", 10)],
                permanent=["pm_x"],
            ),
            2: _planet("Two", districts=[2], buildings=[103], timed=[("m_b", 20)]),
            # m_c removed
            3: _planet("Three", districts=[4], deposits=[201]),
        },
        _districts(
            ("district_city", 3),
            ("district_generator", 1),
            ("district_mining", 2),
            ("district_farming", 2),
            ("district_city", 1),
        ),
        {10: [1, 2], 11: [2, 3]},
    ),
]

EXPECTED = {
    "districts": [
        (1, "district_city", 3),
        (1, "district_farming", 2),
        (1, "district_generator", 0),
        (2, "district_mining", 2),
        (3, "district_city", 1),
    ],
    "buildings": [
        (1, "building_capital", 1),
        (1, "building_research_lab_1", 2),
        (2, "building_foundry_1", 1),
    ],
    "deposits": [
        (1, "d_energy_1", 0),
        (3, "d_minerals_2", 1),
    ],
    "modifiers": [  # with the date they run out, 2300.03.01 is day 36060
        (1, "m_d", 36070),
        (1, "pm_x", None),
        (2, "m_b", 36080),
    ],
}

_ENTITY_TABLES = {
    "districts": (datamodel.PlanetDistrict, datamodel.PlanetDistrict.count),
    "buildings": (datamodel.PlanetBuilding, datamodel.PlanetBuilding.count),
    "deposits": (datamodel.PlanetDeposit, datamodel.PlanetDeposit.count),
    "modifiers": (datamodel.PlanetModifier, datamodel.PlanetModifier.expiry_date),
}


def _stored_rows(session, model, value_column):
    statement = (
        sqlalchemy.select(
            datamodel.Planet.planet_id_in_game, datamodel.SharedDescription.text, value_column
        )
        .join(datamodel.Planet, model.planet_id == datamodel.Planet.planet_id)
        .join(datamodel.SharedDescription)
    )
    return sorted((tuple(row) for row in session.execute(statement)), key=repr)


def test_planet_entities_over_three_saves(tmp_path):
    db = tmp_path / "planets.db"
    outcomes = import_gamestates(db, SAVES, game_id="g")
    assert all(o["imported"] for o in outcomes)

    with open_session(db) as session:
        planet_ids = {p.planet_id_in_game for p in session.query(datamodel.Planet)}
        assert planet_ids == {1, 2, 3}
        for attribute, (model, value_column) in _ENTITY_TABLES.items():
            assert _stored_rows(session, model, value_column) == sorted(EXPECTED[attribute], key=repr)
