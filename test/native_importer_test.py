import base64
import contextlib
import os
import sqlite3
import struct
import subprocess
import sys
import zipfile

import pytest
import rust_parser
import sqlalchemy
from alembic.autogenerate import produce_migrations
from alembic.migration import MigrationContext

from stellarisdashboard import cli, config, datamodel, import_worker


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


def test_native_importer_alembic_zero_drift_and_orm_read(tmp_path, monkeypatch):
    saves = [
        _make_synthetic_sav(tmp_path / "saves" / "g1" / "autosave_2200.01.01.sav", "2200.01.01", 10.0, 5.0),
        _make_synthetic_sav(tmp_path / "saves" / "g1" / "autosave_2201.01.01.sav", "2201.01.01", 25.0, 12.5, extra_planet=True),
    ]
    out_dir = tmp_path / "out"
    db_file = out_dir / "db" / "g1.db"

    outcomes = rust_parser.import_campaign_to_sqlite(str(db_file), "g1", [str(s) for s in saves], workers=2)
    assert len(outcomes) == 2
    assert all(o["imported"] for o in outcomes)
    assert [o["game_date"] for o in outcomes] == ["2200.01.01", "2201.01.01"]

    # Alembic must detect 0 schema differences against SQLAlchemy Base.metadata
    eng = sqlalchemy.create_engine(f"sqlite:///{db_file}")
    try:
        with eng.connect() as conn:
            mc = MigrationContext.configure(conn)
            mig = produce_migrations(mc, datamodel.Base.metadata)
            assert list(mig.upgrade_ops.ops) == []
    finally:
        eng.dispose()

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
    finally:
        datamodel.dispose_engines()


def test_native_importer_hydration_and_duplicate_skip(tmp_path):
    s1 = _make_synthetic_sav(tmp_path / "saves" / "g2" / "autosave_2200.01.01.sav", "2200.01.01", 10.0, 5.0)
    s2 = _make_synthetic_sav(tmp_path / "saves" / "g2" / "autosave_2201.01.01.sav", "2201.01.01", 20.0, 8.0, extra_planet=True)
    db_file = tmp_path / "g2.db"

    # Session 1: import save 1
    with rust_parser.CampaignImporter(str(db_file), "g2") as imp:
        r1 = imp.import_save(str(s1))
        assert r1["imported"] is True
        assert imp.num_imported == 1

    # Session 2: hydrate from SQLite, skip duplicate save 1, import save 2
    with rust_parser.CampaignImporter(str(db_file), "g2") as imp:
        assert imp.num_imported == 1
        dup = imp.import_save(str(s1))
        assert dup["imported"] is False
        r2 = imp.import_save(str(s2))
        assert r2["imported"] is True
        assert imp.num_imported == 2


def test_cli_parse_saves_native_mode(tmp_path, monkeypatch):
    save_dir = tmp_path / "saves"
    _make_synthetic_sav(save_dir / "g3" / "autosave_2200.01.01.sav", "2200.01.01", 10.0, 5.0)
    _make_synthetic_sav(save_dir / "g3" / "autosave_2201.01.01.sav", "2201.01.01", 15.0, 9.0)
    out_dir = tmp_path / "out"
    monkeypatch.setattr(config.CONFIG, "base_output_path", out_dir)
    monkeypatch.setattr(config.CONFIG, "backup_saves", False)
    datamodel.dispose_engines()

    seen = []
    cli.f_parse_saves(save_path=save_dir, on_save_processed=seen.append)
    assert len(seen) == 2
    assert all(r.parsed and r.imported for r in seen)
    assert (out_dir / "db" / "g3.db").exists()
    datamodel.dispose_engines()


def test_bulk_import_does_not_deadlock_on_errors(tmp_path):
    """Regression for PR #275 #1: fail-fast bulk import must unblock workers when rx stops."""
    db_file = tmp_path / "deadlock_check.db"
    missing_20 = [str(tmp_path / f"missing_{i}.sav") for i in range(20)]
    with pytest.raises(RuntimeError):
        rust_parser.import_campaign_to_sqlite(str(db_file), "g", missing_20, workers=4)

    missing_5 = [str(tmp_path / f"missing_1w_{i}.sav") for i in range(5)]
    with pytest.raises(RuntimeError):
        rust_parser.import_campaign_to_sqlite(str(db_file), "g", missing_5, workers=1)


