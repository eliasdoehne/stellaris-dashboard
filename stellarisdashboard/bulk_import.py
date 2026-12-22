"""
Import the existing save files of one game in the background, started from the import page. They are taken
from the save folder and from the backups (save_backup).

An import only submits the saves to the import worker (import_worker) and follows their progress.
Only one import runs at a time. New saves of the same game found by the save watcher meanwhile are
queued after the saves of the import, so the saves of a game are imported in order.

Reprocessing the kept copies of failed saves (save_copies) is an import of the same kind. So is rebuilding
a game, which puts its database aside and imports all saves into a new one. This happens by itself when
a game continues whose database was created by another version of the dashboard (rebuild_if_outdated).
"""

import concurrent.futures
import dataclasses
import logging
import pathlib
import re
import threading
import time
from typing import Dict, List, Optional, Set, Tuple

from stellarisdashboard import activity, config, datamodel, import_worker, save_backup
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


def _saves_with_backups(game_id: str, save_files: List[pathlib.Path]) -> List[SaveInfo]:
    """The saves of a game in the save folder and in the backups, without the backups of the former."""
    saves, versions = [], {}
    for f in save_files:
        try:
            stat = f.stat()
            versions[f] = stat.st_mtime_ns, stat.st_size
            saves.append(read_save_info(f))
        except FileNotFoundError:
            pass  # the game deleted it meanwhile; its backup may be there
    backups = save_backup.list_game_backups(game_id)
    backups_by_date: Dict[Optional[int], List[save_backup.Backup]] = {}
    for b in backups:
        backups_by_date.setdefault(b.date, []).append(b)
    # A save that is in both places is read from the backup: the game deletes its old autosaves, maybe
    # before it is their turn.
    candidates = []  # (modification time, save)
    for s in saves:
        version = versions[s.path]
        if not any(b.is_copy_of(version) for b in backups_by_date.get(s.date, [])):
            candidates.append((version[0], s))
    candidates += [(b.mtime_ns, SaveInfo(b.path, b.date)) for b in backups]
    # Of different saves of a date, the one saved last belongs to the history.
    by_date: Dict[int, SaveInfo] = {}
    unknown_date = []
    for _mtime_ns, save in sorted(candidates, key=lambda c: (c[0], c[1].path)):
        if save.date is None:
            unknown_date.append(save)
        else:
            by_date[save.date] = save
    return [*by_date.values(), *unknown_date]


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
    num_backups: int = 0
    backup_size: int = 0  # bytes


def _mtime(save_file: pathlib.Path) -> float:
    try:
        return save_file.stat().st_mtime
    except OSError:
        return 0.0  # the game deleted it meanwhile


