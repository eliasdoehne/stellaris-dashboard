import dataclasses
import json
import logging
import os
import pathlib
import subprocess
import sys
import time
import zipfile

import pytest

import stellarisdashboard
from stellarisdashboard import config, datamodel, import_worker, serving_cache
from stellarisdashboard.parsing import save_copies

START_METHODS = [None, "spawn"]  # None: the platform's default
needs_fifo = pytest.mark.skipif(not hasattr(os, "mkfifo"), reason="needs named pipes")
needs_posix_signals = pytest.mark.skipif(sys.platform == "win32", reason="needs POSIX signals")

# a save that the Rust parser accepts and that imports with a failed data processor
TINY_GAMESTATE = """\
date="{date}"
galaxy={ template="x" }
country={ 0={ name={ key="A" } } }
player={ { name="p" country=0 } }
"""


def make_save(folder: pathlib.Path, name: str, game_id="game1", gamestate=TINY_GAMESTATE, date="2200.01.05"):
    gamestate = gamestate.replace("{date}", date)
    path = folder / game_id / name
    path.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(path, "w") as z:
        z.writestr("meta", f'version="Test"\ndate="{date}"\nname="x"\n')
        z.writestr("gamestate", gamestate)
    return path


@pytest.fixture
def output(tmp_path, monkeypatch):
    monkeypatch.setattr(config.CONFIG, "base_output_path", tmp_path / "out")
    monkeypatch.setattr(config.CONFIG, "keep_failed_saves", True)
    monkeypatch.setattr(config.CONFIG, "backup_saves", False)
    monkeypatch.setattr(config.CONFIG, "failed_saves_max_size_mb", 1000)
    monkeypatch.setattr(config.CONFIG, "debug_mode", False)
    return tmp_path / "out"


@pytest.fixture(scope="module", params=START_METHODS, ids=lambda m: m or "default")
def worker(request):
    w = import_worker.ImportWorkerPool(1, request.param)
    yield w
    w.shutdown()


def make_hanging_save(folder: pathlib.Path, name="hang.sav", game_id="game1") -> pathlib.Path:
    """A named pipe without a writer: opening it blocks the worker until release()."""
    path = folder / game_id / name
    path.parent.mkdir(parents=True, exist_ok=True)
    os.mkfifo(path)
    return path


def release(fifo: pathlib.Path) -> None:
    try:
        with open(fifo, "wb") as f:  # waits for the worker to open it
            f.write(b"not a save")
    except BrokenPipeError:
        pass  # the parser gave up before reading


def test_module_does_not_import_the_dashboard_app():
    code = (
        "import sys, stellarisdashboard.import_worker\n"
        "bad = sorted(m for m in sys.modules if m.split('.')[0] in ('dash', 'plotly', 'flask', 'waitress')"
        " or m.startswith('stellarisdashboard.dashboard_app') or m in ('stellarisdashboard.cli', 'stellarisdashboard.bulk_import'))\n"
        "assert not bad, bad\n"
    )
    root = str(pathlib.Path(stellarisdashboard.__file__).parent.parent)
    env = dict(os.environ, PYTHONPATH=os.pathsep.join(filter(None, [root, os.environ.get("PYTHONPATH")])))
    done = subprocess.run([sys.executable, "-c", code], env=env, capture_output=True, text=True)
    assert done.returncode == 0, done.stderr[-2000:]


def test_settings_snapshot_has_every_setting_and_the_debug_mode():
    snapshot = import_worker.settings_snapshot()
    assert set(snapshot) == set(config.SETTINGS) | {"debug_mode"}


