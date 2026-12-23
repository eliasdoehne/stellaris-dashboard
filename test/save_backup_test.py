import os
import pathlib
import shutil
import re
import sqlite3
import sys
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
    monkeypatch.setattr(bulk_import, "_automatic_jobs", [])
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


def test_a_newer_save_of_the_same_date_replaces_the_backup_but_not_an_older_one(backup, saves, caplog):
    path = make_save(saves, "2200.01.01")
    backup.sync()
    first = path.read_bytes()
    new = make_save(saves, "2200.01.01")
    with zipfile.ZipFile(new, "a") as z:
        z.writestr("more", "x")
    assert backup.sync() == 1
    copy = save_backup.backup_path() / "game1" / path.name
    content = copy.read_bytes()
    assert content == new.read_bytes()
    replaced = save_backup.backup_path() / "game1_replaced" / path.name
    assert replaced.read_bytes() == first
    assert "game1_replaced" in caplog.text
    os.utime(path, (START - 1000, START - 1000))
    path.write_bytes(make_save(saves.parent / "other", "2200.01.01").read_bytes())
    os.utime(path, (START - 1000, START - 1000))
    assert backup.sync() == 0
    assert copy.read_bytes() == content


def test_each_backup_is_logged(backup, saves, caplog):
    caplog.set_level("INFO")
    make_save(saves, "2200.01.01")
    make_save(saves, "2200.02.01", name="ironman.sav")
    backup.sync()
    backup.sync()
    assert [r.getMessage() for r in caplog.records if r.name == save_backup.logger.name] == [
        "Backed up autosave_2200.01.01.sav of game1",
        "Backed up ironman.sav of game1 as ironman_2200.02.01.sav",
    ]


def test_every_replaced_backup_is_kept(backup, saves, caplog):
    for i in range(3):
        with zipfile.ZipFile(make_save(saves, "2200.01.01"), "a") as z:
            z.writestr("more", "x" * i)
        assert backup.sync() == 1
    assert names("game1_replaced") == ["autosave_2200.01.01.sav", "autosave_2200.01.01_2.sav"]
    assert caplog.text.count("There was a different backup") == 1


def test_a_backup_with_the_same_contents_is_not_replaced(backup, saves):
    path = make_save(saves, "2200.01.01")
    backup.sync()
    copy = save_backup.backup_path() / "game1" / path.name
    mtime = copy.stat().st_mtime
    os.utime(path, (START + 10**6, START + 10**6))  # e.g. downloaded or copied by another program
    assert backup.sync() == 0
    assert copy.stat().st_mtime == mtime
    assert not (save_backup.backup_path() / "game1_replaced").exists()


@pytest.mark.parametrize("save_folder", [".", "game1"])
def test_the_save_folder_is_never_treated_as_backups(saves, settings, monkeypatch, save_folder):
    """For example if the save folder is changed after the backup folder."""
    for date in months(2200, 2200):
        make_save(saves, date)
    make_save(saves, "2200.12.15", name="ironman.sav")
    before = sorted(saves.rglob("*"))
    monkeypatch.setattr(settings, "backup_path", saves)
    monkeypatch.setattr(settings, "save_file_path", saves / save_folder)
    with pytest.raises(save_backup.BackupProblem):
        save_backup.SaveBackup(saves / save_folder).sync()
    assert save_backup.list_backups() == {}
    assert save_backup.thin_out("game1", "year", 11).to_delete == []
    assert sorted(saves.rglob("*")) == before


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
    backup = save_backup.SaveBackup(saves)
    save_backup._sync_and_report(backup)
    assert names() == []
    assert "almost full" in save_backup.STATUS.translated_problem()
    monkeypatch.setattr(save_backup, "MIN_FREE_BYTES", 0)
    save_backup._sync_and_report(backup)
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
    kept = ["2200.01.01"] + months(2200, 2200)[3:]
    assert dates() == kept
    # the save that was only kept as the newest is a normal backup now
    monkeypatch.setattr(settings, "backup_interval", "year")
    play(backup, saves, ["2201.01.01"])
    assert dates() == kept + ["2201.01.01"]


