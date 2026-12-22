import concurrent.futures
import json
import os
import time
import zipfile

import pytest

from stellarisdashboard import activity, bulk_import, cli, config, datamodel, import_worker
from stellarisdashboard.parsing import save_copies


def _meta(date, name="Earth Custodianship"):
    return f'version="Cygnus v4.5.2"\nname="{name}"\ndate="{date}"\n'


def make_save(folder, file_name, date=None, name="Earth Custodianship"):
    """Create a tiny fake .sav; the meta member holds the date unless date is None."""
    folder.mkdir(parents=True, exist_ok=True)
    path = folder / file_name
    with zipfile.ZipFile(path, "w") as zf:
        if date is not None:
            zf.writestr("meta", _meta(date, name))
        zf.writestr("gamestate", "")
    return path


@pytest.fixture(autouse=True)
def isolated_state(monkeypatch, tmp_path, tmp_path_factory):
    bulk_import._save_info_cache.clear()
    monkeypatch.setattr(bulk_import, "_current_job", None)
    monkeypatch.setattr(bulk_import, "_imported_dates", lambda game_id: set())
    monkeypatch.setattr(config.CONFIG, "save_file_path", tmp_path)
    monkeypatch.setattr(config.CONFIG, "skip_saves", 0)
    # outside the save folder, so kept copies of failed saves are not picked up as saves
    monkeypatch.setattr(config.CONFIG, "base_output_path", tmp_path_factory.mktemp("output"))
    monkeypatch.setattr(config.CONFIG, "keep_failed_saves", True)
    monkeypatch.setattr(config.CONFIG, "backup_path", None)
    yield
    bulk_import._save_info_cache.clear()


# --- read_save_info ---


def test_read_save_info_from_meta(tmp_path):
    path = make_save(tmp_path / "gameA", "autosave.sav", "2200.03.01")
    info = bulk_import.read_save_info(path)
    assert info.date == datamodel.date_to_days("2200.03.01")
    assert info.empire_name == "Earth Custodianship"
    assert info.date_str == "2200.03.01"


def test_read_save_info_falls_back_to_filename_without_meta(tmp_path):
    path = make_save(tmp_path / "gameA", "autosave_2201.02.01.sav", None)
    info = bulk_import.read_save_info(path)
    assert info.date == datamodel.date_to_days("2201.02.01")
    assert info.empire_name == ""


def test_read_save_info_falls_back_to_filename_for_non_zip(tmp_path):
    folder = tmp_path / "gameA"
    folder.mkdir()
    path = folder / "autosave_2201.02.01.sav"
    path.write_bytes(b"garbage")
    assert bulk_import.read_save_info(path).date == datamodel.date_to_days("2201.02.01")


def test_read_save_info_unknown_date(tmp_path):
    folder = tmp_path / "gameA"
    folder.mkdir()
    path = folder / "mysave.sav"
    path.write_bytes(b"garbage")
    info = bulk_import.read_save_info(path)
    assert info.date is None
    assert info.date_str == "?"


def test_read_save_info_cache_invalidated_when_file_changes(tmp_path):
    path = make_save(tmp_path / "gameA", "a.sav", "2200.03.01")
    first = bulk_import.read_save_info(path)
    assert bulk_import.read_save_info(path) is first
    make_save(tmp_path / "gameA", "a.sav", "2200.05.01", name="Other Empire")
    second = bulk_import.read_save_info(path)
    assert second is not first
    assert second.date == datamodel.date_to_days("2200.05.01")
    assert second.empire_name == "Other Empire"


# --- get_import_plan ---


def _dates(saves):
    return [s.date_str for s in saves]


def test_plan_orders_chronologically_and_excludes_imported(tmp_path, monkeypatch):
    game = tmp_path / "gameA"
    make_save(game, "c.sav", "2200.03.01")
    make_save(game, "a.sav", "2200.01.01")
    make_save(game, "b.sav", "2200.02.01")
    make_save(game, "d.sav", "2200.04.01")
    monkeypatch.setattr(
        bulk_import,
        "_imported_dates",
        lambda g: {datamodel.date_to_days("2200.01.01"), datamodel.date_to_days("2200.03.01")},
    )
    plan = bulk_import.get_import_plan("gameA", tmp_path)
    assert _dates(plan.saves) == ["2200.01.01", "2200.02.01", "2200.03.01", "2200.04.01"]
    assert _dates(plan.to_import) == ["2200.02.01", "2200.04.01"]
    assert plan.num_saves == 4
    assert plan.num_imported == 2
    assert plan.num_filtered_out == 0
    assert plan.empire_name == "Earth Custodianship"
    assert plan.newest_imported_date == datamodel.date_to_days("2200.03.01")
    assert plan.newest_imported_date_str == "2200.03.01"
    # 2200.02.01 is older than the newest imported save
    assert plan.num_older_than_imported == 1


