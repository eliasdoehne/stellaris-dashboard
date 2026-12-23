import json
import logging
import pathlib
import time
from html.parser import HTMLParser

import pytest

from game_db import write_session
from stellarisdashboard import activity, config, datamodel, import_worker, save_backup, serving_cache
from stellarisdashboard.dashboard_app import activity_page, flask_app


@pytest.fixture(autouse=True)
def fresh(tmp_path, monkeypatch):
    monkeypatch.setattr(config.CONFIG, "base_output_path", tmp_path / "out")
    monkeypatch.setattr(config.CONFIG, "save_file_path", tmp_path / "saves")
    activity.STORE.reset()
    yield
    activity.STORE.reset()


@pytest.fixture
def engines():
    datamodel.dispose_engines()
    yield
    datamodel.dispose_engines()


@pytest.fixture
def client():
    return flask_app.test_client()


def record(game_id="game1", save="autosave_2210.01.01.sav", date="2210.01.01", **fields):
    r = import_worker.ImportResult(game_id=game_id, save_file=pathlib.Path("/saves") / game_id / save, game_date=date)
    r.imported = "error" not in fields
    r.parse_seconds, r.import_seconds = 1.5, 2.5
    for key, value in fields.items():
        setattr(r, key, value)
    return activity.STORE.record_import(r, activity.SOURCE_WATCHER)


def save_import(date="2210.01.01", game_id="game1", **fields):
    """An import in the database of a game."""
    values = dict(finished_at=time.time(), parse_seconds=1.5, import_seconds=2.5, save_size=2_000_000, db_size=8_000_000)
    values["save_path"] = str(pathlib.Path("/saves") / game_id / f"autosave_{date}.sav")
    with write_session(game_id) as session:
        session.add(datamodel.SaveImport(date=datamodel.date_to_days(date), **{**values, **fields}))
        session.commit()


def log(message, level=logging.INFO, game_id=None):
    logging.getLogger("stellarisdashboard.test").log(level, message, extra=activity.game_extra(game_id))


def test_whole_dashboard_page(client, monkeypatch):
    monkeypatch.setattr(
        datamodel,
        "get_available_games_dict",
        lambda: {"game1": {"country_name": "United Nations", "game_date": "2210.01.01", "galaxy": "Medium", "difficulty": "Ensign", "last_updated": "2026-12-18"}},
    )
    record()
    log("something general")
    log("game1 2210.01.01 Processed Gamestate", game_id="game1")
    html = client.get("/activity/").get_data(as_text=True)
    assert "something general" in html
    assert 'act-kpis--2' in html
    assert 'class="rail-link is-active"' in html and "Activity" in html
    assert "data-import-charts" not in html  # only on the page of a game
    assert "page-subtitle" not in html
    assert "Kept in memory" not in html
    assert "Imports are kept in memory" not in html
    # nothing comes after the log
    assert html.index('id="act-log-title"') > max(html.index("act-games-date"), html.index("Settings file"))
    assert "2210.01.01 Processed Gamestate" in html
    assert "act-games-date" in html and "2210.01.01" in html
    assert ">test<" in html  # short_logger_name
    # no game selected: Activity sits in the utility group
    utility = html.split("rail-group--utility", 1)[1].split("</div>", 1)[0]
    assert 'href="/activity"' in utility


def test_game_page_shows_only_the_game_and_stays_in_game_rail(client, engines):
    record("game1")
    record("game2", save="other_game.sav")
    save_import()
    log("about game1", game_id="game1")
    log("about game2", game_id="game2")
    log("general message")
    html = client.get("/activity/game1").get_data(as_text=True)
    assert "autosave_2210.01.01.sav" in html and "other_game.sav" not in html
    assert "about game1" in html and "about game2" not in html
    assert "general message" not in html  # general messages are opt-in on a game's page
    assert "This game" in html and "All games" in html
    assert "act-kpis--4" in html
    assert html.count("<figure") == 5
    assert "1.50 s" in html and "2.50 s" in html  # the parts of the latest import
    assert "Database file" in html and "Failed save copies" in html
    assert "Log of this import" not in html
    assert "page-subtitle" not in html
    assert "Kept in memory" not in html
    assert "Imports are kept in memory" not in html
    # game selected: Activity sits in the main game rail, not duplicated in the utility group
    assert 'href="/activity/game1"' in html.split("rail-group--utility", 1)[0]
    utility = html.split("rail-group--utility", 1)[1].split("</div>", 1)[0]
    assert "Activity" not in utility