def test_parse_failure_is_reported_and_kept(worker, output, tmp_path):
    bad = tmp_path / "saves" / "game1" / "bad.sav"
    bad.parent.mkdir(parents=True)
    bad.write_bytes(b"not a save")
    result = worker.submit(bad, "game1").result(60)
    assert isinstance(result, import_worker.ImportResult)
    assert (result.save_file, result.game_id) == (bad, "game1")
    assert not result.parsed and not result.imported and result.error is None
    assert [f["stage"] for f in result.failures] == [save_copies.STAGE_PARSE]
    assert "ValueError" in result.failures[0]["error"]
    assert result.error_messages()[0].startswith("parse failed: ValueError")
    kept = output / "failed_saves" / "game1" / "bad.sav"
    assert kept.read_bytes() == b"not a save"
    assert json.loads(kept.with_suffix(".json").read_text())["failures"][0]["stage"] == "parse"


def test_import_of_a_tiny_save(worker, output, tmp_path):
    save = make_save(tmp_path / "saves", "tiny.sav")
    result = worker.submit(save, "game1").result(60)
    assert result.error is None
    assert result.parsed and result.imported
    assert result.game_date == "2200.01.05"
    assert not result.failures
    assert set(result.timings) == {"parse", "import"}
    assert (output / "db" / "game1.db").exists()
    assert not (output / "failed_saves" / "game1" / "tiny.sav").exists()
    # the same date again is skipped without a new gamestate
    again = worker.submit(save, "game1").result(60)
    assert again.parsed and not again.imported
    # replace_existing=True re-imports the same date cleanly
    replaced = worker.submit(save, "game1", replace_existing=True).result(60)
    assert replaced.parsed and replaced.imported and not replaced.failures


def test_settings_of_each_job_reach_the_worker(worker, output, tmp_path, monkeypatch):
    save = make_save(tmp_path / "saves", "tiny.sav")
    worker.submit(save, "game1").result(60)
    assert not (output / "save_backups").exists()
    monkeypatch.setattr(config.CONFIG, "backup_saves", True)
    worker.submit(save, "game1").result(60)
    assert (output / "save_backups" / "game1" / "tiny.sav").exists()
    monkeypatch.setattr(config.CONFIG, "keep_failed_saves", False)
    other = make_save(tmp_path / "saves", "tiny2.sav", date="2200.01.06")
    worker.submit(other, "game1").result(60)
    assert not (output / "failed_saves" / "game1" / "tiny2.sav").exists()


def test_log_records_of_the_worker_reach_the_parent_but_not_the_log_file(output, tmp_path, monkeypatch, caplog):
    caplog.set_level(logging.INFO)
    # with log_to_file the worker's own config.initialize() would open log.txt
    monkeypatch.setattr(config.CONFIG, "log_to_file", True)
    pool = import_worker.ImportWorkerPool(1, "spawn")
    bad = tmp_path / "saves" / "game1" / "bad.sav"
    bad.parent.mkdir(parents=True)
    bad.write_bytes(b"not a save")
    try:
        pool.submit(bad, "game1").result(60)
        deadline = time.time() + 10
        while not (records := [r for r in caplog.records if "Error while reading save file" in r.getMessage()]):
            assert time.time() < deadline, "no record arrived"
            time.sleep(0.01)
    finally:
        pool.shutdown()
    assert records[0].levelno == logging.ERROR
    assert records[0].name == "stellarisdashboard.import_worker"
    assert records[0].process != os.getpid()
    assert "ValueError" in records[0].getMessage()  # the traceback is part of the message
    assert not (output / "log.txt").exists()


def test_the_saves_of_a_game_are_imported_one_at_a_time_in_order(worker, output, tmp_path):
    saves = [make_save(tmp_path / "saves", f"s{i}.sav", date=f"2200.01.{10 + i:02d}") for i in range(4)]
    futures = [worker.submit(s, "game1") for s in saves]
    done_order = []
    for f in futures:
        f.add_done_callback(lambda f: done_order.append(f.result().save_file.name))
    results = [f.result(60) for f in futures]
    assert [r.save_file for r in results] == saves
    assert all(r.imported for r in results)
    assert done_order == [s.name for s in saves]
    assert worker.num_waiting == 0