def test_plan_without_imported_saves(tmp_path):
    make_save(tmp_path / "gameA", "a.sav", "2200.01.01")
    plan = bulk_import.get_import_plan("gameA", tmp_path)
    assert plan.num_older_than_imported == 0
    assert plan.newest_imported_date is None
    assert plan.newest_imported_date_str == ""


def test_plan_plans_duplicate_dates_once(tmp_path):
    game = tmp_path / "gameA"
    make_save(game, "a.sav", "2200.01.01")
    make_save(game, "b.sav", "2200.01.01")
    make_save(game, "c.sav", "2200.02.01")
    plan = bulk_import.get_import_plan("gameA", tmp_path)
    assert plan.num_saves == 3
    assert _dates(plan.to_import) == ["2200.01.01", "2200.02.01"]
    assert plan.to_import[0].path.name == "a.sav"


def test_plan_refused_without_saves(tmp_path):
    (tmp_path / "gameA").mkdir()
    with pytest.raises(bulk_import.ImportRefused):
        bulk_import.get_import_plan("gameA", tmp_path)
    make_save(tmp_path / "gameB", "a.sav", "2200.01.01")
    with pytest.raises(bulk_import.ImportRefused):
        bulk_import.get_import_plan("gameA", tmp_path)


def test_plan_skip_saves(tmp_path, monkeypatch):
    game = tmp_path / "gameA"
    for month in range(1, 5):
        make_save(game, f"s{month}.sav", f"2200.0{month}.01")
    monkeypatch.setattr(config.CONFIG, "skip_saves", 1)
    plan = bulk_import.get_import_plan("gameA", tmp_path)
    assert _dates(plan.to_import) == ["2200.02.01", "2200.04.01"]
    assert plan.num_filtered_out == 2
    assert plan.num_saves == 4


# --- list_save_games ---


def test_list_save_games(tmp_path, monkeypatch):
    make_save(tmp_path / "gameA", "a.sav", "2200.01.01")
    make_save(tmp_path / "gameA", "b.sav", "2200.02.01")
    newer = make_save(tmp_path / "gameB", "c.sav", "2200.01.01")
    os.utime(newer, (4_000_000_000, 4_000_000_000))
    monkeypatch.setattr(datamodel, "get_available_games_dict", lambda: {"gameA": {"num_saves": 2}})
    games = bulk_import.list_save_games(tmp_path)
    by_id = {g.game_id: g for g in games}
    assert by_id["gameA"].num_saves == 2 and by_id["gameA"].num_imported == 2
    assert by_id["gameB"].num_saves == 1 and by_id["gameB"].num_imported == 0
    # most recently saved first
    assert [g.game_id for g in games] == ["gameB", "gameA"]


def test_list_save_games_missing_folder(tmp_path):
    assert bulk_import.list_save_games(tmp_path / "nope") == []


# --- ImportJob ---


class FakeWorker:
    """Stands in for the import worker: records the saves, the test completes the imports."""

    def __init__(self, auto_complete=True):
        self.auto_complete = auto_complete
        self.jobs = []  # (save_file, game_id, source, replace_existing, future)

    def submit(self, save_file, game_id, source, replace_existing=False, new_database=False):
        future = concurrent.futures.Future()
        self.jobs.append((save_file, game_id, source, replace_existing, future))
        if self.auto_complete:
            self.complete(save_file.name)
        return future

    def names(self):
        return [job[0].name for job in self.jobs]

    def complete(self, name, **fields):
        ((save_file, game_id, _, _, future),) = [job for job in self.jobs if job[0].name == name]
        fields = dict(game_date=bulk_import.read_save_info(save_file).date_str, imported=True) | fields
        future.set_result(import_worker.ImportResult(game_id, save_file, **fields))


