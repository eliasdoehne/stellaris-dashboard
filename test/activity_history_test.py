import logging
import pathlib
import sqlite3

import pytest

from stellarisdashboard import activity, activity_history, config, import_worker
from stellarisdashboard.dashboard_app import flask_app


@pytest.fixture(autouse=True)
def fresh(tmp_path, monkeypatch):
    monkeypatch.setattr(config.CONFIG, "base_output_path", tmp_path / "out")
    monkeypatch.setattr(config.CONFIG, "save_file_path", tmp_path / "saves")
    activity.STORE.reset()
    yield
    activity_history.stop()
    activity.STORE.reset()


@pytest.fixture
def session(monkeypatch):
    """Runs a function like a session of the dashboard, which ends after it."""
    number = 0

    def run(function):
        nonlocal number
        number += 1
        monkeypatch.setattr(activity_history, "_SESSION", f"session {number}")
        activity_history._read.cache_clear()
        activity_history.start()
        result = function()
        activity_history.stop()
        activity.STORE.reset()
        return result

    yield run
    activity_history._read.cache_clear()


def record(date, game_id="game1", **fields):
    values = dict(imported=True, parse_seconds=0.2, import_seconds=0.05, save_size=1000, db_size=2000)
    result = import_worker.ImportResult(game_id, pathlib.Path(f"/saves/autosave_{date}.sav"), date, **{**values, **fields})
    return activity.STORE.record_import(result)


def log(message, game_id="game1", level=logging.INFO):
    logging.getLogger("stellarisdashboard.test").log(level, message, extra=activity.game_extra(game_id))


def stored(table):
    with sqlite3.connect(activity_history.history_file()) as connection:
        return connection.execute(f"SELECT count(*) FROM {table}").fetchone()[0]


def test_imports_of_earlier_sessions_are_kept_per_game(session):
    first = session(lambda: record("2200.01.01"))
    second = session(lambda: [record("2201.01.01", error="broken", failed_stage="parse", imported=False), record("2200.01.01", "game2")][0])
    earlier = session(lambda: activity_history.earlier_imports("game1"))
    assert [r.seq for r in earlier] == [-2, -1]
    for kept, original in zip(earlier, (first, second)):
        assert {**vars(kept), "seq": 0} == {**vars(original), "seq": 0}


def test_what_happens_now_is_not_an_earlier_session(session):
    def play():
        record("2200.01.01")
        log("hello")
        activity_history.stop()  # writes everything
        return activity_history.earlier_imports("game1") + activity_history.earlier_log("game1")

    assert session(play) == []
    assert stored("imports") == stored("log") == 1


def test_only_messages_about_a_game_are_kept(session):
    def play():
        log("about the game", level=logging.WARNING)
        log("general", game_id=None)
        log("too detailed", level=logging.DEBUG)

    session(play)
    assert [e.message for e in session(lambda: activity_history.earlier_log("game1"))] == ["about the game"]
    assert stored("log") == 1


def test_old_entries_are_deleted_per_game(session, monkeypatch):
    table = activity_history._Table("imports", activity.ImportRecord, 3)
    monkeypatch.setattr(activity_history, "_IMPORTS", table)
    monkeypatch.setattr(activity_history, "_TABLES", (table, activity_history._LOG))
    session(lambda: record("2200.01.01", "game2"))
    for year in range(2200, 2206):
        session(lambda: record(f"{year}.01.01"))
    assert stored("imports") == 4
    assert [r.game_date for r in session(lambda: activity_history.earlier_imports("game1"))] == [
        "2203.01.01", "2204.01.01", "2205.01.01"
    ]
    assert len(session(lambda: activity_history.earlier_imports("game2"))) == 1


def test_tables_of_another_version_are_replaced(session, monkeypatch):
    session(lambda: record("2200.01.01"))
    monkeypatch.setattr(activity_history, "_VERSION", 2)
    assert session(lambda: activity_history.earlier_imports("game1")) == []
    session(lambda: record("2201.01.01"))
    assert [r.game_date for r in session(lambda: activity_history.earlier_imports("game1"))] == ["2201.01.01"]


def test_a_broken_file_does_not_disturb(session, caplog):
    file = activity_history.history_file()
    file.parent.mkdir(parents=True)
    file.write_text("this is not a database, but it is long enough to look like one" * 20)
    session(lambda: [record("2200.01.01"), log("hello")])
    assert session(lambda: activity_history.earlier_imports("game1")) == []
    assert caplog.text.count("Could not keep the activity") == 1


def test_nothing_is_kept_unless_started():
    record("2200.01.01")
    log("hello")
    assert not activity_history.history_file().exists()


def test_page_of_a_game_shows_earlier_sessions(session):
    def play():
        record("2200.01.01")
        log("a message of yesterday")
        log("about the other game", "game2")

    session(play)

    def look():
        record("2210.01.01", parse_seconds=0.4)
        client = flask_app.test_client()
        return [client.get(url).get_data(as_text=True) for url in ("/activity/game1", "/activity/log.txt?game=game1", "/activity/")]

    game, text, all_games = session(look)
    assert "autosave_2200.01.01.sav" in game and "autosave_2210.01.01.sav" in game
    assert "2 saves" in game  # in the histogram
    assert "a message of yesterday" in game and "a message of yesterday" in text
    assert "about the other game" not in game
    assert "a message of yesterday" not in all_games