def test_a_finer_interval_does_not_delete_the_only_save_of_a_period(backup, saves, settings, monkeypatch):
    monkeypatch.setattr(settings, "backup_interval", "five_years")
    play(backup, saves, ["2200.01.01", "2201.01.01"], keep=1)
    monkeypatch.setattr(settings, "backup_interval", "year")
    play(backup, saves, ["2202.01.01"], keep=1)
    assert dates() == ["2200.01.01", "2201.01.01", "2202.01.01"]


@pytest.mark.parametrize("other", ["2202.05.01", None])
def test_the_newest_save_is_the_one_saved_last(saves, settings, monkeypatch, other):
    monkeypatch.setattr(settings, "backup_interval", "year")
    make_save(saves, "2201.01.01")
    if other is None:
        with zipfile.ZipFile(saves / "game1" / "no date.sav", "w") as z:
            z.writestr("gamestate", "")
        os.utime(saves / "game1" / "no date.sav", (START - 100, START - 100))
    else:
        make_save(saves, other)
    make_save(saves, "2201.07.01")  # after loading an older save
    save_backup.SaveBackup(saves).sync()  # the first look at all of them
    assert "autosave_2201.07.01.sav" in names()


@pytest.mark.parametrize("seconds", [0, -1])
def test_a_save_with_the_same_time_is_newer_if_its_date_is(backup, saves, settings, monkeypatch, seconds):
    monkeypatch.setattr(settings, "backup_interval", "year")
    play(backup, saves, ["2200.01.01", "2200.02.01"])
    last = (saves / "game1" / "autosave_2200.02.01.sav").stat().st_mtime
    new = make_save(saves, "2200.03.01")
    os.utime(new, (last + seconds, last + seconds))  # e.g. rounded by the file system
    backup.sync()
    assert dates() == ["2200.01.01", "2200.03.01"]


def test_a_backup_from_the_future_does_not_stop_sampling(backup, saves, settings, monkeypatch):
    monkeypatch.setattr(settings, "backup_interval", "year")
    play(backup, saves, ["2200.01.01"])
    future = time.time() + 10**6
    os.utime(save_backup.backup_path() / "game1" / "autosave_2200.01.01.sav", (future, future))
    play(backup, saves, ["2200.02.01", "2200.03.01"])
    assert dates() == ["2200.01.01", "2200.03.01"]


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


# ---- listing


def test_the_date_is_not_taken_from_a_misleading_name(backup, saves):
    make_save(saves, "2200.01.01")
    backup.sync()
    make_save(saves, "2250.03.01", name="autosave_2200.01.01.sav")  # the player saved over it
    make_save(saves, "2260.01.01", name="2200.01.01 before the war 2210.01.01.sav")
    backup.sync()
    copied = {b.path.name: datamodel.days_to_date(b.date) for b in save_backup.list_game_backups("game1")}
    assert copied == {
        "autosave_2200.01.01.sav": "2200.01.01",
        "autosave_2200.01.01_2250.03.01.sav": "2250.03.01",
        "2200.01.01 before the war 2210.01.01_2260.01.01.sav": "2260.01.01",
    }
    plan = bulk_import.get_import_plan("game1")
    assert [s.date_str for s in plan.to_import] == ["2200.01.01", "2250.03.01", "2260.01.01"]
    assert plan.to_import[0].path.name == "autosave_2200.01.01.sav"


def test_a_folder_that_disappears_does_not_hide_the_other_games(backup, saves, monkeypatch):
    for game_id in ("a", "b", "c"):
        make_save(saves, "2200.01.01", game_id=game_id)
    backup.sync()
    list_folder = save_backup._list_folder

    def disappears(folder):
        if folder.name == "b":
            raise FileNotFoundError(folder)
        return list_folder(folder)

    monkeypatch.setattr(save_backup, "_list_folder", disappears)
    assert set(save_backup.list_backups()) == {"a", "c"}


