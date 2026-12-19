import json

import pytest

from stellarisdashboard import config, datamodel, game_info
from stellarisdashboard.country_color_cache import GAME_COUNTRY_COLORS
from stellarisdashboard.dashboard_app import graph_data, visualization_data


def _seed(game_id: str):
    with datamodel.get_db_session(game_id, write=True) as session:
        game = datamodel.Game(game_name=game_id, player_country_name="Player Empire")
        session.add(game)
        session.flush()
        countries = [
            datamodel.Country(game_id=game.game_id, country_id_in_game=i, country_name=name,
                              country_type="default", is_player=i == 0, first_player_contact_date=0)
            for i, name in [(0, "Player Empire"), (1, "Mirrored Empire"), (2, "Mirrored Empire")]
        ]
        session.add_all(countries)
        session.flush()
        for date in (0, 360):
            gs = datamodel.GameState(game_id=game.game_id, date=date)
            session.add(gs)
            session.flush()
            for i, c in enumerate(countries):
                session.add(datamodel.CountryData(
                    country_id=c.country_id, game_state_id=gs.gamestate_id, date=date,
                    owned_planets=10 * (i + 1), attitude_towards_player=datamodel.Attitude.friendly,
                ))
        session.commit()


@pytest.fixture
def game(tmp_path, monkeypatch):
    monkeypatch.setattr(config.CONFIG, "base_output_path", tmp_path)
    monkeypatch.setattr(config.CONFIG, "tab_layout", {"Planets": ["planet_count_graph"]})
    monkeypatch.setattr(game_info, "render_name", lambda name: name)
    datamodel.dispose_engines()
    graph_data.clear_cache()
    _seed("same_name_game")
    yield "same_name_game"
    datamodel.dispose_engines()
    graph_data.clear_cache()


def _traces(game_id):
    payload = json.loads(graph_data.get_tab(game_id, "Planets").body)
    return payload, {t["key"]: t for t in payload["plots"][0]["traces"]}


def test_same_name_countries_are_separate_series(game):
    payload, traces = _traces(game)
    assert set(traces) == {0, 1, 2}
    assert traces[1]["name"] == "Mirrored Empire (1)" and traces[1]["y"] == [20, 20]
    assert traces[2]["name"] == "Mirrored Empire (2)" and traces[2]["y"] == [30, 30]
    assert payload["player_key"] == 0


def test_same_name_countries_get_distinct_colors(game, monkeypatch):
    colors = visualization_data.CountryColors()
    colors.country_id_to_primary_color = {1: (200, 0, 0), 2: (0, 0, 200)}
    monkeypatch.setitem(GAME_COUNTRY_COLORS, game, colors)
    _payload, traces = _traces(game)
    assert traces[1]["color"] == "#c80000"
    assert traces[2]["color"] == "#0000c8"
    # a country without a known color falls back to a stable per-ID color
    assert visualization_data.get_color_vals(game, 3) == visualization_data.get_color_vals(game, 3)
