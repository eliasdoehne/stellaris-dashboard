"""
Keeps the imports and log messages of the games after the dashboard stops, for their Activity pages.

activity.py keeps what happens in this session in memory. After start(), everything about a game is also
written to activity.db in the output folder, and the page of a game reads the earlier sessions from there.
The databases of the games are not used for this: only the importer writes to them, and it would have to
read the whole campaign again after anyone else did.

Writing happens in a thread, so that neither an import nor a page waits for it.
"""

import atexit
import contextlib
import dataclasses
import functools
import logging
import pathlib
import queue
import sqlite3
import threading
import uuid
from typing import Any, Iterable, Iterator, List, Optional, Union

from stellarisdashboard import activity, config

logger = logging.getLogger(__name__)

_VERSION = 1  # change it with the fields below: tables of another version are replaced by empty ones
_SESSION = uuid.uuid4().hex  # marks what this process wrote, which the page has in memory

Entry = Union[activity.ImportRecord, activity.LogEntry]


@dataclasses.dataclass(frozen=True)
class _Table:
    name: str
    entry_type: type
    max_rows: int  # per game

    @property
    def columns(self) -> List[str]:
        return [f.name for f in dataclasses.fields(self.entry_type) if f.name != "seq"]  # that of the session


_IMPORTS = _Table("imports", activity.ImportRecord, activity.MAX_IMPORTS)
_LOG = _Table("log", activity.LogEntry, activity.MAX_LOG_ENTRIES)
_TABLES = (_IMPORTS, _LOG)


def history_file() -> pathlib.Path:
    return config.CONFIG.base_output_path / "activity.db"


@contextlib.contextmanager
def _transaction(file: pathlib.Path) -> Iterator[sqlite3.Connection]:
    with contextlib.closing(sqlite3.connect(file, timeout=10)) as connection, connection:
        yield connection


# ------------------------------------------------------------------------------------------ writing

_queue: "queue.SimpleQueue[Optional[Entry]]" = queue.SimpleQueue()
_thread: Optional[threading.Thread] = None


def start() -> None:
    """Keep everything that is recorded from now on, until stop() or the end of the program."""
    global _thread
    if _thread is not None:
        return
    _thread = threading.Thread(target=_write_entries, name="activity-history", daemon=True)
    _thread.start()
    activity.STORE.listener = activity.LOG.listener = _add
    atexit.register(stop)


def stop(timeout: float = 5.0) -> None:
    """Write what is still waiting."""
    global _thread
    if _thread is None:
        return
    activity.STORE.listener = activity.LOG.listener = None
    _queue.put(None)
    _thread.join(timeout)
    _thread = None
    atexit.unregister(stop)


def _add(entry: Entry) -> None:
    if entry.game_id is None or (isinstance(entry, activity.LogEntry) and entry.level < logging.INFO):
        return
    _queue.put(entry)


def _write_entries() -> None:
    has_failed = False
    trimmed = set()  # games whose old rows were deleted; once per session is enough
    is_running = True
    while is_running:
        entries = [_queue.get()]
        while not _queue.empty():
            entries.append(_queue.get())
        is_running = None not in entries
        entries = [e for e in entries if e is not None]
        if not entries:
            continue
        new_games = {e.game_id for e in entries} - trimmed
        try:
            _write(history_file(), entries, new_games)
            trimmed |= new_games
        except (OSError, sqlite3.Error) as e:
            if not has_failed:  # one message is enough
                logger.warning(f"Could not keep the activity in {history_file()}: {e}")
            has_failed = True


def _write(file: pathlib.Path, entries: List[Entry], games_to_trim: Iterable[str] = ()) -> None:
    file.parent.mkdir(parents=True, exist_ok=True)
    with _transaction(file) as connection:
        connection.execute("BEGIN IMMEDIATE")
        if connection.execute("PRAGMA user_version").fetchone()[0] != _VERSION:
            for table in _TABLES:
                connection.execute(f"DROP TABLE IF EXISTS {table.name}")
                connection.execute(
                    f"CREATE TABLE {table.name} (id INTEGER PRIMARY KEY, session, {', '.join(table.columns)})"
                )
                connection.execute(f"CREATE INDEX {table.name}_of_game ON {table.name} (game_id, id)")
            connection.execute(f"PRAGMA user_version = {_VERSION}")
        for table in _TABLES:
            connection.executemany(
                f"INSERT INTO {table.name} (session, {', '.join(table.columns)}) "
                f"VALUES (?{', ?' * len(table.columns)})",
                [(_SESSION, *(getattr(e, c) for c in table.columns)) for e in entries if isinstance(e, table.entry_type)],
            )
            for game_id in games_to_trim:
                connection.execute(
                    f"DELETE FROM {table.name} WHERE game_id = ?1 AND id <= "
                    f"(SELECT id FROM {table.name} WHERE game_id = ?1 ORDER BY id DESC LIMIT 1 OFFSET ?2)",
                    (game_id, table.max_rows),
                )


# ------------------------------------------------------------------------------------------ reading


def earlier_imports(game_id: str) -> List[activity.ImportRecord]:
    """The imports of the game in earlier sessions, oldest first. Their sequence numbers are negative."""
    return _read(history_file(), game_id, _IMPORTS)


def earlier_log(game_id: str) -> List[activity.LogEntry]:
    """The log messages about the game in earlier sessions, oldest first. Their sequence numbers are negative."""
    return _read(history_file(), game_id, _LOG)


# What earlier sessions wrote does not change. A few games are enough: only their open pages need it.
@functools.lru_cache(maxsize=8)
def _read(file: pathlib.Path, game_id: str, table: _Table) -> List[Any]:
    if not file.exists():
        return []
    try:
        with _transaction(file) as connection:
            if connection.execute("PRAGMA user_version").fetchone()[0] != _VERSION:
                return []
            rows = connection.execute(
                f"SELECT {', '.join(table.columns)} FROM {table.name} "
                "WHERE game_id = ? AND session != ? ORDER BY id DESC LIMIT ?",
                (game_id, _SESSION, table.max_rows),
            ).fetchall()
    except sqlite3.Error as e:
        logger.warning(f"Could not read the earlier activity from {file}: {e}")
        return []
    entries = [table.entry_type(-number, **dict(zip(table.columns, row))) for number, row in enumerate(rows, start=1)]
    return entries[::-1]
