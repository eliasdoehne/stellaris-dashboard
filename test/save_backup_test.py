import os
import pathlib
import shutil
import sqlite3
import threading
import time
import zipfile

import pytest

from stellarisdashboard import activity, bulk_import, cli, config, datamodel, import_worker, save_backup

GAMESTATE = """\
date="{date}"
galaxy={ template="x" }
country={ 0={ name={ key="A" } } }
player={ { name="p" country=0 } }
"""
START = 1_700_000_000  # modification time of the first save


@pytest.fixture(autouse=True)
def settings(tmp_path, monkeypatch):
    monkeypatch.setattr(config.CONFIG, "save_file_path", tmp_path / "saves")
    monkeypatch.setattr(config.CONFIG, "base_output_path", tmp_path / "out")
    monkeypatch.setattr(config.CONFIG, "backup_saves", True)
    monkeypatch.setattr(config.CONFIG, "backup_interval", "all")
    monkeypatch.setattr(config.CONFIG, "backup_path", None)
    monkeypatch.setattr(config.CONFIG, "skip_saves", 0)
    monkeypatch.setattr(config.CONFIG, "debug_mode", False)
    monkeypatch.setattr(save_backup, "STATUS", save_backup.Status())
    monkeypatch.setattr(save_backup, "COPIED", {})
    monkeypatch.setattr(save_backup, "MIN_FREE_BYTES", 0)
    monkeypatch.setattr(bulk_import, "_current_job", None)
    monkeypatch.setattr(bulk_import, "_automatic_rebuilds", set())
    (tmp_path / "saves").mkdir()
    yield config.CONFIG
    import_worker.shutdown_import_worker()
    datamodel.dispose_engines()


_seconds = iter(range(0, 10**9, 60))


def make_save(folder: pathlib.Path, date: str, name=None, game_id="game1") -> pathlib.Path:
    """A save, modified after all saves made before."""
    path = folder / game_id / (name or f"autosave_{date}.sav")
    path.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(path, "w") as z:
        z.writestr("meta", f'version="Test"\ndate="{date}"\nname="Empire"\n')
        z.writestr("gamestate", GAMESTATE.replace("{date}", date))
    mtime = START + next(_seconds)
    os.utime(path, (mtime, mtime))
    return path


def names(game_id="game1"):
    return sorted(p.name for p in (save_backup.backup_path() / game_id).glob("*.sav"))


def dates(game_id="game1"):
    return [n.removeprefix("autosave_").removesuffix(".sav") for n in names(game_id)]


@pytest.fixture
def saves(tmp_path):
    return tmp_path / "saves"


@pytest.fixture
def backup(saves):
    return save_backup.SaveBackup(saves)


def play(backup, saves, dates, keep=5):
    """Autosave at the given dates like the game, which only keeps the last ones."""
    for date in dates:
        make_save(saves, date)
        backup.sync()
        for old in sorted((saves / "game1").glob("*.sav"), key=lambda p: p.stat().st_mtime)[:-keep]:
            old.unlink()


def months(first_year, last_year):
    return [f"{y}.{m:02d}.01" for y in range(first_year, last_year + 1) for m in range(1, 13)]


# ---- copying


def test_every_save_is_kept_after_the_game_deleted_it(backup, saves):
    play(backup, saves, months(2200, 2202))
    assert dates() == months(2200, 2202)
    assert len(list((saves / "game1").iterdir())) == 5


def test_existing_saves_are_backed_up_and_nothing_is_copied_twice(backup, saves):
    first = make_save(saves, "2200.01.01")
    make_save(saves, "2210.01.01", game_id="game2")
    assert backup.sync() == 2
    copy = save_backup.backup_path() / "game1" / first.name
    assert copy.read_bytes() == first.read_bytes()
    assert int(copy.stat().st_mtime) == int(first.stat().st_mtime)
    assert backup.sync() == 0
    assert save_backup.SaveBackup(saves).sync() == 0  # after a restart


