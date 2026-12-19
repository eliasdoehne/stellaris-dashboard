"""Process-wide cache of the encoded galaxy map payload (``/galaxy/<game>/map.json``).

Dependency-free, like ``country_color_cache``, so ``import_worker.after_import`` can drop a
game's entries without importing the dashboard app. ``dashboard_app.galaxy_payload`` owns
the contents: one entry per (game id, visibility settings hash), holding the JSON bytes and
their gzip form.
"""
import dataclasses
import threading
from collections import OrderedDict
from typing import Hashable, Optional

MAX_ENTRIES = 8


@dataclasses.dataclass(frozen=True)
class CachedMap:
    last_gamestate_id: int  # the newest gamestate the payload was built from
    etag: str
    body: bytes
    gzipped: bytes


_LOCK = threading.Lock()
_ENTRIES: "OrderedDict[Hashable, CachedMap]" = OrderedDict()


def get(key) -> Optional[CachedMap]:
    with _LOCK:
        entry = _ENTRIES.get(key)
        if entry is not None:
            _ENTRIES.move_to_end(key)
        return entry


def put(key, entry: CachedMap) -> None:
    with _LOCK:
        _ENTRIES[key] = entry
        _ENTRIES.move_to_end(key)
        while len(_ENTRIES) > MAX_ENTRIES:
            _ENTRIES.popitem(last=False)


def clear_game(game_id: str) -> None:
    """Drop every entry of the game (key[0] is the game id), e.g. after an import."""
    with _LOCK:
        for key in [k for k in _ENTRIES if k[0] == game_id]:
            del _ENTRIES[key]


def clear_all() -> None:
    with _LOCK:
        _ENTRIES.clear()
