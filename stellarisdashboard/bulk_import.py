"""
Import the existing save files of one game in the background, started from the import page.

An import only submits the saves to the import worker (import_worker) and follows their progress.
Only one import runs at a time. New saves of the same game found by the save watcher meanwhile are
queued after the saves of the import, so the saves of a game are imported in order.

Reprocessing the kept copies of failed saves (save_copies) is an import of the same kind.
"""

import concurrent.futures
import dataclasses
import logging
import pathlib
import re
import threading
import time
from typing import Dict, List, Optional, Set, Tuple

from stellarisdashboard import activity, config, datamodel, import_worker
from stellarisdashboard.i18n import gettext as _
from stellarisdashboard.parsing import save_copies, save_parser

logger = logging.getLogger(__name__)

_FILENAME_DATE_RE = re.compile(r"(\d{4}\.\d{2}\.\d{2})")

_MAX_LISTED_ERRORS = 50

# game_id of a job that reprocesses the kept copies of several games; shown as "all games"
_ALL_GAMES_ID = "all games"


class ImportRefused(Exception):
    """The import cannot be started; the message is shown to the user."""


@dataclasses.dataclass(frozen=True)
class SaveInfo:
    path: pathlib.Path
    date: Optional[int]  # days since 2200.01.01, None if unknown
    empire_name: str = ""

    @property
    def date_str(self) -> str:
        return datamodel.days_to_date(self.date) if self.date is not None else "?"


# path -> (mtime_ns, size, SaveInfo); reading the meta of every save on each page view adds up
_save_info_cache: Dict[pathlib.Path, Tuple[int, int, SaveInfo]] = {}


def read_save_info(path: pathlib.Path) -> SaveInfo:
    """Read the in-game date and empire name from the save's small meta file, without parsing the gamestate."""
    stat = path.stat()
    cached = _save_info_cache.get(path)
    if cached is not None and cached[:2] == (stat.st_mtime_ns, stat.st_size):
        return cached[2]
    date_str, empire_name = save_copies.read_save_meta(path)
    if date_str is None and (m := _FILENAME_DATE_RE.search(path.stem)):
        date_str = m.group(1)
    date = None
    if date_str is not None:
        try:
            date = datamodel.date_to_days(date_str)
        except ValueError:
            pass
    info = SaveInfo(path=path, date=date, empire_name=empire_name)
    _save_info_cache[path] = (stat.st_mtime_ns, stat.st_size, info)
    return info


def _save_files_by_game(save_path: pathlib.Path) -> Dict[str, List[pathlib.Path]]:
    # same file discovery and game ID as the save watcher (SavePathMonitor)
    games: Dict[str, List[pathlib.Path]] = {}
    for f in save_path.glob("**/*.sav"):
        games.setdefault(f.parent.name, []).append(f)
    return games


def _imported_dates(game_id: str) -> Set[int]:
    if not (config.CONFIG.db_path / f"{game_id}.db").exists():
        return set()  # don't create a database just by looking
    try:
        with datamodel.get_db_session(game_id) as session:
            return {date for (date,) in session.query(datamodel.GameState.date)}
    except datamodel.OutdatedDatabaseError:
        return set()  # the importer replaces it


@dataclasses.dataclass
class SaveGameFolder:
    game_id: str
    num_saves: int
    num_imported: int  # gamestates in the game's database


def list_save_games(save_path: Optional[pathlib.Path] = None) -> List[SaveGameFolder]:
    """The games in the save folder, most recently saved first."""
    save_path = save_path or config.CONFIG.save_file_path
    if save_path is None or not save_path.is_dir():
        return []
    db_games = datamodel.get_available_games_dict()
    games = _save_files_by_game(save_path)
    last_saved = {
        game_id: max(f.stat().st_mtime for f in files) for game_id, files in games.items()
    }
    return [
        SaveGameFolder(
            game_id=game_id,
            num_saves=len(files),
            num_imported=db_games.get(game_id, {}).get("num_saves", 0),
        )
        for game_id, files in sorted(games.items(), key=lambda kv: -last_saved[kv[0]])
    ]


