"""The caches behind the web pages.

Every cache is a GameCache whose keys start with the game ID and contain the game_state(): whatever can
change a page (an import, a setting, the language) changes the state, so stale entries are never found.
Clearing a game after an import only frees their memory early.

The import worker processes load this module, so it must not import the dashboard app.
"""

import collections
import hashlib
import itertools
import logging
import secrets
import threading
from typing import Any, Callable, Dict, Hashable, List

from stellarisdashboard import config, datamodel, i18n

logger = logging.getLogger(__name__)

# ETags must not survive a restart, which may come with other game files or another dashboard version
_PROCESS_TOKEN = secrets.token_hex(6)

_caches: List["GameCache"] = []
_imports: Dict[str, int] = {}  # game ID -> number of its latest import in this process
_import_numbers = itertools.count(1)


class GameCache:
    """A thread-safe LRU cache with keys (game ID, ...), limited by the sum of size_of(value)."""

    def __init__(self, max_size: int, size_of: Callable[[Any], int] = lambda value: 1):
        self.max_size = max_size
        self.size = 0
        self._size_of = size_of
        self._entries: "collections.OrderedDict[tuple, Any]" = collections.OrderedDict()
        self._lock = threading.Lock()
        self._build_locks: Dict[str, threading.Lock] = {}
        _caches.append(self)

    def get(self, key: tuple, default=None):
        with self._lock:
            if key not in self._entries:
                return default
            self._entries.move_to_end(key)
            return self._entries[key]

    def put(self, key: tuple, value) -> None:
        with self._lock:
            self._drop(key)
            self._entries[key] = value
            self.size += self._size_of(value)
            while self.size > self.max_size and len(self._entries) > 1:
                self._drop(next(iter(self._entries)))

    def building(self, game_id: str) -> threading.Lock:
        """Held while something is built for the game, so that simultaneous requests build it once."""
        with self._lock:
            return self._build_locks.setdefault(game_id, threading.Lock())

    def get_or_build(self, key: tuple, build: Callable[[], Any]):
        """The entry, built now if there is none. The value must not be None."""
        value = self.get(key)
        if value is None:
            with self.building(key[0]):
                value = self.get(key)
                if value is None:
                    value = build()
                    self.put(key, value)
        return value

    def clear_game(self, game_id: str) -> None:
        with self._lock:
            for key in [key for key in self._entries if key[0] == game_id]:
                self._drop(key)

    def clear(self) -> None:
        with self._lock:
            self._entries.clear()
            self.size = 0

    def keys(self) -> List[tuple]:
        with self._lock:
            return list(self._entries)

    def __len__(self) -> int:
        return len(self._entries)

    def _drop(self, key: tuple) -> None:
        if key in self._entries:
            self.size -= self._size_of(self._entries.pop(key))


def clear_all() -> None:
    for cache in _caches:
        cache.clear()


# --------------------------------------------------------------------------- what the pages depend on


def settings_signature() -> str:
    """Identifies everything outside the database that a page depends on."""
    values = [_PROCESS_TOKEN, i18n.current_locale(), *(getattr(config.CONFIG, key) for key in config.SETTINGS)]
    return hashlib.sha1(repr(values).encode()).hexdigest()[:16]


def game_state(session, game_id: str) -> Hashable:
    """Identifies everything that the pages of the game depend on."""
    database = session.connection().exec_driver_sql(
        "SELECT (SELECT count(*) FROM gamestate), (SELECT max(gamestate_id) FROM gamestate),"
        " (SELECT max(date) FROM gamestate), (SELECT max(historical_event_id) FROM historical_event),"
        " (SELECT max(storyline_id) FROM storyline)"
    ).fetchone()
    # the number of the import tells apart imports that replace a gamestate
    return (*database, _imports.get(game_id), datamodel.effective_show_everything(session), settings_signature())


# --------------------------------------------------------------------------------------- imports


class Prewarmer:
    """Rebuilds what the next visit of a game needs in a background thread, once the imports pause."""

    def __init__(self, quiet_seconds: float = 2.0):
        self.quiet_seconds = quiet_seconds
        self.hooks: List[Callable[[str], None]] = []
        self._pending: "collections.OrderedDict[str, None]" = collections.OrderedDict()
        self._changed = threading.Condition()
        self._running = False

    def request(self, game_id: str) -> None:
        if not self.hooks:
            return
        with self._changed:
            self._pending[game_id] = None
            self._changed.notify()
            if not self._running:
                self._running = True
                threading.Thread(target=self._run, name="prewarm", daemon=True).start()

    def _run(self) -> None:
        while True:
            with self._changed:
                while self._changed.wait(self.quiet_seconds):
                    pass  # another import: wait for the pause after it
                if not self._pending:
                    self._running = False
                    return
                game_id, _ = self._pending.popitem()
            for hook in self.hooks:
                try:
                    hook(game_id)
                except Exception:
                    logger.exception(f"Preparing the pages of {game_id} failed")


PREWARMER = Prewarmer()


def game_imported(game_id: str) -> None:
    """After a save was imported (UI process)."""
    _imports[game_id] = next(_import_numbers)
    for cache in _caches:
        cache.clear_game(game_id)
    PREWARMER.request(game_id)
