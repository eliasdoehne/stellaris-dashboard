"""
Copies the save files of the game to a backup folder while the dashboard runs, see docs/save-backups.md.

The game keeps only a few autosaves per game. With the backups, the history of a game can be imported
again, for example after an update of the dashboard that stores its data differently.

This is independent of the import: it looks for new saves every few seconds (run_backup_loop), so that a
save is copied before the game deletes it, even if the import is behind or skips it. The backup folder has
the layout of the save folder, <backup folder>/<game ID>/*.sav.
"""

import dataclasses
import logging
import os
import pathlib
import re
import shutil
import threading
import time
import zipfile
from typing import Dict, Iterable, Iterator, List, Optional, Set, Tuple

from stellarisdashboard import activity, config, datamodel
from stellarisdashboard.i18n import N_
from stellarisdashboard.i18n import gettext as _
from stellarisdashboard.parsing import save_copies

logger = logging.getLogger(__name__)

# Seconds between two looks at the save folder. At the fastest game speed, an autosave is deleted about
# 20 seconds after it was written.
INTERVAL_SECONDS = 2.0
# Nothing is copied to a disk with less free space
MIN_FREE_BYTES = 2**30
# With sampling, the newest save of a game is also kept, until there is a newer one. This file in the
# folder of the game names it. Only a save named here is ever deleted without asking.
NEWEST_MARKER = ".newest"

# file systems store times with a precision of up to 2 seconds
_MTIME_TOLERANCE_NS = 2 * 10**9
_DATE_RE = re.compile(r"(\d{4,}\.\d{2}\.\d{2})")

_Version = Tuple[int, int]  # modification time in ns, size

# held while backups are written or deleted
_LOCK = threading.RLock()


def backup_path() -> pathlib.Path:
    return config.CONFIG.backup_path or config.CONFIG.base_output_path / "save_backups"


@dataclasses.dataclass(frozen=True)
class Backup:
    path: pathlib.Path
    date: Optional[int]  # days since 2200.01.01, None if unknown
    size: int
    mtime_ns: int


@dataclasses.dataclass
class Status:
    """What the backup loop of this process did, for the Import Saves page."""

    running: bool = False
    num_copied: int = 0
    last_name: Optional[str] = None
    last_game_id: Optional[str] = None
    last_time: Optional[float] = None
    problem: Optional[str] = None  # why saves are not backed up; English, marked for translation
    problem_params: Dict[str, str] = dataclasses.field(default_factory=dict)

    def translated_problem(self) -> str:
        return _(self.problem, **self.problem_params) if self.problem else ""


STATUS = Status()
# save -> its backup, for the saves copied by this process
COPIED: Dict[pathlib.Path, pathlib.Path] = {}


class BackupProblem(Exception):
    """Saves cannot be backed up. The message is shown to the user."""

    def __init__(self, message: str, **params):
        self.message = message
        self.params = params
        super().__init__(message % params if params else message)


# ------------------------------------------------------------------------------------ existing backups

# folder -> (its modification time, its backups)
_listed: Dict[pathlib.Path, Tuple[int, List[Backup]]] = {}


def _to_days(date: Optional[str]) -> Optional[int]:
    try:
        return datamodel.date_to_days(date) if date else None
    except ValueError:
        return None


def _date_in_name(name: str) -> Optional[str]:
    match = _DATE_RE.search(name)
    return match.group(1) if match else None


def _list_folder(folder: pathlib.Path) -> List[Backup]:
    """The backups in the folder of a game. Only opens saves without a date in their name."""
    mtime_ns = folder.stat().st_mtime_ns
    listed = _listed.get(folder)
    if listed is not None and listed[0] == mtime_ns:
        return listed[1]
    backups = []
    with os.scandir(folder) as entries:
        for entry in entries:
            if entry.name.endswith(".sav") and entry.is_file():
                path, stat = pathlib.Path(entry.path), entry.stat()
                date = _date_in_name(entry.name) or save_copies.read_save_meta(path)[0]
                backups.append(Backup(path, _to_days(date), stat.st_size, stat.st_mtime_ns))
    if abs(time.time_ns() - mtime_ns) > _MTIME_TOLERANCE_NS:
        # otherwise the folder may change again without a new modification time
        _listed[folder] = mtime_ns, backups
    return backups


def list_backups() -> Dict[str, List[Backup]]:
    """The backups of all games by game ID."""
    base = backup_path()
    result = {}
    try:
        with os.scandir(base) as entries:
            names = [entry.name for entry in entries if entry.is_dir()]
        for name in names:
            if backups := _list_folder(base / name):
                result[name] = backups
    except FileNotFoundError:
        pass
    except OSError as e:
        logger.warning(f"Could not list the save backups in {base}: {e}")
    return result


def list_game_backups(game_id: str) -> List[Backup]:
    # the ID can come from a request: only look it up, never make a path of it
    return list_backups().get(game_id, [])


# ------------------------------------------------------------------------------------------- sampling


