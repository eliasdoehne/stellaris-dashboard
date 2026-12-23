import json
import re

import pytest

from stellarisdashboard import activity, config, datamodel, save_backup
from stellarisdashboard.dashboard_app import activity_page, backup_chart, flask_app, open_folder

MB = 10**6
KB = 1024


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
    def add(folder, date, size):
        path = tmp_path / "backups" / folder / f"autosave_{date}.sav"
        path.parent.mkdir(parents=True, exist_ok=True)
        with open(path, "wb") as f:
            f.truncate(size)

    return add


def card(game_id=None):
    return backup_chart.backup_card(game_id, {}, activity_page.format_bytes)


def backup(day, size):
    return save_backup.Backup(path=None, date=day, size=size, mtime_ns=0)


def test_growth_adds_up_the_sizes_in_the_order_of_the_game_dates():
    backups = [backup(90, 5), backup(30, 1), backup(60, 3)]
    assert backup_chart.growth(backups, 1) == [(30, 1), (60, 4), (90, 9)]


def test_growth_of_many_backups_has_few_steps_and_the_whole_size():
    steps = backup_chart.growth([backup(30 * i, 2) for i in range(5000)], 3000)
    assert len(steps) == 51
    assert steps[0] == (0, 2)
    assert steps[-1] == (30 * 4999, 10000)
    assert steps == sorted(steps)


def test_backups_of_an_unknown_date_count_from_the_first_date_on():
    assert backup_chart.growth([backup(None, 5), backup(30, 1), backup(60, 1)], 1) == [(30, 6), (60, 7)]
    assert backup_chart.growth([backup(None, 5)], 1) == []


def chart_of(by_game):
    return backup_chart.growth_chart(by_game, {"a": "Game A"}, str)


def test_chart_has_a_line_per_game_over_the_game_date():
    chart = chart_of({
        "b": [backup(720, KB)], "a": [backup(0, KB), backup(360, 2 * KB), backup(720, KB)], "c": [backup(None, KB)]
    })
    lines = json.loads(chart["points"])
    assert [(game, name) for game, name, _points in lines] == [("a", "Game A"), ("b", "b")]  # the largest first
    assert lines[0][2] == [
        [0, 75, "1024", "2200.01.01"], [50, 25, "3072", "2201.01.01"], [100, 0, "4096", "2202.01.01"]
    ]
    assert [line["path"] for line in chart["lines"]] == ["M0.0 75.0L50.0 25.0L100.0 0.0", "M100.0 75.0h0"]
    assert chart["area"] is None
    assert chart["x_ticks"][0] == (0, "2200.01") and chart["x_ticks"][-1] == (100, "2202.01")


def test_chart_of_one_game_is_filled():
    assert chart_of({"a": [backup(0, KB), backup(360, KB)]})["area"] == "M0.0 50.0L100.0 0.0L100.0 100L0.0 100Z"
    assert chart_of({"a": [backup(0, KB)]})["area"] is None


def test_no_chart_without_dates():
    assert chart_of({"a": [backup(None, 5)]}) is None
    assert chart_of({}) is None


def test_chart_of_many_games_has_few_points():
    games = {str(i): [backup(30 * month, 1) for month in range(1000)] for i in range(100)}
    lines = json.loads(chart_of(games)["points"])
    assert len(lines) == 100
    assert all(len(points) <= backup_chart.MIN_STEPS + 2 for _game, _name, points in lines)


def test_no_card_without_backups(client):
    assert card() is None
    html = client.get("/activity/").get_data(as_text=True)
    assert 'id="activity-backups"' in html  # polls, for the first backup
    assert "data-backup-chart" not in html and "act-backups-title" not in html