def test_all_games_scope_keeps_selected_game_in_shell(client, monkeypatch):
    monkeypatch.setattr(
        datamodel,
        "get_available_games_dict",
        lambda: {
            "game1": {"country_name": "United Nations", "game_date": "2210.01.01", "galaxy": "Medium", "difficulty": "Ensign", "last_updated": "2026-12-18"},
            "game2": {"country_name": "Bilnoc Autocracy", "game_date": "2220.01.01", "galaxy": "Small", "difficulty": "Ensign", "last_updated": "2026-12-18"},
        },
    )
    record("game1", save="one.sav")
    record("game2", save="two.sav")
    html = client.get("/activity/game1?scope=all").get_data(as_text=True)
    # sidebar and breadcrumb stay anchored to game1
    assert "United Nations" in html
    assert 'href="/overview/game1"' in html
    assert 'href="/timeline/?game_name=game1"' in html
    assert "game-switch" in html
    assert 'href="/activity/game1"' in html.split("rail-group--utility", 1)[0]
    assert "Activity" not in html.split("rail-group--utility", 1)[1].split("</div>", 1)[0]
    # scope switcher remains visible and marks All games active
    assert 'href="/activity/game1?scope=all" aria-current="page"' in html
    # body shows dashboard-wide Activity across all games
    assert "act-kpis--2" in html
    assert 'href="/activity/game1"' in html and 'href="/activity/game2"' in html
    assert "Dashboard" in html and "Games" in html


def test_game_page_without_a_database(client, engines):
    record("brand_new", save="first.sav", failed_stage="import", error="boom")
    html = client.get("/activity/brand_new").get_data(as_text=True)
    assert "first.sav" in html
    assert "Failed imports" in html and "boom" in html
    assert "data-import-charts" not in html
    assert not (config.CONFIG.db_path / "brand_new.db").exists()


def test_unknown_game(client):
    response = client.get("/activity/no_such_game")
    assert "no_such_game" in response.get_data(as_text=True)


def test_imports_fragment_is_only_sent_when_there_is_a_new_import(client, engines):
    first = record()
    assert client.get(f"/activity/imports?known={first.seq}").status_code == 204
    save_import("2220.01.01")
    second = record(save="autosave_2220.01.01.sav", date="2220.01.01")
    response = client.get(f"/activity/imports?game=game1&known={first.seq}")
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


def test_log_download_keeps_full_message_and_logger(client):
    log("game1 2210.01.01 about game1", level=logging.WARNING, game_id="game1")
    log("general line")
    response = client.get("/activity/log.txt?game=game1")
    assert response.headers["Content-Disposition"] == "attachment; filename=stellaris-dashboard-log-game1.txt"
    text = response.get_data(as_text=True)
    assert "stellarisdashboard.test - WARNING - game1 2210.01.01 about game1" in text
    assert "general line" not in text


def test_preparation_times_of_the_pages(client):
    assert "Page preparation times" not in client.get("/activity/").get_data(as_text=True)
    record()
    activity.STORE.record_timing(activity.TIMING_GRAPHS, "game1", 2.0)
    activity.STORE.record_timing(activity.TIMING_GRAPHS, "game1", 0.5)
    record("game2")
    for url, shown in (("/activity/", True), ("/activity/game1", True), ("/activity/game2", False)):
        assert ("last 500 ms · max 2.00 s" in client.get(url).get_data(as_text=True)) == shown, url