@pytest.fixture
def fake_worker(monkeypatch):
    worker = FakeWorker()
    monkeypatch.setattr(import_worker, "get_import_worker", lambda: worker)
    monkeypatch.setattr(import_worker, "shutdown_import_worker", lambda timeout=0: None)
    return worker


ERROR = dict(imported=False, failed_stage="parse", error="boom")


def _three_saves(tmp_path):
    game = tmp_path / "gameA"
    for m in (1, 2, 3):
        make_save(game, f"s{m}.sav", f"2200.0{m}.01")
    return game


def test_finished_job_with_error(tmp_path, fake_worker):
    _three_saves(tmp_path)
    fake_worker.auto_complete = False
    job = bulk_import.start_import("gameA")
    assert [job[:4] for job in fake_worker.jobs] == [
        (tmp_path / "gameA" / f"s{i}.sav", "gameA", activity.SOURCE_IMPORT, False) for i in (1, 2, 3)
    ]
    fake_worker.complete("s1.sav")
    _wait_for(lambda: job.done == 1)
    assert job.is_active and job.current_date == "2200.01.01"
    fake_worker.complete("s2.sav", **ERROR)
    fake_worker.complete("s3.sav")
    job._thread.join(timeout=10)
    assert not job._thread.is_alive()
    assert bulk_import.get_current_job() is job
    assert job.status == bulk_import.ImportJob.FINISHED
    assert not job.is_active
    assert job.total == 3 and job.done == 3
    assert job.current_date == "2200.03.01"
    assert job.num_errors == 1
    assert job.errors == ["s2.sav: boom"]
    assert job.elapsed_seconds >= 0


def test_start_import_refuses_when_all_imported(tmp_path, monkeypatch):
    _three_saves(tmp_path)
    all_dates = {datamodel.date_to_days(f"2200.0{m}.01") for m in (1, 2, 3)}
    monkeypatch.setattr(bulk_import, "_imported_dates", lambda g: all_dates)
    with pytest.raises(bulk_import.ImportRefused, match="already imported"):
        bulk_import.start_import("gameA")
    assert bulk_import.get_current_job() is None


def test_start_import_refuses_missing_save_folder(tmp_path, monkeypatch):
    monkeypatch.setattr(config.CONFIG, "save_file_path", tmp_path / "nope")
    with pytest.raises(bulk_import.ImportRefused):
        bulk_import.start_import("gameA")


def test_second_import_refused_and_cancel(tmp_path, fake_worker):
    _three_saves(tmp_path)
    make_save(tmp_path / "gameB", "x.sav", "2200.01.01")
    fake_worker.auto_complete = False
    job = bulk_import.start_import("gameA")
    futures = [job[-1] for job in fake_worker.jobs]
    assert futures[0].set_running_or_notify_cancel()  # s1 is being imported
    assert job.is_active
    with pytest.raises(bulk_import.ImportRefused, match="already running"):
        bulk_import.start_import("gameB")
    assert bulk_import.cancel_import() is job
    assert job.status == bulk_import.ImportJob.CANCELLING
    assert job.is_active  # waits for s1
    assert [f.cancelled() for f in futures] == [False, True, True]
    fake_worker.complete("s1.sav")
    job._thread.join(timeout=10)
    assert job.status == bulk_import.ImportJob.CANCELLED
    assert job.done == 1 and job.num_errors == 0
    # a new import can start once the old one has ended
    fake_worker.auto_complete = True
    job2 = bulk_import.start_import("gameB")
    job2._thread.join(timeout=10)
    assert job2.status == bulk_import.ImportJob.FINISHED


def test_cancel_without_job():
    assert bulk_import.cancel_import() is None


def test_shut_down_during_the_import(tmp_path, fake_worker):
    _three_saves(tmp_path)
    fake_worker.auto_complete = False
    job = bulk_import.start_import("gameA")
    for *_, future in fake_worker.jobs:
        future.set_exception(import_worker.ImportWorkerError("shut down"))
    job._thread.join(timeout=10)
    assert job.status == bulk_import.ImportJob.FAILED
    assert job.errors == ["shut down"]


# --- cli.f_parse_saves ---


def _wait_for(condition, timeout=10):
    deadline = time.time() + timeout
    while not condition():
        assert time.time() < deadline, "timed out"
        time.sleep(0.01)


