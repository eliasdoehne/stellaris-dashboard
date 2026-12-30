"""The graphs API against what the dashboard's former Dash graphs (PlotDataManager) computed for the same
database (test/graph_game.py): test/data/graph_golden.json.gz holds that, for several settings and perspectives."""
import gzip
import json
import pathlib

import pytest

from stellarisdashboard import config, datamodel, game_info, serving_cache, visibility
from stellarisdashboard.dashboard_app import graph_data, visualization_data
from game_db import write_session
from graph_game import DATES, GAME_ID, intel_levels, is_subject, load_tab, seed_graph_game

GOLDEN = json.loads(gzip.decompress((pathlib.Path(__file__).parent / "data" / "graph_golden.json.gz").read_bytes()))
OBSERVER_GAME_ID = "graph_game_observer"
PLAYER, UNMET = 0, 4  # IDs in the seeded game
NEW_PLOTS = {"intel", "infiltration"}
# plot with a line per country -> what the lines tell, see visibility.py
COMPARED_INFORMATION = {
    spec.plot_id: spec.source.information for spec in visualization_data.PLOT_SPECIFICATIONS.values()
    if isinstance(spec.source, visualization_data.CountryMetric)
}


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
    shows_everything = expected["game"] == OBSERVER_GAME_ID or expected["settings"].get("show_everything")

    for plot_id, old in expected["plots"].items():
        if not shows_everything:  # the former graphs did not know the intel
            if plot_id in COMPARED_INFORMATION:
                old["traces"] = [t for t in old["traces"] if t["key"] == PLAYER]
                if plot_id in plots:
                    plots[plot_id]["traces"] = [t for t in plots[plot_id]["traces"] if t["key"] == PLAYER]
            elif expected["perspective"] is not None:
                old["traces"] = []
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
    assert set(plots) <= set(expected["plots"]) | NEW_PLOTS


@pytest.mark.parametrize("show_all_country_types", [False, True])
def test_the_lines_of_other_countries_follow_the_intel(show_all_country_types, monkeypatch):
    """Per date, a line has the value that a player with spoilers sees, where the intel reveals it."""
    def values():
        return {
            (plot_id, trace["key"]): {date: y for date, y in zip(plot["x"], trace["y"]) if y is not None}
            for plot_id, plot in _plots(GAME_ID).items() if plot_id in COMPARED_INFORMATION for trace in plot["traces"]
        }

    monkeypatch.setattr(config.CONFIG, "show_all_country_types", show_all_country_types)
    shown = values()
    monkeypatch.setattr(config.CONFIG, "show_everything", True)
    serving_cache.clear_all()
    expected = {}
    for (plot_id, country), line in values().items():
        if country == UNMET:
            continue
        expected[plot_id, country] = {
            date: y for date, y in line.items()
            if country == PLAYER
            or COMPARED_INFORMATION[plot_id] in visibility.revealed(
                *intel_levels(country, DATES.index(date)), is_subject(country, DATES.index(date)))
        }
    assert shown == {key: line for key, line in expected.items() if line}
    # the cases that the seeded game is for
    assert min(shown["military-power", 1]) == DATES[2] and min(shown["fleet-size", 1]) == DATES[4]
    assert min(shown["net-energy-income", 9]) == DATES[3]
    assert ("net-energy-income", 1) not in shown and ("planet-count", 7) not in shown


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
