import logging
import pathlib
import time

import pytest

from stellarisdashboard import activity, config, datamodel, import_worker
from stellarisdashboard.dashboard_app import activity_page, flask_app


@pytest.fixture(autouse=True)
def fresh(tmp_path, monkeypatch):
    monkeypatch.setattr(config.CONFIG, "base_output_path", tmp_path / "out")
    monkeypatch.setattr(config.CONFIG, "save_file_path", tmp_path / "saves")
    activity.STORE.reset()
    yield
    activity.STORE.reset()


@pytest.fixture
def client():
    return flask_app.test_client()


def record(game_id="game1", save="autosave_2210.01.01.sav", date="2210.01.01", **fields):
    r = import_worker.ImportResult(game_id=game_id, save_file=pathlib.Path("/saves") / game_id / save, game_date=date)
    r.parsed = True
    r.imported = True
    r.timings = {"parse": 1.5, "import": 2.5}
    r.commit_seconds = 0.25
    r.processor_timings = [("planet_models", 1.2, "ok"), ("leaders", 0.4, "ok")]
    r.finished_at = time.time()
    for key, value in fields.items():
        setattr(r, key, value)
    return activity.STORE.record_import(r, activity.SOURCE_WATCHER)


def log(message, level=logging.INFO, game_id=None):
    logging.getLogger("stellarisdashboard.test").log(level, message, extra=activity.game_extra(game_id))


def test_whole_dashboard_page(client):
    record()
    log("something general")
    html = client.get("/activity/").get_data(as_text=True)
    assert "autosave_2210.01.01.sav" in html
    assert "planet_models" in html  # slowest steps
    assert "something general" in html
    assert 'class="rail-link is-active"' in html and "Activity" in html


def test_game_page_shows_only_the_game(client):
    record("game1")
    record("game2", save="other_game.sav")
    log("about game1", game_id="game1")
    log("about game2", game_id="game2")
    log("general message")
    html = client.get("/activity/game1").get_data(as_text=True)
    assert "autosave_2210.01.01.sav" in html and "other_game.sav" not in html
    assert "about game1" in html and "about game2" not in html
    assert "general message" not in html  # general messages are opt-in on a game's page
    assert "This game" in html


def test_unknown_game(client):
    response = client.get("/activity/no_such_game")
    assert "no_such_game" in response.get_data(as_text=True)


def test_imports_fragment_is_only_sent_when_there_is_a_new_import(client):
    first = record()
    assert client.get(f"/activity/imports?known={first.seq}").status_code == 204
    second = record(save="autosave_2220.01.01.sav", date="2220.01.01")
    response = client.get(f"/activity/imports?known={first.seq}")
    assert response.status_code == 200
    assert "autosave_2220.01.01.sav" in response.get_data(as_text=True)
    assert f'"known": {second.seq}' in response.get_data(as_text=True)


def test_log_lines_after_a_sequence_number(client):
    log("old line")
    seq = activity.LOG.last_seq
    log("new line")
    response = client.get(f"/activity/log?after={seq}")
    text = response.get_data(as_text=True)
    assert "new line" in text and "old line" not in text
    assert response.headers["X-Log-Seq"] == str(activity.LOG.last_seq)
    problems = client.get("/activity/log?level=problems").get_data(as_text=True)
    assert "new line" not in problems


def test_log_download(client):
    log("about game1", level=logging.WARNING, game_id="game1")
    log("general line")
    response = client.get("/activity/log.txt?game=game1")
    assert response.headers["Content-Disposition"] == 'attachment; filename="stellaris-dashboard-log-game1.txt"'
    text = response.get_data(as_text=True)
    assert "WARNING - about game1" in text and "general line" not in text


def test_chip_on_every_page(client):
    html = client.get("/settings/").get_data(as_text=True)
    assert 'id="run-chip"' in html and "/activity/chip" in html


def test_chip_follows_new_imports_and_toasts_problems(client):
    seen = activity.STORE.last_import_seq
    record(date="2230.01.01")
    html = client.get(f"/activity/chip?game=game1&date=2220.01.01&seen={seen}").get_data(as_text=True)
    assert "2230.01.01" in html and "is-fresh" in html and "toast" not in html
    seen = activity.STORE.last_import_seq
    record(save="broken.sav", imported=False, parsed=False, failures=[{"stage": "parse", "error": "ValueError: bad zip"}])
    html = client.get(f"/activity/chip?game=game1&date=2230.01.01&seen={seen}").get_data(as_text=True)
    assert "run-chip--problem" in html
    assert 'hx-swap-oob="innerHTML"' in html and "broken.sav" in html
    # a failure of another game does not concern this game's chip
    seen = activity.STORE.last_import_seq
    record("game2", save="b.sav", imported=False, parsed=False, error="died")
    assert "toast" not in client.get(f"/activity/chip?game=game1&seen={seen}").get_data(as_text=True)


class FakePool:
    size = 2

    def __init__(self, jobs):
        self.jobs = jobs

    def snapshot(self):
        return self.jobs


