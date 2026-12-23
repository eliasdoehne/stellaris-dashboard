import json
import os
import re
import time

import pytest

from stellarisdashboard import activity, config, datamodel, save_backup
from stellarisdashboard.dashboard_app import activity_page, backup_chart, flask_app, open_folder

DAY = 86400
MB = 10**6


@pytest.fixture(autouse=True)
def settings(tmp_path, monkeypatch):
    monkeypatch.setattr(config.CONFIG, "base_output_path", tmp_path / "out")
    monkeypatch.setattr(config.CONFIG, "save_file_path", tmp_path / "saves")
    monkeypatch.setattr(config.CONFIG, "backup_path", tmp_path / "backups")
    monkeypatch.setattr(config.CONFIG, "backup_saves", True)
    monkeypatch.setattr(save_backup, "STATUS", save_backup.Status())
    datamodel.dispose_engines()
    activity.STORE.reset()
    yield
    activity.STORE.reset()
    datamodel.dispose_engines()


@pytest.fixture
def client():
    return flask_app.test_client()


@pytest.fixture
def add_backup(tmp_path):
    def add(folder, date, size, days_ago):
        path = tmp_path / "backups" / folder / f"autosave_{date}.sav"
        path.parent.mkdir(parents=True, exist_ok=True)
        with open(path, "wb") as f:
            f.truncate(size)
        mtime = time.time() - days_ago * DAY
        os.utime(path, (mtime, mtime))

    return add


def card(game_id=None):
    return backup_chart.backup_card(game_id, {}, activity_page.format_bytes)


NOW = 1_750_000_000


def backup(timestamp, size):
    return save_backup.Backup(path=None, date="2200.01.01", size=size, mtime_ns=int(timestamp * 1e9))


def test_growth_adds_up_the_sizes_in_the_order_of_time():
    backups = [backup(NOW - 100, 5), backup(NOW - 300, 1), backup(NOW - 200, 3)]
    assert backup_chart.growth(backups, NOW) == [(NOW - 300, 1), (NOW - 200, 4), (NOW - 100, 9)]


def test_growth_of_many_backups_has_few_steps_and_the_whole_size():
    steps = backup_chart.growth([backup(NOW - i, 2) for i in range(5000)], NOW)
    assert len(steps) <= backup_chart.MAX_STEPS
    assert steps[-1] == (NOW, 10000)
    assert steps == sorted(steps)


def test_backups_from_the_future_count_as_new():
    assert backup_chart.growth([backup(NOW + 500, 5)], NOW) == [(NOW, 5)]


@pytest.mark.parametrize("odd_time", [0, -5000])
def test_impossible_times_do_not_stretch_the_axis(odd_time):
    assert backup_chart.growth([backup(odd_time, 5), backup(NOW - 60, 1)], NOW) == [(NOW - 60, 6)]
    assert backup_chart.growth([backup(odd_time, 5)], NOW) == [(NOW, 5)]


def test_no_card_without_backups(client):
    assert card() is None
    html = client.get("/activity/").get_data(as_text=True)
    assert 'id="activity-backups"' in html  # polls, for the first backup
    assert "data-backup-chart" not in html and "act-backups-title" not in html


def test_card_of_all_games(client, add_backup):
    add_backup("game1", "2200.01.01", 2 * MB, days_ago=20)
    add_backup("game1", "2201.01.01", 2 * MB, days_ago=10)
    add_backup("game2", "2200.01.01", 3 * MB, days_ago=0)
    shown = card()
    assert shown["num"] == 3
    assert shown["size"] == activity_page.format_bytes(7 * MB)
    size = activity_page.format_bytes
    assert [(g["game_id"], g["num"], g["size"], g["share"]) for g in shown["games"]] == [
        ("game1", 2, size(4 * MB), 100), ("game2", 1, size(3 * MB), 75)
    ]
    chart = backup_chart.growth_chart(shown["backups"], activity_page.format_bytes)
    points = json.loads(chart["points"])
    assert [p[2] for p in points] == [activity_page.format_bytes(n * MB) for n in (2, 4, 7)]
    assert [p[0] for p in points] == pytest.approx([0, 50, 100], abs=0.1)
    assert chart["line"].endswith("H100")
    html = client.get("/activity/").get_data(as_text=True)
    assert html.index("act-backups-title") < html.index('id="act-log-title"')


def test_card_of_a_game_includes_its_replaced_backups(add_backup):
    add_backup("game1", "2200.01.01", 2 * MB, days_ago=3)
    add_backup("game1" + save_backup.REPLACED_SUFFIX, "2200.01.01", MB, days_ago=2)
    add_backup("game2", "2200.01.01", 4 * MB, days_ago=1)
    shown = card("game1")
    assert (shown["num"], shown["size"]) == (2, activity_page.format_bytes(3 * MB))
    assert shown["all_games"] == activity_page.format_bytes(7 * MB)
    assert shown["games"] is None
    assert card("game3") is None