@needs_fifo
def test_games_are_imported_in_parallel_and_queued_saves_can_be_cancelled(output, tmp_path, monkeypatch):
    monkeypatch.setattr(config.CONFIG, "keep_failed_saves", False)  # copying the pipe would block
    pool = import_worker.ImportWorkerPool(2)
    try:
        saves_dir = tmp_path / "saves"
        hanging = make_hanging_save(saves_dir)
        first = pool.submit(hanging, "game1")
        second = pool.submit(make_save(saves_dir, "s1.sav"), "game1")
        third = pool.submit(make_save(saves_dir, "s2.sav", date="2200.01.06"), "game1")
        # game1 waits for its first save; game2 does not
        other = pool.submit(make_save(saves_dir, "o.sav", game_id="game2"), "game2").result(60)
        assert other.imported
        assert not second.running() and not second.done()
        assert third.cancel()
        release(hanging)
        assert not first.result(60).parsed
        assert second.result(60).imported
        assert third.cancelled() and pool.num_waiting == 0
    finally:
        pool.shutdown(timeout=2)


@needs_fifo
def test_a_dying_worker_fails_its_job_and_the_queued_jobs_still_run(output, tmp_path, monkeypatch):
    monkeypatch.setattr(config.CONFIG, "keep_failed_saves", False)  # copying the pipe would block
    pool = import_worker.ImportWorkerPool(1)
    try:
        saves_dir = tmp_path / "saves"
        hanging = make_hanging_save(saves_dir)
        good = [make_save(saves_dir, f"s{i}.sav", date=f"2200.01.{10 + i:02d}") for i in range(2)]
        futures = [pool.submit(hanging, "game1")] + [pool.submit(s, "game1") for s in good]
        for process in list(pool._executor._processes.values()):
            process.kill()  # in the job or before it, the job fails the same way
        first = futures[0].result(60)
        assert first.error and "the import worker failed" in first.error
        assert [f["stage"] for f in first.failures] == [save_copies.STAGE_IMPORT]
        later = [f.result(60) for f in futures[1:]]
        assert [r.save_file for r in later] == good
        assert all(r.imported and r.error is None for r in later)
    finally:
        pool.shutdown(timeout=2)


@needs_fifo
def test_shutdown_terminates_a_stuck_worker_and_fails_waiting_jobs(output, tmp_path):
    pool = import_worker.ImportWorkerPool(1)
    hanging = make_hanging_save(tmp_path / "saves")
    first = pool.submit(hanging, "game1")
    second = pool.submit(make_save(tmp_path / "saves", "s.sav"), "game1")
    processes = list(pool._executor._processes.values())
    pool.shutdown(timeout=0.5)
    for p in processes:
        p.join(5)
    assert not any(p.is_alive() for p in processes)
    for future in (first, second):
        with pytest.raises(import_worker.ImportWorkerError):
            future.result(5)
    with pytest.raises(import_worker.ImportWorkerError):
        pool.submit(hanging, "game1")


def test_shutdown_of_an_idle_pool_is_quick_and_repeatable(output):
    pool = import_worker.ImportWorkerPool(1)
    pool.start()
    processes = list(pool._executor._processes.values())
    t = time.time()
    pool.shutdown()
    pool.shutdown()
    assert time.time() - t < 5
    assert processes and not any(p.is_alive() for p in processes)


