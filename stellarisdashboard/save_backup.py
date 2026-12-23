"""
Copies the save files of the game to a backup folder while the dashboard runs, see docs/save-backups.md.

The game keeps only a few autosaves per game. With the backups, the history of a game can be imported
again, for example after an update of the dashboard that stores its data differently.

This is independent of the import: it looks for new saves every few seconds (run_backup_loop), so that a
save is copied before the game deletes it, even if the import is behind or skips it. The backup folder has
the layout of the save folder, <backup folder>/<game ID>/*.sav. The save folder is only read.
"""

import dataclasses
import filecmp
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
# <game ID><suffix> gets the backups that were replaced by a different save of the same name
REPLACED_SUFFIX = "_replaced"

# file systems store times with a precision of up to 2 seconds
_MTIME_TOLERANCE_NS = 2 * 10**9
_DATE_RE = re.compile(r"\d{4,}\.\d{2}\.\d{2}")
# Names that tell the date of a save for sure: of autosaves, and of our copies of ironman.sav. Players can
# save under any other name, also with the date of another save.
_RELIABLE_NAME_RE = re.compile(r"(?:autosave_|ironman_)?(\d{4,}\.\d{2}\.\d{2})\.sav")
# Look into the folders again after this time, in case something changed that does not change the
# modification time of the folder
_MAX_LISTED_SECONDS = 30.0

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

    def is_copy_of(self, version: _Version) -> bool:
        return self.size == version[1] and abs(self.mtime_ns - version[0]) <= _MTIME_TOLERANCE_NS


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

# folder -> (its modification time, time.monotonic() of the listing, its backups)
_listed: Dict[pathlib.Path, Tuple[int, float, List[Backup]]] = {}
# backup without a reliable name -> (modification time, size, date)
_dates_read: Dict[pathlib.Path, Tuple[int, int, Optional[int]]] = {}


def _to_days(date: Optional[str]) -> Optional[int]:
    try:
        return datamodel.date_to_days(date) if date else None
    except ValueError:
        return None


def _date_of(path: pathlib.Path, version: _Version) -> Optional[int]:
    """The in-game date of a backup, which is only opened if its name does not tell it."""
    if match := _RELIABLE_NAME_RE.fullmatch(path.name):
        return _to_days(match.group(1))
    read = _dates_read.get(path)
    if read is None or read[:2] != version:
        date = save_copies.read_save_meta(path)[0]
        if date is None and (dates := _DATE_RE.findall(path.stem)):
            date = dates[-1]
        read = _dates_read[path] = (*version, _to_days(date))
    return read[2]


def _list_folder(folder: pathlib.Path) -> List[Backup]:
    """The backups in the folder of a game."""
    mtime_ns = folder.stat().st_mtime_ns
    listed = _listed.get(folder)
    if listed is not None and listed[0] == mtime_ns and time.monotonic() - listed[1] < _MAX_LISTED_SECONDS:
        return listed[2]
    backups = []
    with os.scandir(folder) as entries:
        for entry in entries:
            if not entry.name.endswith(".sav"):
                continue
            try:
                path, stat = pathlib.Path(entry.path), entry.stat()
                version = stat.st_mtime_ns, stat.st_size
                backups.append(Backup(path, _date_of(path, version), stat.st_size, stat.st_mtime_ns))
            except FileNotFoundError:
                pass  # deleted meanwhile
    if abs(time.time_ns() - mtime_ns) > _MTIME_TOLERANCE_NS:
        # otherwise the folder may change again without a new modification time
        _listed[folder] = mtime_ns, time.monotonic(), backups
    return backups


_unreadable: Dict[pathlib.Path, str] = {}  # folder -> the problem that was logged


def _report_unreadable(folder: pathlib.Path, error: Optional[OSError]) -> None:
    """Log a problem once, not each time the folder is listed: open pages do that every few seconds."""
    if error is None:
        _unreadable.pop(folder, None)
    elif _unreadable.get(folder) != str(error):
        _unreadable[folder] = str(error)
        logger.warning(f"Could not list the save backups in {folder}: {error}")