def test_saves_that_reuse_a_name_are_all_kept(backup, saves):
    for date in ("2200.01.01", "2200.02.01"):
        make_save(saves, date, name="ironman.sav")
        make_save(saves, date, name="my save.sav")
        backup.sync()
    assert names() == [
        "ironman_2200.01.01.sav", "ironman_2200.02.01.sav", "my save_2200.01.01.sav", "my save_2200.02.01.sav",
    ]


def test_an_incomplete_save_is_copied_once_it_is_complete(backup, saves, tmp_path):
    complete = make_save(tmp_path / "other", "2200.01.01").read_bytes()
    path = saves / "game1" / "autosave_2200.01.01.sav"
    path.parent.mkdir()
    path.write_bytes(complete[:-30])
    assert backup.sync() == 0
    path.write_bytes(complete)
    assert backup.sync() == 1
    assert (save_backup.backup_path() / "game1" / path.name).read_bytes() == complete


def test_a_save_that_changes_while_it_is_copied_is_copied_again(backup, saves, monkeypatch):
    make_save(saves, "2200.01.01")
    copy2 = shutil.copy2

    def change_and_copy(source, target):
        copy2(source, target)
        make_save(saves, "2200.01.01")

    monkeypatch.setattr(shutil, "copy2", change_and_copy)
    assert backup.sync() == 0
    assert [p.name for p in (save_backup.backup_path() / "game1").iterdir()] == []
    monkeypatch.setattr(shutil, "copy2", copy2)
    assert backup.sync() == 1


def test_a_newer_save_of_the_same_date_replaces_the_backup_but_not_an_older_one(backup, saves):
    path = make_save(saves, "2200.01.01")
    backup.sync()
    new = make_save(saves, "2200.01.01")
    with zipfile.ZipFile(new, "a") as z:
        z.writestr("more", "x")
    assert backup.sync() == 1
    copy = save_backup.backup_path() / "game1" / path.name
    content = copy.read_bytes()
    assert content == new.read_bytes()
    os.utime(path, (START - 1000, START - 1000))
    path.write_bytes(make_save(saves.parent / "other", "2200.01.01").read_bytes())
    os.utime(path, (START - 1000, START - 1000))
    assert backup.sync() == 0
    assert copy.read_bytes() == content


def test_a_backup_folder_inside_of_the_save_folder_is_refused(backup, saves, settings, monkeypatch):
    make_save(saves, "2200.01.01")
    monkeypatch.setattr(settings, "backup_path", saves / "backup")
    with pytest.raises(save_backup.BackupProblem):
        backup.sync()
    assert not (saves / "backup").exists()
    result = settings.apply_dict({"backup_path": str(saves / "backup")})
    assert [r.key for r in result.rejected] == ["backup_path"]


def test_nothing_is_copied_to_a_full_disk(saves, monkeypatch):
    make_save(saves, "2200.01.01")
    monkeypatch.setattr(save_backup, "MIN_FREE_BYTES", 2**70)
    save_backup._sync_and_report(save_backup.SaveBackup(saves))
    assert names() == []
    assert "almost full" in save_backup.STATUS.translated_problem()
    monkeypatch.setattr(save_backup, "MIN_FREE_BYTES", 0)
    save_backup._sync_and_report(save_backup.SaveBackup(saves))
    assert save_backup.STATUS.problem is None
    assert len(names()) == 1


# ---- sampling


def test_sampling_keeps_the_first_save_of_each_year_and_the_newest(backup, saves, settings, monkeypatch):
    monkeypatch.setattr(settings, "backup_interval", "year")
    play(backup, saves, months(2200, 2203)[:-3])
    assert dates() == ["2200.01.01", "2201.01.01", "2202.01.01", "2203.01.01", "2203.09.01"]