def test_status_while_importing(client, monkeypatch):
    running = import_worker.QueuedJob("game1", pathlib.Path("/s/game1/a.sav"), import_worker.QueuedJob.RUNNING, time.time() - 3)
    waiting = import_worker.QueuedJob("game1", pathlib.Path("/s/game1/b.sav"), import_worker.QueuedJob.QUEUED, None)
    monkeypatch.setattr(import_worker, "current_import_worker", lambda: FakePool([running, waiting]))
    status = activity_page.get_status("game1")
    assert status.state == activity_page.STATE_IMPORTING
    assert status.summary == "Importing a.sav"
    assert activity_page.get_status("game2").state != activity_page.STATE_IMPORTING
    html = client.get("/activity/status?game=game1").get_data(as_text=True)
    assert "Importing a.sav" in html and "Running for 3 s" in html and "1 save waiting" in html


def test_status_states(tmp_path):
    assert activity_page.get_status().state == activity_page.STATE_OFF  # no watcher in the tests
    activity.STORE.watcher_started(tmp_path)
    assert activity_page.get_status().state == activity_page.STATE_IDLE
    record(imported=False, parsed=False, failures=[{"stage": "parse", "error": "x"}])
    assert activity_page.get_status("game1").state == activity_page.STATE_PROBLEM
    record(save="next.sav")
    assert activity_page.get_status("game1").state == activity_page.STATE_IDLE


@pytest.mark.parametrize(
    "seconds, text",
    [(None, "–"), (0.0123, "12 ms"), (1.234, "1.23 s"), (12.34, "12.3 s"), (75, "1 min 15 s"), (3725, "1 h 2 min")],
)
def test_format_duration(seconds, text):
    assert activity_page.format_duration(seconds) == text


def test_format_bytes():
    assert activity_page.format_bytes(512) == "512 B"
    assert activity_page.format_bytes(2.5 * 1024 * 1024) == "2.5 MB"
    assert activity_page.format_bytes(None) == "–"


def store(game_id="game1", save="stored.sav", log=(), outcome_failed=False, **fields):
    """An import stored in the game's database by the worker (import_worker._store_import_log)."""
    with datamodel.get_db_session(game_id, write=True):
        pass  # makes the database
    r = import_worker.ImportResult(game_id=game_id, save_file=pathlib.Path("/saves") / game_id / save, game_date="2205.01.01")
    r.parsed = not outcome_failed
    r.imported = not outcome_failed
    r.timings = {"parse": 1.0, "import": 2.0}
    r.processor_timings = [("planet_models", 1.5, "ok")]
    r.started_at, r.finished_at = time.time() - 86400 * 400, time.time() - 86400 * 400 + 3
    r.log = list(log)
    for key, value in fields.items():
        setattr(r, key, value)
    import_worker._store_import_log(r)
    assert r.log_id is not None
    return r


@pytest.fixture
def engines():
    datamodel.dispose_engines()  # engines of earlier tests point into their output folders
    yield
    datamodel.dispose_engines()


def test_game_page_lists_the_imports_stored_in_its_database(client, engines):
    store(save="old.sav", log=[(1200, logging.WARNING, "parsing.timeline", "Something odd\nwith more text")])
    store(save="older_failure.sav", outcome_failed=True)
    # this run: an import that was stored (listed once) and one that was not (e.g. the worker died)
    stored_now = store(save="new.sav")
    activity.STORE.record_import(stored_now, activity.SOURCE_WATCHER)
    record(save="unstored.sav")
    html = client.get("/activity/game1").get_data(as_text=True)
    for save in ("old.sav", "older_failure.sav", "new.sav", "unstored.sav"):
        assert html.count(f">{save}<") == 1, save
    assert "Something odd" in html and "with more text" in html  # the log of the import
    assert "Log of this import" in html
    assert 'data-import-key="db-1"' in html and 'data-import-key="run-' in html
    assert ">3<" in html  # saves imported: old, new and unstored
    assert "1 with errors" in html
    # a year ago: shown with its date
    assert time.strftime("%Y-%m-%d", time.localtime(time.time() - 86400 * 400)) in html
    # the whole dashboard's page shows this run only
    html = client.get("/activity/").get_data(as_text=True)
    assert "new.sav" in html and "unstored.sav" in html and "old.sav" not in html


def test_status_after_a_restart_names_the_last_stored_import(client, engines):
    store(save="old.sav")
    html = client.get("/activity/status?game=game1").get_data(as_text=True)
    assert "Last save imported" in html and "2205.01.01" in html
    assert "Last save imported" in client.get("/activity/game1").get_data(as_text=True)


def test_game_page_without_a_database(client, engines):
    record("brand_new", save="first.sav", imported=False, parsed=False, error="boom")
    html = client.get("/activity/brand_new").get_data(as_text=True)
    assert "first.sav" in html
    assert not (config.CONFIG.db_path / "brand_new.db").exists()


@pytest.mark.parametrize(
    "offset, pattern",
    [(0, "%H:%M:%S"), (-86400 * 400, "%Y-%m-%d")],
)
def test_format_when(offset, pattern):
    now = time.time()
    assert activity_page.format_when(now + offset, now) == time.strftime(pattern, time.localtime(now + offset))
