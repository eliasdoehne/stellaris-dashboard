"""The galaxy map payload, its ownership resolver, and the endpoint."""
import datetime
import json
import math

import pytest

from stellarisdashboard import config, datamodel, serving_cache, visibility
from stellarisdashboard.dashboard_app import flask_app, galaxy_payload, system_payload
from game_db import write_session

GAME = "galaxy_game"
N_SYSTEMS = 14
GAMESTATE_DATES = [0, 100, 250, 400, 800]


@pytest.fixture(autouse=True)
def isolated_env(tmp_path, monkeypatch):
    monkeypatch.setattr(config.CONFIG, "base_output_path", tmp_path / "out")
    monkeypatch.setattr(config.CONFIG, "show_everything", False)
    monkeypatch.setattr(config.CONFIG, "hide_other_players", True)
    datamodel.dispose_engines()
    serving_cache.clear_all()
    yield
    datamodel.dispose_engines()
    serving_cache.clear_all()


def _seed(game_id=GAME, observer=False):
    """A ring of systems with every ownership quirk: open starts/ends (0 and null), gaps, the
    current country as a fallback, a system without history, and a country that is not shown."""
    with write_session(game_id) as session:
        game = datamodel.Game(
            game_name=game_id,
            player_country_name="Observer Mode" if observer else "Player",
            db_galaxy_template="medium",
            db_galaxy_shape="elliptical",
            db_difficulty="ensign",
            db_last_updated=datetime.datetime(2300, 1, 1),
        )
        session.add(game)
        session.flush()
        for d in GAMESTATE_DATES:
            session.add(datamodel.GameState(date=d, game_id=game.game_id))
        countries = []
        for idx, (name, player, contact) in enumerate(
            [("A", not observer, None), ("B", False, 10), ("C", False, None)]  # C was never met
        ):
            c = datamodel.Country(
                game_id=game.game_id,
                country_name=json.dumps({"key": name}),
                country_id_in_game=idx + 7,
                country_type="default",
                is_player=player,
                is_other_player=False,
                first_player_contact_date=contact,
            )
            session.add(c)
            countries.append(c)
        session.flush()
        a, b, c = countries
        systems = []
        for i in range(N_SYSTEMS):
            angle = 2 * math.pi * i / N_SYSTEMS
            radius = 100 + 30 * (i % 3)
            systems.append(
                datamodel.System(
                    game_id=game.game_id,
                    name=json.dumps({"key": f"Sys{i}"}),
                    system_id_in_game=1000 + 3 * i,
                    coordinate_x=radius * math.cos(angle),
                    coordinate_y=radius * math.sin(angle),
                )
            )
        session.add_all(systems)
        session.flush()
        for s, t in zip(systems, systems[1:] + systems[:1]):
            session.add(datamodel.HyperLane(system_one_id=s.system_id, system_two_id=t.system_id))
        session.add(datamodel.HyperLane(system_one_id=systems[0].system_id, system_two_id=systems[5].system_id))

        def own(sys_idx, start, end, country):
            session.add(
                datamodel.SystemOwnership(
                    system_id=systems[sys_idx].system_id,
                    start_date_days=start,
                    end_date_days=end,
                    owner_country_id=country.country_id,
                )
            )

        own(0, 0, 150, a)  # start 0 counts as open; later a gap, then the current country
        own(0, 300, 350, b)
        systems[0].country_id = c.country_id
        own(1, 50, None, b)  # open end
        own(1, 120, 200, a)  # overlapping: the first interval wins
        own(2, 100, 200, c)  # not shown
        own(3, 100, 0, a)  # end 0 counts as open
        own(3, 500, 600, b)
        systems[4].country_id = a.country_id  # no history: the current country at any date
        systems[5].country_id = b.country_id
        own(5, 200, 300, a)  # the history does not cover dates before 200: None. After 300: b
        systems[6].country_id = c.country_id
        own(7, 400, 500, b)
        systems[7].country_id = a.country_id
        own(8, 10, 20, a)
        own(8, 30, 40, b)
        own(8, 30, 40, a)
        systems[9].country_id = None
        session.commit()


