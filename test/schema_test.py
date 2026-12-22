"""The schema of the game databases, and what happens to databases with another one."""

import datetime
import sqlite3
import threading

import pytest
import rust_parser

from game_db import write_session
from importer_helpers import import_gamestate_dict
from stellarisdashboard import bulk_import, config, datamodel, schema
from stellarisdashboard.dashboard_app import activity_page, flask_app


@pytest.fixture(autouse=True)
def output(tmp_path, monkeypatch):
    monkeypatch.setattr(config.CONFIG, "base_output_path", tmp_path)
    datamodel.dispose_engines()
    yield
    datamodel.dispose_engines()


def _outdated_database(game_id="old"):
    db_file = config.CONFIG.db_path / f"{game_id}.db"
    db_file.parent.mkdir(parents=True, exist_ok=True)
    connection = sqlite3.connect(db_file)
    connection.executescript("PRAGMA journal_mode = WAL; CREATE TABLE game (x); INSERT INTO game VALUES (42)")
    connection.close()
    return db_file


def _version(db_file):
    connection = sqlite3.connect(db_file)
    try:
        return connection.execute("PRAGMA user_version").fetchone()[0]
    finally:
        connection.close()


def test_the_schema_file_and_the_importer_match_the_models():
    hint = "run `uv run python -m stellarisdashboard.schema && uv sync --reinstall-package rust_parser`"
    assert schema.SCHEMA_FILE.read_text(encoding="utf-8") == schema.schema_sql(), hint
    assert rust_parser.SCHEMA_SQL == schema.schema_sql(), hint
    assert 0 < rust_parser.SCHEMA_VERSION < 2**31


def test_outdated_databases_are_not_shown(caplog):
    _outdated_database()
    with write_session("new") as session:
        game = datamodel.Game(
            game_name="new",
            player_country_name="Player",
            db_galaxy_template="medium",
            db_galaxy_shape="elliptical",
            db_difficulty="ensign",
            db_last_updated=datetime.datetime(2300, 1, 1),
        )
        session.add(datamodel.GameState(date=0, game=game))
        session.commit()
    for _ in range(2):
        assert list(datamodel.get_available_games_dict()) == ["new"]
    assert [r.levelname for r in caplog.records if "another version" in r.getMessage()] == ["WARNING"]


def test_the_saves_of_a_game_with_an_outdated_database_can_be_imported(tmp_path, monkeypatch):
    _outdated_database()
    save_file = tmp_path / "saves" / "old" / "autosave_2200.02.01.sav"
    save_file.parent.mkdir(parents=True)
    save_file.touch()
    monkeypatch.setattr(config.CONFIG, "save_file_path", tmp_path / "saves")
    assert [s.path for s in bulk_import.get_import_plan("old").to_import] == [save_file]
    assert flask_app.test_client().get("/import/plan/old").status_code == 200


def test_the_importer_renames_an_outdated_database():
    for n in (1, 2):
        db_file = _outdated_database()
        assert datamodel.get_available_games_dict() == {}  # the dashboard must not keep the file open
        import_gamestate_dict(db_file, {})
        assert _version(db_file) == rust_parser.SCHEMA_VERSION
        connection = sqlite3.connect(db_file.with_name(f"old.db.outdated{n}"))
        assert connection.execute("SELECT x FROM game").fetchone() == (42,)
        connection.close()
        datamodel.invalidate_game("old")
        assert list(datamodel.get_available_games_dict()) == ["old"]
        datamodel.dispose_engines()
        db_file.unlink()


def test_sessions_cannot_write():
    with write_session("g"):
        pass
    with datamodel.get_db_session("g") as session:
        session.add(datamodel.Game(game_name="g"))
        with pytest.raises(Exception, match="readonly"):
            session.commit()


def test_reading_does_not_create_a_database():
    with pytest.raises(Exception, match="unable to open"):
        with datamodel.get_db_session("missing") as session:
            session.query(datamodel.Game).all()
    assert not (config.CONFIG.db_path / "missing.db").exists()


def test_the_importer_waits_for_readers_of_an_outdated_database():
    db_file = _outdated_database()
    reader = sqlite3.connect(db_file, check_same_thread=False)
    reader.execute("SELECT x FROM game").fetchone()
    timer = threading.Timer(0.5, reader.close)  # until then, Windows does not rename the file
    timer.start()
    import_gamestate_dict(db_file, {})
    timer.join()
    assert _version(db_file) == rust_parser.SCHEMA_VERSION
    assert db_file.with_name("old.db.outdated1").exists()


def test_the_home_page_names_games_with_an_outdated_database(monkeypatch):
    monkeypatch.setattr(datamodel.GameIndex, "_SCAN_INTERVAL", 0.0)
    client = flask_app.test_client()
    assert "first time" in client.get("/").text
    db_file = _outdated_database("old_game")
    for _ in range(2):  # also when the file is not read again
        page = client.get("/").text
        assert "Some games are not shown" in page and "old_game" in page
        assert "first time" not in page
    import_gamestate_dict(db_file, {})
    assert "Some games are not shown" not in client.get("/").text


def test_the_activity_page_expects_outdated_databases(caplog):
    _outdated_database()
    facts = activity_page._database_facts("old")
    assert facts["db_size"] is None and facts["num_gamestates"] == 0
    assert not caplog.records


def test_unreadable_databases_are_closed():
    db_file = config.CONFIG.db_path / "broken.db"
    db_file.parent.mkdir(parents=True, exist_ok=True)
    db_file.write_bytes(b"not a database" * 100)
    with pytest.raises(sqlite3.DatabaseError) as error:
        datamodel._connect(db_file)
    db_file.unlink()  # fails on Windows if it is open; `error` keeps the frame of _connect alive
    assert error.value