def test_sampling_goes_on_after_a_restart(saves, settings, monkeypatch):
    monkeypatch.setattr(settings, "backup_interval", "year")
    for date in months(2200, 2201)[:-2]:
        play(save_backup.SaveBackup(saves), saves, [date])
    assert dates() == ["2200.01.01", "2201.01.01", "2201.10.01"]


def test_sampling_does_not_delete_backups_made_before(backup, saves, settings, monkeypatch):
    play(backup, saves, months(2200, 2200))
    monkeypatch.setattr(settings, "backup_interval", "year")
    play(backup, saves, months(2201, 2202))
    assert dates() == months(2200, 2200) + ["2201.01.01", "2202.01.01", "2202.12.01"]


def test_after_turning_off_sampling_every_save_is_kept(backup, saves, settings, monkeypatch):
    monkeypatch.setattr(settings, "backup_interval", "year")
    play(backup, saves, months(2200, 2200)[:8])
    monkeypatch.setattr(settings, "backup_interval", "all")
    play(backup, saves, months(2200, 2200)[8:])
    # those that were still there when the setting changed
    assert dates() == ["2200.01.01"] + months(2200, 2200)[3:]


def test_sampling_follows_the_player_back_to_an_older_save(backup, saves, settings, monkeypatch):
    monkeypatch.setattr(settings, "backup_interval", "year")
    play(backup, saves, months(2200, 2202)[:-1])
    play(backup, saves, ["2201.06.01", "2201.07.01"])
    assert dates() == ["2200.01.01", "2201.01.01", "2201.07.01", "2202.01.01"]


def test_thin_out(backup, saves):
    play(backup, saves, months(2200, 2203)[:-1])
    plan = save_backup.plan_thin_out("game1", "year")
    assert len(plan.to_delete) == 47 - 5 and plan.size > 0
    # nothing is deleted without the right number
    save_backup.thin_out("game1", "year", 41)
    assert len(dates()) == 47
    save_backup.thin_out("game1", "year", 42)
    assert dates() == ["2200.01.01", "2201.01.01", "2202.01.01", "2203.01.01", "2203.11.01"]
    assert save_backup.plan_thin_out("game1", "all").to_delete == []


@pytest.mark.parametrize("game_id", ["..", "../saves", "..\\saves", "nothing"])
def test_only_backups_of_known_games_are_found(saves, backup, game_id):
    make_save(saves, "2200.01.01")
    backup.sync()
    assert save_backup.list_game_backups(game_id) == []


# ---- importing the backups


def imported_dates(game_id="game1"):
    with datamodel.get_db_session(game_id) as session:
        return sorted(datamodel.days_to_date(d) for (d,) in session.query(datamodel.GameState.date))


def wait_for(job):
    deadline = time.time() + 60
    while job.is_active:
        assert time.time() < deadline
        time.sleep(0.02)
    return job


def test_import_uses_the_saves_and_the_backups(backup, saves):
    play(backup, saves, months(2200, 2200))
    (game,) = bulk_import.list_save_games()
    assert (game.num_saves, game.num_backups) == (5, 12)
    plan = bulk_import.get_import_plan("game1")
    assert [s.date_str for s in plan.to_import] == months(2200, 2200)
    assert plan.empire_name == "Empire"
    # the game may delete its own file before it is imported
    assert all(save_backup.is_inside(s.path, save_backup.backup_path()) for s in plan.to_import)
    shutil.rmtree(saves)
    assert [g.game_id for g in bulk_import.list_save_games()] == ["game1"]
    wait_for(bulk_import.start_import("game1"))
    assert imported_dates() == months(2200, 2200)


