"""The galaxy map payload, its ownership resolver (a reference of the client's JS), and the endpoint."""
import gzip
import itertools
import json
import math
import pathlib

import pytest

from stellarisdashboard import config, datamodel, galaxy_cache, import_worker
from stellarisdashboard.dashboard_app import flask_app, galaxy_payload, visualization_data
import stellarisdashboard.dashboard_app.galaxy_map  # noqa: F401  (registers the routes)

GAME = "galaxy_game"
N_SYSTEMS = 14
GAMESTATE_DATES = [0, 100, 250, 400, 800]


@pytest.fixture(autouse=True)
def isolated_env(tmp_path, monkeypatch):
    monkeypatch.setattr(config.CONFIG, "base_output_path", tmp_path / "out")
    monkeypatch.setattr(config.CONFIG, "show_everything", False)
    monkeypatch.setattr(config.CONFIG, "hide_other_players", True)
    datamodel.dispose_engines()
    galaxy_cache.clear_all()
    visualization_data.GAME_COUNTRY_COLORS.clear()
    yield
    datamodel.dispose_engines()
    galaxy_cache.clear_all()


def _seed(game_id=GAME, observer=False):
    """A ring of systems with every ownership quirk: open starts/ends (0 and null), gaps, the
    current country as a fallback, a system without history, and a country that is not shown."""
    with datamodel.get_db_session(game_id, write=True) as session:
        game = datamodel.Game(
            game_name=game_id,
            player_country_name="Observer Mode" if observer else "Player",
            db_galaxy_template="medium",
            db_galaxy_shape="elliptical",
            db_difficulty="ensign",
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


def _dates():
    return sorted(set(range(0, 900, 7)) | set(GAMESTATE_DATES) | {149, 150, 151, 299, 300, 301, 350, 351, 99, 100})


def test_payload_structure():
    _seed()
    payload = json.loads(json.dumps(galaxy_payload.build_payload(GAME)))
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
    assert sorted(payload["countries"]) == ["7", "8"]
    assert payload["countries"]["7"][0].endswith("(7)")
    assert len(payload["countries"]["7"][1]) == 3 and isinstance(payload["countries"]["7"][2], int)
    assert payload["own"][0][:3] == [0, 150, 7]


def _orm_owner_key(session, system, t):
    country = system.get_owner_country_at(t)
    if country is None:
        return None
    if datamodel.effective_show_everything(country=country) or country.has_met_player():
        return country.country_id_in_game
    return None


@pytest.mark.parametrize("observer", [False, True])
def test_reference_resolver_matches_get_owner_country_at(observer):
    _seed(observer=observer)
    payload = json.loads(json.dumps(galaxy_payload.build_payload(GAME)))
    mismatches = []
    seen_owners = set()
    with datamodel.get_db_session(GAME) as session:
        systems = {s.system_id_in_game: s for s in session.query(datamodel.System)}
        order = sorted(systems)
        for t in _dates():
            owners = galaxy_payload.owners_at(payload, t)
            for i, sys_in_game in enumerate(order):
                expected = _orm_owner_key(session, systems[sys_in_game], t)
                seen_owners.add(expected)
                if owners[i] != expected:
                    mismatches.append((t, sys_in_game, owners[i], expected))
    assert not mismatches
    assert {None, 7, 8} <= seen_owners
    assert (9 in seen_owners) == observer  # country C (id 9) is only shown in observer games


def test_border_rule_matches_previous_server_borders():
    _seed()
    payload = json.loads(json.dumps(galaxy_payload.build_payload(GAME)))
    galaxy = visualization_data.GalaxyMapData(GAME)
    galaxy.initialize_galaxy_graph()
    graph = galaxy.galaxy_graph
    verts = payload["verts"]
    R = lambda v: round(float(v), 1)

    def old_borders(t):
        galaxy.update_graph_for_date(t)
        borders = graph.graph["system_borders"]
        unclaimed = visualization_data.GalaxyMapData.UNCLAIMED
        country_ridges = {unclaimed: set(borders.get(galaxy.ARTIFICIAL_NODE, set()))}
        for node in graph.nodes:
            country_ridges.setdefault(graph.nodes[node]["country"], set()).update(borders.get(node, set()))
        return {
            frozenset([(R(xs[0]), R(ys[0])), (R(xs[1]), R(ys[1]))])
            for xs, ys in galaxy.get_country_border_ridges(country_ridges)
        }

    checked_nonempty = 0
    for t in [0, 40, 110, 160, 220, 310, 420, 550, 700]:
        owners = galaxy_payload.owners_at(payload, t)
        new = {
            frozenset([(verts[2 * a], verts[2 * a + 1]), (verts[2 * b], verts[2 * b + 1])])
            for a, b in galaxy_payload.border_ridges(payload, owners)
        }
        old = old_borders(t)
        assert new == old, f"borders differ at day {t}"
        checked_nonempty += bool(old)
    assert checked_nonempty >= 5


def test_map_json_etag_gzip_and_not_modified():
    _seed()
    client = flask_app.test_client()
    resp = client.get(f"/galaxy/{GAME}/map.json", headers={"Accept-Encoding": "gzip"})
    assert resp.status_code == 200
    assert resp.headers["Content-Encoding"] == "gzip"
    assert resp.headers["Cache-Control"] == "private, no-cache"
    etag = resp.headers["ETag"]
    assert etag.startswith(f'"{GAME}-') and etag.endswith('"')
    payload = json.loads(gzip.decompress(resp.data))
    assert payload["names"][0] == "Sys0"

    plain = client.get(f"/galaxy/{GAME}/map.json")
    assert "Content-Encoding" not in plain.headers
    assert json.loads(plain.data) == payload
    assert plain.headers["ETag"] == etag

    again = client.get(f"/galaxy/{GAME}/map.json", headers={"If-None-Match": etag})
    assert again.status_code == 304 and again.data == b""
    stale = client.get(f"/galaxy/{GAME}/map.json", headers={"If-None-Match": '"other"'})
    assert stale.status_code == 200

    assert client.get("/galaxy/no_such_game/map.json").status_code == 404
    # the removed endpoints
    assert client.get(f"/galaxy/{GAME}/geometry").status_code == 404
    assert client.get(f"/galaxy/{GAME}/data?days=5").status_code == 404


def test_visibility_settings_are_part_of_the_cache_key(monkeypatch):
    _seed()
    client = flask_app.test_client()
    first = client.get(f"/galaxy/{GAME}/map.json")
    assert sorted(json.loads(first.data)["countries"]) == ["7", "8"]
    monkeypatch.setattr(config.CONFIG, "show_everything", True)
    second = client.get(f"/galaxy/{GAME}/map.json")
    assert second.headers["ETag"] != first.headers["ETag"]
    assert sorted(json.loads(second.data)["countries"]) == ["7", "8", "9"]


def test_cache_is_reused_and_dropped_after_import(monkeypatch):
    _seed()
    builds = []
    real = galaxy_payload.build_payload
    monkeypatch.setattr(galaxy_payload, "build_payload", lambda g: builds.append(g) or real(g))
    first = galaxy_payload.get_cached_map(GAME)
    assert galaxy_payload.get_cached_map(GAME) is first and builds == [GAME]

    other = galaxy_payload.get_cached_map(GAME)
    result = import_worker.ImportResult(game_id=GAME, save_file=pathlib.Path("x.sav"))
    import_worker.after_import(result)
    rebuilt = galaxy_payload.get_cached_map(GAME)
    assert rebuilt is not other and len(builds) == 2

    # a new gamestate (e.g. imported by another process) changes the ETag and rebuilds
    with datamodel.get_db_session(GAME, write=True) as session:
        game = session.query(datamodel.Game).one()
        session.add(datamodel.GameState(date=900, game_id=game.game_id))
        session.commit()
    newer = galaxy_payload.get_cached_map(GAME)
    assert newer.etag != rebuilt.etag and len(builds) == 3

    galaxy_cache.clear_all()
    galaxy_payload.get_cached_map(GAME)
    assert len(builds) == 4


def test_cache_is_bounded():
    for i in range(galaxy_cache.MAX_ENTRIES + 3):
        galaxy_cache.put((f"g{i}", "v"), galaxy_cache.CachedMap(i, "e", b"", b""))
    assert galaxy_cache.get(("g0", "v")) is None
    assert galaxy_cache.get((f"g{galaxy_cache.MAX_ENTRIES + 2}", "v")) is not None


def test_no_dead_outer_outer_ridges_and_empty_galaxy():
    _seed()
    payload = galaxy_payload.build_payload(GAME)
    ridges = payload["ridges"]
    assert ridges and len(ridges) % 4 == 0
    for j in range(0, len(ridges), 4):
        assert not (ridges[j] == -1 and ridges[j + 1] == -1)

    with datamodel.get_db_session("empty_galaxy", write=True) as session:
        session.add(datamodel.Game(game_name="empty_galaxy", player_country_name="Nobody"))
        session.commit()
    empty = galaxy_payload.build_payload("empty_galaxy")
    assert empty["names"] == [] and empty["terr"] == [] and empty["ridges"] == []


def test_visibility_hash_tracks_language_and_colors(monkeypatch):
    from stellarisdashboard import country_color_cache, game_info

    _seed()
    base = galaxy_payload.visibility_hash()
    monkeypatch.setattr(config.CONFIG, "stellaris_language", "l_german")
    assert galaxy_payload.visibility_hash() != base
    monkeypatch.setattr(config.CONFIG, "stellaris_language", "l_english")
    before = galaxy_payload.visibility_hash()
    country_color_cache.clear_cached_country_colors()
    assert galaxy_payload.visibility_hash() != before
    client = flask_app.test_client()
    etag1 = client.get(f"/galaxy/{GAME}/map.json").headers["ETag"]
    monkeypatch.setattr(game_info, "global_renderer", game_info.NameRenderer([]))
    etag2 = client.get(f"/galaxy/{GAME}/map.json").headers["ETag"]
    assert etag2 != etag1


def test_duplicate_system_coordinates_do_not_crash_payload_or_timelapse():
    from stellarisdashboard.dashboard_app import timelapse_exporter

    with datamodel.get_db_session("dup_galaxy", write=True) as session:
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

    # Ensure timelapse drawing skips degenerate <3-vertex polygons without raising ValueError.
    import matplotlib
    matplotlib.use("Agg")
    import matplotlib.pyplot as plt

    gmap = visualization_data.GalaxyMapData("dup_galaxy")
    gmap.initialize_galaxy_graph()
    exporter = timelapse_exporter.TimelapseExporter("dup_galaxy", width=4, height=4, dpi=50)
    fig = plt.figure()
    ax = fig.add_subplot(111)
    exporter._draw_systems(ax)
    plt.close(fig)
