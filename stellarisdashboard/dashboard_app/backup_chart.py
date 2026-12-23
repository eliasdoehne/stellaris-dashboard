"""The card about the save backups on the Activity page: how much space they take, and how that grew.

This comes from the files in the backup folder, so unlike the imports it does not start empty with the
dashboard. The time of a backup is the time at which the game saved it.
"""

import datetime
import json
import pathlib
import shutil
import time
from typing import Any, Callable, Dict, List, Optional, Tuple

from stellarisdashboard import config, save_backup
from stellarisdashboard.dashboard_app import import_charts

LOW_SPACE_BYTES = 10 * 2**30  # a warning well before save_backup.MIN_FREE_BYTES, when nothing is copied anymore
MAX_STEPS = 300  # with more backups, those of about the same time are one step of the line
_NUM_X_TICKS = 5
_OLDEST_TIME = datetime.datetime(2016, 5, 9).timestamp()  # the release of Stellaris
_DAY = 86400


def _free_space(folder: pathlib.Path) -> Optional[int]:
    """On the disk of the folder, which may not exist yet."""
    for path in (folder, *folder.parents):
        try:
            return shutil.disk_usage(path).free
        except FileNotFoundError:
            continue
        except OSError:
            break
    return None


def _backups_by_game() -> Dict[str, List[save_backup.Backup]]:
    """The backups of each game, with the ones that were replaced, which take space as well."""
    result: Dict[str, List[save_backup.Backup]] = {}
    for folder, backups in save_backup.list_backups().items():
        result.setdefault(folder.removesuffix(save_backup.REPLACED_SUFFIX), []).extend(backups)
    return result


def _time_text(timestamp: float, span: float) -> str:
    """As exact as it needs to be on an axis of `span` seconds."""
    pattern = "%Y-%m-%d" if span > 300 * _DAY else "%m-%d" if span > 5 * _DAY else "%m-%d %H:%M"
    return time.strftime(pattern, time.localtime(timestamp))


def growth(backups: List[save_backup.Backup], now: float) -> List[Tuple[float, int]]:
    """
    (time, total size since then), at most MAX_STEPS of them. Files with an impossible time, for example of
    1970 after a faulty copy, count from the first backup on.
    """
    times = [min(b.mtime_ns / 1e9, now) for b in backups]
    oldest = min((t for t in times if t >= _OLDEST_TIME), default=now)
    ordered = sorted((max(t, oldest), b.size) for t, b in zip(times, backups))
    first = ordered[0][0]
    width = (now - first) / MAX_STEPS or 1
    steps: Dict[int, Tuple[float, int]] = {}
    total = 0
    for timestamp, size in ordered:
        total += size
        steps[min(int((timestamp - first) / width), MAX_STEPS - 1)] = timestamp, total
    return list(steps.values())


def growth_chart(backups: List[save_backup.Backup], format_bytes: Callable[[Optional[int]], str]) -> Dict[str, Any]:
    now = time.time()
    steps = growth(backups, now)
    start = min(steps[0][0], now - 3600)  # an hour at least
    span = now - start
    top, y_ticks = import_charts.y_axis(steps[-1][1], import_charts.BYTES)
    points = [
        [
            round(100 * (timestamp - start) / span, 2),
            round(100 * (1 - size / top), 2),
            format_bytes(size),
            time.strftime("%Y-%m-%d %H:%M", time.localtime(timestamp)),
        ]
        for timestamp, size in steps
    ]
    # steps: the size stays the same until the next backup, and until now
    line = f"M{points[0][0]} 100" + "".join(f"H{x}V{y}" for x, y, _size, _time in points) + "H100"
    return dict(
        line=line,
        area=f"{line}V100Z",
        y_ticks=y_ticks,
        x_ticks=[
            (100 * i / (_NUM_X_TICKS - 1), _time_text(start + span * i / (_NUM_X_TICKS - 1), span))
            for i in range(_NUM_X_TICKS)
        ],
        points=json.dumps(points, separators=(",", ":")),
    )


def backup_folder(game_id: Optional[str]) -> Optional[pathlib.Path]:
    """The folder with the backups of a game, or of all games; None if there is none."""
    base = save_backup.backup_path()
    if game_id is None:
        return base if base.is_dir() else None
    backups = save_backup.list_backups()  # only look the ID up, never make a path of it
    folder = next((f for f in (game_id, game_id + save_backup.REPLACED_SUFFIX) if f in backups), None)
    return base / folder if folder is not None else None


def backup_card(
    game_id: Optional[str], game_names: Dict[str, str], format_bytes: Callable[[Optional[int]], str]
) -> Optional[Dict[str, Any]]:
    """The backups of a game, or of all games. None if there is nothing to tell."""
    by_game = _backups_by_game()
    sizes = {game: sum(b.size for b in backups) for game, backups in by_game.items()}
    shown = by_game.get(game_id, []) if game_id else [b for backups in by_game.values() for b in backups]
    problem = save_backup.STATUS.translated_problem()
    if not shown and not problem:
        return None
    free = _free_space(save_backup.backup_path())
    games = [
        dict(
            game_id=game,
            name=game_names.get(game, game),
            has_page=game in game_names,
            num=len(by_game[game]),
            size=format_bytes(size),
            share=round(100 * size / max(sizes.values()), 1) if size else 0,  # of the largest
        )
        for game, size in sorted(sizes.items(), key=lambda s: s[1], reverse=True)
    ]
    return dict(
        backups=shown,  # for growth_chart
        size=format_bytes(sum(b.size for b in shown)),
        num=len(shown),
        all_games=format_bytes(sum(sizes.values())) if game_id else None,
        games=games if not game_id else None,
        folder=str(backup_folder(game_id) or save_backup.backup_path()),
        free=format_bytes(free),
        is_space_low=free is not None and free < LOW_SPACE_BYTES,
        enabled=config.CONFIG.backup_saves,
        problem=problem,
    )
