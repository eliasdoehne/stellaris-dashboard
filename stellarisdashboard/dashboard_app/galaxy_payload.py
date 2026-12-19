"""The galaxy map payload: everything that is needed to draw the map at any date.

``build_payload`` turns the database into one compact, date-independent structure. The browser
(``assets/galaxy_map.js``) and the timelapse export draw it, and resolve who owns a system at a date
from it: ``resolve_owner`` here and ``resolveOwner`` there follow the same rules.

Payload layout (JSON; ``i`` is the index into the sorted-by-in-game-ID systems):

* ``names[i]``, ``sysids[i]`` (database ``system_id``, for ledger links), ``xy`` (flat x, y;
  with the signs flipped, so that the map has the orientation of the game)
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
import json
import logging
import time
from typing import Any, Dict, Hashable, List, Optional, Tuple

from stellarisdashboard import datamodel, game_info, serving_cache
from stellarisdashboard.dashboard_app import visualization_data
from stellarisdashboard.parsing.save_parser import rust_parser

logger = logging.getLogger(__name__)

# the ring around the galaxy, as a side of a ridge
OUTSIDE = -1
UNCLAIMED = None

_MAPS = serving_cache.GameCache(8)  # (game ID, state) -> JSON document


def is_country_shown(show_everything: bool, is_player, first_player_contact_date) -> bool:
    """The space of a country that is not shown is displayed as unclaimed."""
    return bool(show_everything or is_player or first_player_contact_date is not None)


def _round1(v: float) -> float:
    r = round(float(v), 1)
    return 0.0 if r == 0.0 else r


def build_payload(game_id: str) -> Dict[str, Any]:
    """The map of a game, see the top of this file."""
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


def get_map(game_id: str, state: Hashable) -> bytes:
    """The payload as JSON, built on the first use of a state of the game (see serving_cache.game_state)."""
    return _MAPS.get_or_build(
        (game_id, state), lambda: json.dumps(build_payload(game_id), separators=(",", ":")).encode()
    )


# --------------------------------------------------------------------------- ownership resolver


def resolve_owner(own: List, current: Optional[int], t: float) -> Optional[int]:
    """The country key owning one system at day ``t``: its owner in the interval containing ``t``.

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
    shown = payload["countries"]
    result = []
    for own, cur in zip(payload["own"], payload["cur"]):
        key = resolve_owner(own, cur, t)
        result.append(key if key in shown else UNCLAIMED)
    return result


def border_ridges(payload: Dict[str, Any], owners: List[Optional[int]]) -> List[Tuple[int, int]]:
    """(v1, v2) vertex index pairs of the ridges separating different owners."""

    def owner(side):
        return owners[side] if side != OUTSIDE else UNCLAIMED

    ridges = payload["ridges"]
    return [
        (ridges[j + 2], ridges[j + 3])
        for j in range(0, len(ridges), 4)
        if owner(ridges[j]) != owner(ridges[j + 1])
    ]
