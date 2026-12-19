"""Process-wide cache of per-game country colors.

Lives in its own dependency-free module so the save-parsing pipeline
(`parsing.timeline`) can invalidate the cache when a country's color may have
changed, without importing the heavy visualization stack (matplotlib /
networkx) that `dashboard_app.visualization_data` pulls in.

`visualization_data.get_color_vals` owns the cache's contents; this module only
holds the shared dict and the invalidation hook.
"""
from collections import OrderedDict
import secrets

# Fresh per-process token so ETags never survive a restart that changed localisation or defaults.
PROCESS_CACHE_TOKEN = secrets.token_hex(6)


class LRUDict(OrderedDict):
    """Dict that keeps only the `max_size` most recently read or written keys."""

    def __init__(self, max_size: int):
        super().__init__()
        self.max_size = max_size

    def __getitem__(self, key):
        value = super().__getitem__(key)
        self.move_to_end(key)
        return value

    def __setitem__(self, key, value):
        super().__setitem__(key, value)
        self.move_to_end(key)
        while len(self) > self.max_size:
            self.popitem(last=False)


# game_id -> CountryColors (populated by visualization_data.get_color_vals)
GAME_COUNTRY_COLORS = LRUDict(16)


# changes whenever the colors are cleared, for caches of what was made with them
_generation = 0


def color_generation() -> int:
    return _generation


def clear_cached_country_colors():
    global _generation
    _generation += 1
    GAME_COUNTRY_COLORS.clear()
