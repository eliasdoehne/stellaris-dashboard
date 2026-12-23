"""
Import saves into the databases, in a separate process.

Importing a save keeps the CPU busy for a few hundred milliseconds and a crash of the native importer
ends its process, so this is not done in the dashboard's process. The worker process gets the
paths of up to CHUNK_SIZE saves of one game at a time, imports them in one transaction and sends back
an ImportResult for each. Its log records are handled by the logging of the submitting process
(stdout, log.txt). See docs/import-worker.md.

This module is imported by the worker process, so it must not import the dashboard app (flask,
waitress), the database layer (SQLAlchemy), ``cli`` or ``bulk_import`` at the top level.
test/import_worker_test.py checks that.
"""

import atexit
import collections
import concurrent.futures
import contextlib
import dataclasses
import logging
import logging.handlers
import multiprocessing
import os
import pathlib
import signal
import sqlite3
import sys
import threading
import time
from typing import Any, Deque, Dict, List, Optional

from stellarisdashboard import activity, config, game_info
from stellarisdashboard.parsing import save_copies

logger = logging.getLogger(__name__)

# Saves of a game that are imported together, if that many are waiting. They are read in parallel and
# written in one transaction, which is about three times as fast as one by one. Larger chunks are
# hardly faster, but a new save or a cancelled import would wait longer for them.
CHUNK_SIZE = 8


@dataclasses.dataclass
class ImportResult:
    game_id: str
    save_file: pathlib.Path
    game_date: Optional[str] = None
    imported: bool = False  # False if it failed, or if the date is already in the database
    failed_stage: Optional[str] = None  # save_copies.STAGE_*
    error: Optional[str] = None
    parse_seconds: float = 0.0
    import_seconds: float = 0.0
    save_size: Optional[int] = None  # bytes
    db_size: Optional[int] = None  # bytes of the game's database after this save
    replace_existing: bool = False  # it replaced the gamestate of its date, if there was one


class ImportWorkerError(RuntimeError):
    """A save was not imported because the worker was shut down."""


class NewDatabaseError(ImportWorkerError):
    """A game was not rebuilt because its present database could not be put aside. It is unchanged."""


@dataclasses.dataclass(eq=False)
class Rebuild:
    """Shared by the saves that are imported into a new database of a game, see ImportWorker.submit."""

    started: bool = False
    error: Optional[str] = None


def settings_snapshot() -> Dict[str, Any]:
    """The settings the import depends on: every setting, plus the debug mode."""
    snapshot = {key: getattr(config.CONFIG, key) for key in config.SETTINGS}
    snapshot["debug_mode"] = config.CONFIG.debug_mode
    return snapshot


# ----------------------------------------------------------------------------- worker process


def _init_worker(log_queue) -> None:
    signal.signal(signal.SIGINT, signal.SIG_IGN)  # Ctrl+C is handled by the dashboard, which stops us
    sys.stdout = open(os.devnull, "w")
    root = logging.getLogger()
    for handler in list(root.handlers):
        # the stdout and log.txt handlers of config.initialize(): the submitting process logs for us
        root.removeHandler(handler)
        handler.close()
    # If another worker was terminated while it sent a record, the queue's write lock stays taken and
    # records can no longer be sent; then this worker must still be able to exit (see
    # ImportWorker._get_executor). Records are sent as they are logged, so none wait at the exit.
    log_queue.cancel_join_thread()
    queue_handler = logging.handlers.QueueHandler(log_queue)
    queue_handler.addFilter(_tag_with_current_game)
    root.addHandler(queue_handler)
    # The worker waits for saves forever, also when the dashboard was killed: exit with it.
    threading.Thread(target=_exit_with_parent, daemon=True).start()


# the game whose saves this worker imports, see _tag_with_current_game
_current_game_id: Optional[str] = None


def _tag_with_current_game(record: logging.LogRecord) -> bool:
    """Name the game in the worker's log records, for the Activity page."""
    if _current_game_id is not None and getattr(record, activity.GAME_ATTR, None) is None:
        setattr(record, activity.GAME_ATTR, _current_game_id)
    return True


def _exit_with_parent() -> None:
    multiprocessing.parent_process().join()
    os._exit(0)


def _apply_settings(settings: Dict[str, Any]) -> None:
    game_folders = (config.CONFIG.stellaris_install_path, config.CONFIG.stellaris_user_data_path)
    for key, value in settings.items():
        setattr(config.CONFIG, key, value)
    if game_folders != (config.CONFIG.stellaris_install_path, config.CONFIG.stellaris_user_data_path):
        game_info.clear_game_info_caches()
    logging.getLogger().setLevel(config.LOG_LEVELS.get(config.CONFIG.log_level, logging.INFO))


