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

from stellarisdashboard import config, datamodel, galaxy_cache, game_info
from stellarisdashboard.dashboard_app import visualization_data

logger = logging.getLogger(__name__)

# the artificial outer ring around the galaxy, and "no owner", in ridge sides and owner lists
OUTSIDE = -1
UNCLAIMED = None


def visibility_hash() -> str:
    """Everything outside the database that changes the payload (visibility and names)."""
    parts = [
        config.CONFIG.show_everything,
        config.CONFIG.hide_other_players,
        config.CONFIG.mp_username,
        getattr(config.CONFIG, "language", ""),
        str(config.CONFIG.base_output_path),
    ]
    return hashlib.sha1(repr(parts).encode()).hexdigest()[:10]


def is_country_shown(show_everything: bool, is_player, first_player_contact_date) -> bool:
    """Same rule as ``GalaxyMapData._country_display_tuple``: a country that is not shown
    is displayed as unclaimed space."""
    return bool(show_everything or is_player or first_player_contact_date is not None)


def _round(v: float) -> float:
    return round(float(v), 1)


def build_payload(game_id: str) -> Dict[str, Any]:
    start = time.perf_counter()
    with datamodel.get_db_session(game_id) as session:
        systems = session.query(
            datamodel.System.system_id,
            datamodel.System.system_id_in_game,
            datamodel.System.name,
            datamodel.System.coordinate_x,
            datamodel.System.coordinate_y,
            datamodel.System.country_id,
        ).all()
        lanes = visualization_data.GalaxyMapData.query_hyperlanes(session)
        ownership = (
            session.query(
                datamodel.SystemOwnership.system_id,
                datamodel.SystemOwnership.start_date_days,
                datamodel.SystemOwnership.end_date_days,
                datamodel.SystemOwnership.owner_country_id,
            )
            .order_by(
                datamodel.SystemOwnership.system_id,
                datamodel.SystemOwnership.start_date_days,
                datamodel.SystemOwnership.system_ownership_id,
            )
            .all()
        )
        countries = session.query(
            datamodel.Country.country_id,
            datamodel.Country.country_id_in_game,
            datamodel.Country.country_name,
            datamodel.Country.is_player,
            datamodel.Country.first_player_contact_date,
        ).all()
        show_everything = datamodel.effective_show_everything(session)

    galaxy = visualization_data.GalaxyMapData(game_id)
    galaxy.initialize_from_rows([s[:5] for s in systems], lanes)
    graph = galaxy.galaxy_graph

    nodes = sorted(graph.nodes)
    index = {node: i for i, node in enumerate(nodes)}

    # --- geometry
    vertex_ids: Dict[Tuple[float, float], int] = {}
    verts: List[float] = []

    def vertex(x, y) -> int:
        key = (_round(x), _round(y))
        vid = vertex_ids.get(key)
        if vid is None:
            vid = vertex_ids[key] = len(verts) // 2
            verts.extend(key)
        return vid

    terr = []
    for node in nodes:
        shape_x, shape_y = graph.nodes[node]["shape"]
        terr.append([vertex(x, y) for x, y in zip(shape_x, shape_y)])

    sides_by_ridge = defaultdict(set)
    for side, ridges in graph.graph["system_borders"].items():
        for ridge in ridges:
            sides_by_ridge[ridge].add(side)
    ridges_flat: List[int] = []
    for (v1, v2), sides in sides_by_ridge.items():
        side_idx = sorted(index.get(side, OUTSIDE) for side in sides)
        a1, a2 = vertex(*v1), vertex(*v2)
        if a1 == a2:
            continue  # collapsed by rounding
        first = side_idx[0]
        if len(side_idx) == 1:
            ridges_flat += [first, OUTSIDE, a1, a2]
        else:
            # more than two sides only happens for degenerate ridges sharing both vertices
            for other in side_idx[1:]:
                ridges_flat += [first, other, a1, a2]

    lanes_flat = [index[node] for edge in graph.edges for node in edge]

    # --- ownership
    key_by_db_id = {db_id: key for db_id, key, *_ in countries}
    sys_index_by_db_id = {row[0]: index[row[1]] for row in systems}
    own: List[List[Optional[int]]] = [[] for _ in nodes]
    referenced = set()
    for system_id, start_days, end_days, owner_db_id in ownership:
        i = sys_index_by_db_id.get(system_id)
        if i is None:
            continue
        key = key_by_db_id.get(owner_db_id)
        own[i] += [start_days, end_days, key]
        referenced.add(key)
    cur: List[Optional[int]] = [None] * len(nodes)
    for row in systems:
        key = key_by_db_id.get(row[5])
        cur[sys_index_by_db_id[row[0]]] = key
        referenced.add(key)

    country_entries = {}
    for db_id, key, name, is_player, first_contact in countries:
        if key not in referenced or not is_country_shown(
            show_everything, is_player, first_contact
        ):
            continue
        r, g, b = visualization_data.get_color_vals(game_id, key)
        country_entries[key] = [
            f"{game_info.render_name_or_prettify(name)} ({key})",
            [int(r), int(g), int(b)],
            db_id,
        ]

    payload = dict(
        names=[graph.nodes[n]["name"] for n in nodes],
        sysids=[graph.nodes[n]["system_id"] for n in nodes],
        xy=[_round(c) for n in nodes for c in graph.nodes[n]["pos"]],
        verts=verts,
        terr=terr,
        ridges=ridges_flat,
        lanes=lanes_flat,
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
