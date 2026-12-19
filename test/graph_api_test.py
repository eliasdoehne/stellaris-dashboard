"""The graphs page and API: HTTP behaviour, ETag, cache invalidation, single-flight computation."""
import json
import threading
import time

import pytest

from stellarisdashboard import config, datamodel
from stellarisdashboard.dashboard_app import flask_app, graph_data, visualization_data
from graph_game import GAME_ID, seed_graph_game

TAB = "All"


@pytest.fixture(autouse=True)
def env(tmp_path, monkeypatch):
    monkeypatch.setattr(config.CONFIG, "base_output_path", tmp_path / "out")
    monkeypatch.setattr(config.CONFIG, "show_everything", False)
    monkeypatch.setattr(config.CONFIG, "hide_other_players", True)
    monkeypatch.setattr(config.CONFIG, "plot_time_resolution", 500)
    plots = [k for k, s in visualization_data.PLOT_SPECIFICATIONS.items() if not s.plot_id.startswith("total-")]
    monkeypatch.setattr(config.CONFIG, "tab_layout", {TAB: plots, "Other": plots[:3], config.MARKET_TAB: []})
    datamodel.dispose_engines()
    graph_data.clear_cache()
    graph_data.STATS.clear()
    seed_graph_game(GAME_ID)
    datamodel.clear_available_games_cache()
    yield
    datamodel.dispose_engines()
    graph_data.clear_cache()


@pytest.fixture
def client():
    return flask_app.test_client()


def test_page_renders_each_tab_and_meta(client):
    for tab in (TAB, "Other", config.MARKET_TAB):
        response = client.get(f"/timeline/?game_name={GAME_ID}&tab={tab}")
        assert response.status_code == 200
        assert b'id="graphs-meta"' in response.data
    # an unknown tab falls back to the first
    assert client.get(f"/timeline/?game_name={GAME_ID}&tab=Nope").status_code == 200


def test_page_for_unknown_game_is_404(client):
    assert client.get("/timeline/?game_name=no_such_game").status_code == 404


def test_api_errors_and_shape(client):
    assert client.get("/api/graphs/no_such_game/All").status_code == 404
    assert client.get(f"/api/graphs/{GAME_ID}/Nope").status_code == 404
    response = client.get(f"/api/graphs/{GAME_ID}/{TAB}")
    assert response.status_code == 200 and response.mimetype == "application/json"
    assert response.headers["Cache-Control"] == "no-cache"
    payload = response.get_json()
    assert payload["game"] == GAME_ID and payload["tab"] == TAB and payload["plots"]
    plot = payload["plots"][0]
    assert {"id", "title", "style", "x", "traces"} <= set(plot)


def test_names_are_plain_json_strings(client):
    body = client.get(f"/api/graphs/{GAME_ID}/{TAB}").get_data(as_text=True)
    assert "<script" not in body
    json.loads(body)


def test_etag_and_304(client):
    first = client.get(f"/api/graphs/{GAME_ID}/{TAB}")
    etag = first.headers["ETag"]
    calls = graph_data.STATS["compute_calls"]
    second = client.get(f"/api/graphs/{GAME_ID}/{TAB}", headers={"If-None-Match": etag})
    assert second.status_code == 304 and second.data == b""
    assert graph_data.STATS["compute_calls"] == calls
    other = client.get(f"/api/graphs/{GAME_ID}/{TAB}?perspective=1", headers={"If-None-Match": etag})
    assert other.status_code == 200 and other.headers["ETag"] != etag


def _add_gamestate(date):
    with datamodel.get_db_session(GAME_ID, write=True) as session:
        game = session.query(datamodel.Game).filter_by(game_name=GAME_ID).one()
        session.add(datamodel.GameState(game_id=game.game_id, date=date))
        session.commit()


def test_new_gamestate_changes_etag_and_recomputes(client):
    etag = client.get(f"/api/graphs/{GAME_ID}/{TAB}").headers["ETag"]
    _add_gamestate(4000)
    response = client.get(f"/api/graphs/{GAME_ID}/{TAB}", headers={"If-None-Match": etag})
    assert response.status_code == 200 and response.headers["ETag"] != etag


def test_drop_cached_plot_data_forces_recompute(client):
    client.get(f"/api/graphs/{GAME_ID}/{TAB}")
    calls = graph_data.STATS["compute_calls"]
    client.get(f"/api/graphs/{GAME_ID}/{TAB}")
    assert graph_data.STATS["compute_calls"] == calls  # served from the cache
    visualization_data.drop_cached_plot_data(GAME_ID)
    client.get(f"/api/graphs/{GAME_ID}/{TAB}")
    assert graph_data.STATS["compute_calls"] == calls + 1


def test_setting_change_changes_etag(client, monkeypatch):
    etag = client.get(f"/api/graphs/{GAME_ID}/{TAB}").headers["ETag"]
    monkeypatch.setattr(config.CONFIG, "show_everything", True)
    assert client.get(f"/api/graphs/{GAME_ID}/{TAB}").headers["ETag"] != etag


