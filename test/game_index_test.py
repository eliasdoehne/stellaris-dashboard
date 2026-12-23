import calendar
import datetime
import os
import threading
import time

import pytest

from stellarisdashboard import config, datamodel
from stellarisdashboard.dashboard_app import flask_app, utils
from game_db import write_session


@pytest.fixture(autouse=True)
def isolated_env(tmp_path, monkeypatch):
    monkeypatch.setattr(config.CONFIG, "base_output_path", tmp_path / "out")
    # these tests change files between accesses: scan on every access
    monkeypatch.setattr(datamodel.GameIndex, "_SCAN_INTERVAL", 0.0)
    datamodel.dispose_engines()
    yield
    datamodel.dispose_engines()


def _make_game(game_id, dates=(360,), country="United Nations", mtime=None):
    with write_session(game_id) as session:
        game = datamodel.Game(
            game_name=game_id,
            player_country_name=country,
            db_galaxy_template="medium",
            db_galaxy_shape="elliptical",
            db_difficulty="ensign",
            db_last_updated=datetime.datetime(2026, 1, 2, 3, 4),
        )
        session.add(game)
        session.flush()
        for date in dates:
            session.add(datamodel.GameState(game_id=game.game_id, date=date))
        session.commit()
    if mtime is not None:
        _set_mtime(game_id, mtime)


def _add_gamestate(game_id, date):
    with write_session(game_id) as session:
        game = session.query(datamodel.Game).one()
        session.add(datamodel.GameState(game_id=game.game_id, date=date))
        session.commit()


def _set_mtime(game_id, seconds):
    db_file = config.CONFIG.db_path / f"{game_id}.db"
    os.utime(db_file, (seconds, seconds))


def _count_reads(monkeypatch):
    reads = []
    original = datamodel.GameIndex._read_game
    monkeypatch.setattr(datamodel.GameIndex, "_read_game", staticmethod(lambda g: reads.append(g) or original(g)))
    return reads


def test_info_has_the_fields_callers_use():
    _make_game("alpha", dates=(360, 720))
    info = datamodel.get_available_games_dict()["alpha"]
    assert set(info) == {"game_id", "game_date", "num_saves", "country_name", "difficulty", "galaxy", "last_updated"}
    assert info["game_id"] == "alpha"
    assert info["game_date"] == datamodel.days_to_date(720)
    assert info["num_saves"] == 2
    stored_utc = calendar.timegm((2026, 1, 2, 3, 4, 0))
    assert info["last_updated"] == time.strftime("%Y.%m.%d %H:%M", time.localtime(stored_utc))


def test_unchanged_games_are_not_read_again(monkeypatch):
    _make_game("alpha")
    _make_game("beta")
    datamodel.get_available_games_dict()
    reads = _count_reads(monkeypatch)
    for _ in range(3):
        datamodel.get_available_games_dict()
        datamodel.get_available_games_dict()
    assert reads == []


def test_only_the_changed_game_is_read_again(monkeypatch):
    _make_game("alpha")
    _make_game("beta")
    assert datamodel.get_available_games_dict()["alpha"]["num_saves"] == 1
    reads = _count_reads(monkeypatch)
    _add_gamestate("alpha", 720)  # another process would change the db or its WAL the same way
    games = datamodel.get_available_games_dict()
    assert games["alpha"]["num_saves"] == 2
    assert games["alpha"]["game_date"] == datamodel.days_to_date(720)
    assert set(reads) == {"alpha"}


def test_invalidate_one_game_and_all_games(monkeypatch):
    _make_game("alpha")
    _make_game("beta")
    datamodel.get_available_games_dict()
    reads = _count_reads(monkeypatch)
    datamodel.invalidate_game("beta")
    datamodel.get_available_games_dict()
    assert reads == ["beta"]
    datamodel.GAME_INDEX.invalidate()
    datamodel.get_available_games_dict()
    assert sorted(reads[1:]) == ["alpha", "beta"]
    datamodel.invalidate_game("not-a-game")  # harmless


def test_dispose_engines_forgets_the_index(monkeypatch, tmp_path):
    _make_game("alpha")
    assert list(datamodel.get_available_games_dict()) == ["alpha"]
    monkeypatch.setattr(config.CONFIG, "base_output_path", tmp_path / "other")
    datamodel.dispose_engines()
    assert datamodel.get_available_games_dict() == {}


def test_changed_output_folder_is_noticed_without_dispose(monkeypatch, tmp_path):
    _make_game("alpha")
    datamodel.get_available_games_dict()
    monkeypatch.setattr(config.CONFIG, "base_output_path", tmp_path / "other")
    assert datamodel.get_available_games_dict() == {}


def test_a_game_is_found_by_the_prefix_of_its_id():
    _make_game("alpha_1", mtime=1000)
    _make_game("alpha_2", mtime=2000)
    _make_game("beta_1", mtime=3000)
    for prefix, game_id in (("alpha", "alpha_2"), ("alpha_1", "alpha_1"), ("", "beta_1")):
        assert utils.find_game(prefix)["game_id"] == game_id
    client = flask_app.test_client()
    for page in ("/overview/", "/history/", "/galaxy/", "/codex/", "/activity/", "/timeline/?game_name="):
        assert client.get(f"{page}alpha_1").status_code == 200
        response = client.get(f"{page}gamma")
        assert response.status_code == 404 and "gamma" in response.get_data(as_text=True)