# The importer of the last game stays open: it keeps the state of the campaign in memory, so the next
# save of the game does not need to read it from the database. Kept with what it was opened with.
_importer: Optional[tuple] = None


def _get_importer(game_id: str):
    import rust_parser

    global _importer
    opened_with = (config.CONFIG.db_path / f"{game_id}.db", game_info.importer_metadata())
    if _importer is None or _importer[0] != opened_with:
        _close_importer()
        db_file, metadata = opened_with
        _importer = opened_with, rust_parser.CampaignImporter(str(db_file), game_id, metadata)
    return _importer[1]


def _start_new_database(game_id: str, settings: Dict[str, Any]) -> None:
    """Replace the database of a game, which has schema version 0. Fails if it cannot be renamed."""
    _apply_settings(settings)
    _close_importer()
    _get_importer(game_id)


def set_schema_version(db_file: pathlib.Path, version: int) -> Optional[int]:
    """
    Set the schema version of a database, and return the previous one (None if there is no database).
    With version 0, the dashboard does not show the database, and the importer renames it and starts a new
    one, as for the databases of other versions of the dashboard.
    """
    if not db_file.exists():
        return None
    with contextlib.closing(sqlite3.connect(db_file, timeout=30)) as connection:
        if connection.execute("SELECT count(*) FROM sqlite_master").fetchone()[0] == 0:
            return None  # empty
        previous = connection.execute("PRAGMA user_version").fetchone()[0]
        if previous != version:
            connection.execute(f"PRAGMA user_version = {version:d}")
        return previous


def _close_importer() -> None:
    global _importer
    if _importer is not None:
        _importer[1].close()
        _importer = None


def _import_saves(
    save_files: List[pathlib.Path],
    game_id: str,
    replace_existing: bool,
    settings: Dict[str, Any],
) -> List[ImportResult]:
    """Import saves of a game in the given order."""
    global _current_game_id
    _current_game_id = game_id
    _apply_settings(settings)
    try:
        outcomes = _get_importer(game_id).import_saves(
            [str(f.absolute()) for f in save_files],
            threads=config.CONFIG.threads,
            replace_existing=replace_existing,
        )
    except Exception as e:  # the database cannot be opened or written
        logger.exception(f"Could not import saves into the database of {game_id}")
        _close_importer()
        failed = dict(failed_stage=save_copies.STAGE_IMPORT, error=str(e))
        return [_failed(ImportResult(game_id, f, **failed)) for f in save_files]
    results = []
    for save_file, outcome in zip(save_files, outcomes):
        result = ImportResult(
            game_id,
            save_file,
            game_date=outcome["game_date"],
            imported=outcome["imported"],
            failed_stage=outcome["failed_stage"],
            error=outcome["error"],
            parse_seconds=outcome["timings"]["parse"],
            import_seconds=outcome["timings"]["import"],
            save_size=_size(save_file),
            db_size=outcome["db_size"],
            replace_existing=replace_existing,
        )
        if result.error is not None:
            _failed(result)
        elif result.imported and save_copies.is_kept_copy(save_file):
            save_copies.remove_kept_copy(save_file)
        results.append(result)
    return results


def _size(save_file: pathlib.Path) -> Optional[int]:
    try:
        return save_file.stat().st_size
    except OSError:
        return None


def _failed(result: ImportResult) -> ImportResult:
    logger.error(
        f"Could not {result.failed_stage} save file {result.save_file}: {result.error}",
        extra=activity.game_extra(result.game_id),
    )
    save_copies.keep_failed_save(
        result.save_file, result.game_id, result.failed_stage, result.error, result.game_date
    )
    return result


# ------------------------------------------------------------------------- submitting process


def _handle_worker_logs(log_queue) -> None:
    try:
        while (record := log_queue.get()) is not None:
            logging.getLogger(record.name).handle(record)
    except (EOFError, OSError):
        pass  # the queue was closed at exit


def after_import(result: ImportResult, source: str) -> None:
    """Make a new gamestate visible to the pages and record the import for the Activity page."""
    from stellarisdashboard import datamodel, serving_cache  # not needed by the worker

    if result.imported:
        datamodel.invalidate_game(result.game_id)
        serving_cache.game_imported(result.game_id, may_replace=result.replace_existing)
    activity.STORE.record_import(result, source)


def _present_file(save_file: pathlib.Path) -> pathlib.Path:
    """The save, or its backup if the game deleted it while it waited."""
    if save_file.exists():
        return save_file
    from stellarisdashboard import save_backup  # not needed by the worker

    backup = save_backup.COPIED.get(save_file)
    return backup if backup is not None and backup.exists() else save_file


@dataclasses.dataclass(frozen=True)
class _Job:
    save_file: pathlib.Path
    game_id: str
    source: str
    replace_existing: bool
    rebuild: Optional[Rebuild]
    future: concurrent.futures.Future


