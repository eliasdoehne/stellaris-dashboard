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
from typing import Any, Dict, List, Optional, Tuple

from sqlalchemy import func

from stellarisdashboard import config, datamodel, galaxy_cache, game_info, i18n
from stellarisdashboard.country_color_cache import PROCESS_CACHE_TOKEN, color_generation
from stellarisdashboard.dashboard_app import visualization_data
from stellarisdashboard.parsing.save_parser import rust_parser

logger = logging.getLogger(__name__)

PAYLOAD_VERSION = 1

# the artificial outer ring around the galaxy, and "no owner", in ridge sides and owner lists
OUTSIDE = -1
UNCLAIMED = None


def visibility_hash() -> str:
    """Everything outside the database that changes the payload (visibility, names, and colors)."""
    parts = [
        PAYLOAD_VERSION,
        PROCESS_CACHE_TOKEN,
        config.CONFIG.show_everything,
        config.CONFIG.hide_other_players,
        config.CONFIG.mp_username,
        config.CONFIG.stellaris_language,
        str(config.CONFIG.stellaris_install_path),
        id(game_info.get_global_renderer()),
        i18n.current_locale(),
        color_generation(),
        str(config.CONFIG.base_output_path),
    ]
    return hashlib.sha1(repr(parts).encode()).hexdigest()[:10]


def is_country_shown(show_everything: bool, is_player, first_player_contact_date) -> bool:
    """Same rule as ``GalaxyMapData._country_display_tuple``: a country that is not shown
    is displayed as unclaimed space."""
    return bool(show_everything or is_player or first_player_contact_date is not None)


def _round1(v: float) -> float:
    r = round(float(v), 1)
    return 0.0 if r == 0.0 else r


def build_payload(game_id: str) -> Dict[str, Any]:
    """Read galaxy rows via Python's single SQLite library (POSIX-safe locking) and compute
    Voronoi polygons and border ridges in Rust with the GIL released."""
    start = time.perf_counter()
    with datamodel.get_db_session(game_id) as session:
        conn = session.connection()
        systems = conn.exec_driver_sql(
            "SELECT system_id, system_id_in_game, name, coordinate_x, coordinate_y, country_id "
            "FROM system ORDER BY system_id_in_game ASC, system_id ASC"
        ).fetchall()
        hyperlanes = conn.exec_driver_sql(
            "SELECT system_one_id, system_two_id FROM hyperlane"
        ).fetchall()
        ownership = conn.exec_driver_sql(
            "SELECT system_id, start_date_days, end_date_days, owner_country_id "
            "FROM system_ownership "
            "ORDER BY system_id ASC, start_date_days ASC, system_ownership_id ASC"
        ).fetchall()
        countries = conn.exec_driver_sql(
            "SELECT country_id, country_id_in_game, country_name, is_player, first_player_contact_date "
            "FROM country ORDER BY country_id ASC"
        ).fetchall()
        show_everything = bool(datamodel.effective_show_everything(session))

    n = len(systems)
    sys_idx_by_db_id: Dict[int, int] = {}
    coords: List[Tuple[float, float]] = []
    raw_names: List[str] = []
    sysids: List[int] = []
    xy: List[float] = []
    for i, (sys_id, _ig, name, x, y, _cid) in enumerate(systems):
        sys_idx_by_db_id[sys_id] = i
        px = -float(x or 0.0)
        py = -float(y or 0.0)
        coords.append((px, py))
        raw_names.append(name or "")
        sysids.append(sys_id)
        xy.append(_round1(px))
        xy.append(_round1(py))

    verts, terr, ridges = rust_parser.compute_galaxy_voronoi(coords)

    # Undirected deduplicated hyperlanes (matches networkx.Graph edge set).
    lane_set = set()
    lanes: List[int] = []
    for s1, s2 in hyperlanes:
        i1 = sys_idx_by_db_id.get(s1)
        i2 = sys_idx_by_db_id.get(s2)
        if i1 is None or i2 is None:
            continue
        edge = (i1, i2) if i1 <= i2 else (i2, i1)
        if edge not in lane_set:
            lane_set.add(edge)
            lanes.append(i1)
            lanes.append(i2)

    key_by_db_id = {db_id: (key if key is not None else 0) for db_id, key, _name, _ip, _fc in countries}
    own: List[List[Optional[int]]] = [[] for _ in range(n)]
    referenced = set()
    for sys_id, start_d, end_d, owner_db_id in ownership:
        i = sys_idx_by_db_id.get(sys_id)
        if i is None:
            continue
        key = key_by_db_id.get(owner_db_id) if owner_db_id is not None else None
        own[i].extend((start_d, end_d, key))
        if key is not None:
            referenced.add(key)

    cur: List[Optional[int]] = [None] * n
    for i, (_sys_id, _ig, _name, _x, _y, owner_db_id) in enumerate(systems):
        key = key_by_db_id.get(owner_db_id) if owner_db_id is not None else None
        cur[i] = key
        if key is not None:
            referenced.add(key)

    country_entries = {}
    for db_id, raw_key, name, is_player, first_contact in countries:
        key = raw_key if raw_key is not None else 0
        if key not in referenced or not is_country_shown(show_everything, is_player, first_contact):
            continue
        r, g, b = visualization_data.get_color_vals(game_id, key)
        country_entries[key] = [
            f"{game_info.render_name_or_prettify(name or '')} ({key})",
            [int(r), int(g), int(b)],
            db_id,
        ]

    payload = dict(
        names=[game_info.render_name(name) for name in raw_names],
        sysids=sysids,
        xy=xy,
        verts=verts,
        terr=terr,
        ridges=ridges,
        lanes=lanes,
        own=own,
        cur=cur,
        countries=country_entries,
    )
    logger.debug(f"Built the galaxy map payload in {time.perf_counter() - start:.3f} seconds.")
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