def test_overlapped_inflate_rejects_truncated_stream_without_spinning(tmp_path):
    """Regression for PR #275 #2: cut-short compressed stream (>4.5 MB zip) must error, not spin."""
    gs = (
        'version="4.6.2"\ndate="2200.01.01"\nfiller="'
        + base64.b64encode(os.urandom(6_500_000)).decode("ascii")
        + '"\n'
    )
    sav = tmp_path / "truncated_large.sav"
    with zipfile.ZipFile(sav, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        zf.writestr("meta", 'version="4.6.2"\ndate="2200.01.01"\n')
        zf.writestr("gamestate", gs)
    assert sav.stat().st_size >= 4_500_000  # ensures overlapped path is taken

    raw = bytearray(sav.read_bytes())
    first_cd = raw.find(b"PK\x01\x02")
    gs_cd = raw.find(b"PK\x01\x02", first_cd + 4)
    assert gs_cd != -1
    orig_comp = struct.unpack_from("<I", raw, gs_cd + 20)[0]
    struct.pack_into("<I", raw, gs_cd + 20, orig_comp // 2)
    sav.write_bytes(raw)

    db_file = tmp_path / "trunc.db"
    with rust_parser.CampaignImporter(str(db_file), "g") as imp:
        with pytest.raises(ValueError, match="truncated|size mismatch|buffer error"):
            imp.import_save(str(sav), overlapped_workers=2)


def test_concurrent_importers_rehydrate_via_data_version(tmp_path):
    """Regression for PR #275 #4: separate CampaignImporter handles sharing a DB must stay in sync."""
    s0 = _make_synthetic_sav(tmp_path / "saves" / "g" / "autosave_2200.01.01.sav", "2200.01.01", 10.0, 5.0)
    s1 = _make_synthetic_sav(tmp_path / "saves" / "g" / "autosave_2201.01.01.sav", "2201.01.01", 15.0, 6.0)
    s2 = _make_synthetic_sav(tmp_path / "saves" / "g" / "autosave_2202.01.01.sav", "2202.01.01", 20.0, 7.0)
    db_file = tmp_path / "shared.db"

    with rust_parser.CampaignImporter(str(db_file), "g") as a, rust_parser.CampaignImporter(str(db_file), "g") as b:
        assert a.import_save(str(s0))["imported"] is True
        assert b.import_save(str(s1))["imported"] is True
        # `a` must detect `b`'s external commit via PRAGMA data_version and re-hydrate cleanly
        assert a.import_save(str(s2))["imported"] is True
        assert a.num_imported == 3
        assert b.num_imported == 3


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


def test_failed_import_rolls_back_in_memory_state_for_retry(tmp_path):
    """Regression for PR #275 #3: SQL rollback must also restore in-memory CampaignState."""
    s0 = _make_synthetic_sav(tmp_path / "saves" / "g" / "autosave_2200.01.01.sav", "2200.01.01", 10.0, 5.0)
    db_file = tmp_path / "rollback.db"

    with rust_parser.CampaignImporter(str(db_file), "g") as imp:
        # Inject a trigger that aborts insertion mid-transaction (after gamestate/seen_dates updated)
        _run_external_sql(
            db_file,
            "CREATE TRIGGER fail_once BEFORE INSERT ON country_data "
            "BEGIN SELECT RAISE(ABORT, 'injected failure'); END;",
        )

        with pytest.raises(RuntimeError, match="injected failure"):
            imp.import_save(str(s0))
        assert imp.num_imported == 0

        # Remove trigger and retry the exact same save: must succeed and report imported=True!
        _run_external_sql(db_file, "DROP TRIGGER fail_once;")

        res = imp.import_save(str(s0))
        assert res["imported"] is True
        assert imp.num_imported == 1


def test_cli_parse_saves_native_continues_past_corrupt_save_and_across_games(tmp_path, monkeypatch):
    """Regression for PR #275 #5: one corrupt save must not lose valid saves or skip other games."""
    save_dir = tmp_path / "saves"
    _make_synthetic_sav(save_dir / "game_a" / "autosave_2200.01.01.sav", "2200.01.01", 10.0, 5.0)
    corrupt = save_dir / "game_a" / "autosave_2200.06.01.sav"
    corrupt.write_bytes(b"not a valid zip file")
    _make_synthetic_sav(save_dir / "game_a" / "autosave_2201.01.01.sav", "2201.01.01", 20.0, 8.0)
    _make_synthetic_sav(save_dir / "game_b" / "autosave_2200.01.01.sav", "2200.01.01", 12.0, 6.0)

    out_dir = tmp_path / "out"
    monkeypatch.setattr(config.CONFIG, "base_output_path", out_dir)
    monkeypatch.setattr(config.CONFIG, "backup_saves", False)
    monkeypatch.setattr(config.CONFIG, "keep_failed_saves", True)
    datamodel.dispose_engines()

    seen = []
    cli.f_parse_saves(save_path=save_dir, on_save_processed=seen.append)
    by_name = {(r.game_id, r.save_file.name): r for r in seen}
    assert len(seen) == 4
    assert by_name[("game_a", "autosave_2200.01.01.sav")].imported is True
    assert by_name[("game_a", "autosave_2200.06.01.sav")].imported is False
    assert by_name[("game_a", "autosave_2200.06.01.sav")].failures
    assert by_name[("game_a", "autosave_2201.01.01.sav")].imported is True
    assert by_name[("game_b", "autosave_2200.01.01.sav")].imported is True
    assert (out_dir / "failed_saves" / "game_a" / "autosave_2200.06.01.sav").exists()

    with sqlite3.connect(out_dir / "db" / "game_a.db") as con:
        assert con.execute("SELECT COUNT(*) FROM gamestate").fetchone()[0] == 2
    with sqlite3.connect(out_dir / "db" / "game_b.db") as con:
        assert con.execute("SELECT COUNT(*) FROM gamestate").fetchone()[0] == 1
    datamodel.dispose_engines()


def test_replace_existing_replaces_gamestate_and_snapshot_rows(tmp_path):
    s1_a = _make_synthetic_sav(tmp_path / "saves" / "g" / "a.sav", "2200.01.01", fleet_size=10.0, energy=5.0)
    s1_b = _make_synthetic_sav(tmp_path / "saves" / "g" / "b.sav", "2200.01.01", fleet_size=99.0, energy=42.0)
    db_file = tmp_path / "replace.db"

    with rust_parser.CampaignImporter(str(db_file), "g") as imp:
        assert imp.import_save(str(s1_a))["imported"] is True
        assert imp.import_save(str(s1_b), replace_existing=False)["imported"] is False
        assert imp.import_save(str(s1_b), replace_existing=True)["imported"] is True
        assert imp.num_imported == 1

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
    with rust_parser.CampaignImporter(str(db_file), "g") as imp:
        with pytest.raises(ValueError):
            imp.import_save(str(bad))
        assert imp.num_imported == 0


def test_malformed_name_map_does_not_hang(tmp_path):
    """Regression for PR #275 #1: stray item in a map after its first entry must terminate."""
    gs = (
        'version="4.6.2"\ndate="2200.01.01"\n'
        'country={ 0={ name={ key="UNE" { key="A" } } type="default" } }\n'
    )
    db_file = tmp_path / "malformed_map.db"
    with rust_parser.CampaignImporter(str(db_file), "g") as imp:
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
    with rust_parser.CampaignImporter(str(db_file), "g") as imp:
        assert imp.import_gamestate_str(gs1)["imported"] is True
    # Fresh importer forces SQLite hydration before save 2
    with rust_parser.CampaignImporter(str(db_file), "g") as imp:
        assert imp.import_gamestate_str(gs2)["imported"] is True

    with sqlite3.connect(db_file) as con:
        rows = con.execute(
            "SELECT start_date_days, end_date_days FROM historical_event WHERE event_type='researched_technology'"
        ).fetchall()
    assert rows == [(0, 359)]


def test_overlapped_path_rejects_stray_top_level_bytes_without_hanging(tmp_path):
    """Regression for Checkpoint 1 #2: >4.5 MB saves use overlapped scanner and must reject stray '}' or '>'."""
    filler = base64.b64encode(os.urandom(5_000_000)).decode("ascii")
    base_gs = (
        f'version="4.6.2"\ndate="2200.01.01"\n'
        f'filler="{filler}"\n'
        f'country={{ 0={{ name={{ key="UNE" }} type="default" }} }}\n'
    )
    db_file = tmp_path / "overlapped_bad.db"
    with rust_parser.CampaignImporter(str(db_file), "g") as imp:
        for label, suffix in (("brace", "\n}\n"), ("angle", "\n>\n")):
            bad = tmp_path / f"bad_{label}.sav"
            with zipfile.ZipFile(bad, "w", compression=zipfile.ZIP_DEFLATED) as zf:
                zf.writestr("meta", 'version="4.6.2"\ndate="2200.01.01"\n')
                zf.writestr("gamestate", base_gs + suffix)
            assert bad.stat().st_size >= 4_500_000
            with pytest.raises(ValueError):
                imp.import_save(str(bad))
        assert imp.num_imported == 0


def test_apply_settings_clears_importer_cache_on_mp_username_change(tmp_path, monkeypatch):
    """Regression for PR #275 #5: changing mp_username must invalidate cached importers."""
    closed = []

    class DummyImporter:
        def close(self):
            closed.append(True)

    monkeypatch.setattr(config.CONFIG, "mp_username", "alice")
    import_worker._IMPORTERS[(tmp_path / "g.db", "g", "alice")] = DummyImporter()
    try:
        snapshot = import_worker.settings_snapshot()
        snapshot["mp_username"] = "bob"
        import_worker._apply_settings(snapshot)
        assert closed == [True]
        assert import_worker._IMPORTERS == {}
    finally:
        import_worker._IMPORTERS.clear()


def test_real_save(tmp_path):
    # Test a real save end to end
    config.CONFIG.debug_mode = True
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