def list_backups(only_game_id: Optional[str] = None) -> Dict[str, List[Backup]]:
    """The backups of all games by game ID, or only of one game."""
    base = backup_path()
    result = {}
    try:
        with os.scandir(base) as entries:
            # the ID can come from a request: only look it up, never make a path of it
            names = [e.name for e in entries if only_game_id in (None, e.name) and e.is_dir()]
    except FileNotFoundError:
        return {}
    except OSError as e:
        _report_unreadable(base, e)
        return {}
    _report_unreadable(base, None)
    for name in names:
        if is_inside(base / name, config.CONFIG.save_file_path):
            continue  # these are the saves of the game, which must not be offered for deletion
        try:
            if backups := _list_folder(base / name):
                result[name] = backups
            _report_unreadable(base / name, None)
        except FileNotFoundError:
            pass
        except OSError as e:
            _report_unreadable(base / name, e)
    return result


def list_game_backups(game_id: str) -> List[Backup]:
    return list_backups(game_id).get(game_id, [])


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


def _is_newer(mtime_ns: int, date: Optional[int], than: Optional[Backup]) -> bool:
    """Whether a save was made after a backup. Within the precision of the times, the later date decides."""
    if than is None or abs(mtime_ns - than.mtime_ns) > _MTIME_TOLERANCE_NS:
        return than is None or mtime_ns > than.mtime_ns
    return date is not None and (than.date is None or date > than.date)


def _newest(backups: Iterable[Backup]) -> Optional[Backup]:
    newest = None
    latest_possible = time.time_ns() + _MTIME_TOLERANCE_NS
    for b in backups:
        # a wrong time in the future must not keep all following saves from being the newest
        if b.mtime_ns <= latest_possible and _is_newer(b.mtime_ns, b.date, newest):
            newest = b
    return newest


# --------------------------------------------------------------------------------------- the backup loop


def is_inside(path: pathlib.Path, folder: pathlib.Path) -> bool:
    try:
        return path.resolve().is_relative_to(folder.resolve())
    except OSError:
        return False


def _scan(folder: pathlib.Path) -> Iterator[Tuple[pathlib.Path, _Version]]:
    try:
        with os.scandir(folder) as found:
            entries = list(found)
    except OSError:
        return  # deleted or locked meanwhile; look again next time
    for entry in entries:
        try:
            if entry.is_dir(follow_symlinks=False):
                yield from _scan(pathlib.Path(entry.path))
            elif entry.name.endswith(".sav"):
                stat = entry.stat()
                yield pathlib.Path(entry.path), (stat.st_mtime_ns, stat.st_size)
        except OSError:
            pass


def _version(path: pathlib.Path) -> _Version:
    stat = path.stat()
    return stat.st_mtime_ns, stat.st_size


def _backup_name(save_file: pathlib.Path, date: Optional[str], version: _Version) -> str:
    """The name of the save, with its date, so that saves that reuse a name are all kept (ironman.sav)."""
    match = _RELIABLE_NAME_RE.fullmatch(save_file.name)
    if date is None or save_file.stem == "ironman" or (match and match.group(1) == date):
        return save_copies.copy_name(save_file, date, version[0] / 1e9)
    return f"{save_file.stem}_{date}{save_file.suffix}"


def _unused_path(path: pathlib.Path) -> pathlib.Path:
    result, n = path, 2
    while result.exists():
        result, n = path.with_name(f"{path.stem}_{n}{path.suffix}"), n + 1
    return result


def _copy(source: pathlib.Path, target: pathlib.Path, version: _Version, keep_replaced: bool) -> bool:
    """
    Copy a save, unless it changes meanwhile. The backup is never incomplete, also after a crash.

    :param keep_replaced: Move the present target to the folder for replaced backups.
    """
    if shutil.disk_usage(target.parent).free < MIN_FREE_BYTES + version[1]:
        raise BackupProblem(
            N_("The disk of the backup folder %(folder)s is almost full."), folder=str(backup_path())
        )
    temporary = target.with_name(f".{target.name}.{os.getpid()}.tmp")
    try:
        shutil.copy2(source, temporary)
        if _version(source) != version:
            return False
        if keep_replaced:
            replaced_folder = target.parent.with_name(target.parent.name + REPLACED_SUFFIX)
            replaced_folder.mkdir(exist_ok=True)
            os.rename(target, _unused_path(replaced_folder / target.name))
        os.replace(temporary, target)
        return True
    finally:
        temporary.unlink(missing_ok=True)


def _is_same_file(a: pathlib.Path, b: pathlib.Path) -> bool:
    try:
        return filecmp.cmp(a, b, shallow=False)
    except OSError:
        return False  # deleted or locked meanwhile


