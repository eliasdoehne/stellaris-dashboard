"""The schema of the game databases, and what happens to databases with another one."""

import sqlite3

import pytest
import rust_parser

from game_db import write_session
from importer_helpers import import_gamestate_dict
from stellarisdashboard import config, datamodel, schema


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
        session.add(datamodel.Game(game_name="new"))
        session.commit()
    assert datamodel.get_known_games() == ["new"]
    assert datamodel.get_known_games() == ["new"]
    assert [r.levelname for r in caplog.records if "another version" in r.getMessage()] == ["WARNING"]


def test_the_importer_renames_an_outdated_database():
    for n in (1, 2):
        db_file = _outdated_database()
        assert datamodel.get_known_games() == []  # the dashboard must not keep the file open
        import_gamestate_dict(db_file, {})
        assert _version(db_file) == rust_parser.SCHEMA_VERSION
        connection = sqlite3.connect(db_file.with_name(f"old.db.outdated{n}"))
        assert connection.execute("SELECT x FROM game").fetchone() == (42,)
        connection.close()
        datamodel.invalidate_game("old")
        assert datamodel.get_known_games() == ["old"]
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