def test_f_parse_saves_imports_the_saves_of_the_games_with_the_prefix(tmp_path, fake_worker, monkeypatch):
    monkeypatch.setattr(config.CONFIG, "threads", 4)
    a = make_save(tmp_path / "gameA", "a.sav", "2200.01.01")
    make_save(tmp_path / "gameB", "b.sav", "2200.01.01")
    cli.f_parse_saves(threads=2, save_path=tmp_path, game_name_prefix="gameA")
    assert [job[:4] for job in fake_worker.jobs] == [(a, "gameA", activity.SOURCE_IMPORT, False)]
    assert config.CONFIG.threads == 2


def test_f_reprocess_failed_saves(fake_worker, monkeypatch):
    monkeypatch.setattr(config.CONFIG, "skip_saves", 1)  # does not apply to the kept copies
    kept = [_keep("gameA", f"{i}.sav", f"220{i}.01.01") for i in range(3)]
    _keep("gameB", "b.sav", "2200.01.01")
    cli.f_reprocess_failed_saves(game_name_prefix="gameA")
    assert [job[:4] for job in fake_worker.jobs] == [(f, "gameA", activity.SOURCE_REPROCESS, True) for f in kept]


# --- reprocessing kept copies of failed saves ---


def _keep(game, name, date, error="bad value"):
    """Create a kept copy of a failed save together with its record."""
    path = make_save(save_copies.failed_saves_path() / game, name, date)
    save_copies.record_path(path).write_text(
        json.dumps(dict(game_id=game, game_date=date, failed_at="2300-01-02T03:04:05", stage="import", error=error))
    )
    return path


def test_list_kept_copies():
    _keep("gameB", "b.sav", "2200.01.01")
    _keep("gameA", "late.sav", "2210.01.01")
    early = _keep("gameA", "early.sav", "2205.05.05")
    save_copies.record_path(early).unlink()  # a copy without a record is still listed
    copies = save_copies.list_kept_copies()
    assert [(c.game_id, c.path.name) for c in copies] == [
        ("gameA", "early.sav"),
        ("gameA", "late.sav"),
        ("gameB", "b.sav"),
    ]
    assert copies[0].game_date == "2205.05.05" and copies[0].reason == ""
    assert copies[1].reason == "import: bad value"
    assert copies[1].failed_at == "2300-01-02T03:04:05"
    assert [c.path for c in save_copies.list_kept_copies("gameB")] == [copies[2].path]


def test_list_kept_copies_without_folder():
    assert save_copies.list_kept_copies() == []


def test_start_reprocess_refuses_without_copies():
    with pytest.raises(bulk_import.ImportRefused, match="no kept copies"):
        bulk_import.start_reprocess()
    assert bulk_import.get_current_job() is None


def test_reprocess_all_games(fake_worker):
    kept = [
        _keep("gameB", "b.sav", "2200.01.01"),
        _keep("gameA", "a2.sav", "2201.01.01"),
        _keep("gameA", "a1.sav", "2200.06.01"),
    ]
    job = bulk_import.start_reprocess()
    job._thread.join(timeout=10)
    assert job.status == bulk_import.ImportJob.FINISHED
    assert job.is_reprocess and job.total == 3 and job.done == 3
    # in order of game and date
    assert [job[:4] for job in fake_worker.jobs] == [
        (kept[2], "gameA", activity.SOURCE_REPROCESS, True),
        (kept[1], "gameA", activity.SOURCE_REPROCESS, True),
        (kept[0], "gameB", activity.SOURCE_REPROCESS, True),
    ]


def test_reprocess_one_game(fake_worker):
    _keep("gameA", "a.sav", "2200.01.01")
    _keep("gameB", "b.sav", "2200.01.01")
    bulk_import.start_reprocess("gameB")._thread.join(timeout=10)
    assert fake_worker.names() == ["b.sav"]


def test_reprocess_refuses_second_job(fake_worker):
    _keep("gameA", "a1.sav", "2200.01.01")
    fake_worker.auto_complete = False
    job = bulk_import.start_reprocess("gameA")
    with pytest.raises(bulk_import.ImportRefused, match="already running"):
        bulk_import.start_reprocess()
    fake_worker.complete("a1.sav", **ERROR)
    job._thread.join(timeout=10)
    assert job.errors == ["a1.sav: boom"]


