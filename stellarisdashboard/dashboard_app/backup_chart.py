"""The card about the save backups on the Activity page: how much space they take, and how that
grows in the course of a game.

This comes from the files in the backup folder, so unlike the imports it does not start empty with the
dashboard.
"""

import json
import pathlib
import shutil
from typing import Any, Callable, Dict, List, Optional, Tuple

from stellarisdashboard import config, datamodel, save_backup
from stellarisdashboard.dashboard_app import import_charts

LOW_SPACE_BYTES = 10 * 2**30  # a warning well before save_backup.MIN_FREE_BYTES, when nothing is copied anymore
MAX_STEPS = 1000  # of all lines together; backups of about the same date are one step
MIN_STEPS = 30  # of each line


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


def growth(backups: List[save_backup.Backup], width: float) -> List[Tuple[int, int]]:
    """
    (in-game date, total size up to that date) of a game: the first date, then one for each `width` days with
    backups. Backups of an unknown date count from the first date on. Empty if no date is known.
    """
    first = min((b.date for b in backups if b.date is not None), default=None)
    if first is None:
        return []
    steps: Dict[int, Tuple[int, int]] = {}
    total = 0
    for day, size in sorted((first if b.date is None else b.date, b.size) for b in backups):
        total += size
        steps[-1 if day == first else int((day - first) / width)] = day, total
    return list(steps.values())


def growth_chart(
    by_game: Dict[str, List[save_backup.Backup]],
    game_names: Dict[str, str],
    format_bytes: Callable[[Optional[int]], str],
) -> Optional[Dict[str, Any]]:
    """A line per game over the in-game date. None if no date is known."""
    days = [b.date for backups in by_game.values() for b in backups if b.date is not None]
    if not days:
        return None
    first, last, x_ticks = import_charts.x_axis(min(days), max(days))
    width = (last - first) / max(MIN_STEPS, MAX_STEPS // len(by_game)) or 1
    steps_by_game = {game: steps for game, backups in by_game.items() if (steps := growth(backups, width))}
    top, y_ticks = import_charts.y_axis(max(steps[-1][1] for steps in steps_by_game.values()), import_charts.BYTES)

    def x_of(day: int) -> float:
        return round(100 * (day - first) / (last - first), 2) if last > first else 50.0

    lines = []
    for game, steps in sorted(steps_by_game.items(), key=lambda s: s[1][-1][1], reverse=True):
        points = [
            [x_of(day), round(100 * (1 - size / top), 2), format_bytes(size), datamodel.days_to_date(day)]
            for day, size in steps
        ]
        # a line of no length with round ends is a dot
        path = "M" + "L".join(f"{p[0]} {p[1]}" for p in points) + ("h0" if len(points) == 1 else "")
        lines.append(dict(game_id=game, name=game_names.get(game, game), path=path, points=points))
    only = lines[0]["points"] if len(lines) == 1 else []
    return dict(
        lines=lines,
        area=f"{lines[0]['path']}L{only[-1][0]} 100L{only[0][0]} 100Z" if len(only) > 1 else None,
        y_ticks=y_ticks,
        x_ticks=[(x_of(day), text) for day, text in x_ticks],
        points=json.dumps([[line["game_id"], line["name"], line["points"]] for line in lines], separators=(",", ":")),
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
        by_game={game_id: shown} if game_id else by_game,  # for growth_chart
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
