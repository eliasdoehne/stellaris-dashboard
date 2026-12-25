import base64
import contextlib
import os
import pathlib
import sqlite3
import struct
import subprocess
import sys
import time
import zipfile

import pytest

from importer_helpers import import_gamestate_dict, import_gamestates, open_importer, open_session
from stellarisdashboard import activity, cli, config, datamodel, import_worker


def _import(db_file, game_id, saves, **kwargs):
    with open_importer(db_file, game_id) as imp:
        return imp.import_saves([str(s) for s in saves], **kwargs)


def _num_gamestates(db_file):
    with sqlite3.connect(db_file) as con:
        return con.execute("SELECT COUNT(*) FROM gamestate").fetchone()[0]


def _make_synthetic_sav(path, date: str, fleet_size: float = 10.0, energy: float = 5.0, extra_planet: bool = False):
    planets_extra = ""
    sys_planets = "planet=1"
    if extra_planet:
        sys_planets = "planet=1 planet=2"
        planets_extra = """
        2={
            name={ key="NAME_Mars" }
            planet_class="pc_continental"
            colonize_date="2201.01.01"
        }
        """
    gs = f"""
version="4.6.2"
date="{date}"
galaxy={{ template="medium" shape="elliptical" difficulty=1 }}
player={{ {{ name="Player" country=0 }} }}
galactic_object={{
    0={{
        coordinate={{ x=10.5 y=-20.25 }}
        star_class="sc_g"
        name={{ key="NAME_Sol" }}
        {sys_planets}
        starbases={{ 0 }}
    }}
}}
nebula={{
    coordinate={{ x=29.17 y=-391.71 }}
    name={{ key="Arija_Patch" }}
    radius=30
    galactic_object=0
}}
nebula={{ coordinate={{ x=-100 y=50 }} name={{ key="Veil" }} radius=45 }}
starbase_mgr={{
    starbases={{
        0={{ level="starbase_level_outpost" station=100 }}
    }}
}}
ships={{
    100={{ fleet=200 ship_design=0 }}
}}
fleet={{
    200={{ name={{ key="Starbase" }} civilian=no ships={{ 100 }} }}
}}
country={{
    0={{
        name={{ key="UNE" }}
        type="default"
        flag={{ colors={{ "blue" "white" }} }}
        government={{ origin="origin_default" authority="auth_democratic" type="gov_representative_democracy" civics={{ "civic_beacon_of_liberty" }} }}
        ethos={{ ethic="ethic_egalitarian" }}
        fleet_size={fleet_size}
        military_power=150.5
        economy_power=80.0
        tech_power=40.0
        empire_size=50.0
        owned_planets={{ 1 }}
        fleets_manager={{ owned_fleets={{ {{ fleet=200 }} }} }}
        budget={{
            current_month={{
                balance={{
                    country_base={{ energy={energy} alloys=3.5 }}
                }}
            }}
        }}
    }}
}}
planets={{
    planet={{
        1={{
            name={{ key="NAME_Earth" }}
            planet_class="pc_continental"
            colonize_date="2200.01.01"
        }}
        {planets_extra}
    }}
}}
"""
    path.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(path, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        zf.writestr("meta", f'version="4.6.2"\ndate="{date}"\nname="UNE"\n')
        zf.writestr("gamestate", gs)
    return path


def test_imported_rows_are_read_by_the_orm(tmp_path, monkeypatch):
    saves = [
        _make_synthetic_sav(tmp_path / "saves" / "g1" / "autosave_2200.01.01.sav", "2200.01.01", 10.0, 5.0),
        _make_synthetic_sav(tmp_path / "saves" / "g1" / "autosave_2201.01.01.sav", "2201.01.01", 25.0, 12.5, extra_planet=True),
    ]
    out_dir = tmp_path / "out"
    db_file = out_dir / "db" / "g1.db"

    outcomes = _import(db_file, "g1", saves, threads=2)
    assert len(outcomes) == 2
    assert all(o["imported"] for o in outcomes)
    assert [o["game_date"] for o in outcomes] == ["2200.01.01", "2201.01.01"]

    # SQLAlchemy ORM must read all written rows cleanly
    monkeypatch.setattr(config.CONFIG, "base_output_path", out_dir)
    datamodel.dispose_engines()
    try:
        with datamodel.get_db_session("g1") as session:
            game = session.query(datamodel.Game).one()
            assert game.game_name == "g1"
            assert session.query(datamodel.GameState).count() == 2
            assert session.query(datamodel.Country).count() == 1
            cds = session.query(datamodel.CountryData).order_by(datamodel.CountryData.date).all()
            assert len(cds) == 2
            assert cds[0].net_energy == pytest.approx(5.0)
            assert cds[1].net_energy == pytest.approx(12.5)
            assert cds[1].controlled_systems == 1
            assert session.query(datamodel.Planet).count() == 2
            nebulae = session.query(datamodel.Nebula).order_by(datamodel.Nebula.nebula_id).all()
            # not repeated by the second save
            assert [(n.name, n.coordinate_x, n.coordinate_y, n.radius) for n in nebulae] == [
                ('{"key": "Arija_Patch"}', 29.17, -391.71, 30), ('{"key": "Veil"}', -100, 50, 45)
            ]
    finally:
        datamodel.dispose_engines()


def test_an_importer_continues_the_database(tmp_path):
    s1 = _make_synthetic_sav(tmp_path / "saves" / "g2" / "autosave_2200.01.01.sav", "2200.01.01", 10.0, 5.0)
    s2 = _make_synthetic_sav(tmp_path / "saves" / "g2" / "autosave_2201.01.01.sav", "2201.01.01", 20.0, 8.0, extra_planet=True)
    db_file = tmp_path / "g2.db"
    assert [o["imported"] for o in _import(db_file, "g2", [s1])] == [True]
    outcomes = _import(db_file, "g2", [s1, s2])
    assert [(o["game_date"], o["imported"], o["error"]) for o in outcomes] == [
        ("2200.01.01", False, None),
        ("2201.01.01", True, None),
    ]
    assert _num_gamestates(db_file) == 2


def test_a_date_is_imported_once_within_a_call(tmp_path):
    saves = [_make_synthetic_sav(tmp_path / f"{i}.sav", "2200.01.01") for i in range(3)]
    assert [o["imported"] for o in _import(tmp_path / "g.db", "g", saves, threads=2)] == [True, False, False]


@pytest.mark.parametrize("threads", [1, 4])
def test_saves_that_cannot_be_read_are_reported_and_skipped(tmp_path, threads):
    good = [_make_synthetic_sav(tmp_path / f"{i}.sav", f"220{i}.01.01") for i in range(3)]
    paths = [tmp_path / "missing.sav", good[0], tmp_path / "missing.sav", good[1], good[2]]
    outcomes = _import(tmp_path / "g.db", "g", paths, threads=threads)
    assert [o["imported"] for o in outcomes] == [False, True, False, True, True]
    assert [o["failed_stage"] for o in outcomes] == ["parse", None, "parse", None, None]
    assert "could not read the file" in outcomes[0]["error"]
    assert _import(tmp_path / "g.db", "g", []) == []


def test_a_broken_file_is_rejected(tmp_path):
    filler = base64.b64encode(os.urandom(500_000)).decode("ascii")
    gamestate = f'date="2200.01.01"\nfiller="{filler}"\ncountry={{ 0={{ type="default" }} }}\n'

    def save(name, text):
        with zipfile.ZipFile(tmp_path / name, "w", compression=zipfile.ZIP_DEFLATED) as zf:
            zf.writestr("meta", 'date="2200.01.01"\n')
            zf.writestr("gamestate", text)
        return tmp_path / name

    # the compressed text ends in the middle
    truncated = save("truncated.sav", gamestate)
    raw = bytearray(truncated.read_bytes())
    entry = raw.find(b"PK\x01\x02", raw.find(b"PK\x01\x02") + 4)
    struct.pack_into("<I", raw, entry + 20, struct.unpack_from("<I", raw, entry + 20)[0] // 2)
    truncated.write_bytes(raw)
    saves = [
        truncated,
        save("brace.sav", gamestate + "\n}\n"),
        save("no_date.sav", gamestate.replace("date=", "day=")),
    ]
    outcomes = _import(tmp_path / "g.db", "g", saves)
    assert [o["failed_stage"] for o in outcomes] == ["parse"] * 3, outcomes
    assert _num_gamestates(tmp_path / "g.db") == 0
    assert _import(tmp_path / "g.db", "g", [save("good.sav", gamestate)])[0]["imported"]


def test_importers_notice_the_imports_of_each_other(tmp_path):
    saves = [
        _make_synthetic_sav(tmp_path / "saves" / "g" / f"autosave_220{i}.01.01.sav", f"220{i}.01.01", 10.0 + i, 5.0)
        for i in range(3)
    ]
    db_file = tmp_path / "shared.db"
    with open_importer(db_file, "g") as a, open_importer(db_file, "g") as b:
        for importer, save in ((a, saves[0]), (b, saves[1]), (a, saves[2])):
            assert importer.import_saves([str(save)])[0]["imported"] is True
        for importer in (a, b):
            assert not any(o["imported"] for o in importer.import_saves([str(s) for s in saves]))
    assert _num_gamestates(db_file) == 3


def _run_external_sql(db_file, sql: str) -> None:
    """Execute SQL in a separate process.

    On POSIX, opening the same WAL database simultaneously from Python's system libsqlite3
    and rusqlite's statically bundled SQLite inside the *same* process causes fcntl lock
    clobbering when the second library closes and unlinks -shm/-wal. Using a subprocess
    matches real multi-process operation (import worker vs web server / external tools).
    """
    subprocess.run(
        [
            sys.executable,
            "-c",
            "import sqlite3, sys; con = sqlite3.connect(sys.argv[1]); "
            "con.execute(sys.argv[2]); con.commit(); con.close()",
            str(db_file),
            sql,
        ],
        check=True,
    )


def test_a_failed_save_leaves_no_trace_and_does_not_affect_the_others(tmp_path):
    saves = [
        str(_make_synthetic_sav(tmp_path / f"{i}.sav", f"220{i}.01.01", fleet_size=float(i))) for i in range(3)
    ]
    db_file = tmp_path / "rollback.db"
    with open_importer(db_file, "g") as imp:
        # fails in the middle of the second save, after its gamestate was inserted
        _run_external_sql(
            db_file,
            "CREATE TRIGGER fail_once BEFORE INSERT ON country_data WHEN NEW.fleet_size = 1.0 "
            "BEGIN SELECT RAISE(ABORT, 'injected failure'); END;",
        )
        outcomes = imp.import_saves(saves)
        assert [(o["imported"], o["failed_stage"]) for o in outcomes] == [
            (True, None),
            (False, "import"),
            (True, None),
        ]
        assert "injected failure" in outcomes[1]["error"]
        _run_external_sql(db_file, "DROP TRIGGER fail_once;")
        assert [o["imported"] for o in imp.import_saves(saves)] == [False, True, False]
    assert _num_gamestates(db_file) == 3


def test_a_closed_importer_raises(tmp_path):
    with open_importer(tmp_path / "g.db", "g") as imp:
        pass
    with pytest.raises(RuntimeError, match="closed"):
        imp.import_saves([])


def test_cli_parse_saves(tmp_path, monkeypatch):
    """Imports the saves of all games; a corrupt save is kept and does not affect the others."""
    save_dir = tmp_path / "saves"
    _make_synthetic_sav(save_dir / "game_a" / "autosave_2200.01.01.sav", "2200.01.01", 10.0, 5.0)
    corrupt = save_dir / "game_a" / "autosave_2200.06.01.sav"
    corrupt.write_bytes(b"not a valid zip file")
    _make_synthetic_sav(save_dir / "game_a" / "autosave_2201.01.01.sav", "2201.01.01", 20.0, 8.0)
    _make_synthetic_sav(save_dir / "game_b" / "autosave_2200.01.01.sav", "2200.01.01", 12.0, 6.0)

    out_dir = tmp_path / "out"
    monkeypatch.setattr(config.CONFIG, "base_output_path", out_dir)
    monkeypatch.setattr(config.CONFIG, "keep_failed_saves", True)
    activity.STORE.reset()
    cli.f_parse_saves(save_path=save_dir)
    assert [(r.game_id, r.game_date, r.outcome) for r in activity.STORE.imports()] == [
        ("game_a", "2200.01.01", "imported"),
        ("game_a", None, "failed"),
        ("game_a", "2201.01.01", "imported"),
        ("game_b", "2200.01.01", "imported"),
    ]
    assert (out_dir / "failed_saves" / "game_a" / "autosave_2200.06.01.sav").exists()
    assert _num_gamestates(out_dir / "db" / "game_a.db") == 2
    assert _num_gamestates(out_dir / "db" / "game_b.db") == 1


def test_replace_existing_replaces_gamestate_and_snapshot_rows(tmp_path):
    s1_a = _make_synthetic_sav(tmp_path / "saves" / "g" / "a.sav", "2200.01.01", fleet_size=10.0, energy=5.0)
    s1_b = _make_synthetic_sav(tmp_path / "saves" / "g" / "b.sav", "2200.01.01", fleet_size=99.0, energy=42.0)
    db_file = tmp_path / "replace.db"

    with open_importer(db_file, "g") as imp:
        assert imp.import_saves([str(s1_a)])[0]["imported"] is True
        assert imp.import_saves([str(s1_b)])[0]["imported"] is False
        assert imp.import_saves([str(s1_b)], replace_existing=True)[0]["imported"] is True

    with sqlite3.connect(db_file) as con:
        assert con.execute("SELECT COUNT(*) FROM gamestate").fetchone()[0] == 1
        assert con.execute("SELECT COUNT(*) FROM country_data").fetchone()[0] == 1
        net_energy, fleet_size = con.execute("SELECT net_energy, fleet_size FROM country_data").fetchone()
        assert net_energy == pytest.approx(42.0)
        assert fleet_size == pytest.approx(99.0)


def test_stray_quote_save_is_rejected_without_committing(tmp_path):
    """Regression for PR #275 #2: malformed saves must fail loudly instead of losing data."""
    bad = tmp_path / "saves" / "g" / "corrupt.sav"
    bad.parent.mkdir(parents=True, exist_ok=True)
    gs = 'version="4.6.2"\ndate="2200.01.01"\ncountry={ 0={ name={ key="UNE } } }\n'
    with zipfile.ZipFile(bad, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        zf.writestr("meta", 'version="4.6.2"\ndate="2200.01.01"\n')
        zf.writestr("gamestate", gs)
    db_file = tmp_path / "corrupt.db"
    with open_importer(db_file, "g") as imp:
        (outcome,) = imp.import_saves([str(bad)])
    assert outcome["failed_stage"] == "parse"
    assert _num_gamestates(db_file) == 0


def test_malformed_name_map_does_not_hang(tmp_path):
    """Regression for PR #275 #1: stray item in a map after its first entry must terminate."""
    gs = (
        'version="4.6.2"\ndate="2200.01.01"\n'
        'country={ 0={ name={ key="UNE" { key="A" } } type="default" } }\n'
    )
    db_file = tmp_path / "malformed_map.db"
    with open_importer(db_file, "g") as imp:
        res = imp.import_gamestate_str(gs)
        assert res["imported"] is True


def test_researched_technology_closes_across_importer_restart(tmp_path):
    """Regression for PR #275 #3 (hydrate.rs): open researched_technology events must re-attach on hydrate."""
    def make_gs(date: str, tech_status: str) -> str:
        return f'''
version="4.6.2"
date="{date}"
galaxy={{ template="medium" shape="elliptical" difficulty=1 }}
player={{ {{ name="Player" country=0 }} }}
country={{
    0={{
        name={{ key="UNE" }}
        type="default"
        {tech_status}
    }}
}}
'''
    db_file = tmp_path / "tech_hydrate.db"
    gs1 = make_gs(
        "2200.01.01",
        'tech_status={ physics_queue={ { technology="tech_lasers_1" } } }',
    )
    gs2 = make_gs(
        "2201.01.01",
        'tech_status={ technology="tech_lasers_1" level=1 }',
    )
    with open_importer(db_file, "g") as imp:
        assert imp.import_gamestate_str(gs1)["imported"] is True
    # Fresh importer forces SQLite hydration before save 2
    with open_importer(db_file, "g") as imp:
        assert imp.import_gamestate_str(gs2)["imported"] is True

    with sqlite3.connect(db_file) as con:
        rows = con.execute(
            "SELECT start_date_days, end_date_days FROM historical_event WHERE event_type='researched_technology'"
        ).fetchall()
    assert rows == [(0, 359)]


def test_the_worker_opens_a_new_importer_if_the_metadata_changes(tmp_path, monkeypatch):
    monkeypatch.setattr(config.CONFIG, "base_output_path", tmp_path)
    monkeypatch.setattr(config.CONFIG, "mp_username", "alice")
    importer = import_worker._get_importer("g")
    try:
        assert import_worker._get_importer("g") is importer
        monkeypatch.setattr(config.CONFIG, "mp_username", "bob")
        assert import_worker._get_importer("g") is not importer
        with pytest.raises(RuntimeError, match="closed"):
            importer.import_saves([])
    finally:
        import_worker._close_importer()


def _content(db_file):
    """All rows of a database with their IDs, except for the time of the import."""
    with contextlib.closing(sqlite3.connect(db_file)) as con:
        con.execute("UPDATE game SET db_last_updated = NULL")
        return list(con.iterdump())


def _system_with_objects(year, starbase_level, *, megastructure=None, has_station=True, extra_planet=False):
    """A system with a star, a planet and its moon, a starbase and a mining station."""
    def place(x, y):
        return {"x": x, "y": y, "origin": 0}

    planets = {
        1: {"name": {"key": "Star"}, "planet_class": "pc_g_star", "planet_size": 30, "orbit": 0, "coordinate": place(0, 0)},
        2: {"name": {"key": "World"}, "planet_class": "pc_barren", "planet_size": 13, "orbit": 40.5,
            "coordinate": place(40.5, 0), "shipclass_orbital_station": 200 if has_station else None},
        3: {"name": {"key": "Moon"}, "planet_class": "pc_barren", "planet_size": 5, "orbit": 8,
            "coordinate": place(40.5, 8), "moon_of": 2},
    }
    if extra_planet:
        planets[4] = {"name": {"key": "Habitat"}, "planet_class": "pc_habitat", "planet_size": 6, "orbit": 12, "coordinate": place(0, 12)}
    return {
        "date": f"{year}.01.01",
        "galactic_object": {0: {
            "coordinate": {"x": 1, "y": 2}, "star_class": "sc_g", "name": {"key": "Sys"}, "starbases": [0, 1],
            "planet": list(planets),
        }},
        "planets": {"planet": planets},
        "country": {0: {
            "name": {"key": "Empire"}, "type": "default",
            "fleets_manager": {"owned_fleets": [{"fleet": 100}, {"fleet": 200}, {"fleet": 300}]},
        }},
        "starbase_mgr": {"starbases": {
            0: {"level": starbase_level, "type": "sshipyard", "station": 10,
                "modules": {0: "shipyard", 1: "anchorage"}, "buildings": {0: "crew_quarters"}},
            1: {"level": "starbase_level_civilian_arkship_1", "station": 30},
        }},
        "ships": {
            10: {"fleet": 100, "coordinate": place(20, -20)},
            20: {"fleet": 200, "ship_design_implementation": {"design": 5}},
            30: {"fleet": 300, "coordinate": place(year, 0)},
        },
        "ship_design": {5: {"growth_stages": [{"ship_size": "mining_station"}]}},
        "fleet": {fleet: {"name": {"key": "F"}, "ships": [fleet // 10]} for fleet in (100, 200, 300)},
        "megastructures": {7: {"type": megastructure, "coordinate": place(0, 60), "owner": 0, "planet": 4294967295}} if megastructure else {},
    }


def test_starbases_stations_and_megastructures_have_a_history(tmp_path):
    gamestates = [
        _system_with_objects(2200, "starbase_level_outpost"),
        _system_with_objects(2201, "starbase_level_outpost", megastructure="dyson_sphere_0"),
        _system_with_objects(2202, "starbase_level_starport", megastructure="dyson_sphere_1", extra_planet=True),
        _system_with_objects(2203, "starbase_level_starport", megastructure="dyson_sphere_1", has_station=False),
    ]
    import_gamestates(tmp_path / "continuous.db", gamestates)
    for gs in gamestates:
        import_gamestate_dict(tmp_path / "continued.db", gs)
    assert _content(tmp_path / "continuous.db") == _content(tmp_path / "continued.db")

    with contextlib.closing(sqlite3.connect(tmp_path / "continuous.db")) as con:
        objects = con.execute(
            "SELECT kind, text, planet_id, coordinate_x, coordinate_y, start_date_days, end_date_days, country_id IS NOT NULL "
            "FROM system_object JOIN shared_description USING (description_id) ORDER BY system_object_id"
        ).fetchall()
        planets = con.execute(
            "SELECT planet_id_in_game, planet_size, orbit, coordinate_x, coordinate_y, moon_of, created_date FROM planet"
        ).fetchall()
    fittings = "sshipyard|shipyard,anchorage|crew_quarters"
    # what is in the first save has no start, and arkships are not starbases
    assert objects == [
        ("starbase", f"starbase_level_outpost|{fittings}", None, 20, -20, None, 720, 1),
        ("station", "mining_station", 2, 40.5, 0, None, 1080, 1),
        ("megastructure", "dyson_sphere_0", None, 0, 60, 360, 720, 1),
        ("megastructure", "dyson_sphere_1", None, 0, 60, 720, None, 1),
        ("starbase", f"starbase_level_starport|{fittings}", None, 20, -20, 720, None, 1),
    ]
    assert planets == [
        (1, 30, 0, 0, 0, None, None), (2, 13, 40.5, 40.5, 0, None, None), (3, 5, 8, 40.5, 8, 2, None), (4, 6, 12, 0, 12, None, 720),
    ]


def test_an_import_continued_from_the_database_gives_the_same_result(tmp_path):
    def gamestate(year, first_project, num_leaders):
        projects = [{"special_project": f"PROJECT_{i}"} for i in range(first_project, first_project + 10)]
        return {
            "date": f"{year}.01.01",
            "country": {
                0: {
                    "name": {"key": "Empire"},
                    "type": "default",
                    "owned_leaders": list(range(num_leaders)),
                    "events": {"special_project": projects},
                }
            },
            "leaders": {
                i: {"name": {"first_name": {"key": f"Leader {i}"}}, "class": "scientist", "country": 0, "age": 40}
                for i in range(num_leaders)
            },
        }

    gamestates = [gamestate(2210, 0, 5), gamestate(2220, 8, 10), gamestate(2230, 20, 20)]
    import_gamestates(tmp_path / "continuous.db", gamestates)
    for gs in gamestates:
        import_gamestate_dict(tmp_path / "continued.db", gs)

    content = _content(tmp_path / "continuous.db")
    assert sum(line.startswith('INSERT INTO "leader"') for line in content) == 20
    assert sum("INSERT INTO" in line and "'special_project'" in line for line in content) == 28
    assert content == _content(tmp_path / "continued.db")


@pytest.mark.skipif(
    not any(pathlib.Path("test/saves").glob("**/*.sav")), reason="the private submodule test/saves is not checked out"
)
def test_real_save(tmp_path):
    # Test a real save end to end
    config.CONFIG.base_output_path = tmp_path
    cli.f_parse_saves(save_path="test/saves")
    db_files = list(tmp_path.glob('**/*.db'))
    assert len(db_files) > 0, f"When parsing saves, no output .db files were produced (output folder: {tmp_path})"

    # Guard against save format changes silently leaving parts of the data empty
    totals = dict(districts=0, buildings=0, ships=0, faction_support=0)
    for db_file in db_files:
        with contextlib.closing(sqlite3.connect(db_file)) as con:
            totals["districts"] += con.execute("SELECT COUNT(*) FROM planet_district").fetchone()[0]
            totals["buildings"] += con.execute("SELECT COUNT(*) FROM planet_building").fetchone()[0]
            totals["ships"] += con.execute(
                "SELECT COALESCE(SUM(ship_count_frigate + ship_count_corvette + ship_count_destroyer + ship_count_cruiser"
                " + ship_count_battleship + ship_count_titan + ship_count_colossus), 0) FROM country_data"
            ).fetchone()[0]
            totals["faction_support"] += con.execute("SELECT COUNT(*) FROM popstats_faction WHERE support > 0").fetchone()[0]
    for name, total in totals.items():
        assert total > 0, f"No {name} were extracted from the test saves"


def test_imports_are_kept_with_their_timings_and_errors(tmp_path):
    good, broken, missing = (tmp_path / name for name in ("good.sav", "broken.sav", "missing.sav"))
    _make_synthetic_sav(good, "2200.02.01")
    broken.write_bytes(b"not a zip file")
    before = time.time()
    with open_importer(tmp_path / "g.db") as importer:
        importer.import_saves([str(good), str(broken), str(missing)])
        importer.import_saves([str(good)])  # skipped
        importer.import_saves([str(good)], replace_existing=True)
        importer.import_gamestate_str('date="2203.01.01"\ngalaxy={ }')  # not from a file
    with open_session(tmp_path / "g.db") as session:
        first, second, third, replaced = session.query(datamodel.SaveImport).order_by(datamodel.SaveImport.save_import_id)
        assert before <= first.finished_at <= second.finished_at <= time.time()
        assert (first.save_path, first.save_name, first.game_date) == (str(good), good.name, "2200.02.01")
        assert first.save_size == good.stat().st_size
        assert first.db_size > 0 and first.db_size % 4096 == 0
        assert first.parse_seconds > 0 and first.import_seconds > 0
        assert first.failed_stage is None and first.error is None
        assert (second.save_name, second.failed_stage) == (broken.name, "parse") and second.error
        assert (third.save_name, third.failed_stage, third.save_size) == ("missing.sav", "parse", None)
        assert (replaced.save_name, replaced.failed_stage) == (good.name, None)
        assert session.query(datamodel.GameState).count() == 2