def test_card_of_all_games(client, add_backup):
    add_backup("game1", "2200.01.01", 2 * MB)
    add_backup("game1", "2201.01.01", 2 * MB)
    add_backup("game2", "2200.01.01", 3 * MB)
    shown = card()
    assert shown["num"] == 3
    assert shown["size"] == activity_page.format_bytes(7 * MB)
    size = activity_page.format_bytes
    assert [(g["game_id"], g["num"], g["size"], g["share"]) for g in shown["games"]] == [
        ("game1", 2, size(4 * MB), 100), ("game2", 1, size(3 * MB), 75)
    ]
    html = client.get("/activity/").get_data(as_text=True)
    assert html.index("act-backups-title") < html.index('id="act-log-title"')
    assert html.count('class="act-line"') == 1 and html.count('class="act-dots"') == 1
    assert html.count("data-backup-game=") == 2 and "data-backup-name" in html


def test_card_of_a_game_includes_its_replaced_backups(add_backup):
    add_backup("game1", "2200.01.01", 2 * MB)
    add_backup("game1" + save_backup.REPLACED_SUFFIX, "2200.01.01", MB)
    add_backup("game2", "2200.01.01", 4 * MB)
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
    add_backup("game1", "2200.01.01", MB)
    add_backup("game2" + save_backup.REPLACED_SUFFIX, "2200.01.01", MB)
    html = client.get("/activity/").get_data(as_text=True)
    assert 'hx-post="/activity/backups/open?game=game1"' in html
    for query in ("?game=game1", "?game=game2", ""):
        assert client.post(f"/activity/backups/open{query}").status_code == 204
    base = tmp_path / "backups"
    assert opened == [base / "game1", base / ("game2" + save_backup.REPLACED_SUFFIX), base]


@pytest.mark.parametrize("order", [1, -1])
def test_the_folder_of_the_game_comes_before_its_replaced_backups(add_backup, monkeypatch, tmp_path, order):
    for folder in ("game1", "game1" + save_backup.REPLACED_SUFFIX):
        add_backup(folder, "2200.01.01", MB)
    backups = dict(sorted(save_backup.list_backups().items())[::order])  # the file system decides the order
    monkeypatch.setattr(save_backup, "list_backups", lambda: backups)
    assert backup_chart.backup_folder("game1") == tmp_path / "backups" / "game1"


@pytest.mark.parametrize("game_id", ["game3", "..", "../backups/game1", "/"])
def test_only_folders_of_backups_can_be_opened(client, add_backup, opened, game_id):
    add_backup("game1", "2200.01.01", MB)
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
    add_backup("game1", "2200.01.01", MB)
    assert client.post("/activity/backups/open?game=game1", **request_from).status_code == 403
    assert opened == []
    if "Sec-Fetch-Site" not in request_from.get("headers", {}):
        assert "/activity/backups/open" not in client.get("/activity/", **request_from).get_data(as_text=True)


def test_low_disk_space_is_marked(add_backup, monkeypatch):
    add_backup("game1", "2200.01.01", MB)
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
    add_backup("game1", "2200.01.01", MB)
    response = client.get(f"/activity/backups?known={empty}")
    assert response.status_code == 200
    html = response.get_data(as_text=True)
    assert "data-backup-chart" in html
    assert client.get(f"/activity/backups?known={known(html)}").status_code == 204


def test_polling_notices_a_replaced_backup_of_about_the_same_size(client, add_backup, tmp_path):
    def known():
        return re.search(r'"known": "(\w+)"', client.get("/activity/").get_data(as_text=True)).group(1)

    add_backup("game1", "2200.01.01", 150 * MB)
    add_backup("game1", "2200.06.01", 2 * MB)
    before = known()
    (tmp_path / "backups" / "game1" / "autosave_2200.06.01.sav").unlink()
    add_backup("game1", "2204.06.01", 2 * MB + 1)
    assert known() != before


def test_polling_keeps_the_game(client, add_backup, monkeypatch):
    monkeypatch.setattr(activity_page, "_is_known_game", lambda game_id: game_id == "game1")
    add_backup("game1", "2200.01.01", MB)
    html = client.get("/activity/backups?game=game1").get_data(as_text=True)
    assert 'hx-get="/activity/backups?game=game1"' in html
    assert client.get("/activity/backups?game=game2").status_code == 404