def list_save_games(save_path: Optional[pathlib.Path] = None) -> List[SaveGameFolder]:
    """The games in the save folder and in the backups, most recently saved first."""
    save_path = save_path or config.CONFIG.save_file_path
    backups = save_backup.list_backups()
    games = _save_files_by_game(save_path) if save_path is not None and save_path.is_dir() else {}
    games = {**{game_id: [] for game_id in backups}, **games}
    db_games = datamodel.get_available_games_dict()
    last_saved = {
        game_id: max([_mtime(f) for f in files] + [b.mtime_ns / 1e9 for b in backups.get(game_id, [])])
        for game_id, files in games.items()
    }
    return [
        SaveGameFolder(
            game_id=game_id,
            num_saves=len(files),
            num_imported=db_games.get(game_id, {}).get("num_saves", 0),
            num_backups=len(backups.get(game_id, [])),
            backup_size=sum(b.size for b in backups.get(game_id, [])),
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
    num_only_imported: int = 0  # imported dates of which there is no save anymore

    @property
    def can_rebuild(self) -> bool:
        """True if there is a database that can be created again from the saves."""
        return self.newest_imported_date is not None and bool(self.saves)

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
    from_scratch: bool = False,
) -> ImportPlan:
    """
    Work out which saves of the game still need to be imported. Saves are selected with the same
    skip_saves setting as the CLI (unless the backups are sampled already), then saves whose date is already in the database are dropped
    (one save per date).

    :param save_path: Only use the saves in this folder. By default, those in the save folder and the backups.
    :param from_scratch: Plan to import all saves, as if there was no database and no skip_saves setting.
    """
    with_backups = save_path is None
    save_path = save_path or config.CONFIG.save_file_path
    files = _save_files_by_game(save_path).get(game_id, []) if save_path else []
    infos = _saves_with_backups(game_id, files) if with_backups else [read_save_info(f) for f in files]
    if not infos:
        raise ImportRefused(
            _("No save files found for game %(game_id)s in %(save_path)s.", game_id=game_id, save_path=save_path)
        )
    saves = sorted(
        infos,
        key=lambda s: (s.date if s.date is not None else float("inf"), s.path),
    )
    imported = _imported_dates(game_id)
    selected_paths = {s.path for s in saves}
    is_sampled = with_backups and config.CONFIG.backup_saves and config.CONFIG.backup_interval != "all"
    if not from_scratch and not is_sampled:
        monitor = save_parser.SavePathMonitor(save_path)
        selected_paths = set(monitor.apply_save_filters([s.path for s in saves]))
    to_import = []
    planned_dates = set()
    for s in saves:
        if s.path not in selected_paths or (s.date in imported and not from_scratch):
            continue
        if s.date is not None:
            if s.date in planned_dates:
                continue
            planned_dates.add(s.date)
        to_import.append(s)
    empire_name = next((s.empire_name for s in reversed(saves) if s.empire_name), "")
    if not empire_name and saves:
        empire_name = read_save_info(saves[-1].path).empire_name  # not read for the backups
    return ImportPlan(
        game_id=game_id,
        empire_name=empire_name,
        saves=saves,
        num_imported=sum(1 for s in saves if s.date in imported),
        num_filtered_out=len(saves) - len(selected_paths),
        to_import=to_import,
        newest_imported_date=max(imported, default=None),
        num_only_imported=len(imported - {s.date for s in saves}),
    )


class ImportJob:
    """A background import of one game's saves. Its fields are read by the import page while it runs."""

    RUNNING = "running"
    CANCELLING = "cancelling"
    FINISHED = "finished"
    CANCELLED = "cancelled"
    FAILED = "failed"

    def __init__(
        self,
        plan: ImportPlan,
        reprocess_game_ids: Optional[List[str]] = None,
        is_rebuild: bool = False,
    ):
        """
        :param reprocess_game_ids: Reprocess the kept copies of these games (the plan's saves) instead of importing.
        :param is_rebuild: Put the present database of the game aside and import the saves into a new one.
        """
        self.is_rebuild = is_rebuild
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
        rebuild = import_worker.Rebuild() if is_rebuild else None
        self._futures = [
            worker.submit(
                s.path,
                s.path.parent.name,
                source,
                replace_existing=self.is_reprocess,
                rebuild=rebuild,
            )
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
        self._cancel_waiting()

    def _cancel_waiting(self) -> None:
        for future in self._futures:
            future.cancel()

    def _record_error(self, message: str) -> None:
        self.num_errors += 1
        if len(self.errors) < _MAX_LISTED_ERRORS:
            self.errors.append(message)

    def _run(self) -> None:
        extra = activity.game_extra(None if self.game_id == _ALL_GAMES_ID else self.game_id)
        action = "Reprocessing" if self.is_reprocess else "Rebuilding from" if self.is_rebuild else "Importing"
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
                self._cancel_waiting()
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
_automatic_jobs: List[ImportJob] = []  # started by rebuild_if_outdated while another import was running


def get_current_job() -> Optional[ImportJob]:
    """The import that is shown on the import page: a running one if possible, otherwise the most recent one."""
    global _current_job
    with _jobs_lock:
        if _automatic_jobs and (_current_job is None or not _current_job.is_active):
            _current_job = _automatic_jobs.pop(0)
        return _current_job


def start_import(game_id: str) -> ImportJob:
    """Start importing the missing saves of the game in the background, or raise ImportRefused."""
    global _current_job
    _refuse_if_running()
    plan = get_import_plan(game_id)
    if not plan.to_import:
        raise ImportRefused(_("All saves of %(game_id)s are already imported.", game_id=game_id))
    with _jobs_lock:
        _refuse_if_running()
        _current_job = ImportJob(plan)
    return _current_job


def start_rebuild(game_id: str) -> ImportJob:
    """
    Start importing all saves of the game into a new database in the background, or raise ImportRefused.
    The present database is kept as a file with another name.
    """
    global _current_job
    _refuse_if_running()
    plan = get_import_plan(game_id, from_scratch=True)
    if not plan.to_import:
        raise ImportRefused(
            _("No save files found for game %(game_id)s in %(save_path)s.", game_id=game_id, save_path=config.CONFIG.save_file_path)
        )
    with _jobs_lock:
        _refuse_if_running()
        job = _current_job = ImportJob(plan, is_rebuild=True)
    # Saves that the watcher found since the plan was made, or that waited already, are imported into the
    # present database. Add them to the new one, which skips them if they are there.
    planned = {s.date or s.path for s in plan.saves}
    for save in get_import_plan(game_id, from_scratch=True).saves:
        if (save.date or save.path) not in planned:
            import_worker.get_import_worker().submit(save.path, game_id, activity.SOURCE_IMPORT)
    return job


# the games that rebuild_if_outdated already took care of; only once, in case it fails
_automatic_rebuilds: Set[str] = set()


def rebuild_if_outdated(save_file: pathlib.Path) -> bool:
    """
    Before a new save is imported into a database of another version of the dashboard, which the importer
    replaces by an empty one: import all saves of the game instead, so that its history is not lost.

    Returns False if the save still has to be imported.
    """
    global _current_job
    game_id = save_file.parent.name
    if game_id in _automatic_rebuilds or game_id not in datamodel.get_outdated_games():
        return False
    _automatic_rebuilds.add(game_id)
    try:
        date = read_save_info(save_file).date
        plan = get_import_plan(game_id)
        if not plan.to_import:
            return False
        with _jobs_lock:
            job = _current_job
            is_busy = job is not None and job.is_active
            if is_busy and job.game_id == game_id:
                return False  # the user was faster
            logger.info(
                f"The database of {game_id} was created by another version of the dashboard, "
                f"importing its saves again",
                extra=activity.game_extra(game_id),
            )
            if is_busy:
                _automatic_jobs.append(ImportJob(plan))
            else:
                _current_job = ImportJob(plan)
    except ImportRefused:
        return False
    except Exception:  # the save watcher has to go on
        logger.exception(f"Could not rebuild the history of {game_id}", extra=activity.game_extra(game_id))
        return False
    return any(s.path == save_file or (date is not None and s.date == date) for s in plan.to_import)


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
    job = next((j for j in [_current_job, *_automatic_jobs] if j is not None and j.is_active), None)
    if job is not None:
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
