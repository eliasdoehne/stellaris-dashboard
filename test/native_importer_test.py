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
    cli.f_parse_saves(save_path=save_dir, on_save_processed=seen.append, native=True)
    assert len(seen) == 2
    assert all(r.parsed and r.imported for r in seen)
    assert (out_dir / "db" / "g3.db").exists()
    datamodel.dispose_engines()