@dataclasses.dataclass
class ImportPlan:
    game_id: str
    empire_name: str
    saves: List[SaveInfo]  # all considered save files of the game, in chronological order
    num_imported: int  # of those, saves whose date is already in the database
    num_filtered_out: int  # not imported due to the skip_saves setting
    to_import: List[SaveInfo]  # in chronological order
    newest_imported_date: Optional[int]

    @property
    def num_saves(self) -> int:
        return len(self.saves)

    @property
    def num_older_than_imported(self) -> int:
        """Saves to import that are older than the newest imported save, so they are imported out of order."""
        if self.newest_imported_date is None:
            return 0
        return sum(
            1
            for s in self.to_import
            if s.date is not None and s.date < self.newest_imported_date
        )

    @property
    def newest_imported_date_str(self) -> str:
        return datamodel.days_to_date(self.newest_imported_date) if self.newest_imported_date is not None else ""


def get_import_plan(
    game_id: str,
    save_path: Optional[pathlib.Path] = None,
) -> ImportPlan:
    """
    Work out which saves of the game still need to be imported. Saves are selected with the same
    skip_saves setting as the CLI, then saves whose date is already in the database are dropped
    (one save per date).
    """
    save_path = save_path or config.CONFIG.save_file_path
    files = _save_files_by_game(save_path).get(game_id) if save_path else None
    if not files:
        raise ImportRefused(
            _("No save files found for game %(game_id)s in %(save_path)s.", game_id=game_id, save_path=save_path)
        )
    saves = sorted(
        (read_save_info(f) for f in files),
        key=lambda s: (s.date if s.date is not None else float("inf"), s.path),
    )
    imported = _imported_dates(game_id)
    monitor = save_parser.SavePathMonitor(save_path)
    selected_paths = set(monitor.apply_save_filters([s.path for s in saves]))
    to_import = []
    planned_dates = set()
    for s in saves:
        if s.path not in selected_paths or s.date in imported:
            continue
        if s.date is not None:
            if s.date in planned_dates:
                continue
            planned_dates.add(s.date)
        to_import.append(s)
    empire_name = next((s.empire_name for s in reversed(saves) if s.empire_name), "")
    return ImportPlan(
        game_id=game_id,
        empire_name=empire_name,
        saves=saves,
        num_imported=sum(1 for s in saves if s.date in imported),
        num_filtered_out=len(saves) - len(selected_paths),
        to_import=to_import,
        newest_imported_date=max(imported, default=None),
    )


class ImportJob:
    """A background import of one game's saves. Its fields are read by the import page while it runs."""

    RUNNING = "running"
    CANCELLING = "cancelling"
    FINISHED = "finished"
    CANCELLED = "cancelled"
    FAILED = "failed"

    def __init__(self, plan: ImportPlan, reprocess_game_ids: Optional[List[str]] = None):
        """:param reprocess_game_ids: Reprocess the kept copies of these games (the plan's saves) instead of importing."""
        self.reprocess_game_ids = reprocess_game_ids
        self.game_id = plan.game_id
        self.empire_name = plan.empire_name
        self.status = ImportJob.RUNNING
        self.total = len(plan.to_import)
        self.done = 0
        self.current_date: Optional[str] = None
        self.errors: List[str] = []
        self.num_errors = 0
        self.started = time.time()
        self.finished: Optional[float] = None
        worker = import_worker.get_import_worker()
        source = activity.SOURCE_REPROCESS if self.is_reprocess else activity.SOURCE_IMPORT
        self._futures = [
            worker.submit(s.path, s.path.parent.name, source, replace_existing=self.is_reprocess)
            for s in plan.to_import
        ]
        self._thread = threading.Thread(target=self._run, name=f"bulk-import-{self.game_id}", daemon=True)
        self._thread.start()

    @property
    def game_label(self) -> str:
        """The game ID as shown on the import page."""
        if self.game_id == _ALL_GAMES_ID and self.is_reprocess:
            return _("all games")
        return self.game_id

    @property
    def is_reprocess(self) -> bool:
        return self.reprocess_game_ids is not None

    @property
    def is_active(self) -> bool:
        return self.status in (ImportJob.RUNNING, ImportJob.CANCELLING)

    @property
    def elapsed_seconds(self) -> float:
        return (self.finished or time.time()) - self.started

    def cancel(self) -> None:
        """Drop the saves that wait; the ones that are being imported finish."""
        if self.status == ImportJob.RUNNING:
            self.status = ImportJob.CANCELLING
        for future in self._futures:
            future.cancel()

    def _record_error(self, message: str) -> None:
        self.num_errors += 1
        if len(self.errors) < _MAX_LISTED_ERRORS:
            self.errors.append(message)

    def _run(self) -> None:
        extra = activity.game_extra(None if self.game_id == _ALL_GAMES_ID else self.game_id)
        action = "Reprocessing" if self.is_reprocess else "Importing"
        logger.info(f"{action} {self.total} saves of {self.game_id}", extra=extra)
        status = ImportJob.FINISHED
        for future in self._futures:
            try:
                result = future.result()
            except concurrent.futures.CancelledError:
                status = ImportJob.CANCELLED
                continue
            except import_worker.ImportWorkerError as e:
                self._record_error(str(e))
                status = ImportJob.FAILED
                break
            self.done += 1
            self.current_date = result.game_date or self.current_date
            if result.error is not None:
                self._record_error(f"{result.save_file.name}: {result.error}")
        self.finished = time.time()
        self.status = status
        logger.info(
            f"Import of game {self.game_id} {status}: {self.done} of {self.total} saves, {self.num_errors} errors",
            extra=extra,
        )


