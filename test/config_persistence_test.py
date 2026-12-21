import copy

import pytest
import yaml

from stellarisdashboard import config


def _old_tab_layout():
    """The last default that was written to config.yml: with two graphs that were removed since then."""
    layout = copy.deepcopy(config.DEFAULT_TAB_LAYOUT)
    layout["Planets"].insert(1, "planet_migration_graph")
    layout["Science"].insert(1, "survey_progress_graph")
    return layout


OLD_TAB_LAYOUT = _old_tab_layout()
# the first default
OLD_MARKET_RESOURCES = [{"name": "time", "base_price": None}, {"name": "energy", "base_price": None}] + [
    r
    for r in config.DEFAULT_MARKET_RESOURCES
    if r["name"] not in ("energy", "trade", "astral_threads", "biomass", "advanced_logic", "feral_insight")
]


@pytest.fixture
def settings_dir(tmp_path, monkeypatch):
    """Run in an empty directory, so that config.yml is read from and written to tmp_path."""
    monkeypatch.chdir(tmp_path)
    monkeypatch.setenv(config.SETTINGS_FILE_ENV_VAR, str(tmp_path / "config.yml"))
    return tmp_path


def _write_settings(directory, **settings):
    # keep any output created by the config out of the real working directory
    settings.setdefault("base_output_path", str(directory / "output"))
    with open(directory / "config.yml", "w") as f:
        yaml.dump(settings, f, default_flow_style=False, sort_keys=False)


def _load_config():
    cfg = config.Config()
    config._apply_existing_settings(cfg)
    return cfg


def _read_written_settings(directory):
    with open(directory / "config.yml") as f:
        return yaml.safe_load(f)


def _comparable_layout(layout):
    return config._comparable_setting("tab_layout", layout)


def test_old_market_resources_are_ignored_on_load(settings_dir):
    assert OLD_MARKET_RESOURCES != config.DEFAULT_MARKET_RESOURCES
    _write_settings(settings_dir, market_resources=OLD_MARKET_RESOURCES)
    cfg = _load_config()
    assert cfg.market_resources == config.DEFAULT_MARKET_RESOURCES


def test_old_tab_layout_is_ignored_on_load(settings_dir):
    _write_settings(settings_dir, tab_layout=OLD_TAB_LAYOUT)
    assert _load_config().tab_layout == config.DEFAULT_TAB_LAYOUT


def test_old_layout_with_dynamic_markets_tab_filled_is_still_old(settings_dir):
    layout = copy.deepcopy(OLD_TAB_LAYOUT)
    layout[config.MARKET_TAB] = ["some_market_graph"]
    _write_settings(settings_dir, tab_layout=layout)
    cfg = _load_config()
    assert _comparable_layout(cfg.tab_layout) == _comparable_layout(
        config.DEFAULT_TAB_LAYOUT
    )


def test_customized_market_resources_and_tab_layout_are_kept_and_persisted(
    settings_dir,
):
    custom_resources = [{"name": "energy", "base_price": 1}]
    custom_layout = {
        "Budget": ["energy_budget"],
        "Economy": ["net_energy_income_graph"],
    }
    _write_settings(
        settings_dir, market_resources=custom_resources, tab_layout=custom_layout
    )
    cfg = _load_config()
    assert cfg.market_resources == custom_resources
    assert cfg.tab_layout == custom_layout

    cfg.write_to_file()
    written = _read_written_settings(settings_dir)
    assert written["market_resources"] == custom_resources
    assert written["tab_layout"] == custom_layout

    reloaded = _load_config()
    assert reloaded.market_resources == custom_resources
    assert reloaded.tab_layout == custom_layout


def test_reordered_tab_layout_is_a_customization(settings_dir):
    default = config.DEFAULT_TAB_LAYOUT
    reordered = {tab: default[tab] for tab in reversed(list(default))}
    _write_settings(settings_dir, tab_layout=reordered)
    cfg = _load_config()
    assert list(cfg.tab_layout) == list(reordered)
    cfg.write_to_file()
    assert list(_read_written_settings(settings_dir)["tab_layout"]) == list(reordered)


def test_defaults_are_not_written_to_file(settings_dir):
    cfg = _load_config()
    cfg.write_to_file()
    # only customized settings are persisted, and nothing is customized
    assert _read_written_settings(settings_dir) is None


def test_old_defaults_are_removed_from_file_on_next_write(settings_dir):
    _write_settings(
        settings_dir,
        market_resources=OLD_MARKET_RESOURCES,
        tab_layout=OLD_TAB_LAYOUT,
        port=12345,
    )
    cfg = _load_config()
    cfg.write_to_file()
    written = _read_written_settings(settings_dir)
    assert "market_resources" not in written
    assert "tab_layout" not in written
    assert written["port"] == 12345


def test_settings_page_write_path_keeps_defaults_out_of_file(settings_dir):
    # the settings page calls apply_dict() with the previous tab_layout, then write_to_file()
    cfg = _load_config()
    cfg.apply_dict(
        {
            "port": 4321,
            "tab_layout": cfg.tab_layout,
            "market_fee": cfg.market_fee,
        }
    )
    cfg.write_to_file()
    written = _read_written_settings(settings_dir)
    assert written["port"] == 4321
    assert "market_resources" not in written
    assert "tab_layout" not in written


def test_default_dicts_are_unchanged_by_loading_and_writing(settings_dir):
    layout_before = copy.deepcopy(config.DEFAULT_TAB_LAYOUT)
    resources_before = copy.deepcopy(config.DEFAULT_MARKET_RESOURCES)
    _write_settings(settings_dir, tab_layout=OLD_TAB_LAYOUT)
    cfg = _load_config()
    cfg.write_to_file()
    assert config.DEFAULT_TAB_LAYOUT == layout_before
    assert config.DEFAULT_MARKET_RESOURCES == resources_before


@pytest.mark.parametrize(
    "stored,expected", [("pt-BR", "pt_BR"), ("german", "auto"), ("de", "de")]
)
def test_dashboard_language_is_validated_on_load(settings_dir, stored, expected):
    _write_settings(settings_dir, dashboard_language=stored)
    assert _load_config().dashboard_language == expected


@pytest.fixture
def settings_client(settings_dir, monkeypatch):
    from stellarisdashboard import dashboard_app

    _write_settings(settings_dir, stellaris_language="l_english")
    monkeypatch.setattr(config, "CONFIG", _load_config())
    return dashboard_app.flask_app.test_client()


def _apply_settings(client, **form):
    return client.post("/applysettings/", data=form, headers={"HX-Request": "true"})


def test_settings_page_reloads_when_the_dashboard_language_changes(settings_client):
    response = _apply_settings(settings_client, dashboard_language="de")
    assert response.headers.get("HX-Refresh") == "true"
    assert config.CONFIG.dashboard_language == "de"


def test_settings_page_reloads_when_the_followed_stellaris_language_changes(
    settings_client,
):
    response = _apply_settings(
        settings_client, dashboard_language="auto", stellaris_language="l_french"
    )
    assert response.headers.get("HX-Refresh") == "true"


def test_settings_page_shows_toast_when_the_language_is_unchanged(settings_client):
    response = _apply_settings(settings_client, dashboard_language="auto", port="4321")
    assert "HX-Refresh" not in response.headers
    assert "toast" in response.get_data(as_text=True)