def test_chip_on_every_page(client):
    html = client.get("/settings/").get_data(as_text=True)
    assert 'id="run-chip"' in html and "/activity/chip" in html


def test_chip_follows_new_imports_and_toasts_problems(client):
    seen = activity.STORE.last_import_seq
    record(date="2230.01.01")
    html = client.get(f"/activity/chip?game=game1&date=2220.01.01&seen={seen}").get_data(as_text=True)
    assert "2230.01.01" in html and "is-fresh" in html and "toast" not in html
    seen = activity.STORE.last_import_seq
    record(save="broken.sav", failed_stage="parse", error="ValueError: bad zip")
    html = client.get(f"/activity/chip?game=game1&date=2230.01.01&seen={seen}").get_data(as_text=True)
    assert "run-chip--problem" in html
    assert 'hx-swap-oob="innerHTML"' in html and "broken.sav" in html
    # a failure of another game does not concern this game's chip
    seen = activity.STORE.last_import_seq
    record("game2", save="b.sav", failed_stage="import", error="died")
    assert "toast" not in client.get(f"/activity/chip?game=game1&seen={seen}").get_data(as_text=True)


def _chip_version(html):
    import re
    return re.search(r'"v": "([0-9a-f]+)"', html).group(1)


def test_chip_poll_is_204_while_nothing_changed(client):
    record(date="2210.01.01")
    html = client.get("/activity/chip?game=game1&date=2210.01.01").get_data(as_text=True)
    seen = activity.STORE.last_import_seq
    args = f"game=game1&date=2210.01.01&seen={seen}&v={_chip_version(html)}"
    assert client.get(f"/activity/chip?{args}").status_code == 204
    # no version sent (older page): rendered as before
    assert client.get(f"/activity/chip?game=game1&date=2210.01.01&seen={seen}").status_code == 200
    # a stale version swaps
    assert client.get(f"/activity/chip?game=game1&date=2210.01.01&seen={seen}&v=0000").status_code == 200


def test_chip_poll_swaps_after_a_new_import_then_settles(client):
    record(date="2210.01.01")
    html = client.get("/activity/chip?game=game1&date=2210.01.01").get_data(as_text=True)
    seen = activity.STORE.last_import_seq
    record(date="2230.01.01")
    response = client.get(f"/activity/chip?game=game1&date=2210.01.01&seen={seen}&v={_chip_version(html)}")
    assert response.status_code == 200 and "2230.01.01" in response.get_data(as_text=True)
    html = response.get_data(as_text=True)
    assert "is-fresh" in html
    seen = activity.STORE.last_import_seq
    # the next poll clears the highlight, then nothing changes any more
    response = client.get(f"/activity/chip?game=game1&date=2230.01.01&seen={seen}&v={_chip_version(html)}")
    assert response.status_code == 200 and "is-fresh" not in response.get_data(as_text=True)
    html = response.get_data(as_text=True)
    assert client.get(f"/activity/chip?game=game1&date=2230.01.01&seen={seen}&v={_chip_version(html)}").status_code == 204


def test_chip_tells_the_page_of_an_import_of_its_game(client, monkeypatch):
    monkeypatch.setattr(serving_cache, "_imports", {})

    def poll(version=""):
        response = client.get(f"/activity/chip?game=game1&date=2210.01.01&v={version}")
        return response.status_code, response.get_data(as_text=True)

    record(date="2210.01.01")
    html = poll()[1]
    assert 'data-import=""' in html
    serving_cache.game_imported("another_game")
    assert poll(_chip_version(html))[0] == 204
    serving_cache.game_imported("game1")
    status, html = poll(_chip_version(html))
    assert status == 200 and f'data-import="{serving_cache.import_number("game1")}"' in html