@pytest.mark.parametrize("interval, num", [("all", 12 // 3), ("year", 12)])
def test_skip_saves_does_not_thin_out_sampled_backups(backup, saves, settings, monkeypatch, interval, num):
    play(backup, saves, months(2200, 2200))
    monkeypatch.setattr(settings, "skip_saves", 2)
    monkeypatch.setattr(settings, "backup_interval", interval)
    assert len(bulk_import.get_import_plan("game1").to_import) == num


def test_a_failed_automatic_rebuild_does_not_stop_the_watcher(saves, monkeypatch):
    def fail(game_id):
        raise ValueError

    monkeypatch.setattr(datamodel, "get_outdated_games", lambda: ["game1"])
    monkeypatch.setattr(bulk_import, "get_import_plan", fail)
    assert bulk_import.rebuild_if_outdated(make_save(saves, "2200.01.01")) is False


def test_rebuild_puts_the_database_aside(backup, saves):
    play(backup, saves, months(2200, 2200))
    wait_for(bulk_import.start_import("game1"))
    (save_backup.backup_path() / "game1" / "autosave_2200.02.01.sav").unlink()
    plan = bulk_import.get_import_plan("game1")
    assert plan.to_import == [] and plan.can_rebuild and plan.num_only_imported == 1
    # the pages have the database open
    assert datamodel.get_available_games_dict()["game1"]["num_saves"] == 12
    job = wait_for(bulk_import.start_rebuild("game1"))
    assert (job.status, job.done, job.num_errors) == (job.FINISHED, 11, 0)
    assert imported_dates() == [d for d in months(2200, 2200) if d != "2200.02.01"]
    old = config.CONFIG.db_path / "game1.db.outdated1"
    with sqlite3.connect(old) as connection:
        assert connection.execute("SELECT count(*) FROM gamestate").fetchone() == (12,)
    connection.close()


def test_a_rebuild_cancelled_before_it_starts_changes_nothing(backup, saves, monkeypatch):
    play(backup, saves, months(2200, 2200))
    wait_for(bulk_import.start_import("game1"))
    worker = import_worker.get_import_worker()
    go_on, started, do_import = threading.Event(), threading.Event(), worker._import

    def hold(chunk):
        started.set()
        go_on.wait(30)
        return do_import(chunk)

    monkeypatch.setattr(worker, "_import", hold)
    other = worker.submit(make_save(saves, "2200.01.01", game_id="game2"), "game2", activity.SOURCE_IMPORT)
    started.wait(30)
    job = bulk_import.start_rebuild("game1")
    assert "game1" not in datamodel.get_available_games_dict()
    job.cancel()
    go_on.set()
    other.result(60)
    wait_for(job)
    assert job.status == job.CANCELLED and job.done == 0
    assert imported_dates() == months(2200, 2200)
    assert not list(config.CONFIG.db_path.glob("*.outdated*"))


def make_outdated(game_id="game1"):
    import_worker.shutdown_import_worker()
    datamodel.dispose_engines()
    import_worker.set_schema_version(config.CONFIG.db_path / f"{game_id}.db", 1)


def test_watcher_rebuilds_the_history_of_an_outdated_game(backup, saves, monkeypatch):
    monkeypatch.setattr(cli, "POLLING_INTERVAL", 0.05)
    monkeypatch.setattr(save_backup, "INTERVAL_SECONDS", 0.05)
    play(backup, saves, months(2200, 2200))
    wait_for(bulk_import.start_import("game1"))
    make_outdated()
    assert datamodel.get_outdated_games() == ["game1"]

    stop = threading.Event()
    monitor = threading.Thread(target=cli.f_monitor_saves, args=(saves, stop))
    started = activity.STORE.watcher.started_at
    monitor.start()
    try:
        deadline = time.time() + 60
        while activity.STORE.watcher.started_at == started:
            assert time.time() < deadline
            time.sleep(0.01)
        # nothing happens until the player goes on with this game
        time.sleep(0.3)
        assert datamodel.get_outdated_games() == ["game1"]
        play(backup, saves, ["2201.01.01", "2201.02.01"])
        expected = months(2200, 2200) + ["2201.01.01", "2201.02.01"]
        while True:
            assert time.time() < deadline
            games = datamodel.get_available_games_dict()
            if "game1" in games and imported_dates() == expected:
                break
            time.sleep(0.05)
    finally:
        stop.set()
        monitor.join(30)
    assert dates() == expected
    with sqlite3.connect(config.CONFIG.db_path / "game1.db") as connection:
        ordered = connection.execute("SELECT date FROM gamestate ORDER BY gamestate_id").fetchall()
    connection.close()
    assert ordered == sorted(ordered)


def test_an_outdated_game_is_only_rebuilt_once(backup, saves, monkeypatch):
    play(backup, saves, months(2200, 2200)[:3])
    wait_for(bulk_import.start_import("game1"))
    make_outdated()
    monkeypatch.setattr(datamodel, "get_outdated_games", lambda: ["game1"])  # as if it had failed
    new = make_save(saves, "2200.04.01")
    assert bulk_import.rebuild_if_outdated(new) is True
    assert bulk_import.rebuild_if_outdated(new) is False
    wait_for(bulk_import.get_current_job())


def test_a_save_deleted_while_it_waits_is_imported_from_its_backup(backup, saves):
    save = make_save(saves, "2200.01.01")
    backup.sync()
    save.unlink()
    result = import_worker.get_import_worker().submit(save, "game1", activity.SOURCE_WATCHER).result(60)
    assert result.imported


# ---- the page


@pytest.fixture
def client(monkeypatch, tmp_path):
    from stellarisdashboard.dashboard_app import flask_app

    monkeypatch.setenv(config.SETTINGS_FILE_ENV_VAR, str(tmp_path / "config.yml"))
    return flask_app.test_client()


def test_backups_can_be_turned_on_from_the_import_page(client, settings, monkeypatch, tmp_path):
    monkeypatch.setattr(settings, "backup_saves", False)
    page = client.get("/import/").text
    assert 'action="/import/backup/turn-on"' in page and 'hx-get="/import/backup"' not in page
    fragment = client.post("/import/backup/turn-on", headers={"HX-Request": "true"}).text
    assert 'hx-get="/import/backup"' in fragment and str(save_backup.backup_path()) in fragment
    assert settings.backup_saves is True
    assert "backup_saves: true" in (tmp_path / "config.yml").read_text()


def test_thin_out_from_the_import_page(client, backup, saves):
    play(backup, saves, months(2200, 2201))
    assert "import-thin-out" in client.get("/import/plan/game1").text
    url = "/import/thin-out/game1"
    preview = client.get(url, query_string={"interval": "year"}).text
    assert 'name="num" value="21"' in preview
    assert len(names()) == 24
    assert 'role="alert"' in client.post(url, data={"interval": "year", "num": 5}).text
    assert 'role="alert"' in client.post(url, data={"interval": "junk", "num": 5}).text
    assert len(names()) == 24
    assert 'role="status"' in client.post(url, data={"interval": "year", "num": 21}).text
    assert len(names()) == 3


def test_rebuild_from_the_import_page(client, backup, saves):
    play(backup, saves, months(2200, 2200))
    assert 'action="/import/rebuild"' not in client.get("/import/plan/game1").text  # nothing imported yet
    wait_for(bulk_import.start_import("game1"))
    assert 'action="/import/rebuild"' in client.get("/import/plan/game1").text
    client.post("/import/rebuild", data={"game_id": "game1"}, headers={"HX-Request": "true"})
    assert wait_for(bulk_import.get_current_job()).is_rebuild
    assert imported_dates() == months(2200, 2200)
    assert 'role="alert"' in client.post("/import/rebuild", data={"game_id": "x"}, headers={"HX-Request": "true"}).text


def test_settings_page_shows_the_backup_settings(client):
    page = client.get("/settings/").text
    assert 'id="setting-backup_interval"' in page
    assert f'placeholder="{save_backup.backup_path()}"' in page