def _interval_months() -> int:
    return config.BACKUP_INTERVAL_MONTHS[config.CONFIG.backup_interval]


def _period(date: int, months: int) -> int:
    return date // (30 * months)


def select_backups(backups: Iterable[Backup], months: int) -> Set[pathlib.Path]:
    """
    The backups of a game to keep with one save per `months` months: the first save of each period, the
    newest save, and the saves of which the date is unknown. All of them if months is 0.
    """
    backups = list(backups)
    if months == 0 or not backups:
        return {b.path for b in backups}
    keep = {b.path for b in backups if b.date is None}
    dated = sorted((b for b in backups if b.date is not None), key=lambda b: (b.date, b.mtime_ns))
    periods = set()
    for b in dated:
        if (period := _period(b.date, months)) not in periods:
            periods.add(period)
            keep.add(b.path)
    if dated:
        keep.add(dated[-1].path)
        keep.add(max(dated, key=lambda b: b.mtime_ns).path)  # not the same after loading an older save
    return keep


# --------------------------------------------------------------------------------------- the backup loop


def is_inside(path: pathlib.Path, folder: pathlib.Path) -> bool:
    try:
        return path.resolve().is_relative_to(folder.resolve())
    except OSError:
        return False


def _scan(folder: pathlib.Path) -> Iterator[Tuple[pathlib.Path, _Version]]:
    try:
        with os.scandir(folder) as entries:
            for entry in entries:
                if entry.is_dir():
                    yield from _scan(pathlib.Path(entry.path))
                elif entry.name.endswith(".sav"):
                    stat = entry.stat()
                    yield pathlib.Path(entry.path), (stat.st_mtime_ns, stat.st_size)
    except OSError:
        pass  # deleted or locked meanwhile; look again next time


def _version(path: pathlib.Path) -> _Version:
    stat = path.stat()
    return stat.st_mtime_ns, stat.st_size


def _backup_name(save_file: pathlib.Path, date: Optional[str], version: _Version) -> str:
    """The name of the save, with its date, so that saves that reuse a name are all kept (ironman.sav)."""
    if date is None or date in save_file.stem:
        return save_copies.copy_name(save_file, date, version[0] / 1e9)
    return f"{save_file.stem}_{date}{save_file.suffix}"


def _copy(source: pathlib.Path, target: pathlib.Path, version: _Version) -> bool:
    """Copy a save, unless it changes meanwhile. The backup is never incomplete, also after a crash."""
    if shutil.disk_usage(target.parent).free < MIN_FREE_BYTES + version[1]:
        raise BackupProblem(
            N_("The disk of the backup folder %(folder)s is almost full."), folder=str(backup_path())
        )
    temporary = target.with_name(f".{target.name}.{os.getpid()}.tmp")
    try:
        shutil.copy2(source, temporary)
        if _version(source) != version:
            return False
        os.replace(temporary, target)
        return True
    finally:
        temporary.unlink(missing_ok=True)


class SaveBackup:
    """Copies the new saves of the save folder to the backup folder, each time sync() is called."""

    def __init__(self, save_path: pathlib.Path):
        self.save_path = pathlib.Path(save_path)
        # the saves that need no copy (anymore), with the settings that this depends on
        self._done: Dict[pathlib.Path, _Version] = {}
        self._settings: Optional[tuple] = None

    def sync(self) -> int:
        """Copy what is new. Returns the number of copied saves, raises BackupProblem or OSError."""
        base = backup_path()
        if is_inside(base, self.save_path):
            raise BackupProblem(
                N_("The backup folder %(folder)s is inside of the save files folder. Choose another one."),
                folder=str(base),
            )
        settings = (base, config.CONFIG.backup_interval)
        if settings != self._settings:
            self._settings, self._done = settings, {}
        saves = dict(_scan(self.save_path))
        self._done = {path: version for path, version in self._done.items() if path in saves}
        new: Dict[str, List[pathlib.Path]] = {}
        for path, version in saves.items():
            if self._done.get(path) != version:
                new.setdefault(path.parent.name, []).append(path)
        num_copied, error = 0, None
        for game_id, paths in new.items():
            with _LOCK:
                try:
                    num_copied += self._sync_game(base / game_id, paths)
                except OSError as e:
                    error = e  # go on with the other games
        if error is not None:
            raise error
        return num_copied

    def _sync_game(self, folder: pathlib.Path, paths: List[pathlib.Path]) -> int:
        saves = []
        for path in paths:
            try:
                version = _version(path)
                # the end of a zip file is written last: otherwise it is incomplete, look again next time
                if zipfile.is_zipfile(path):
                    date = save_copies.read_save_meta(path)[0]
                    saves.append((path, version, date, _to_days(date)))
            except OSError:
                pass  # deleted or locked
        if not saves:
            return 0
        saves.sort(key=lambda s: (s[3] if s[3] is not None else float("inf"), s[1]))
        folder.mkdir(parents=True, exist_ok=True)
        months = _interval_months()
        existing = {b.path.name: b for b in _list_folder(folder)}
        marker = folder / NEWEST_MARKER
        marked = existing.get(_read_marker(marker)) if months else None
        periods = {
            _period(b.date, months) for b in existing.values() if b.date is not None and b is not marked
        } if months else set()
        newest_ns = max((b.mtime_ns for b in existing.values()), default=0)
        num_copied = 0
        for i, (path, version, date, days) in enumerate(saves):
            name = _backup_name(path, date, version)
            backup = existing.get(name)
            if backup is not None and (
                abs(backup.mtime_ns - version[0]) <= _MTIME_TOLERANCE_NS and backup.size == version[1]
                or backup.mtime_ns > version[0] + _MTIME_TOLERANCE_NS
            ):
                self._done[path] = version  # there already, or a newer save of that name
                continue
            replaces_sample = backup is not None and backup is not marked
            is_sample = not months or days is None or replaces_sample or _period(days, months) not in periods
            is_newest = i == len(saves) - 1 and version[0] > newest_ns
            if not is_sample and not is_newest:
                self._done[path] = version
                continue
            try:
                if not _copy(path, folder / name, version):
                    continue
            except FileNotFoundError:
                if path.exists():
                    raise  # the backup folder is gone
                continue
            self._done[path] = version
            COPIED[path] = folder / name
            num_copied += 1
            STATUS.num_copied += 1
            STATUS.last_name, STATUS.last_game_id, STATUS.last_time = name, folder.name, time.time()
            logger.debug(f"Backed up {path.name} to {folder / name}", extra=activity.game_extra(folder.name))
            if not months:
                continue
            if is_sample and days is not None:
                periods.add(_period(days, months))
            if version[0] > newest_ns:
                newest_ns = version[0]
                if is_sample:
                    marker.unlink(missing_ok=True)
                else:
                    marker.write_text(name, encoding="utf-8")
                if marked is not None and marked.path.name != name:
                    marked.path.unlink(missing_ok=True)
                marked = None
        if not months:
            marker.unlink(missing_ok=True)  # every save is kept now, also this one
        return num_copied