_jobs_lock = threading.Lock()
_current_job: Optional[ImportJob] = None  # the running or most recent import


def get_current_job() -> Optional[ImportJob]:
    return _current_job


def start_import(game_id: str) -> ImportJob:
    """Start importing the missing saves of the game in the background, or raise ImportRefused."""
    global _current_job
    save_path = config.CONFIG.save_file_path
    if save_path is None or not save_path.is_dir():
        raise ImportRefused(
            _("The save files folder %(save_path)s does not exist. Check the settings.", save_path=save_path)
        )
    _refuse_if_running()
    plan = get_import_plan(game_id, save_path)
    if not plan.to_import:
        raise ImportRefused(_("All saves of %(game_id)s are already imported.", game_id=game_id))
    with _jobs_lock:
        _refuse_if_running()
        _current_job = ImportJob(plan)
    return _current_job


def start_reprocess(game_id: Optional[str] = None) -> ImportJob:
    """
    Start importing the kept copies of failed saves again in the background (of one game, by default
    all), or raise ImportRefused. Gamestates of the same date are replaced, copies that import
    cleanly are deleted and the records of the others are updated.
    """
    global _current_job
    _refuse_if_running()
    copies = save_copies.list_kept_copies(game_id)
    if not copies:
        raise ImportRefused(_("There are no kept copies of failed saves to reprocess."))
    infos = []
    for c in copies:
        try:
            infos.append(read_save_info(c.path))
        except OSError:
            logger.warning(f"Kept copy {c.path} disappeared, skipping it")
    if not infos:
        raise ImportRefused(_("There are no kept copies of failed saves to reprocess."))
    game_ids = sorted({i.path.parent.name for i in infos})
    plan = ImportPlan(
        game_id=game_id or (game_ids[0] if len(game_ids) == 1 else _ALL_GAMES_ID),
        empire_name="",
        saves=infos,
        num_imported=0,
        num_filtered_out=0,
        to_import=infos,
        newest_imported_date=None,
    )
    with _jobs_lock:
        _refuse_if_running()
        _current_job = ImportJob(plan, reprocess_game_ids=game_ids)
    return _current_job


def _refuse_if_running() -> None:
    job = _current_job
    if job is not None and job.is_active:
        raise ImportRefused(
            _(
                "An import of %(game_id)s is already running. Wait for it to finish or cancel it.",
                game_id=job.game_label,
            )
        )


def cancel_import() -> Optional[ImportJob]:
    job = _current_job
    if job is not None and job.is_active:
        job.cancel()
    return job