def test_the_listing_is_cached_but_notices_changes(backup, saves, monkeypatch):
    make_save(saves, "2200.01.01")
    backup.sync()
    folder = save_backup.backup_path() / "game1"
    os.utime(folder, (START, START))
    first = save_backup.list_game_backups("game1")
    assert save_backup.list_game_backups("game1") is first
    # overwritten by another program, which leaves the time of the folder alone
    (folder / "autosave_2200.01.01.sav").write_bytes(b"other content")
    os.utime(folder, (START, START))
    monkeypatch.setattr(save_backup, "_MAX_LISTED_SECONDS", 0)
    assert save_backup.list_game_backups("game1")[0].size == len(b"other content")
    monkeypatch.setattr(save_backup, "_MAX_LISTED_SECONDS", 1000)
    make_save(saves, "2200.02.01")
    backup.sync()
    os.utime(folder, (START, START))
    assert len(save_backup.list_game_backups("game1")) == 2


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


@pytest.fixture
def busy_worker(saves, monkeypatch):
    """The import worker, which imports a save of another game until go_on() is called."""
    worker = import_worker.get_import_worker()
    event, started, do_import = threading.Event(), threading.Event(), worker._import

    def hold(chunk):
        if chunk[0].game_id == "other":
            started.set()
            event.wait(30)
        return do_import(chunk)

    monkeypatch.setattr(worker, "_import", hold)
    worker.submit(make_save(saves, "2200.01.01", game_id="other"), "other", activity.SOURCE_IMPORT)
    started.wait(30)
    worker.go_on = event.set
    yield worker
    event.set()


def outdated_files():
    return sorted(p.name for p in config.CONFIG.db_path.glob("*.outdated*"))


@pytest.fixture
def imported(backup, saves):
    """A game with 12 saves in the backups and in the database."""
    play(backup, saves, months(2200, 2200))
    wait_for(bulk_import.start_import("game1"))
    assert imported_dates() == months(2200, 2200)


def test_a_rebuild_cancelled_while_it_waits_changes_nothing(imported, busy_worker, saves):
    new = busy_worker.submit(make_save(saves, "2201.01.01"), "game1", activity.SOURCE_WATCHER)
    job = bulk_import.start_rebuild("game1")
    assert "game1" in datamodel.get_available_games_dict()
    job.cancel()
    busy_worker.go_on()
    assert new.result(60).imported
    wait_for(job)
    assert job.status == job.CANCELLED and job.done == 0
    assert imported_dates() == months(2200, 2200) + ["2201.01.01"]
    assert outdated_files() == []


def test_a_rebuild_includes_the_saves_that_waited_before_it(imported, busy_worker, saves, monkeypatch):
    plan = bulk_import.get_import_plan("game1", from_scratch=True)
    new = busy_worker.submit(make_save(saves, "2201.01.01"), "game1", activity.SOURCE_WATCHER)
    # found by the watcher just after the plan was made
    plans = iter([plan, bulk_import.get_import_plan("game1", from_scratch=True)])
    monkeypatch.setattr(bulk_import, "get_import_plan", lambda *args, **kwargs: next(plans))
    job = bulk_import.start_rebuild("game1")
    busy_worker.go_on()
    new.result(60)
    wait_for(job)
    while busy_worker.num_waiting:
        time.sleep(0.02)
    assert imported_dates() == months(2200, 2200) + ["2201.01.01"]
    assert outdated_files() == ["game1.db.outdated1"]


def test_shutdown_before_a_rebuild_starts_changes_nothing(imported, busy_worker):
    job = bulk_import.start_rebuild("game1")
    threading.Timer(0.2, busy_worker.go_on).start()
    import_worker.shutdown_import_worker()
    wait_for(job)
    assert job.status == job.FAILED
    assert imported_dates() == months(2200, 2200)