def test_chip_poll_with_a_problem_always_swaps_and_toasts(client):
    record(date="2210.01.01")
    html = client.get("/activity/chip?game=game1&date=2210.01.01").get_data(as_text=True)
    seen = activity.STORE.last_import_seq
    record(save="broken.sav", failed_stage="parse", error="bad")
    response = client.get(f"/activity/chip?game=game1&date=2210.01.01&seen={seen}&v={_chip_version(html)}")
    assert response.status_code == 200 and "toast" in response.get_data(as_text=True)


class FakeWorker:
    def __init__(self, jobs):
        self.jobs = jobs

    def snapshot(self):
        return self.jobs


def test_status_while_importing(client, monkeypatch):
    running = import_worker.QueuedSave("game1", pathlib.Path("/s/game1/a.sav"), time.time() - 3)
    waiting = import_worker.QueuedSave("game1", pathlib.Path("/s/game1/b.sav"), None)
    monkeypatch.setattr(import_worker, "current_import_worker", lambda: FakeWorker([running, waiting]))
    status = activity_page.get_status("game1")
    assert status.state == activity_page.STATE_IMPORTING
    assert status.summary == "Importing a.sav"
    assert activity_page.get_status("game2").state != activity_page.STATE_IMPORTING
    html = client.get("/activity/status?game=game1").get_data(as_text=True)
    assert "Importing a.sav" in html and "3 s elapsed" in html and "1 queued" in html


def test_status_states_and_watcher_display(client, tmp_path):
    assert activity_page.get_status().state == activity_page.STATE_OFF  # no watcher in the tests
    activity.STORE.watcher_started(tmp_path)
    assert activity_page.get_status().state == activity_page.STATE_IDLE
    html = client.get("/activity/status").get_data(as_text=True)
    assert "Watching save folder" in html and f'title="{tmp_path}"' in html
    record(failed_stage="parse", error="x")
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


@pytest.mark.parametrize(
    "offset, pattern",
    [(0, "%H:%M:%S"), (-86400 * 400, "%Y-%m-%d")],
)
def test_format_when(offset, pattern):
    now = time.time()
    assert activity_page.format_when(now + offset, now) == time.strftime(pattern, time.localtime(now + offset))


def test_polled_endpoints_reject_path_traversal(client, tmp_path, engines):
    import sqlite3

    victim = tmp_path / "victim.db"
    conn = sqlite3.connect(victim)
    conn.execute("CREATE TABLE keep_me (x INT)")
    conn.commit()
    conn.close()

    # compute relative path from db_path to victim (without .db)
    db_dir = config.CONFIG.db_path
    db_dir.mkdir(parents=True, exist_ok=True)
    rel = "../../victim"
    for endpoint in ("/activity/imports", "/activity/status", "/activity/backups", "/activity/log", "/activity/log.txt"):
        assert client.get(f"{endpoint}?game={rel}").status_code == 404, endpoint
    assert client.get(f"/activity/chip?game={rel}").status_code == 204

    conn = sqlite3.connect(victim)
    tables = [row[0] for row in conn.execute("SELECT name FROM sqlite_master WHERE type='table'").fetchall()]
    conn.close()
    assert tables == ["keep_me"]


def test_html_escaping_in_untrusted_values(client):
    xss = '"><img src=x onerror=1>'
    record(game_id=xss, save=f"{xss}.sav", failed_stage="parse", error=xss)
    log(xss, level=logging.ERROR, game_id=xss)
    for url in ("/activity/", f"/activity/imports?known=0"):
        html = client.get(url).get_data(as_text=True)
        assert "<img src=x" not in html
        assert "&lt;img src=x" in html
    log_html = client.get("/activity/log").get_data(as_text=True)
    assert "<img src=x" not in log_html and "&lt;img src=x" in log_html
    chip_html = client.get("/activity/chip?seen=0").get_data(as_text=True)
    assert "<img src=x" not in chip_html and "&lt;img src=x" in chip_html


