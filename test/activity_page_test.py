import logging
import pathlib
import time

import pytest

from stellarisdashboard import activity, config, import_worker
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