def test_a_failed_rebuild_changes_nothing(imported, monkeypatch):
    worker = import_worker.get_import_worker()
    get_executor = worker._get_executor

    def fail_once():
        monkeypatch.setattr(worker, "_get_executor", get_executor)
        raise OSError("the file is open")

    monkeypatch.setattr(worker, "_get_executor", fail_once)
    job = wait_for(bulk_import.start_rebuild("game1"))
    assert (job.status, job.done, job.num_errors) == (job.FAILED, 0, 1)
    while worker.num_waiting:
        time.sleep(0.02)
    assert imported_dates() == months(2200, 2200)
    assert outdated_files() == []
    assert not (config.CONFIG.base_output_path / "failed_saves").exists()
    # and it works the next time
    job = wait_for(bulk_import.start_rebuild("game1"))
    assert (job.status, job.done) == (job.FINISHED, 12)


def test_the_worker_survives_a_rebuild_that_cannot_be_undone(imported, monkeypatch):
    set_schema_version = import_worker.set_schema_version

    def cannot_restore(db_file, version):
        if version != 0:
            raise sqlite3.OperationalError("database is locked")
        return set_schema_version(db_file, version)

    def fail():
        raise OSError("the file is open")

    with monkeypatch.context() as m:
        m.setattr(import_worker, "set_schema_version", cannot_restore)
        m.setattr(import_worker.get_import_worker(), "_get_executor", fail)
        assert wait_for(bulk_import.start_rebuild("game1")).status == bulk_import.ImportJob.FAILED
    job = wait_for(bulk_import.start_rebuild("game1"))
    assert (job.status, job.done) == (job.FINISHED, 12)


def test_a_page_that_is_being_loaded_does_not_block_the_rebuild(imported):
    with datamodel.get_db_session("game1") as session:
        session.query(datamodel.GameState).first()
        job = bulk_import.start_rebuild("game1")
        time.sleep(0.5)
    wait_for(job)
    assert (job.status, job.done, job.num_errors) == (job.FINISHED, 12, 0)
    assert imported_dates() == months(2200, 2200)


@pytest.mark.skipif(sys.platform != "win32", reason="only Windows refuses to rename open files")
def test_a_database_that_stays_open_is_not_rebuilt(imported):
    connection = sqlite3.connect(config.CONFIG.db_path / "game1.db")
    connection.execute("SELECT * FROM gamestate").fetchone()
    job = wait_for(bulk_import.start_rebuild("game1"))
    connection.close()
    assert (job.status, job.done, job.num_errors) == (job.FAILED, 0, 1)
    assert imported_dates() == months(2200, 2200)


def test_a_rebuild_ignores_skip_saves(imported, settings, monkeypatch):
    monkeypatch.setattr(settings, "backup_saves", False)
    monkeypatch.setattr(settings, "skip_saves", 5)
    assert wait_for(bulk_import.start_rebuild("game1")).done == 12


def test_undated_backups_are_imported_too(backup, saves):
    path = saves / "game1" / "no date.sav"
    path.parent.mkdir()
    with zipfile.ZipFile(path, "w") as z:
        z.writestr("gamestate", GAMESTATE.replace("{date}", "2200.01.01"))
    backup.sync()
    assert [s.path.parent.parent for s in bulk_import.get_import_plan("game1").to_import] == [
        save_backup.backup_path()
    ]
    path.unlink()
    assert len(bulk_import.get_import_plan("game1").to_import) == 1


def test_of_two_saves_of_a_date_the_later_one_is_imported(backup, saves):
    old = make_save(saves, "2200.01.01")
    backup.sync()
    ns = old.stat().st_mtime_ns
    new = make_save(saves, "2200.01.01", name="2200.01.01.sav")
    with zipfile.ZipFile(new, "a") as z:
        z.writestr("more", "x")
    os.utime(new, ns=(ns + 5 * 10**8, ns + 5 * 10**8))
    assert [s.path for s in bulk_import.get_import_plan("game1").to_import] == [new]