def test_html_escaping_in_the_charts(client, monkeypatch, tmp_path, engines):
    xss = """"'><img src=x onerror=1>"""
    monkeypatch.setattr(datamodel, "get_available_games_dict", lambda: {
        game: {"game_id": game, "country_name": xss, "game_date": "2210.01.01", "galaxy": "", "difficulty": "", "last_updated": ""}
        for game in ("game1", "game2")
    })
    monkeypatch.setattr(save_backup, "list_backups", lambda: {
        game: [save_backup.Backup(tmp_path / "a.sav", 0, 10**6, time.time_ns())] for game in ("game1", "game2")
    })
    save_import(save_path=f"{xss}.sav")
    save_import(failed_stage="parse", error=xss, finished_at=1.0)
    all_games = client.get("/activity/").get_data(as_text=True)
    assert "data-backup-chart" in all_games and "act-backup-games" in all_games
    html = client.get("/activity/game1").get_data(as_text=True)
    assert "data-import-charts" in html
    assert "<img src=x" not in html + all_games
    # the data for activity.js stays in its attributes
    def points(page, chart):
        attributes = {}
        parser = HTMLParser()
        parser.handle_starttag = lambda tag, attrs: attributes.update(attrs if chart in dict(attrs) else {})
        parser.feed(page)
        return json.loads(attributes["data-points"])

    assert [p[2] for p in points(html, "data-import-charts")] == [f"{xss}.sav"]
    assert [(game, name) for game, name, _points in points(all_games, "data-backup-chart")] == [("game1", xss), ("game2", xss)]


def test_import_during_the_request_is_new_for_the_next_poll(client, monkeypatch, engines):
    save_import("2210.01.01")
    record(date="2210.01.01")
    facts = activity_page._database_facts

    def import_meanwhile(game_id):
        monkeypatch.setattr(activity_page, "_database_facts", facts)
        result = facts(game_id)
        save_import("2211.01.01")
        record(date="2211.01.01")
        return result

    monkeypatch.setattr(activity_page, "_database_facts", import_meanwhile)
    context = activity_page._imports_context("game1")
    assert len(json.loads(context["charts"]["points"])) == 1
    response = client.get(f"/activity/imports?game=game1&known={context['imports_seq']}")
    assert response.status_code == 200 and "2211.01.01" in response.get_data(as_text=True)


def test_earlier_sessions_are_in_the_charts_and_the_log_of_a_game(client, engines):
    yesterday = time.time() - 86400
    save_import("2200.01.01", finished_at=yesterday, parse_seconds=0.5, import_seconds=0.1)
    save_import("2201.01.01", finished_at=yesterday + 1, failed_stage="parse", error="broken\nmore about it")
    save_import("2202.01.01")  # in this session, which has its own log message
    record(date="2202.01.01")
    log("Imported the one of this session", game_id="game1")
    html = client.get("/activity/game1").get_data(as_text=True)
    assert "2 saves" in html and "last 4.00 s · max 4.00 s" in html
    assert "Imported autosave_2200.01.01.sav of game1 (2200.01.01)" in html
    assert "Imported autosave_2202.01.01.sav of" not in html
    text = client.get("/activity/log.txt?game=game1").get_data(as_text=True)
    lines = text.splitlines()
    assert [line.split(" - ")[2] for line in lines if " - " in line] == ["INFO", "ERROR", "INFO"]
    assert lines[1].endswith("autosave_2201.01.01.sav: broken") and lines[2] == "more about it"
    assert lines[1].startswith(time.strftime("%Y-%m-%d %H:%M", time.localtime(yesterday + 1)))
    # neither the failures of this session nor the view of all games are about them
    assert "Failed imports" not in html
    assert "autosave_2200" not in client.get("/activity/").get_data(as_text=True)


def test_kept_copy_of_an_ironman_save_resolves_its_failure():
    failed = record(save="ironman.sav", date="2210.01.01", failed_stage="import", error="broken")
    other = record(save="ironman_2209.01.01.sav", date="2209.01.01")
    assert activity_page._unresolved_failures([failed, other]) == [failed]
    copy = record(save="ironman_2210.01.01.sav", date="2210.01.01")
    assert activity_page._unresolved_failures([failed, other, copy]) == []


