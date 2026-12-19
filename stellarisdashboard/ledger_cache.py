"""Process-wide caches of the event ledger: the per-game ledger index, rendered row HTML and previews.

Dependency-free, like ``country_color_cache``, so ``import_worker.after_import`` can drop a game's
entries and start the rebuild without importing the dashboard app (the import worker processes import
that module). ``dashboard_app.ledger_index`` owns the index, ``dashboard_app.history_ledger`` the rows.

Every entry is keyed by the state of the game's database and the settings that change what the ledger
shows (see ``settings_signature``), so a stale entry is never served: the explicit invalidation after an
import only frees memory early, and the prewarm hooks rebuild what the next request would need.

Set the environment variable STELLARIS_LEDGER_CACHE=0 (or ``set_enabled(False)``) to bypass every cache.
"""
import collections
import dataclasses
import hashlib
import logging
import os
import threading
from typing import Callable, Dict, Hashable, List, Optional

from stellarisdashboard import config, i18n

logger = logging.getLogger(__name__)

MAX_INDEX_GAMES = 3  # games with a ledger index in memory
MAX_ROW_BYTES = 32 * 1024 * 1024  # rendered row HTML
MAX_PREVIEWS = 512  # hover previews and focus headers, a few KB each

_enabled = os.environ.get("STELLARIS_LEDGER_CACHE", "1") not in ("0", "false", "no", "off")


def enabled() -> bool:
    return _enabled


def set_enabled(value: bool) -> None:
    global _enabled
    _enabled = bool(value)


def settings_signature() -> str:
    """Everything outside the database that changes what the ledger shows or how it reads: every setting
    (visibility, languages, game files, ...) and the dashboard's locale."""
    values = [repr(getattr(config.CONFIG, key, None)) for key in config.SETTINGS]
    values.append(i18n.current_locale())
    return hashlib.sha1("\x00".join(values).encode()).hexdigest()[:16]


@dataclasses.dataclass(frozen=True)
class CachedRow:
    """The inner HTML of one ledger row and what the page needs of it around the HTML."""
    html: str
    category: str  # the css class suffix of the row
    tier: int
    key: str
    keys: frozenset  # the row's key and its sides' keys

    @property
    def size(self) -> int:
        return len(self.html) + 400  # the HTML and a rough allowance for the object, key and frozenset


_LOCK = threading.RLock()
_INDEXES: "collections.OrderedDict[str, tuple]" = collections.OrderedDict()  # game id -> (key, index)
_ROWS: "collections.OrderedDict[Hashable, Optional[CachedRow]]" = collections.OrderedDict()
_ROW_BYTES = 0
_SMALL: "collections.OrderedDict[Hashable, object]" = collections.OrderedDict()  # previews, focus headers
_PREWARM_HOOKS: List[Callable[[str], None]] = []


# ---- the ledger index (one per game, the most recently used few)


def get_index(game_id: str, key: Hashable):
    with _LOCK:
        entry = _INDEXES.get(game_id)
        if entry is None or entry[0] != key:
            return None
        _INDEXES.move_to_end(game_id)
        return entry[1]


def put_index(game_id: str, key: Hashable, index) -> None:
    with _LOCK:
        _INDEXES[game_id] = (key, index)
        _INDEXES.move_to_end(game_id)
        while len(_INDEXES) > MAX_INDEX_GAMES:
            _INDEXES.popitem(last=False)


# ---- rendered rows; key[0] is the game id. A value of None remembers a row the page drops.


def get_row(key: Hashable):
    """(found, row): found is False for an unknown row, a known row may be None."""
    with _LOCK:
        if key not in _ROWS:
            return False, None
        _ROWS.move_to_end(key)
        return True, _ROWS[key]


def put_row(key: Hashable, row: Optional[CachedRow]) -> None:
    global _ROW_BYTES
    with _LOCK:
        old = _ROWS.pop(key, None)
        if old is not None:
            _ROW_BYTES -= old.size
        _ROWS[key] = row
        if row is not None:
            _ROW_BYTES += row.size
        while _ROW_BYTES > MAX_ROW_BYTES and _ROWS:
            _, evicted = _ROWS.popitem(last=False)
            if evicted is not None:
                _ROW_BYTES -= evicted.size


def row_bytes() -> int:
    return _ROW_BYTES


# ---- small entries keyed (game id, ...)


def get_small(key: Hashable):
    with _LOCK:
        value = _SMALL.get(key)
        if value is not None:
            _SMALL.move_to_end(key)
        return value


def put_small(key: Hashable, value) -> None:
    with _LOCK:
        _SMALL[key] = value
        _SMALL.move_to_end(key)
        while len(_SMALL) > MAX_PREVIEWS:
            _SMALL.popitem(last=False)


# ---- invalidation


def clear_game(game_id: str) -> None:
    """Drop everything cached for the game, e.g. after an import."""
    global _ROW_BYTES
    with _LOCK:
        _INDEXES.pop(game_id, None)
        for key in [k for k in _ROWS if k[0] == game_id]:
            row = _ROWS.pop(key)
            if row is not None:
                _ROW_BYTES -= row.size
        for key in [k for k in _SMALL if k[0] == game_id]:
            del _SMALL[key]


def clear_all() -> None:
    global _ROW_BYTES
    with _LOCK:
        _INDEXES.clear()
        _ROWS.clear()
        _SMALL.clear()
        _ROW_BYTES = 0


def register_prewarm(hook: Callable[[str], None]) -> None:
    """Have the hook called with the game id, in a background thread, after each import of a game.
    The dashboard app registers its rebuilds here; the import worker never loads the app."""
    if hook not in _PREWARM_HOOKS:
        _PREWARM_HOOKS.append(hook)


def game_imported(game_id: str) -> None:
    """After an import (UI process): drop the game's entries now, rebuild what the next request needs in
    the background. Light work only."""
    clear_game(game_id)
    hooks = list(_PREWARM_HOOKS)
    if not hooks or not _enabled:
        return
    threading.Thread(target=_run_hooks, args=(game_id, hooks), name=f"ledger-prewarm-{game_id}", daemon=True).start()


def _run_hooks(game_id: str, hooks: List[Callable[[str], None]]) -> None:
    for hook in hooks:
        try:
            hook(game_id)
        except Exception:
            logger.exception(f"Ledger prewarm {getattr(hook, '__name__', hook)} failed for {game_id}")
