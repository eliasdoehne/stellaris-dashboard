import sqlite3
from pathlib import Path

import pytest

import rust_parser
from stellarisdashboard import config, datamodel, game_info


def _write(path: Path, text: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")


@pytest.fixture
def isolated_game_dirs(monkeypatch):
    """Points config.CONFIG.game_data_dirs at caller-supplied directories and clears caches."""

    def _set(dirs):
        monkeypatch.setattr(
            type(config.CONFIG),
            "game_data_dirs",
            property(lambda self: list(dirs)),
        )
        game_info.clear_game_info_caches()

    yield _set
    game_info.clear_game_info_caches()


def test_parse_script_items_preserves_bare_list_tokens():
    script = """
    dyson_sphere_1 = {
        # comment
        entity = "dyson_sphere_phase_01_entity"
        upgrade_from = {
            dyson_sphere_0
            dyson_swarm_3
        }
    }
    """
    parsed = game_info.parse_script_items(script)
    assert len(parsed) == 1
    key, block = parsed[0]
    assert key == "dyson_sphere_1"
    fields = {k: v for k, v in block if k is not None}
    assert fields["entity"] == "dyson_sphere_phase_01_entity"
    assert fields["upgrade_from"] == [(None, "dyson_sphere_0"), (None, "dyson_swarm_3")]


def test_dynamic_discovery_from_base_game_and_mod(tmp_path, isolated_game_dirs):
    base = tmp_path / "base"
    mod = tmp_path / "mod"

    _write(
        base / "common" / "planet_classes" / "00_planets.txt",
        """pc_continental = {
    colonizable = yes
}
pc_barren = {
    colonizable = no
}
""",
    )
    _write(
        mod / "common" / "planet_classes" / "01_mod_planets.txt",
        """pc_mod_paradise = {
    colonizable = yes
}
pc_mod_dead = {
    colonizable = no
}
""",
    )
    _write(
        base / "common" / "country_types" / "00_countries.txt",
        """default = {
    counts_for_victory = yes
}
primitive = {
    counts_for_victory = no
}
swarm = {
    end_game_crisis = yes
}
""",
    )
    _write(
        mod / "common" / "country_types" / "01_mod_countries.txt",
        """mod_nomad_empire = {
    counts_for_victory = yes
}
mod_void_crisis = {
    end_game_crisis = yes
}
""",
    )
    _write(
        base / "common" / "scripted_triggers" / "00_triggers.txt",
        """
        is_crisis_faction = {
            OR = {
                is_country_type = swarm
                is_country_type = gray_goo
            }
        }
        """,
    )
    _write(
        base / "common" / "situations" / "00_situations.txt",
        """
        visible_sit = { stages = { s1 = {} } }
        mod_hidden_sit = { show_in_outliner = no stages = { s1 = {} } }
        """,
    )
    _write(
        mod / "common" / "megastructures" / "00_mod_megas.txt",
        """
        giga_matrioshka_0 = { build_time = 1800 }
        giga_matrioshka_1 = { upgrade_from = { giga_matrioshka_0 } }
        giga_matrioshka_2 = {
            upgrade_from = { giga_matrioshka_1 }
            on_build_complete = { set_country_flag = has_built_or_repaired_megastructure }
        }
        giga_matrioshka_3 = {
            upgrade_from = { giga_matrioshka_2 }
            potential = { always = no }
        }
        giga_matrioshka_ruined = { entity = "ruined" }
        giga_matrioshka_restored = { upgrade_from = { giga_matrioshka_ruined } }
        mod_relay_0 = { construction_blocks_and_blocked_by = self_type }
        mod_relay_1 = {
            construction_blocks_and_blocked_by = self_type
            upgrade_from = { mod_relay_0 }
        }
        """,
    )
    _write(
        mod / "common" / "ship_sizes" / "00_mod_ships.txt",
        """
        explorer_vessel = { class = shipclass_science_ship }
        nsc_battlecruiser = {
            class = shipclass_military
            fleet_slot_size = 6
        }
        nsc_super_colossus = {
            class = shipclass_military_special
            fleet_slot_size = 32
        }
        mod_leviathan = {
            class = shipclass_military
            is_designable = no
            fleet_slot_size = 16
        }
        """,
    )

    isolated_game_dirs([base, mod])

    # Tier 1: planets, countries, crises, situations
    assert game_info.colonizable_planet_classes() == frozenset(
        {"pc_continental", "pc_mod_paradise"}
    )
    assert game_info.is_colonizable_planet("pc_mod_paradise")
    assert not game_info.is_colonizable_planet("pc_mod_dead")

    assert game_info.real_country_types() == frozenset({"default", "mod_nomad_empire"})
    assert game_info.end_game_crisis_country_types() == frozenset(
        {"swarm", "mod_void_crisis"}
    )
    assert game_info.crisis_country_types() == frozenset(
        {"swarm", "gray_goo", "mod_void_crisis"}
    )

    # datamodel.Country delegates to dynamic discovery
    mod_emp = datamodel.Country(country_type="mod_nomad_empire")
    mod_crisis = datamodel.Country(country_type="mod_void_crisis")
    assert mod_emp.is_real_country()
    assert not mod_emp.is_crisis_country()
    assert mod_crisis.is_crisis_country()

    # Tier 2: megastructures & ship sizes
    assert game_info.megastructure_stages() == {
        "giga_matrioshka_0": ("giga_matrioshka_2", False),
        "giga_matrioshka_1": ("giga_matrioshka_2", False),
        "giga_matrioshka_2": ("giga_matrioshka_2", True),
        "giga_matrioshka_3": ("giga_matrioshka_2", True),
    }
    hulls, sci = game_info.ship_size_metadata()
    assert hulls == {"nsc_battlecruiser": 4, "nsc_super_colossus": 6}
    assert sci == frozenset({"explorer_vessel"})

    meta = game_info.importer_metadata()
    assert meta.hidden_situations == {"mod_hidden_sit"}
    kwargs = meta.as_kwargs()
    assert kwargs["colonizable_planet_classes"] == {"pc_continental", "pc_mod_paradise"}
    assert kwargs["science_ship_sizes"] == {"explorer_vessel"}


def test_empty_game_dirs_fall_back_to_vanilla_defaults(isolated_game_dirs):
    isolated_game_dirs([])

    assert "pc_continental" in game_info.colonizable_planet_classes()
    assert "pc_volcanic" in game_info.colonizable_planet_classes()
    assert "default" in game_info.real_country_types()
    assert "swarm" in game_info.crisis_country_types()
    assert "swarm" in game_info.end_game_crisis_country_types()
    assert game_info.megastructure_stages() == {}
    assert game_info.ship_size_metadata() == ({}, frozenset())

    # Empty sets/dicts become None in as_kwargs() so Rust activates its compiled-in fallbacks.
    kwargs = game_info.importer_metadata().as_kwargs()
    assert all(v is None for v in kwargs.values())


def test_rust_importer_honors_dynamic_metadata_end_to_end(tmp_path):
    db_path = tmp_path / "modded.db"
    gs_1 = """
    version="Corona Borealis v4.6.2"
    date="2250.01.01"
    player={ { name="Player" country=0 } }
    galactic_object={
        0={ name={ key="Sol" literal=yes } coordinate={ x=0 y=0 } planet=10 }
    }
    planets={
        planet={
            10={
                name={ key="ModHome" literal=yes }
                planet_class="pc_mod_paradise"
                coordinate={ x=0 y=0 origin=0 }
                owner=0
                controller=0
                is_under_colonization=yes
            }
        }
    }
    sectors={
        1={ name={ key="Core" literal=yes } systems={ 0 } }
    }
    ship_design={
        1={ growth_stages={ { ship_size="nsc_battlecruiser" } } }
        2={ growth_stages={ { ship_size="explorer_vessel" } } }
    }
    ships={
        100={ ship_design_implementation={ design=1 } fleet=200 }
        101={ ship_design_implementation={ design=2 } fleet=201 leader=50 }
    }
    fleet={
        200={ name={ key="1st Fleet" literal=yes } ships={ 100 } }
        201={ name={ key="ISS Explorer" literal=yes } ships={ 101 } }
    }
    leaders={
        50={
            name={ first_name={ key="Ada" literal=yes } }
            class="scientist"
            country=0
            date="2220.01.01"
            location={ type=ship id=101 }
        }
    }
    megastructures={
        300={ type="giga_matrioshka_0" coordinate={ x=0 y=0 origin=0 } owner=0 }
    }
    situations={
        situations={
            400={ type="mod_hidden_sit" country=0 stage=0 progress=10 }
        }
    }
    country={
        0={
            name={ key="Mod Empire" literal=yes }
            type="mod_nomad_empire"
            capital=10
            owned_planets={ 10 }
            controlled_planets={ 10 }
            sectors={ owned={ 1 } }
            fleets_manager={ owned_fleets={ { fleet=200 } { fleet=201 } } }
            timeline_events={
                { definition="timeline_megastructure" data={ 0 300 } date="2250.01.01" }
            }
        }
    }
    """
    gs_2 = gs_1.replace('date="2250.01.01"', 'date="2255.01.01"', 1).replace(
        'type="giga_matrioshka_0"', 'type="giga_matrioshka_2"'
    )

    with rust_parser.CampaignImporter(
        str(db_path),
        "modded",
        colonizable_planet_classes={"pc_mod_paradise"},
        real_country_types={"mod_nomad_empire"},
        hidden_situations={"mod_hidden_sit"},
        megastructure_stages={
            "giga_matrioshka_0": ("giga_matrioshka_2", False),
            "giga_matrioshka_2": ("giga_matrioshka_2", True),
        },
        ship_size_hulls={"nsc_battlecruiser": 4},
        science_ship_sizes={"explorer_vessel"},
    ) as imp:
        imp.import_gamestate_str(gs_1)
        imp.import_gamestate_str(gs_2)

    conn = sqlite3.connect(db_path)
    try:
        # Modded colonizable planet produced a colonization event
        col_events = conn.execute(
            "SELECT COUNT(*) FROM historical_event WHERE event_type = 'colonization'"
        ).fetchone()[0]
        assert col_events == 1

        # Modded hidden situation was skipped
        sit_events = conn.execute(
            "SELECT COUNT(*) FROM storyline WHERE storyline_type = 'situation'"
        ).fetchone()[0]
        assert sit_events == 0

        # Modded megastructure started and completed on gs_2
        ms_row = conn.execute(
            "SELECT start_date_days, end_date_days FROM historical_event WHERE event_type = 'megastructure_construction'"
        ).fetchone()
        assert ms_row is not None and ms_row[1] is not None and ms_row[1] > ms_row[0]

        # Modded ship size counted in battleship bucket (index 4)
        bs_count = conn.execute(
            "SELECT MAX(ship_count_battleship) FROM country_data"
        ).fetchone()[0]
        assert bs_count == 1

        # Modded science ship marked civilian
        civ_flags = conn.execute(
            "SELECT is_civilian_fleet FROM fleet WHERE fleet_id_in_game = 201"
        ).fetchone()
        assert civ_flags == (1,)
    finally:
        conn.close()