def test_a_save_deleted_while_the_games_are_listed(saves, monkeypatch):
    make_save(saves, "2200.01.01")
    gone = saves / "game1" / "gone.sav"
    monkeypatch.setattr(
        bulk_import, "_save_files_by_game", lambda _path: {"game1": [gone, *(saves / "game1").glob("*.sav")]}
    )
    assert [g.game_id for g in bulk_import.list_save_games()] == ["game1"]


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


def test_an_outdated_game_is_only_rebuilt_once(imported, saves, monkeypatch):
    make_outdated()
    plan = bulk_import.get_import_plan("game1")
    monkeypatch.setattr(datamodel, "get_outdated_games", lambda: ["game1"])  # as if it had failed
    monkeypatch.setattr(bulk_import, "get_import_plan", lambda game_id: plan)
    assert bulk_import.rebuild_if_outdated(plan.saves[-1].path) is True
    job = wait_for(bulk_import.get_current_job())
    assert bulk_import.rebuild_if_outdated(make_save(saves, "2201.01.01")) is False
    assert bulk_import.get_current_job() is job


def test_an_automatic_rebuild_does_not_disturb_a_running_import(imported, saves):
    make_outdated()
    for date in months(2200, 2202):
        make_save(saves, date, game_id="game2")
    first = bulk_import.start_import("game2")
    assert bulk_import.rebuild_if_outdated(make_save(saves, "2201.01.01")) is True
    assert bulk_import.get_current_job() is first or not first.is_active
    with pytest.raises(bulk_import.ImportRefused):
        bulk_import.start_rebuild("game1")
    wait_for(first)
    second = wait_for(bulk_import.get_current_job())
    assert second.game_id == "game1"
    assert imported_dates() == months(2200, 2200) + ["2201.01.01"]


def test_the_new_save_of_an_outdated_game_can_disappear(imported, saves):
    make_outdated()
    new = make_save(saves, "2201.01.01")
    new.unlink()
    assert bulk_import.rebuild_if_outdated(new) is False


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
    assert 'action="/import/backup/turn-on"' in page and 'hx-get="/import/backup' not in page
    fragment = client.post("/import/backup/turn-on", headers={"HX-Request": "true"}).text
    assert 'hx-get="/import/backup?known=' in fragment and str(save_backup.backup_path()) in fragment
    assert settings.backup_saves is True
    assert "backup_saves: true" in (tmp_path / "config.yml").read_text()


def test_the_backup_status_is_only_sent_again_if_it_changed(client, backup, saves):
    make_save(saves, "2200.01.01")
    backup.sync()
    url = re.search(r'hx-get="(/import/backup[^"]*)"', client.get("/import/").text).group(1)
    assert client.get(url).status_code == 204
    make_save(saves, "2200.02.01")
    backup.sync()
    response = client.get(url)
    assert response.status_code == 200 and "autosave_2200.02.01.sav" in response.text


def test_thin_out_from_the_import_page(client, imported):
    assert "import-thin-out" in client.get("/import/plan/game1").text
    url, htmx = "/import/thin-out/game1", {"HX-Request": "true"}
    preview = client.get(url, query_string={"interval": "year"}).text
    assert 'name="num" value="10"' in preview
    for interval, num in [("year", 5), ("junk", 5), ("junk", 0), ("all", 0)]:
        response = client.post(url, data={"interval": interval, "num": num}, headers=htmx).text
        assert 'role="alert"' in response and 'role="status"' not in response, interval
    assert len(names()) == 12
    response = client.post(url, data={"interval": "year", "num": 10}, headers=htmx).text
    assert 'role="status"' in response
    assert names() == ["autosave_2200.01.01.sav", "autosave_2200.12.01.sav"]
    # the whole plan is shown again: a rebuild would lose dates now (four more are in the save folder)
    assert "6 imported dates have no save anymore" in response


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