class SaveBackup:
    """Copies the new saves of the save folder to the backup folder, each time sync() is called."""

    def __init__(self, save_path: pathlib.Path):
        self.save_path = pathlib.Path(save_path)
        # the saves that need no copy (anymore), with the settings that this depends on
        self._done: Dict[pathlib.Path, _Version] = {}
        self._settings: Optional[tuple] = None
        self._warned: Set[str] = set()  # the games with a warning about replaced backups

    def sync(self) -> int:
        """Copy what is new. Returns the number of copied saves, raises BackupProblem or OSError."""
        base = backup_path()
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
            if is_inside(base / game_id, self.save_path):
                raise BackupProblem(
                    N_("The backup folder %(folder)s is inside of the save files folder. Choose another one."),
                    folder=str(base),
                )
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
        newest = _newest(existing.values())
        # not the one with the latest date, after loading an older save
        candidates = [Backup(path, days, version[1], version[0]) for path, version, _date, days in saves]
        newest_save = _newest(candidates) or max(candidates, key=lambda b: b.mtime_ns)
        num_copied = 0
        for path, version, date, days in saves:
            name = _backup_name(path, date, version)
            backup = existing.get(name)
            if backup is not None and (
                backup.is_copy_of(version)
                or backup.mtime_ns > version[0] + _MTIME_TOLERANCE_NS
                or _is_same_file(path, backup.path)
            ):
                self._done[path] = version  # there already, or a newer save of that name
                continue
            replaces_sample = backup is not None and backup is not marked
            is_sample = not months or days is None or replaces_sample or _period(days, months) not in periods
            is_newest = _is_newer(version[0], days, newest)
            if not is_sample and not (is_newest and path == newest_save.path):
                self._done[path] = version
                continue
            try:
                if not _copy(path, folder / name, version, keep_replaced=replaces_sample):
                    continue
            except FileNotFoundError:
                if path.exists():
                    raise  # the backup folder is gone
                continue
            if replaces_sample and folder.name not in self._warned:
                self._warned.add(folder.name)
                logger.warning(
                    f"There was a different backup named {name}. It was moved to {folder.name}{REPLACED_SUFFIX}, as "
                    f"will be others of this game. This happens after loading an older save, or if the backup "
                    f"folder contains other saves.",
                    extra=activity.game_extra(folder.name),
                )
            self._done[path] = version
            COPIED[path] = folder / name
            num_copied += 1
            STATUS.num_copied += 1
            STATUS.last_name, STATUS.last_game_id, STATUS.last_time = name, folder.name, time.time()
            renamed = f" as {name}" if name != path.name else ""
            logger.info(
                f"Backed up {path.name} of {folder.name}{renamed}", extra=activity.game_extra(folder.name)
            )
            if not months:
                continue
            if is_sample and days is not None:
                periods.add(_period(days, months))
            if is_newest:
                newest = Backup(folder / name, days, version[1], version[0])
                if is_sample:
                    marker.unlink(missing_ok=True)
                else:
                    marker.write_text(name, encoding="utf-8")
                # after a change of the interval, it can be the only one of its period
                if marked is not None and marked.path.name != name and (
                    marked.date is not None and _period(marked.date, months) in periods
                ):
                    marked.path.unlink(missing_ok=True)
                marked = None
        if not months:
            marker.unlink(missing_ok=True)  # every save is kept now, also this one
        if num_copied:
            _listed.pop(folder, None)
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
        backup.sync()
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
    total_size: int
    to_delete: List[Backup]

    @property
    def size(self) -> int:
        return sum(b.size for b in self.to_delete)


def plan_thin_out(game_id: str, interval: str) -> ThinOutPlan:
    """What applying the interval to the existing backups of a game would delete."""
    backups = list_game_backups(game_id)
    keep = select_backups(backups, config.BACKUP_INTERVAL_MONTHS.get(interval, 0))
    return ThinOutPlan(
        game_id, interval, len(backups), sum(b.size for b in backups), [b for b in backups if b.path not in keep]
    )


def thin_out(game_id: str, interval: str, num_confirmed: int) -> ThinOutPlan:
    """
    Delete the backups of a game that the interval leaves out.

    :param num_confirmed: The number of backups that the user agreed to delete. Nothing is deleted if it
        is another number now; the returned plan tells the present one.
    """
    with _LOCK:
        plan = plan_thin_out(game_id, interval)
        if plan.to_delete and len(plan.to_delete) == num_confirmed:
            _listed.pop(plan.to_delete[0].path.parent, None)
            for backup in plan.to_delete:
                backup.path.unlink(missing_ok=True)
            logger.info(
                f"Deleted {len(plan.to_delete)} of {plan.num_backups} save backups of {game_id}",
                extra=activity.game_extra(game_id),
            )
        return plan