def test_ordering_is_by_database_mtime_newest_first():
    _make_game("a", mtime=3000)
    _make_game("b", mtime=1000)
    _make_game("c", mtime=2000)
    assert list(datamodel.get_available_games_dict()) == ["a", "c", "b"]
    _set_mtime("b", 5000)
    assert list(datamodel.get_available_games_dict()) == ["b", "a", "c"]


def test_vanished_and_new_games():
    _make_game("alpha")
    _make_game("beta")
    assert set(datamodel.get_available_games_dict()) == {"alpha", "beta"}
    datamodel.dispose_engines()
    (config.CONFIG.db_path / "alpha.db").unlink()
    for suffix in ("-wal", "-shm"):
        (config.CONFIG.db_path / f"alpha.db{suffix}").unlink(missing_ok=True)
    assert set(datamodel.get_available_games_dict()) == {"beta"}
    _make_game("gamma")
    assert set(datamodel.get_available_games_dict()) == {"beta", "gamma"}


def test_database_without_a_game_is_not_available():
    _make_game("alpha")
    with write_session("empty"):
        pass  # creates the schema only
    assert set(datamodel.get_available_games_dict()) == {"alpha"}


def test_a_broken_database_does_not_hide_the_others(tmp_path):
    _make_game("alpha")
    (config.CONFIG.db_path / "junk.db").write_text("not a database")
    assert set(datamodel.get_available_games_dict()) == {"alpha"}


def test_concurrent_access_is_safe():
    for name in ("a", "b", "c"):
        _make_game(name)
    errors = []

    def work():
        try:
            for _ in range(20):
                assert set(datamodel.get_available_games_dict()) == {"a", "b", "c"}
                datamodel.invalidate_game("b")
        except Exception as e:  # pragma: no cover
            errors.append(e)

    threads = [threading.Thread(target=work) for _ in range(4)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    assert errors == []


def test_scans_are_throttled_but_invalidation_is_immediate(monkeypatch):
    monkeypatch.setattr(datamodel.GameIndex, "_SCAN_INTERVAL", 60.0)
    _make_game("g1", dates=(360,))
    assert datamodel.get_available_games_dict()["g1"]["num_saves"] == 1
    scans = []
    original_scan = datamodel.GameIndex._scan
    monkeypatch.setattr(datamodel.GameIndex, "_scan", staticmethod(lambda f: scans.append(1) or original_scan(f)))
    _add_gamestate("g1", 720)
    # within the interval the folder is not scanned again
    assert datamodel.get_available_games_dict()["g1"]["num_saves"] == 1
    assert scans == []
    # an import in this process invalidates the game, which is read again at once
    datamodel.invalidate_game("g1")
    assert datamodel.get_available_games_dict()["g1"]["num_saves"] == 2
    assert scans == [1]


def test_transient_read_error_is_retried_and_not_cached(monkeypatch):
    monkeypatch.setattr(datamodel.GameIndex, "_RETRY_INTERVAL", 0.0)
    _make_game("alpha")
    original = datamodel.GameIndex._read_game
    attempts = []

    def flaky(game_id):
        attempts.append(game_id)
        if len(attempts) == 1:
            raise OSError("busy")
        return original(game_id)

    monkeypatch.setattr(datamodel.GameIndex, "_read_game", staticmethod(flaky))
    assert datamodel.get_available_games_dict() == {}
    assert "alpha" in datamodel.get_available_games_dict()
    assert attempts == ["alpha", "alpha"]


def test_broken_database_backs_off_instead_of_retrying_every_call(monkeypatch):
    monkeypatch.setattr(datamodel.GameIndex, "_RETRY_INTERVAL", 60.0)
    _make_game("alpha")
    (config.CONFIG.db_path / "junk.db").write_text("not a database")
    reads = _count_reads(monkeypatch)
    for _ in range(20):
        assert set(datamodel.get_available_games_dict()) == {"alpha"}
    assert reads.count("junk") == 1
    # Explicit invalidation clears the backoff immediately.
    datamodel.invalidate_game("junk")
    assert set(datamodel.get_available_games_dict()) == {"alpha"}
    assert reads.count("junk") == 2


def test_concurrent_reader_after_invalidate_waits_for_fresh_data(monkeypatch):
    _make_game("alpha", dates=(360,))
    assert datamodel.get_available_games_dict()["alpha"]["num_saves"] == 1
    _add_gamestate("alpha", 720)
    entered = threading.Event()
    release = threading.Event()
    original = datamodel.GameIndex._read_game

    def slow_read(game_id):
        if game_id == "alpha":
            entered.set()
            release.wait(timeout=5.0)
        return original(game_id)

    monkeypatch.setattr(datamodel.GameIndex, "_read_game", staticmethod(slow_read))
    datamodel.invalidate_game("alpha")
    results = []

    t1 = threading.Thread(target=lambda: results.append(datamodel.get_available_games_dict()["alpha"]["num_saves"]))
    t1.start()
    assert entered.wait(timeout=5.0)
    t2 = threading.Thread(target=lambda: results.append(datamodel.get_available_games_dict()["alpha"]["num_saves"]))
    t2.start()
    # Give t2 a moment to ask while t1 is mid-read; it must wait and see 2, not stale 1.
    threading.Event().wait(0.05)
    release.set()
    t1.join(timeout=5.0)
    t2.join(timeout=5.0)
    assert results == [2, 2]


def test_empty_zero_save_database_is_cached_as_omitted(monkeypatch):
    with write_session("zero"):
        pass
    assert datamodel.get_available_games_dict() == {}
    reads = _count_reads(monkeypatch)
    assert datamodel.get_available_games_dict() == {}
    assert reads == []
