"""The galaxy map payload: everything that is needed to draw the map at any date.

``build_payload`` turns the database into one compact, date-independent structure, which
``assets/galaxy_map.js`` draws.

The only thing that depends on the date is ``date``, the day of the latest gamestate.

Payload layout (JSON; ``i`` is the index into the sorted-by-in-game-ID systems):

* ``names[i]``, ``sysids[i]`` (database ``system_id``, for ledger links), ``xy`` (flat x, y;
  with the signs flipped, so that the map has the orientation of the game)
* ``stars[i]``: star class
* ``colonies[i]``: the days on which its planets were colonized
* ``lanes``: flat pairs of system indices
* ``owners[i]``: flat pairs ``(day, countryKey)`` sorted by day: who owns the system from that day
  on. The key is null if it is unclaimed, as it is before the first pair.
* ``countries``: ``{countryKey: [name, [r, g, b], database country_id]}``. The space of a country
  that is hidden (see visibility.py) is unclaimed. Capitals, colonies, starbases and megastructures are left out if the
  player's intel does not reveal them.
* ``capitals``: flat pairs ``(system index, countryKey)``, as of the latest date
* ``bypasses``: ``[system index, type, network, is active]``, as of the latest date
* ``nebulae``: ``[name, x, y, radius]``
* ``starbases[i]``: flat pairs ``(day, level)`` like the owners: the level of its starbase from that day on, null for
  an outpost, none, or one that the player does not know
* ``structures[i]``: its megastructures, flat ``(type, first day, day on which it ends or null)``
* ``classNames``: the names of the star classes, bypass types, levels of starbases and types of megastructures
"""
import json
from typing import Any, Dict, Hashable, List, Optional, Set

from stellarisdashboard import activity, config, datamodel, game_info, serving_cache, visibility
from stellarisdashboard.dashboard_app import visualization_data

_MAPS = serving_cache.GameCache(8)  # (game ID, state) -> JSON document


STARBASE_LEVELS = ("starport", "starhold", "starfortress", "citadel")
# too many of them to mark their systems, or already there as bypasses
_COMMON_STRUCTURES = ("hyper_relay", "gateway", "lgate")


def _round1(v: float) -> float:
    r = round(float(v), 1)
    return 0.0 if r == 0.0 else r


def starbase_name(level: str) -> str:
    """The name of a level like starbase_level_citadel, which the game calls starbase_citadel."""
    return game_info.lookup_id_name(level.replace("starbase_level_", "starbase_"), remove_prefix="starbase")


def known_information(session) -> Dict[int, frozenset]:
    """What the player knows of the countries that they know of, at the latest date: database country_id ->
    pieces of information of visibility.py."""
    show_everything = bool(datamodel.effective_show_everything(session))
    intel = {
        row[0]: row[1:]
        for row in session.connection().exec_driver_sql(
            f"SELECT country_id, {', '.join(visibility.INTEL_COLUMNS)} FROM country_data WHERE game_state_id = "
            "(SELECT gamestate_id FROM gamestate ORDER BY date DESC LIMIT 1)"
        )
    }
    known = {}
    for country_id, is_player, is_other_player, first_contact in session.connection().exec_driver_sql(
        "SELECT country_id, is_player, is_other_player, first_player_contact_date FROM country"
    ):
        hidden = visibility.is_hidden_country(
            is_player, is_other_player, first_contact, show_everything, config.CONFIG.hide_other_players
        )
        if hidden:
            continue
        if visibility.is_fully_visible(is_player, hidden, show_everything):
            known[country_id] = visibility.EVERYTHING
        elif country_id in intel:
            known[country_id] = visibility.revealed(*intel[country_id])
        else:
            known[country_id] = frozenset()
    return known