@needs_posix_signals
def test_the_worker_exits_when_the_dashboard_is_killed(tmp_path):
    code = (
        "import sys, time\n"
        "from stellarisdashboard import import_worker\n"
        "if __name__ == '__main__':\n"
        "    w = import_worker.ImportWorkerPool(1)\n"
        "    w.start()\n"
        "    print('WORKER-PID', *w._executor._processes, flush=True)\n"
        "    time.sleep(600)\n"
    )
    root = str(pathlib.Path(stellarisdashboard.__file__).parent.parent)
    env = dict(os.environ, PYTHONPATH=os.pathsep.join(filter(None, [root, os.environ.get("PYTHONPATH")])))
    parent = subprocess.Popen([sys.executable, "-c", code], env=env, stdout=subprocess.PIPE, text=True)
    try:
        line = ""
        while not line.startswith("WORKER-PID"):  # after the log lines
            line = parent.stdout.readline()
            assert line, "the dashboard process ended"
        pid = int(line.split()[1])
        os.kill(pid, 0)  # alive
        parent.kill()
        parent.wait()
        deadline = time.time() + 15
        while True:
            try:
                os.kill(pid, 0)
                # a zombie of a process whose parent is gone is reaped by init; wait for that
            except ProcessLookupError:
                break
            assert time.time() < deadline, "the worker is still running"
            time.sleep(0.2)
    finally:
        parent.kill()
        parent.wait()


def test_after_import_clears_the_caches(monkeypatch):
    cache = serving_cache.GameCache(10)
    cache.put(("g", 1), "page")
    cache.put(("other", 1), "page")
    stale = []
    monkeypatch.setattr(datamodel, "invalidate_game", stale.append)
    skipped = import_worker.ImportResult(game_id="g", save_file=pathlib.Path("x.sav"), imported=False)
    import_worker.after_import(skipped)
    assert len(cache) == 2 and stale == []
    import_worker.after_import(dataclasses.replace(skipped, imported=True))
    assert cache.keys() == [("other", 1)]
    assert stale == ["g"]


def test_get_import_worker_makes_one_pool_of_threads_workers(monkeypatch):
    monkeypatch.setattr(import_worker, "_worker", None)
    monkeypatch.setattr(config.CONFIG, "threads", 3)
    pool = import_worker.get_import_worker()
    assert isinstance(pool, import_worker.ImportWorkerPool) and pool._size == 3
    assert import_worker.get_import_worker() is pool


def test_opening_a_new_database_in_two_processes_at_once(tmp_path):
    """The dashboard's warm-up and the import worker can both migrate a database that is new to them."""
    code = (
        "import sys, time, pathlib\n"
        "from stellarisdashboard import config, datamodel\n"
        "config.CONFIG.base_output_path = pathlib.Path(sys.argv[1])\n"
        "start = pathlib.Path(sys.argv[2])\n"
        "(start.parent / sys.argv[3]).write_text('')\n"
        "while not start.exists():\n"
        "    time.sleep(0.001)\n"
        "datamodel._get_or_create_sessionmaker('g')\n"
        "with datamodel.get_db_session('g') as s:\n"
        "    s.query(datamodel.Game).count()\n"
    )
    root = str(pathlib.Path(stellarisdashboard.__file__).parent.parent)
    env = dict(os.environ, PYTHONPATH=os.pathsep.join(filter(None, [root, os.environ.get("PYTHONPATH")])))
    start = tmp_path / "start"
    procs = [
        subprocess.Popen(
            [sys.executable, "-c", code, str(tmp_path / "out"), str(start), f"ready{i}"],
            env=env,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE,
            text=True,
        )
        for i in range(3)
    ]
    deadline = time.time() + 60
    while not all((tmp_path / f"ready{i}").exists() for i in range(3)):  # the modules are imported
        assert time.time() < deadline
        time.sleep(0.01)
    start.write_text("")
    for p in procs:
        _, err = p.communicate(timeout=120)
        assert p.returncode == 0, err[-3000:]


def test_the_result_has_timings_and_metadata(worker, output, tmp_path):
    save = make_save(tmp_path / "saves", "timed.sav", date="2200.02.01")
    result = worker.submit(save, "game1").result(60)
    assert result.imported
    assert result.timings["parse"] >= 0 and result.timings["import"] >= 0
    assert result.save_size == save.stat().st_size
    assert result.started_at <= result.finished_at