@dataclasses.dataclass(frozen=True)
class QueuedSave:
    game_id: str
    save_file: pathlib.Path
    running_since: Optional[float]  # None while it waits


class ImportWorker:
    """
    Imports saves in a worker process, which is started with the first save. Thread-safe.

    The saves of a game are imported in the order in which they were submitted. New saves found by
    the save watcher do not wait for a long import of another game.
    """

    def __init__(self, start_method: Optional[str] = None):
        """:param start_method: "spawn", "forkserver" or "fork"; by default the platform's."""
        self._context = multiprocessing.get_context(start_method)
        self._executor: Optional[concurrent.futures.ProcessPoolExecutor] = None
        self._log_queue = None
        self._log_thread: Optional[threading.Thread] = None
        self._changed = threading.Condition()  # guards the fields below
        self._waiting: Dict[str, Deque[_Job]] = {}  # per game
        self._running: List[_Job] = []
        self._running_since: Optional[float] = None
        self._thread: Optional[threading.Thread] = None
        self._closed = False

    def submit(
        self,
        save_file: pathlib.Path,
        game_id: str,
        source: str,
        replace_existing: bool = False,
        rebuild: Optional[Rebuild] = None,
    ) -> "concurrent.futures.Future[ImportResult]":
        """
        Queue a save for import. The future resolves to an ImportResult, also if the import fails. It
        can be cancelled until the import starts, and fails with ImportWorkerError if the worker is
        shut down first. Callbacks added to it run in a thread of this object.

        :param source: Why the save is imported, one of activity.SOURCE_*.
        :param replace_existing: Replace a gamestate of the same date instead of skipping the save.
        :param rebuild: Before the first save with this object is imported, the present database of the game is
            put aside and a new one is started. If this fails, all of them fail with NewDatabaseError.
        """
        future = concurrent.futures.Future()
        with self._changed:
            if self._closed:
                raise ImportWorkerError("The import worker has been shut down")
            job = _Job(pathlib.Path(save_file), game_id, source, replace_existing, rebuild, future)
            self._waiting.setdefault(game_id, collections.deque()).append(job)
            if self._thread is None:
                self._thread = threading.Thread(target=self._run, name="import-worker", daemon=True)
                self._thread.start()
            self._changed.notify()
        return future

    def snapshot(self) -> List[QueuedSave]:
        """The saves that are being imported, then those that wait, per game in import order."""
        with self._changed:
            return [QueuedSave(j.game_id, j.save_file, self._running_since) for j in self._running] + [
                QueuedSave(j.game_id, j.save_file, None) for jobs in self._waiting.values() for j in jobs
            ]

    @property
    def num_waiting(self) -> int:
        """Saves that wait or are being imported."""
        return len(self.snapshot())

    def _run(self) -> None:
        while chunk := self._next_chunk():
            try:
                if chunk[0].rebuild is not None:
                    self._start_rebuild(chunk[0].game_id, chunk[0].rebuild)
                results = self._import(chunk)
            except NewDatabaseError as e:
                with self._changed:
                    self._running = []
                for job in chunk:
                    job.future.set_exception(e)
                continue
            except ImportWorkerError as e:
                with self._changed:
                    self._running = []
                for job in chunk:
                    job.future.set_exception(e)
                return
            for job, result in zip(chunk, results):
                try:
                    after_import(result, job.source)
                except Exception:
                    logger.exception(f"Could not process the import of {job.save_file}")
            with self._changed:
                self._running = []
            for job, result in zip(chunk, results):
                job.future.set_result(result)

    def _next_chunk(self) -> List[_Job]:
        """Waits for saves and takes the next ones to import; empty after shutdown()."""
        with self._changed:
            while not self._closed:
                while self._waiting:
                    game_id = next(
                        (g for g, jobs in self._waiting.items() if jobs[-1].source == activity.SOURCE_WATCHER),
                        next(iter(self._waiting)),
                    )
                    jobs, chunk = self._waiting[game_id], []
                    while jobs and len(chunk) < CHUNK_SIZE:
                        if chunk and (
                            jobs[0].replace_existing != chunk[0].replace_existing
                            or jobs[0].rebuild is not chunk[0].rebuild
                        ):
                            break
                        job = jobs.popleft()
                        if job.future.set_running_or_notify_cancel():
                            chunk.append(job)
                    if not jobs:
                        del self._waiting[game_id]
                    if chunk:
                        self._running, self._running_since = chunk, time.time()
                        return chunk
                self._changed.wait()
        return []

    def _start_rebuild(self, game_id: str, rebuild: Rebuild) -> None:
        """Replace the database of the game by a new one, unless this was done for an earlier chunk."""
        from stellarisdashboard import datamodel, serving_cache  # not needed by the worker

        if rebuild.started:
            return
        if rebuild.error is not None:
            raise NewDatabaseError(rebuild.error)
        db_file = config.CONFIG.db_path / f"{game_id}.db"
        previous = None
        try:
            # The importer renames the database, which Windows refuses while it is open: with another
            # version, the pages do not open it again, and what they have open is closed.
            previous = set_schema_version(db_file, 0)
            datamodel.dispose_engine(game_id)
            self._get_executor().submit(_start_new_database, game_id, settings_snapshot()).result()
            rebuild.started = True
        except Exception as e:
            if isinstance(e, concurrent.futures.BrokenExecutor):
                self._executor = None
            logger.exception(f"Could not start a new database of {game_id}", extra=activity.game_extra(game_id))
            if previous is not None:
                try:
                    set_schema_version(db_file, previous)
                except Exception:  # the worker has to go on with the other saves
                    logger.exception(f"Could not restore the database of {game_id}", extra=activity.game_extra(game_id))
            if self._closed:
                raise ImportWorkerError("The import worker was shut down before the import") from e
            rebuild.error = f"The database of {game_id} could not be replaced: {e}"
            raise NewDatabaseError(rebuild.error) from e
        finally:
            datamodel.invalidate_game(game_id)
            serving_cache.game_imported(game_id, may_replace=True)

    def _import(self, chunk: List[_Job]) -> List[ImportResult]:
        job = chunk[0]
        try:
            return (
                self._get_executor()
                .submit(
                    _import_saves,
                    [_present_file(j.save_file) for j in chunk],
                    job.game_id,
                    job.replace_existing,
                    settings_snapshot(),
                )
                .result()
            )
        except Exception as e:
            # The worker died (a crash of the importer, the out-of-memory killer): start a new one.
            self._executor = None
            if self._closed:
                raise ImportWorkerError("The import worker was shut down during the import") from e
            if len(chunk) > 1:  # find the save that is to blame
                return [result for j in chunk for result in self._import([j])]
            error = f"the import worker failed: {e!r}"
            result = ImportResult(
                job.game_id, job.save_file, failed_stage=save_copies.STAGE_IMPORT, error=error
            )
            return [_failed(result)]

    def _get_executor(self) -> concurrent.futures.ProcessPoolExecutor:
        if self._executor is None:
            if self._log_queue is None:
                self._log_queue = self._context.Queue()
                # This process only puts the end marker of shutdown() into the queue. A worker
                # terminated while it sends a record keeps the queue's write lock forever, and the
                # marker can then never be sent: don't let the exit of this process wait for that.
                self._log_queue.cancel_join_thread()
                self._log_thread = threading.Thread(
                    target=_handle_worker_logs, args=(self._log_queue,), name="import-worker-logs", daemon=True
                )
                self._log_thread.start()
            self._executor = concurrent.futures.ProcessPoolExecutor(
                1, mp_context=self._context, initializer=_init_worker, initargs=(self._log_queue,)
            )
        return self._executor

    def shutdown(self, timeout: float = 10.0) -> None:
        """
        Stop the worker: the running import may finish for up to `timeout` seconds, then the worker is
        terminated. Saves that were not imported fail with ImportWorkerError. No more are accepted.
        """
        with self._changed:
            self._closed = True
            waiting = [job for jobs in self._waiting.values() for job in jobs]
            self._waiting.clear()
            self._changed.notify()
        for job in waiting:
            if job.future.set_running_or_notify_cancel():
                job.future.set_exception(ImportWorkerError("The import worker was shut down before the import"))
        if self._thread is not None:
            self._thread.join(timeout)
        executor, self._executor = self._executor, None
        if executor is not None:
            if self._thread.is_alive():
                logger.warning("The import worker did not stop in time, terminating it")
                executor.terminate_workers()
                self._thread.join(timeout)
            else:
                executor.shutdown()
        if self._log_queue is not None:
            self._log_queue.put(None)  # ends the thread that handles the logs, unless the write lock is lost
            self._log_thread.join(1.0)


_worker: Optional[ImportWorker] = None
_worker_lock = threading.Lock()


def current_import_worker() -> Optional[ImportWorker]:
    """The import worker of this process if it exists, without creating it."""
    return _worker


def get_import_worker() -> ImportWorker:
    """The import worker of this process, shared by the save watcher and the import page."""
    global _worker
    with _worker_lock:
        if _worker is None:
            _worker = ImportWorker()
        return _worker


def shutdown_import_worker(timeout: float = 10.0) -> None:
    """Stop the import worker of this process, if there is one. The next get_import_worker() makes a new one."""
    global _worker
    with _worker_lock:
        worker, _worker = _worker, None
    if worker is not None:
        worker.shutdown(timeout)


atexit.register(shutdown_import_worker, 3.0)