def test_payload_structure():
    _seed()
    payload = galaxy_payload.build_payload(GAME)
    n = N_SYSTEMS
    with datamodel.get_db_session(GAME) as session:
        assert payload["date"] == max(gs.date for gs in session.query(datamodel.GameState))
    assert len(payload["names"]) == len(payload["sysids"]) == len(payload["stars"]) == len(payload["colonies"]) == len(payload["owners"]) == n
    assert len(payload["xy"]) == 2 * n
    assert payload["names"][0] == "Sys0"
    assert len(payload["lanes"]) == 2 * (N_SYSTEMS + 1) and all(0 <= i < n for i in payload["lanes"])
    # only A and B are shown; C was never met
    assert sorted(payload["countries"]) == [7, 8]
    name, color, country_id = payload["countries"][7]
    assert name.endswith("(7)") and len(color) == 3 and isinstance(country_id, int)
    assert payload["owners"][0] == [0, 7, 151, None, 300, 8, 351, None]
    assert payload["owners"][9] == []


# (system, day, owner); 9 is country C, which is only shown in observer games
OWNERS = [
    (0, 0, 7), (0, 150, 7), (0, 151, None), (0, 300, 8), (0, 350, 8), (0, 351, 9),
    (1, 49, None), (1, 50, 8), (1, 130, 8), (1, 800, 8),
    (2, 99, None), (2, 150, 9), (2, 201, None),
    (3, 99, None), (3, 100, 7), (3, 550, 7),
    (4, 0, 7), (4, 800, 7),
    (5, 199, None), (5, 200, 7), (5, 301, 8),
    (6, 0, 9),
    (7, 399, None), (7, 450, 8), (7, 501, 7),
    (8, 25, None), (8, 35, 8),
    (9, 0, None),
]


@pytest.mark.parametrize("observer", [False, True])
def test_owners(observer):
    _seed(observer=observer)
    payload = galaxy_payload.build_payload(GAME)
    for system, day, owner in OWNERS:
        expected = None if owner == 9 and not observer else owner
        changes = payload["owners"][system]
        owner_at_day = [key for start, key in zip(changes[::2], changes[1::2]) if start <= day][-1:] or [None]
        assert owner_at_day == [expected], (system, day)


def test_map_json_and_its_etag():
    _seed()
    client = flask_app.test_client()
    url = f"/galaxy/{GAME}/map.json"
    response = client.get(url)
    assert response.status_code == 200 and response.mimetype == "application/json"
    assert response.headers["Cache-Control"] == "no-cache"
    assert response.get_json()["names"][0] == "Sys0"
    etag = response.headers["ETag"]
    again = client.get(url, headers={"If-None-Match": etag})
    assert again.status_code == 304 and again.data == b""
    assert client.get(url, headers={"If-None-Match": '"other"'}).status_code == 200
    assert client.get("/galaxy/no_such_game/map.json").status_code == 404


def test_visibility_settings_are_part_of_the_cache_key(monkeypatch):
    _seed()
    client = flask_app.test_client()
    first = client.get(f"/galaxy/{GAME}/map.json")
    assert sorted(json.loads(first.data)["countries"]) == ["7", "8"]
    monkeypatch.setattr(config.CONFIG, "show_everything", True)
    second = client.get(f"/galaxy/{GAME}/map.json")
    assert second.headers["ETag"] != first.headers["ETag"]
    assert sorted(json.loads(second.data)["countries"]) == ["7", "8", "9"]


def test_the_map_is_built_once_per_state(monkeypatch):
    _seed()
    builds = []
    real = galaxy_payload.build_payload
    monkeypatch.setattr(galaxy_payload, "build_payload", lambda g: builds.append(g) or real(g))
    client = flask_app.test_client()

    def etag():
        return client.get(f"/galaxy/{GAME}/map.json").headers["ETag"]

    first = etag()
    assert etag() == first and builds == [GAME]
    serving_cache.game_imported(GAME)
    second = etag()
    assert second != first and len(builds) == 2
    # a gamestate imported by another process
    with write_session(GAME) as session:
        game = session.query(datamodel.Game).one()
        session.add(datamodel.GameState(date=900, game_id=game.game_id))
        session.commit()
    assert etag() != second and len(builds) == 3