def test_status_off_after_import_and_keep_failed_saves_and_skipped(client, monkeypatch):
    # off state must take precedence over an earlier import
    record(save="first.sav")
    html = client.get("/activity/status?game=game1").get_data(as_text=True)
    assert "Not watching" in html and "Up to date" not in html

    # skipped save uses accurate wording when watching
    activity.STORE.watcher_started(config.CONFIG.save_file_path)
    record(save="dup.sav", imported=False)
    html = client.get("/activity/status?game=game1").get_data(as_text=True)
    assert "already imported" in html and "Last save imported" not in html

    # the failed imports respect the keep_failed_saves setting
    record(save="bad.sav", failed_stage="parse", error="bad zip")
    monkeypatch.setattr(config.CONFIG, "keep_failed_saves", False)
    html_no_copy = client.get("/activity/imports?game=game1").get_data(as_text=True)
    assert "Failed copy kept" not in html_no_copy
    monkeypatch.setattr(config.CONFIG, "keep_failed_saves", True)
    html_copy = client.get("/activity/imports?game=game1").get_data(as_text=True)
    assert "Failed copy kept" in html_copy


def test_per_game_imports_poll_returns_204_for_other_game(client):
    first = record("game1")
    seq_g1 = activity.STORE.last_import_seq_for("game1")
    assert seq_g1 == first.seq
    record("game2", save="other.sav")
    assert client.get(f"/activity/imports?game=game1&known={seq_g1}").status_code == 204
    assert client.get(f"/activity/imports?known={seq_g1}").status_code == 200


def test_non_ascii_log_download(client):
    game_id = "星海帝国_42"
    record(game_id=game_id)
    log("hello", level=logging.INFO, game_id=game_id)
    resp = client.get("/activity/log.txt", query_string={"game": game_id})
    assert resp.status_code == 200
    assert "attachment" in resp.headers["Content-Disposition"]


def test_log_time_uses_iso_datetime(client):
    import re

    log("timestamp check")
    html = client.get("/activity/log").get_data(as_text=True)
    assert re.search(r'<time class="log-time" datetime="\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}Z"', html)


def test_database_tile_hides_rolling_save_folder_count_when_up_to_date(client, monkeypatch, engines):
    record("game1")
    monkeypatch.setattr(
        activity_page,
        "_save_folder_facts",
        lambda game_id: {"folder": "/saves/game1", "num_saves": 5, "num_missing": 0},
    )
    html = client.get("/activity/game1").get_data(as_text=True)
    assert "5 saves" not in html
    assert "Files in folder" in html

    monkeypatch.setattr(
        activity_page,
        "_save_folder_facts",
        lambda game_id: {"folder": "/saves/game1", "num_saves": 5, "num_missing": 2},
    )
    html_missing = client.get("/activity/game1").get_data(as_text=True)
    assert "2 saves not imported" in html_missing
    assert 'href="/import/">2 saves not imported</a>' in html_missing


def test_failed_imports_are_listed_until_the_save_is_imported(client):
    broken = dict(failed_stage="parse", error="bad zip")
    for day in range(1, 6):
        record(save=f"save{day}.sav", **broken)
    html = client.get("/activity/imports").get_data(as_text=True)
    assert "save5.sav" in html and "save3.sav" in html and "save2.sav" not in html
    assert "Showing latest 3 of 5" in html
    record(save="save5.sav")
    html = client.get("/activity/imports").get_data(as_text=True)
    assert "Showing latest 3 of 4" in html
    for day in range(1, 5):
        record(save=f"save{day}.sav")
    assert "Failed imports" not in client.get("/activity/imports").get_data(as_text=True)


def test_long_list_of_games_is_cut(client):
    for i in range(activity_page.MAX_LISTED_GAMES + 2):
        record(f"game{i}")
    html = client.get("/activity/").get_data(as_text=True)
    assert "2 more games" in html