def build_payload(game_id: str) -> Dict[str, Any]:
    """The map of a game, see the top of this file."""
    with datamodel.get_db_session(game_id) as session:
        conn = session.connection()
        systems = conn.exec_driver_sql(
            "SELECT system_id, system_id_in_game, name, coordinate_x, coordinate_y, star_class, country_id "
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
            "SELECT country_id, country_id_in_game, country_name FROM country ORDER BY country_id ASC"
        ).fetchall()
        colonized = conn.exec_driver_sql(
            "SELECT system_id, colonized_date FROM planet "
            "WHERE system_id IS NOT NULL AND colonized_date IS NOT NULL ORDER BY colonized_date ASC"
        ).fetchall()
        capitals = conn.exec_driver_sql(
            "SELECT p.system_id, c.country_id FROM country c JOIN planet p ON p.planet_id = c.capital_planet_id "
            "ORDER BY c.country_id ASC"
        ).fetchall()
        bypasses = conn.exec_driver_sql(
            "SELECT b.system_id, d.text, b.network_id, b.is_active FROM bypass b "
            "JOIN shared_description d ON d.description_id = b.bypass_type_description_id ORDER BY b.bypass_id ASC"
        ).fetchall()
        nebulae = conn.exec_driver_sql(
            "SELECT name, coordinate_x, coordinate_y, radius FROM nebula ORDER BY nebula_id ASC"
        ).fetchall()
        latest_date = conn.exec_driver_sql("SELECT coalesce(max(date), 0) FROM gamestate").scalar()
        objects = conn.exec_driver_sql(
            "SELECT o.system_id, o.kind, d.text, o.country_id, coalesce(o.start_date_days, 0), o.end_date_days "
            "FROM system_object o JOIN shared_description d ON d.description_id = o.description_id "
            "WHERE o.kind IN ('starbase', 'megastructure') ORDER BY o.system_object_id ASC"
        ).fetchall()
        known = known_information(session)

    sys_idx_by_db_id: Dict[int, int] = {}
    raw_names: List[str] = []
    sysids: List[int] = []
    xy: List[float] = []
    for i, (sys_id, _ig, name, x, y, _star, _cid) in enumerate(systems):
        sys_idx_by_db_id[sys_id] = i
        raw_names.append(name or "")
        sysids.append(sys_id)
        xy.append(_round1(-(x or 0.0)))
        xy.append(_round1(-(y or 0.0)))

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

    key_by_db_id = {db_id: (key if key is not None else 0) for db_id, key, _name in countries}
    own: List[List[tuple]] = [[] for _ in systems]
    for sys_id, start_d, end_d, owner_db_id in ownership:
        i = sys_idx_by_db_id.get(sys_id)
        if i is None:
            continue
        key = key_by_db_id.get(owner_db_id) if owner_db_id is not None else None
        own[i].append((start_d, end_d, key))

    shown = {key_by_db_id[db_id] for db_id in known}
    with_colonies = {key_by_db_id[db_id] for db_id, information in known.items() if visibility.ECONOMY in information}
    owners = [
        _owner_changes(own[i], key_by_db_id.get(system[-1]), shown) for i, system in enumerate(systems)
    ]
    referenced = {key for changes in owners for key in changes[1::2]}

    country_entries = {}
    for db_id, raw_key, name in countries:
        key = raw_key if raw_key is not None else 0
        if key not in referenced:
            continue
        r, g, b = visualization_data.get_color_vals(game_id, key)
        country_entries[key] = [
            f"{game_info.render_name_or_prettify(name or '')} ({key})",
            [int(r), int(g), int(b)],
            db_id,
        ]

    colonies: List[List[int]] = [[] for _ in systems]
    for sys_id, day in colonized:
        i = sys_idx_by_db_id.get(sys_id)
        if i is not None and not with_colonies.isdisjoint(owners[i][1::2]):
            colonies[i].append(day)

    capital_entries: List[int] = []
    for sys_id, country_db_id in capitals:
        if sys_id in sys_idx_by_db_id and visibility.CONTACT in known.get(country_db_id, ()):
            capital_entries += [sys_idx_by_db_id[sys_id], key_by_db_id[country_db_id]]

    starbases: List[List[Any]] = [[] for _ in systems]
    structures: List[List[Any]] = [[] for _ in systems]
    object_names = {}
    for sys_id, kind, description, country_db_id, start, end in objects:
        i = sys_idx_by_db_id.get(sys_id)
        if i is None or country_db_id not in known:
            continue
        if kind == "megastructure":
            if visibility.ECONOMY in known[country_db_id] and not description.startswith(_COMMON_STRUCTURES):
                structures[i] += [description, start, end]
                object_names[description] = game_info.lookup_id_name(description)
            continue
        level_id = description.split("|")[0]
        level = level_id.removeprefix("starbase_level_")
        if level in STARBASE_LEVELS and visibility.MILITARY in known[country_db_id]:
            object_names[level] = starbase_name(level_id)
            if starbases[i][-2:-1] == [start]:  # one that ended on this day, and is replaced now
                starbases[i].pop()
                starbases[i].pop()
            if starbases[i][-1:] != [level]:
                starbases[i] += [start, level]
            if end is not None:
                starbases[i] += [end, None]

    class_names = {row[-2]: game_info.lookup_id_name(row[-2], remove_prefix="sc") for row in systems if row[-2]}
    for _sys_id, kind, _network, _active in bypasses:
        class_names[kind] = game_info.lookup_key_if_known(f"BYPASS_{kind.upper()}") or game_info.lookup_id_name(kind)

    payload = dict(
        date=latest_date,
        names=[game_info.render_name(name) for name in raw_names],
        sysids=sysids,
        xy=xy,
        stars=[row[-2] for row in systems],
        colonies=colonies,
        lanes=lanes,
        owners=owners,
        countries=country_entries,
        capitals=capital_entries,
        bypasses=[
            [sys_idx_by_db_id[sys_id], kind, network, bool(active)]
            for sys_id, kind, network, active in bypasses
            if sys_id in sys_idx_by_db_id
        ],
        starbases=starbases,
        structures=structures,
        nebulae=[
            [game_info.render_name(name), _round1(-(x or 0.0)), _round1(-(y or 0.0)), radius]
            for name, x, y, radius in nebulae
        ],
        classNames={**class_names, **object_names},
    )
    return payload


