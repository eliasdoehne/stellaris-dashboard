"""The graphs API against what the dashboard's former Dash graphs (PlotDataManager) computed for the same
database (test/graph_game.py): test/data/graph_golden.json.gz holds that, for several settings and perspectives."""
import gzip
import json
import pathlib

import pytest

from stellarisdashboard import config, datamodel, game_info, serving_cache
from stellarisdashboard.dashboard_app import graph_data, visualization_data
from game_db import write_session
from graph_game import GAME_ID, load_tab, seed_graph_game

GOLDEN = json.loads(gzip.decompress((pathlib.Path(__file__).parent / "data" / "graph_golden.json.gz").read_bytes()))
OBSERVER_GAME_ID = "graph_game_observer"


@pytest.fixture(autouse=True)
def isolated_env(tmp_path, monkeypatch):
    monkeypatch.setattr(config.CONFIG, "base_output_path", tmp_path / "out")
    monkeypatch.setattr(config.CONFIG, "show_everything", False)
    monkeypatch.setattr(config.CONFIG, "hide_other_players", True)
    monkeypatch.setattr(config.CONFIG, "show_all_country_types", False)
    monkeypatch.setattr(config.CONFIG, "plot_time_resolution", 500)
    monkeypatch.setattr(game_info, "global_renderer", game_info.NameRenderer([]))
    name_caches = (
        game_info.render_name,
        game_info.lookup_id_name,
        game_info.lookup_faction_type,
        game_info.render_name_or_prettify,
    )
    for fn in name_caches:
        fn.cache_clear()
    # every plot, in a tab of its own so that they can be requested together
    all_plots = [
        key for key, spec in visualization_data.PLOT_SPECIFICATIONS.items() if not spec.plot_id.startswith("total-")
    ]
    monkeypatch.setattr(config.CONFIG, "tab_layout", {"All": all_plots, config.MARKET_TAB: []})
    datamodel.dispose_engines()
    serving_cache.clear_all()
    seed_graph_game(GAME_ID)
    seed_graph_game(OBSERVER_GAME_ID, observer=True)
    yield
    for fn in name_caches:
        fn.cache_clear()
    datamodel.dispose_engines()
    serving_cache.clear_all()


def _plots(game_id, perspective=None):
    plots = {}
    for tab in ("All", config.MARKET_TAB):
        payload = json.loads(load_tab(game_id, tab, perspective))
        assert payload["tab"] == tab
        plots.update({plot["id"]: plot for plot in payload["plots"]})
    return plots


def _hidden_countries(game_id):
    with datamodel.get_db_session(game_id) as session:
        return {c.country_id_in_game for c in session.query(datamodel.Country) if c.is_hidden_country()}


def _hex(rgb):
    return "#%02x%02x%02x" % tuple(rgb)


def _assert_same_values(new, old, where):
    assert len(new) == len(old), where
    for a, b in zip(new, old):
        if b is None:
            assert a is None, where
        else:
            assert a == pytest.approx(b, abs=0.0051), where


@pytest.mark.parametrize("scenario", sorted(GOLDEN))
def test_plots_equal_those_of_the_former_dash_graphs(scenario, monkeypatch):
    expected = GOLDEN[scenario]
    for setting, value in expected["settings"].items():
        monkeypatch.setattr(config.CONFIG, setting, value)
    plots = _plots(expected["game"], expected["perspective"])
    hidden = _hidden_countries(expected["game"])

    for plot_id, old in expected["plots"].items():
        # the former graphs showed hidden countries where an attitude or a treaty revealed their data
        old["traces"] = [t for t in old["traces"] if t["key"] not in hidden]
        if not old["traces"]:
            assert plot_id not in plots, f"{scenario}: {plot_id} should have no data"
            continue
        assert plot_id in plots, f"{scenario}: {plot_id} is missing"
        new = plots[plot_id]
        assert new["style"] == old["style"] and new["title"] == old["title"]
        assert [t["key"] for t in new["traces"]] == [t["key"] for t in old["traces"]], f"{scenario}: {plot_id}"
        for trace, old_trace in zip(new["traces"], old["traces"]):
            where = f"{scenario}: {plot_id}: {old_trace['key']}"
            assert trace["name"] == old_trace["name"], where
            assert trace["color"] == _hex(old_trace["color"]), where
            # the plot has one x for all traces, which the old traces also share (up to the dates they lack)
            assert new["x"] == old_trace["x"], where
            _assert_same_values(trace["y"], old_trace["y"], where)
    assert set(plots) <= set(expected["plots"])


def test_every_known_plot_can_be_computed(monkeypatch):
    """Also the plots that the default layout does not show."""
    monkeypatch.setattr(
        config.CONFIG, "tab_layout", {"Everything": list(visualization_data.PLOT_SPECIFICATIONS), config.MARKET_TAB: []}
    )
    for tab in ("Everything", config.MARKET_TAB):
        specs = graph_data.tab_specs(tab)
        shown = {plot["id"] for plot in json.loads(load_tab(GAME_ID, tab))["plots"]}
        assert specs and shown <= {spec.plot_id for spec in specs}


@pytest.mark.parametrize("country_type", ["fallen_empire", "awakened_fallen_empire", "awakened_marauders"])
def test_countries_out_of_scale_are_only_compared_on_request(country_type, monkeypatch):
    with write_session(GAME_ID) as session:
        session.query(datamodel.Country).filter_by(country_id_in_game=1).one().country_type = country_type
        session.commit()
    for show_all in (False, True):
        monkeypatch.setattr(config.CONFIG, "show_all_country_types", show_all)
        serving_cache.clear_all()
        keys = {trace["key"] for trace in _plots(GAME_ID)["fleet-size"]["traces"]}
        assert (1 in keys) == show_all
        assert 0 in keys