def test_clean_import_of_kept_copy_removes_it(tmp_path):
    kept = _keep("gameA", "a.sav", "2200.01.01")
    with zipfile.ZipFile(kept, "w") as zf:
        zf.writestr("meta", _meta("2200.01.01"))
        zf.writestr("gamestate", 'date="2200.01.01"\ngalaxy={}\ncountry={}\n')
    res = import_worker._import_saves([kept], "gameA", True, import_worker.settings_snapshot())[0]
    assert res.imported and res.error is None
    assert not kept.exists() and not save_copies.record_path(kept).exists()
    import_worker._close_importer()
    datamodel.dispose_engines()


def test_failed_saves_page(fake_worker):
    from stellarisdashboard.dashboard_app import flask_app, import_page

    _keep("gameA", "a.sav", "2200.01.01", error="KeyError: 'boom'")
    # the views are called directly: the app's before-request hooks need the whole app
    with flask_app.test_request_context("/import/failed"):
        html = import_page.import_failed_saves()
    assert "a.sav" in html and "KeyError: &#39;boom&#39;" in html
    assert "Reprocess all 1 failed save" in html
    with flask_app.test_request_context(
        "/import/reprocess", method="POST", headers={"HX-Request": "true"}
    ):
        resp = import_page.start_reprocess()
    assert resp.headers["HX-Trigger"] == "reprocess-started"
    assert "eprocessing" in resp.get_data(as_text=True)  # "Reprocessing" or, if already done, "Finished reprocessing"
    bulk_import.get_current_job()._thread.join(timeout=10)


def test_list_kept_copies_ignores_glob_and_traversal_in_game_id():
    _keep("gameA", "a.sav", "2200.01.01")
    outside = make_save(save_copies.failed_saves_path().parent / "outside", "x.sav", "2200.01.01")
    assert outside.exists()
    for bad in ("../outside", "*", "game[A]", "gam?A", ".."):
        assert save_copies.list_kept_copies(bad) == []
        with pytest.raises(bulk_import.ImportRefused):
            bulk_import.start_reprocess(bad)
    assert bulk_import.get_current_job() is None


def test_reprocess_all_with_a_single_game_targets_that_game(fake_worker):
    from stellarisdashboard.dashboard_app import flask_app, import_page

    _keep("gameA", "a.sav", "2200.01.01")
    job = bulk_import.start_reprocess()
    job._thread.join(timeout=10)
    assert job.game_id == "gameA"
    with flask_app.test_request_context("/import/status"):
        html = import_page.import_status()
    assert "Finished reprocessing" in html and "game_name=gameA" in html.replace("?", "&").replace("/timeline/&", "")


def test_reprocess_of_several_games_has_no_game_links(fake_worker):
    from stellarisdashboard.dashboard_app import flask_app, import_page

    _keep("gameA", "a.sav", "2200.01.01")
    _keep("gameB", "b.sav", "2200.01.01")
    job = bulk_import.start_reprocess()
    job._thread.join(timeout=10)
    with flask_app.test_request_context("/import/status"):
        html = import_page.import_status()
    assert "Timeline Graphs" not in html


def test_finished_bulk_import_wording(tmp_path, fake_worker):
    from stellarisdashboard.dashboard_app import flask_app, import_page

    _three_saves(tmp_path)
    job = bulk_import.start_import("gameA")
    job._thread.join(timeout=10)
    with flask_app.test_request_context("/import/status"):
        assert "Finished importing" in import_page.import_status()


def test_reprocess_skips_copy_that_disappeared(monkeypatch, fake_worker):
    gone = _keep("gameA", "gone.sav", "2200.01.01")
    kept = _keep("gameA", "kept.sav", "2200.02.01")
    real = bulk_import.read_save_info

    def read(path):
        if path == gone:
            raise FileNotFoundError(path)
        return real(path)

    monkeypatch.setattr(bulk_import, "read_save_info", read)
    job = bulk_import.start_reprocess()
    job._thread.join(timeout=10)
    assert fake_worker.names() == [kept.name] and job.total == 1


def test_copy_that_fails_again_stays_listed_with_refreshed_record():
    kept = _keep("gameA", "a.sav", "2200.01.01", error="old")
    save_copies.keep_failed_save(kept, "gameA", "import", "new", "2200.01.01")
    (copy,) = save_copies.list_kept_copies()
    assert copy.path == kept and copy.reason == "import: new"