def get_map(game_id: str, state: Hashable) -> bytes:
    """The payload as JSON, built on the first use of a state of the game (see serving_cache.game_state)."""

    def build():
        with activity.timed(activity.TIMING_GALAXY_MAP, game_id):
            return json.dumps(build_payload(game_id), separators=(",", ":")).encode()

    return _MAPS.get_or_build((game_id, state), build)


# --------------------------------------------------------------------------- ownership resolver


def resolve_owner(own: List[tuple], current: Optional[int], t: float) -> Optional[int]:
    """The country key owning one system at day ``t``: its owner in the interval containing ``t``.

    ``own`` has the (start, end, key) of the system, sorted by start; ``current`` is its
    current country key. A start or end of 0 or null counts as open. The walk stops with
    "unclaimed" at the first interval that starts after ``t`` without containing it. After the last
    interval the system's current country applies."""
    if not own and current is None:
        return None
    for raw_start, raw_end, key in own:
        start = raw_start or float("-inf")
        end = raw_end or float("inf")
        if start <= t <= end:
            return key
        if raw_start is not None and raw_start > t:
            return None
    return current


def _owner_changes(own: List[tuple], current: Optional[int], shown: Set[int]) -> List[Optional[int]]:
    """Flat pairs of a day and the owner from that day on, see resolve_owner."""
    days = {0}
    for start, end, _key in own:
        days.update((start or 0, end + 1 if end else 0))
    changes: List[Optional[int]] = []
    for day in sorted(days):
        key = resolve_owner(own, current, day)
        if key not in shown:
            key = None
        if key != (changes[-1] if changes else None):
            changes += [day, key]
    return changes