def _read_marker(marker: pathlib.Path) -> str:
    try:
        return marker.read_text(encoding="utf-8")
    except (OSError, UnicodeDecodeError):
        return ""


def run_backup_loop(save_path: pathlib.Path, stop_event: threading.Event) -> None:
    """Back up new saves until stop_event is set, whenever backup_saves is turned on."""
    backup = SaveBackup(save_path)
    STATUS.running = True
    try:
        while not stop_event.is_set():
            if config.CONFIG.backup_saves:
                _sync_and_report(backup)
            else:
                STATUS.problem, STATUS.problem_params = None, {}
            stop_event.wait(INTERVAL_SECONDS)
    finally:
        STATUS.running = False


def _sync_and_report(backup: SaveBackup) -> None:
    problem, params = None, {}
    try:
        if num_copied := backup.sync():
            logger.info(f"Backed up {num_copied} save{'s' if num_copied > 1 else ''} to {backup_path()}")
    except BackupProblem as e:
        problem, params = e.message, e.params
    except OSError as e:
        problem, params = N_("Saves could not be copied to %(folder)s: %(error)s"), dict(
            folder=str(backup_path()), error=str(e)
        )
    except Exception as e:
        logger.exception("Could not back up saves")
        problem, params = N_("Saves could not be copied to %(folder)s: %(error)s"), dict(
            folder=str(backup_path()), error=repr(e)
        )
    if problem is not None and (problem, params) != (STATUS.problem, STATUS.problem_params):
        logger.warning(problem % params)  # once, although every sync fails
    STATUS.problem_params, STATUS.problem = params, problem


# ------------------------------------------------------------------------------- deleting old backups


@dataclasses.dataclass(frozen=True)
class ThinOutPlan:
    game_id: str
    interval: str  # one of config.BACKUP_INTERVAL_MONTHS
    num_backups: int
    to_delete: List[Backup]

    @property
    def size(self) -> int:
        return sum(b.size for b in self.to_delete)


def plan_thin_out(game_id: str, interval: str) -> ThinOutPlan:
    """What applying the interval to the existing backups of a game would delete."""
    backups = list_game_backups(game_id)
    keep = select_backups(backups, config.BACKUP_INTERVAL_MONTHS.get(interval, 0))
    return ThinOutPlan(game_id, interval, len(backups), [b for b in backups if b.path not in keep])


def thin_out(game_id: str, interval: str, num_confirmed: int) -> ThinOutPlan:
    """
    Delete the backups of a game that the interval leaves out.

    :param num_confirmed: The number of backups that the user agreed to delete. Nothing is deleted if it
        is another number now; the returned plan tells the present one.
    """
    with _LOCK:
        plan = plan_thin_out(game_id, interval)
        if len(plan.to_delete) == num_confirmed:
            for backup in plan.to_delete:
                backup.path.unlink(missing_ok=True)
            logger.info(
                f"Deleted {len(plan.to_delete)} of {plan.num_backups} save backups of {game_id}",
                extra=activity.game_extra(game_id),
            )
        return plan
