"""The galaxy map payload, its ownership resolver (whose rules the client's JS follows), and the endpoint."""
import datetime
import json
import math

import pytest

from stellarisdashboard import config, datamodel, serving_cache
from stellarisdashboard.dashboard_app import flask_app, galaxy_payload, timelapse_exporter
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
    assert len(payload["names"]) == len(payload["sysids"]) == len(payload["terr"]) == len(payload["own"]) == len(payload["cur"]) == n
    assert len(payload["xy"]) == 2 * n
    assert payload["names"][0] == "Sys0"
    assert len(payload["lanes"]) == 2 * (N_SYSTEMS + 1) and all(0 <= i < n for i in payload["lanes"])
    n_verts = len(payload["verts"]) // 2
    assert all(0 <= v < n_verts for poly in payload["terr"] for v in poly)
    ridges = payload["ridges"]
    assert len(ridges) % 4 == 0 and ridges
    assert all(-1 <= ridges[j] < n and -1 <= ridges[j + 1] < n and 0 <= ridges[j + 2] < n_verts for j in range(0, len(ridges), 4))
    assert any(r == -1 for r in ridges[0::4]) or any(r == -1 for r in ridges[1::4])  # the outer ring
    # only A and B are shown; C was never met
    assert sorted(payload["countries"]) == [7, 8]
    name, color, country_id = payload["countries"][7]
    assert name.endswith("(7)") and len(color) == 3 and isinstance(country_id, int)
    assert payload["own"][0][:3] == [0, 150, 7]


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
def test_owners_at(observer):
    _seed(observer=observer)
    payload = galaxy_payload.build_payload(GAME)
    for system, day, owner in OWNERS:
        expected = None if owner == 9 and not observer else owner
        assert galaxy_payload.owners_at(payload, day)[system] == expected, (system, day)


def test_border_ridges_separate_different_owners():
    outside = galaxy_payload.OUTSIDE
    payload = dict(ridges=[0, 1, 10, 11, 1, 2, 11, 12, 2, outside, 12, 13, 0, outside, 13, 14])
    assert galaxy_payload.border_ridges(payload, [7, 8, None]) == [(10, 11), (11, 12), (13, 14)]
    assert galaxy_payload.border_ridges(payload, [7, 7, 7]) == [(12, 13), (13, 14)]
    assert galaxy_payload.border_ridges(payload, [None, None, None]) == []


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


def test_no_dead_outer_outer_ridges_and_empty_galaxy():
    _seed()
    payload = galaxy_payload.build_payload(GAME)
    ridges = payload["ridges"]
    assert ridges and len(ridges) % 4 == 0
    for j in range(0, len(ridges), 4):
        assert not (ridges[j] == -1 and ridges[j + 1] == -1)

    with write_session("empty_galaxy") as session:
        session.add(datamodel.Game(game_name="empty_galaxy", player_country_name="Nobody"))
        session.commit()
    empty = galaxy_payload.build_payload("empty_galaxy")
    assert empty["names"] == [] and empty["terr"] == [] and empty["ridges"] == []


def test_duplicate_system_coordinates_do_not_crash_payload_or_timelapse():
    with write_session("dup_galaxy") as session:
        game = datamodel.Game(game_name="dup_galaxy", player_country_name="Alpha")
        session.add(game)
        session.flush()
        systems = [
            datamodel.System(game_id=game.game_id, name="S0", system_id_in_game=0, coordinate_x=10.0, coordinate_y=20.0),
            datamodel.System(game_id=game.game_id, name="S1", system_id_in_game=1, coordinate_x=10.0, coordinate_y=20.0),
            datamodel.System(game_id=game.game_id, name="S2", system_id_in_game=2, coordinate_x=-30.0, coordinate_y=15.0),
            datamodel.System(game_id=game.game_id, name="S3", system_id_in_game=3, coordinate_x=0.0, coordinate_y=-40.0),
        ]
        session.add_all(systems)
        session.commit()

    payload = galaxy_payload.build_payload("dup_galaxy")
    assert len(payload["names"]) == 4

    # a territory without an area is skipped
    frame = timelapse_exporter.TimelapseExporter("dup_galaxy", width=4, height=4, dpi=50).draw_frame(0, None, None)
    assert frame.size == (200, 200)
