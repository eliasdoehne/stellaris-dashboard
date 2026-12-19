"""The galaxy map payload: everything the client needs to draw the map at any date.

``build_payload`` turns the database into one compact, date-independent structure (see
``assets/galaxy_map.js``, which renders it with Canvas2D and resolves system ownership
for the date slider client-side). ``owners_at`` is the pure Python reference of the
client's ownership resolver; it replicates ``System.get_owner_country_at`` exactly,
including its quirks, and is what the tests compare against the ORM method.

Payload layout (JSON; ``i`` is the index into the sorted-by-in-game-ID systems):

* ``names[i]``, ``sysids[i]`` (database ``system_id``, for ledger links), ``xy`` (flat x, y;
  already sign-flipped like the old graph's ``pos``)
* ``verts``: flat x, y of the deduplicated Voronoi vertices (1 decimal)
* ``terr[i]``: vertex indices of the territory polygon of system ``i``
* ``ridges``: flat quadruples ``(sideA, sideB, v1, v2)``; a side is a system index or -1 for
  the artificial outer ring. A ridge is drawn as a border iff its two sides have different owners.
* ``lanes``: flat pairs of system indices
* ``own[i]``: flat triples ``(start, end, countryKey)`` sorted by start; ``cur[i]``: the system's
  current country key (the fallback), or null
* ``countries``: ``{countryKey: [name, [r, g, b], database country_id]}`` for the countries that
  are visible (see ``is_country_shown``); a country without an entry is displayed as unclaimed.
"""
import gzip
import hashlib
import json
import logging
import time
from collections import defaultdict
from typing import Any, Dict, List, Optional, Tuple

from sqlalchemy import func

from stellarisdashboard import config, datamodel, galaxy_cache, game_info, i18n
from stellarisdashboard.country_color_cache import color_generation
from stellarisdashboard.dashboard_app import visualization_data
from stellarisdashboard.parsing.save_parser import rust_parser

logger = logging.getLogger(__name__)

# the artificial outer ring around the galaxy, and "no owner", in ridge sides and owner lists
OUTSIDE = -1
UNCLAIMED = None


def visibility_hash() -> str:
    """Everything outside the database that changes the payload (visibility, names, and colors)."""
    parts = [
        config.CONFIG.show_everything,
        config.CONFIG.hide_other_players,
        config.CONFIG.mp_username,
        config.CONFIG.stellaris_language,
        i18n.current_locale(),
        color_generation(),
        str(config.CONFIG.base_output_path),
    ]
    return hashlib.sha1(repr(parts).encode()).hexdigest()[:10]


def is_country_shown(show_everything: bool, is_player, first_player_contact_date) -> bool:
    """Same rule as ``GalaxyMapData._country_display_tuple``: a country that is not shown
    is displayed as unclaimed space."""
    return bool(show_everything or is_player or first_player_contact_date is not None)


def build_payload(game_id: str) -> Dict[str, Any]:
    start = time.perf_counter()
    with datamodel.get_db_session(game_id) as session:
        show_everything = datamodel.effective_show_everything(session)

    db_path = str(config.CONFIG.db_path / f"{game_id}.db")
    raw = rust_parser.load_galaxy_map_raw(db_path, bool(show_everything))

    country_entries = {}
    for db_id, key, name in raw["visible_countries"]:
        r, g, b = visualization_data.get_color_vals(game_id, key)
        country_entries[key] = [
            f"{game_info.render_name_or_prettify(name)} ({key})",
            [int(r), int(g), int(b)],
            db_id,
        ]

    payload = dict(
        names=[game_info.render_name(name) for name in raw["raw_names"]],
        sysids=raw["sysids"],
        xy=raw["xy"],
        verts=raw["verts"],
        terr=raw["terr"],
        ridges=raw["ridges"],
        lanes=raw["lanes"],
        own=raw["own"],
        cur=raw["cur"],
        countries=country_entries,
    )
    logger.debug(f"Built the galaxy map payload (Rust) in {time.perf_counter() - start:.3f} seconds.")
    return payload


def encode(payload: Dict[str, Any]) -> Tuple[bytes, bytes]:
    body = json.dumps(payload, separators=(",", ":")).encode()
    return body, gzip.compress(body, 6, mtime=0)


def get_cached_map(game_id: str) -> galaxy_cache.CachedMap:
    """The encoded payload of the game, built on first use and after each import."""
    vis = visibility_hash()
    key = (game_id, vis)
    with datamodel.get_db_session(game_id) as session:
        last_gamestate_id = session.query(func.max(datamodel.GameState.gamestate_id)).scalar() or 0
    entry = galaxy_cache.get(key)
    if entry is not None and entry.last_gamestate_id == last_gamestate_id:
        return entry
    body, gzipped = encode(build_payload(game_id))
    entry = galaxy_cache.CachedMap(
        last_gamestate_id=last_gamestate_id,
        etag=f'"{game_id}-{last_gamestate_id}-{vis}"',
        body=body,
        gzipped=gzipped,
    )
    galaxy_cache.put(key, entry)
    return entry


# --------------------------------------------------------------------------- ownership resolver


def resolve_owner(own: List, current: Optional[int], t: float) -> Optional[int]:
    """The country key owning one system at day ``t``: a port of ``System.get_owner_country_at``.

    ``own`` is the flat (start, end, key) list of the system, sorted by start; ``current`` its
    current country key. A start or end of 0 or null counts as open. The walk stops with
    "unclaimed" at the first interval that starts after ``t`` without containing it. After the last
    interval the system's current country applies."""
    if not own and current is None:
        return UNCLAIMED
    for j in range(0, len(own), 3):
        raw_start, raw_end, key = own[j], own[j + 1], own[j + 2]
        start = raw_start or float("-inf")
        end = raw_end or float("inf")
        if start <= t <= end:
            return key
        if raw_start is not None and raw_start > t:
            return UNCLAIMED
    return current


def owners_at(payload: Dict[str, Any], t: float) -> List[Optional[int]]:
    """Country key per system index at day ``t``; None for unclaimed or not shown."""
    shown = {str(key) for key in payload["countries"]}  # a JSON round trip makes the keys strings
    result = []
    for own, cur in zip(payload["own"], payload["cur"]):
        key = resolve_owner(own, cur, t)
        result.append(key if key is not None and str(key) in shown else UNCLAIMED)
    return result


def border_ridges(payload: Dict[str, Any], owners: List[Optional[int]]) -> List[Tuple[int, int]]:
    """(v1, v2) vertex index pairs of the ridges separating different owners."""

    def owner(side):
        return owners[side] if side >= 0 else UNCLAIMED

    ridges = payload["ridges"]
    return [
        (ridges[j + 2], ridges[j + 3])
        for j in range(0, len(ridges), 4)
        if owner(ridges[j]) != owner(ridges[j + 1])
    ]