@pytest.fixture
def opened(monkeypatch):
    """The folders that were opened, by a computer that can do that."""
    folders = []
    monkeypatch.setattr(open_folder, "_command", lambda: ["file-manager"])
    monkeypatch.setattr(open_folder, "open_folder", folders.append)
    return folders


def test_folders_can_be_opened(client, add_backup, opened, tmp_path):
    add_backup("game1", "2200.01.01", MB, days_ago=1)
    add_backup("game2" + save_backup.REPLACED_SUFFIX, "2200.01.01", MB, days_ago=1)
    html = client.get("/activity/").get_data(as_text=True)
    assert 'hx-post="/activity/backups/open?game=game1"' in html
    for query in ("?game=game1", "?game=game2", ""):
        assert client.post(f"/activity/backups/open{query}").status_code == 204
    base = tmp_path / "backups"
    assert opened == [base / "game1", base / ("game2" + save_backup.REPLACED_SUFFIX), base]


@pytest.mark.parametrize("order", [1, -1])
def test_the_folder_of_the_game_comes_before_its_replaced_backups(add_backup, monkeypatch, tmp_path, order):
    for folder in ("game1", "game1" + save_backup.REPLACED_SUFFIX):
        add_backup(folder, "2200.01.01", MB, days_ago=1)
    backups = dict(sorted(save_backup.list_backups().items())[::order])  # the file system decides the order
    monkeypatch.setattr(save_backup, "list_backups", lambda: backups)
    assert backup_chart.backup_folder("game1") == tmp_path / "backups" / "game1"


@pytest.mark.parametrize("game_id", ["game3", "..", "../backups/game1", "/"])
def test_only_folders_of_backups_can_be_opened(client, add_backup, opened, game_id):
    add_backup("game1", "2200.01.01", MB, days_ago=1)
    assert client.post("/activity/backups/open", query_string={"game": game_id}).status_code == 404
    assert opened == []


@pytest.mark.parametrize(
    "request_from",
    [
        dict(environ_base={"REMOTE_ADDR": "192.168.1.5"}),
        dict(headers={"X-Forwarded-For": "192.168.1.5"}),
        dict(headers={"Sec-Fetch-Site": "cross-site"}),
    ],
)
def test_folders_are_only_opened_for_the_player_at_this_computer(client, add_backup, opened, request_from):
    add_backup("game1", "2200.01.01", MB, days_ago=1)
    assert client.post("/activity/backups/open?game=game1", **request_from).status_code == 403
    assert opened == []
    if "Sec-Fetch-Site" not in request_from.get("headers", {}):
        assert "/activity/backups/open" not in client.get("/activity/", **request_from).get_data(as_text=True)


def test_low_disk_space_is_marked(add_backup, monkeypatch):
    add_backup("game1", "2200.01.01", MB, days_ago=1)
    monkeypatch.setattr(backup_chart, "_free_space", lambda folder: backup_chart.LOW_SPACE_BYTES - 1)
    assert card()["is_space_low"]
    monkeypatch.setattr(backup_chart, "_free_space", lambda folder: None)
    assert not card()["is_space_low"]


def test_unreadable_folder_is_logged_once(client, tmp_path, caplog):
    folder = tmp_path / "backups"
    folder.write_text("not a folder")
    for _i in range(3):
        assert client.get("/activity/backups").status_code == 200
    assert caplog.text.count("Could not list the save backups") == 1
    folder.unlink()
    folder.mkdir()
    client.get("/activity/backups")
    folder.rmdir()
    folder.write_text("again")
    client.get("/activity/backups")
    assert caplog.text.count("Could not list the save backups") == 2


def test_polling_only_answers_when_something_changed(client, add_backup):
    def known(html):
        return re.search(r'"known": "(\w+)"', html).group(1)

    empty = known(client.get("/activity/").get_data(as_text=True))
    assert client.get(f"/activity/backups?known={empty}").status_code == 204
    add_backup("game1", "2200.01.01", MB, days_ago=1)
    response = client.get(f"/activity/backups?known={empty}")
    assert response.status_code == 200
    html = response.get_data(as_text=True)
    assert "data-backup-chart" in html
    assert client.get(f"/activity/backups?known={known(html)}").status_code == 204


def test_polling_keeps_the_game(client, add_backup, monkeypatch):
    monkeypatch.setattr(activity_page, "_is_known_game", lambda game_id: game_id == "game1")
    add_backup("game1", "2200.01.01", MB, days_ago=1)
    html = client.get("/activity/backups?game=game1").get_data(as_text=True)
    assert 'hx-get="/activity/backups?game=game1"' in html
    assert client.get("/activity/backups?game=game2").status_code == 404