def test_perspective_switch_recomputes_only_perspective_plots(client):
    client.get(f"/api/graphs/{GAME_ID}/{TAB}")
    graph_data.STATS.clear()
    client.get(f"/api/graphs/{GAME_ID}/{TAB}?perspective=1")
    specs = graph_data.tab_specs(TAB)
    expected = sum(1 for s in specs if graph_data.is_perspective_plot(s))
    assert 0 < graph_data.STATS["computed_plots"] == expected < len(specs)


def test_concurrent_identical_requests_compute_once(monkeypatch):
    real = graph_data._compute_fragments

    def slow(*args, **kwargs):
        time.sleep(0.3)
        return real(*args, **kwargs)

    monkeypatch.setattr(graph_data, "_compute_fragments", slow)
    results = []

    def request():
        results.append(graph_data.get_tab(GAME_ID, TAB).body)

    threads = [threading.Thread(target=request) for _ in range(4)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    assert graph_data.STATS["compute_calls"] == 1
    assert len(results) == 4 and len(set(results)) == 1


def test_sample_indices_is_stable_and_bounded():
    assert graph_data.sample_indices(10, 0) == list(range(10))
    assert graph_data.sample_indices(10, 20) == list(range(10))
    for n in (101, 500, 1001, 4000):
        picked = graph_data.sample_indices(n, 100)
        assert len(picked) <= 101 and picked[0] == 0 and picked[-1] == n - 1
    a = set(graph_data.sample_indices(1000, 100)[:-1])
    b = set(graph_data.sample_indices(1010, 100)[:-1])
    assert a <= b


def test_fragment_cache_is_bounded_lru():
    cache = graph_data._FragmentCache(10)
    cache.put(("g", 1), b"12345")
    cache.put(("g", 2), b"12345")
    cache.get(("g", 1))
    cache.put(("g", 3), b"12345")
    assert cache.size <= 10 and cache.get(("g", 2)) is None and cache.get(("g", 1)) is not None
    cache.drop_game("g")
    assert len(cache) == 0 and cache.size == 0


def test_etag_changes_when_localisation_renderer_changes(client, monkeypatch):
    from stellarisdashboard import game_info

    etag1 = client.get(f"/api/graphs/{GAME_ID}/{TAB}").headers["ETag"]
    monkeypatch.setattr(game_info, "global_renderer", game_info.NameRenderer([]))
    etag2 = client.get(f"/api/graphs/{GAME_ID}/{TAB}").headers["ETag"]
    assert etag2 != etag1


def test_colliding_rendered_faction_names_match_python_and_rust(monkeypatch):
    from stellarisdashboard import game_info

    collide_game = "collide_factions"
    with datamodel.get_db_session(collide_game, write=True) as session:
        game = datamodel.Game(game_name=collide_game, player_country_name="Player")
        session.add(game)
        session.flush()
        player = datamodel.Country(
            game_id=game.game_id,
            country_name="Player",
            country_id_in_game=0,
            country_type="default",
            is_player=True,
        )
        f_a = datamodel.PoliticalFaction(faction_name="Faction A", faction_id_in_game=1)
        f_b = datamodel.PoliticalFaction(faction_name="Faction B", faction_id_in_game=2)
        session.add_all([player, f_a, f_b])
        session.flush()
        gs0 = datamodel.GameState(game_id=game.game_id, date=0)
        gs1 = datamodel.GameState(game_id=game.game_id, date=360)
        session.add_all([gs0, gs1])
        session.flush()
        cd0 = datamodel.CountryData(country_id=player.country_id, game_state_id=gs0.gamestate_id, date=0)
        cd1 = datamodel.CountryData(country_id=player.country_id, game_state_id=gs1.gamestate_id, date=360)
        session.add_all([cd0, cd1])
        session.flush()
        # Date 0: B=5 creates the shared rendered trace first.
        # Date 360: A=10 appears BEFORE B=20 in SQL row order, so first-row-wins must pick 10, not 20.
        session.add_all([
            datamodel.PopStatsByFaction(country_data_id=cd0.country_data_id, faction_id=f_b.faction_id, pop_count=5),
            datamodel.PopStatsByFaction(country_data_id=cd1.country_data_id, faction_id=f_a.faction_id, pop_count=10),
            datamodel.PopStatsByFaction(country_data_id=cd1.country_data_id, faction_id=f_b.faction_id, pop_count=20),
        ])
        session.commit()

    monkeypatch.setattr(config.CONFIG, "tab_layout", {"Factions": ["faction_distribution_graph"], config.MARKET_TAB: []})
    monkeypatch.setattr(game_info, "render_name_or_prettify", lambda name: "Shared" if name in ("Faction A", "Faction B") else name)
    datamodel.dispose_engines()

    monkeypatch.setattr(graph_data, "_USE_RUST_GRAPHS", False)
    graph_data.clear_cache()
    py_payload = json.loads(graph_data.get_tab(collide_game, "Factions").body)

    datamodel.dispose_engines()
    monkeypatch.setattr(graph_data, "_USE_RUST_GRAPHS", True)
    graph_data.clear_cache()
    rs_payload = json.loads(graph_data.get_tab(collide_game, "Factions").body)

    assert rs_payload == py_payload
    assert py_payload["plots"][0]["traces"][0]["y"] == [5, 10]