@pytest.mark.parametrize("observer", [False, True])
def test_what_there_is_in_the_systems(observer):
    _seed(observer=observer)
    with write_session(GAME) as session:
        latest = session.query(datamodel.GameState).order_by(datamodel.GameState.date.desc()).first()
        known = session.query(datamodel.Country).filter_by(country_id_in_game=8).one()
        session.add(datamodel.CountryData(
            date=latest.date, game_state=latest, country=known, government_intel=visibility.LOW, economy_intel=visibility.LOW))
        systems = session.query(datamodel.System).order_by(datamodel.System.system_id_in_game).all()
        countries = session.query(datamodel.Country).order_by(datamodel.Country.country_id_in_game).all()
        systems[1].star_class = "sc_black_hole"

        def planet(system, planet_class, colonized=None):
            count = session.query(datamodel.Planet).count()
            row = datamodel.Planet(
                planet_name="P", planet_class=planet_class, planet_id_in_game=count, system=system, colonized_date=colonized
            )
            session.add(row)
            session.flush()
            return row

        planet(systems[1], "pc_black_hole")
        planet(systems[1], "pc_gas_giant")
        planet(systems[1], "pc_ice_asteroid")
        countries[1].capital_planet_id = planet(systems[1], "pc_ocean", 40).planet_id
        countries[2].capital_planet_id = planet(systems[6], "pc_ocean", 30).planet_id  # C was never met
        gateway = datamodel.SharedDescription(text="gateway")
        session.add(gateway)
        session.flush()
        session.add(datamodel.Bypass(
            system_id=systems[2].system_id, bypass_type_description_id=gateway.description_id, network_id=5, is_active=False
        ))
        session.add(datamodel.Nebula(name=json.dumps({"key": "Veil"}), coordinate_x=10, coordinate_y=-20.25, radius=30))
        session.commit()

    payload = galaxy_payload.build_payload(GAME)
    assert payload["stars"][:2] == [None, "sc_black_hole"]
    assert payload["colonies"][1] == [40]
    assert payload["colonies"][6] == ([30] if observer else [])
    assert payload["capitals"] == ([1, 8, 6, 9] if observer else [1, 8])
    assert payload["bypasses"] == [[2, "gateway", 5, False]]
    assert payload["nebulae"] == [["Veil", -10, 20.2, 30]]
    assert set(payload["classNames"]) == {"sc_black_hole", "gateway"}


def _add_objects(economy_of_b=visibility.LOW):
    """Things in the systems 1 (owned by B), 6 (by C, which was never met), and 7 (by A). Returns the ID of 7."""
    with write_session(GAME) as session:
        systems = session.query(datamodel.System).order_by(datamodel.System.system_id_in_game).all()
        countries = session.query(datamodel.Country).order_by(datamodel.Country.country_id_in_game).all()
        by_name = dict(zip("ABC", countries))
        latest = session.query(datamodel.GameState).order_by(datamodel.GameState.date.desc()).first()
        session.add(datamodel.CountryData(
            date=latest.date, game_state=latest, country=by_name["B"], economy_intel=economy_of_b
        ))
        system = systems[7]
        star = datamodel.Planet(planet_name='{"key": "Star"}', planet_class="pc_g_star", planet_id_in_game=1, system=system)
        world = datamodel.Planet(
            planet_name='{"key": "World"}', planet_class="pc_ocean", planet_id_in_game=2, system=system, planet_size=16,
            orbit=50, coordinate_x=30, coordinate_y=-40, colonized_date=40,
        )
        moon = datamodel.Planet(
            planet_name='{"key": "Moon"}', planet_class="pc_barren", planet_id_in_game=3, system=system, moon_of=2, created_date=100
        )
        gone = datamodel.Planet(planet_name='{"key": "Gone"}', planet_class=None, planet_id_in_game=4, system=system)
        session.add_all([star, world, moon, gone])
        session.flush()

        def add(system, kind, text, owner, start, end, planet=None):
            description = session.query(datamodel.SharedDescription).filter_by(text=text).one_or_none()
            session.add(datamodel.SystemObject(
                system_id=system.system_id, kind=kind, db_description=description or datamodel.SharedDescription(text=text),
                country_id=owner and by_name[owner].country_id, object_id_in_game=1, start_date_days=start, end_date_days=end,
                coordinate_x=1, coordinate_y=2, planet_id=planet and planet.planet_id,
            ))
            session.flush()

        starport = "starbase_level_starport|sshipyard|shipyard,shipyard,anchorage|crew_quarters"
        add(system, "starbase", "starbase_level_outpost|||", "A", None, 100)
        add(system, "starbase", starport, "A", 100, 250)
        add(system, "starbase", "starbase_level_citadel|||", "A", 250, None)
        add(system, "station", "mining_station", "A", 100, None, planet=moon)
        add(system, "megastructure", "dyson_sphere_1", "A", 100, 250)
        add(system, "megastructure", "hyper_relay", "A", 100, None)
        add(system, "megastructure", "ring_world_ruined", None, None, None)  # nobody's
        for i, owner in ((1, "B"), (6, "C")):
            add(systems[i], "starbase", starport, owner, None, 400)
            add(systems[i], "megastructure", "dyson_sphere_1", owner, None, None)
        session.commit()
        return system.system_id


