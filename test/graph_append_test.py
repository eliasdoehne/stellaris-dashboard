"""After an import, the graphs only compute the new gamestates (see graph_data._KEPT). Whatever the import
changed, the result has to be the one of a computation from scratch."""
import sqlite3

import pytest

from stellarisdashboard import config, datamodel, serving_cache
from stellarisdashboard.dashboard_app import graph_data, visualization_data
from graph_game import DATES, GAME_ID, load_tab, seed_graph_game

TABS = ("All", config.MARKET_TAB)
PERSPECTIVES = (None, 1)
# table -> the column with the ID of the gamestate or of the country data of its rows
GAMESTATE_TABLES = {"gamestate": "gamestate_id", "country_data": "game_state_id", "galactic_market_resource": "game_state_id"}
COUNTRY_DATA_TABLES = {
    "budget_item": "country_data_id", "internal_market_resource": "country_data_id", "planetstats": "countrydata_id",
    **{f"popstats_{table}": "country_data_id" for table in ("species", "faction", "job", "stratum", "ethos")},
}  # fmt: skip


class GrowingGame:
    """The test game, whose gamestates are taken out and added one by one."""

    def __init__(self):
        self.db = sqlite3.connect(config.CONFIG.db_path / f"{GAME_ID}.db", isolation_level=None)
        self.waiting = []
        for (gs_id,) in self.db.execute("SELECT gamestate_id FROM gamestate ORDER BY date").fetchall():
            ids = f"SELECT country_data_id FROM country_data WHERE game_state_id = {gs_id}"
            where = {t: f"{column} IN ({ids})" for t, column in COUNTRY_DATA_TABLES.items()}
            where.update({t: f"{column} = {gs_id}" for t, column in GAMESTATE_TABLES.items()})
            self.waiting.append({t: self.db.execute(f"SELECT * FROM {t} WHERE {w}").fetchall() for t, w in where.items()})
        for table in (*COUNTRY_DATA_TABLES, *GAMESTATE_TABLES):
            self.db.execute(f"DELETE FROM {table}")

    def add_gamestate(self, may_replace=False):
        self.db.execute("BEGIN")
        for table, rows in self.waiting.pop(0).items():
            if rows:
                self.db.executemany(f"INSERT INTO {table} VALUES ({','.join('?' * len(rows[0]))})", rows)
        self.db.execute("COMMIT")
        serving_cache.game_imported(GAME_ID, may_replace=may_replace)


@pytest.fixture
def game(tmp_path, monkeypatch):
    monkeypatch.setattr(config.CONFIG, "base_output_path", tmp_path / "out")
    for key, value in dict(show_everything=False, hide_other_players=True, stellaris_language="l_english").items():
        monkeypatch.setattr(config.CONFIG, key, value)
    monkeypatch.setattr(config.CONFIG, "plot_time_resolution", 500)
    monkeypatch.setattr(config.CONFIG, "tab_layout", {"All": list(visualization_data.PLOT_SPECIFICATIONS), config.MARKET_TAB: []})
    datamodel.dispose_engines()
    serving_cache.clear_all()
    seed_graph_game(GAME_ID)
    game = GrowingGame()
    yield game
    game.db.close()
    datamodel.dispose_engines()
    serving_cache.clear_all()


def _load_all(perspectives=PERSPECTIVES):
    graph_data.STATS.clear()
    responses = {(tab, p): load_tab(GAME_ID, tab, p) for tab in TABS for p in perspectives}
    return responses, graph_data.STATS["computed_values"]


def _check(perspectives=PERSPECTIVES) -> bool:
    """Compares with a computation from scratch; returns whether less was computed."""
    responses, computed = _load_all(perspectives)
    kept = {key: graph_data._KEPT.get(key) for key in graph_data._KEPT.keys()}
    serving_cache.clear_all()
    expected, all_values = _load_all(perspectives)
    assert responses == expected
    serving_cache.clear_all()
    for key, plot in kept.items():
        graph_data._KEPT.put(key, plot)
    return computed < all_values


@pytest.mark.parametrize("resolution", [500, 3])
def test_growing_game(game, monkeypatch, resolution):
    monkeypatch.setattr(config.CONFIG, "plot_time_resolution", resolution)
    from_scratch = []
    for count in range(1, len(DATES) + 1):
        game.add_gamestate()
        # one perspective is not looked at after every import
        if not _check(PERSPECTIVES if count % 3 == 0 else PERSPECTIVES[:1]):
            from_scratch.append(count)
    # the first time, and when the distance of the shown gamestates doubles
    assert from_scratch == ([1] if resolution == 500 else [1, 4, 7])


def test_changes_of_earlier_data(game, monkeypatch):
    for _ in range(4):
        game.add_gamestate()
    _check()

    changes = [
        "UPDATE country SET first_player_contact_date = 90 WHERE country_id_in_game = 4",  # met
        "UPDATE country SET country_type = 'fallen_empire' WHERE country_id_in_game = 2",
        "UPDATE planet SET planet_name = 'New Name' WHERE planet_id_in_game = 101",
        "UPDATE species SET species_name = 'Zorgs' WHERE species_id_in_game = 1",
        # now they share a trace
        "UPDATE political_faction SET faction_name = 'Faction 0-0' WHERE faction_id_in_game = 1",
    ]
    for change in changes:
        game.db.execute(change)
        game.add_gamestate()
        assert _check(), change  # some of the plots do not depend on it

    # the names of countries are not part of the kept values
    game.db.execute("UPDATE country SET country_name = 'Renamed' WHERE country_id_in_game = 1")
    game.add_gamestate()
    assert _check()
    assert "Renamed (1)" in load_tab(GAME_ID, "All").decode()

    monkeypatch.setattr(config.CONFIG, "stellaris_language", "l_german")
    assert not _check()
    monkeypatch.setattr(config.CONFIG, "show_everything", True)
    assert not _check()


def test_a_replaced_gamestate_with_the_same_ids(game):
    for _ in range(4):
        game.add_gamestate()
    _check()
    before, _computed = _load_all()
    kept = {key: graph_data._KEPT.get(key) for key in graph_data._KEPT.keys()}
    game.db.execute("UPDATE budget_item SET net_energy = net_energy + 100")
    game.db.execute("UPDATE country_data SET economy_power = economy_power + 100")
    serving_cache.game_imported(GAME_ID, may_replace=True)
    for key, plot in kept.items():  # as by a request that was still running
        graph_data._KEPT.put(key, plot)
    assert not _check()
    assert _load_all()[0] != before


def test_a_gamestate_before_the_others(game):
    game.waiting[0], game.waiting[2] = game.waiting[2], game.waiting[0]
    for _ in range(3):
        game.add_gamestate()
        _check()