def test_log_records_of_a_job_name_its_game(output, tmp_path, caplog):
    from stellarisdashboard import activity

    caplog.set_level(logging.INFO)
    pool = import_worker.ImportWorkerPool(1, "spawn")
    bad = tmp_path / "saves" / "game7" / "bad.sav"
    bad.parent.mkdir(parents=True)
    bad.write_bytes(b"not a save")
    try:
        pool.submit(bad, "game7").result(60)
        deadline = time.time() + 10
        while not (records := [r for r in caplog.records if "Error while reading save file" in r.getMessage()]):
            assert time.time() < deadline, "no record arrived"
            time.sleep(0.01)
    finally:
        pool.shutdown()
    assert getattr(records[0], activity.GAME_ATTR) == "game7"
    assert [e for e in activity.LOG.entries(game_id="game7", include_general=False) if "Error while reading" in e.message]


def test_pool_failed_tags_log_record_with_game(output, tmp_path):
    from stellarisdashboard import activity

    activity.STORE.reset()
    bad = tmp_path / "saves" / "game9" / "crash.sav"
    bad.parent.mkdir(parents=True)
    bad.write_bytes(b"x")
    result = import_worker.ImportWorkerPool._failed("game9", bad, "worker crashed")
    assert result.error == "worker crashed"
    entries = activity.LOG.entries(game_id="game9", include_general=False)
    assert any("worker crashed" in e.message for e in entries)


@needs_fifo
def test_snapshot_of_the_queued_and_running_jobs(output, tmp_path, monkeypatch):
    monkeypatch.setattr(config.CONFIG, "keep_failed_saves", False)  # copying the pipe would block
    pool = import_worker.ImportWorkerPool(1)
    try:
        assert pool.snapshot() == []
        hanging = make_hanging_save(tmp_path / "saves")
        first = pool.submit(hanging, "game1")
        second = pool.submit(make_save(tmp_path / "saves", "s1.sav"), "game1")
        deadline = time.time() + 30
        while (jobs := pool.snapshot())[0].state != import_worker.QueuedJob.RUNNING:
            assert time.time() < deadline, jobs
            time.sleep(0.05)
        assert [(j.save_file.name, j.state) for j in jobs] == [("hang.sav", "running"), ("s1.sav", "queued")]
        assert jobs[0].since is not None and jobs[1].since is None
        release(hanging)
        first.result(60)
        # finish before the shutdown: terminating a worker that is sending log records can leave
        # the log queue locked
        second.result(60)
        assert pool.snapshot() == []
    finally:
        pool.shutdown(timeout=2)


@needs_posix_signals
def test_the_dashboard_exits_when_a_terminated_worker_left_the_log_queue_locked(tmp_path):
    # A worker terminated while it sends a log record keeps the queue's write lock forever. The
    # dashboard's shutdown then cannot send the queue its end marker, and Python's exit used to wait
    # for that send without end. Here the lock is held by the dashboard process itself instead.
    code = (
        "from stellarisdashboard import import_worker\n"
        "pool = import_worker.ImportWorkerPool(1)\n"
        "pool.start()\n"
        "assert pool._log_queue._wlock.acquire(timeout=5)\n"
        "pool.shutdown(timeout=5)\n"
        "print('shut down')\n"
    )
    root = str(pathlib.Path(stellarisdashboard.__file__).parent.parent)
    env = dict(
        os.environ,
        PYTHONPATH=os.pathsep.join(filter(None, [root, os.environ.get("PYTHONPATH")])),
        STELLARIS_DASHBOARD_CONFIG=str(tmp_path / "config.yml"),
    )
    try:
        done = subprocess.run([sys.executable, "-c", code], env=env, capture_output=True, text=True, timeout=60)
    except subprocess.TimeoutExpired:
        pytest.fail("the process did not exit")
    assert done.returncode == 0, done.stderr[-2000:]
    assert "shut down" in done.stdout