@pytest.mark.parametrize("show_everything", [False, True])
def test_starbases_and_megastructures_on_the_map(show_everything, monkeypatch):
    monkeypatch.setattr(config.CONFIG, "show_everything", show_everything)
    _seed()
    _add_objects()
    payload = galaxy_payload.build_payload(GAME)
    assert payload["starbases"][7] == [100, "starport", 250, "citadel"]
    assert payload["structures"][7] == ["dyson_sphere_1", 100, 250]
    # the player has intel on the economy of B, but not on its military, and does not know C
    assert payload["starbases"][1] == payload["starbases"][6] == ([0, "starport", 400, None] if show_everything else [])
    assert payload["structures"][1] == ["dyson_sphere_1", 0, None]
    assert payload["structures"][6] == (["dyson_sphere_1", 0, None] if show_everything else [])
    assert {"starport", "citadel", "dyson_sphere_1"} <= set(payload["classNames"])


def test_a_system():
    _seed()
    system_id = _add_objects()
    client = flask_app.test_client()
    url = f"/galaxy/{GAME}/system/{system_id}.json"
    response = client.get(url)
    system = response.get_json()
    assert [(p["name"], p["x"], p["y"], p["moonOf"], p["created"], p["colonized"]) for p in system["planets"]] == [
        ("Star", 0, 0, None, None, None), ("World", -30, 40, None, None, 40), ("Moon", 0, 0, 1, 100, None),
    ]
    assert [(o["kind"], o["planet"], o["start"], o["end"]) for o in system["objects"]] == [
        ("starbase", None, None, 100), ("starbase", None, 100, 250), ("starbase", None, 250, None),
        ("station", 2, 100, None), ("megastructure", None, 100, 250), ("megastructure", None, 100, None),
    ]
    assert [count for _name, count in system["objects"][1]["modules"]] == [1, 2]
    assert client.get(url, headers={"If-None-Match": response.headers["ETag"]}).status_code == 304
    assert client.get(f"/galaxy/{GAME}/system/99999.json").status_code == 404


@pytest.mark.parametrize("economy", [visibility.NONE, visibility.LOW, visibility.HIGH])
def test_a_system_of_another_empire(economy):
    _seed()
    _add_objects(economy)
    with write_session(GAME) as session:
        systems = session.query(datamodel.System).order_by(datamodel.System.system_id_in_game).all()
        countries = session.query(datamodel.Country).order_by(datamodel.Country.country_id_in_game).all()
        systems[1].country_id, systems[6].country_id = countries[1].country_id, countries[2].country_id
        for i in (1, 6):
            session.add(datamodel.Planet(
                planet_name='{"key": "P"}', planet_class="pc_ocean", planet_id_in_game=10 + i, system=systems[i], colonized_date=30
            ))
        session.commit()
        known, unknown = systems[1].system_id, systems[6].system_id

    system = system_payload.build_payload(GAME, known)
    # the player has no intel on the military of B
    assert [o["kind"] for o in system["objects"]] == (["megastructure"] if economy else [])
    assert system["planets"][0]["colonized"] == (30 if economy else None)
    assert ("buildings" in system["planets"][0]) is (economy == visibility.HIGH)
    payload = galaxy_payload.build_payload(GAME)
    assert payload["structures"][1] == (["dyson_sphere_1", 0, None] if economy else [])
    assert payload["colonies"][1] == ([30] if economy else [])
    system = system_payload.build_payload(GAME, unknown)
    assert system["objects"] == [] and system["planets"][0]["colonized"] is None


def test_empty_galaxy():
    with write_session("empty_galaxy") as session:
        session.add(datamodel.Game(game_name="empty_galaxy", player_country_name="Nobody"))
        session.commit()
    empty = galaxy_payload.build_payload("empty_galaxy")
    assert empty["names"] == [] and empty["colonies"] == [] and empty["lanes"] == []
