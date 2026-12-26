"""What the system panel of the galaxy map shows about one system: its stars, planets, starbases, stations and
megastructures, at any date.

``build_payload`` returns

* ``planets``: with the stars, moons and asteroids. ``x``, ``y`` are relative to the centre of the system, with the
  signs flipped like on the map; ``orbit`` is the radius around the star or, if there is a ``moonOf`` (an index in
  this list), around that planet. ``created`` and ``colonized`` are days or null. ``districts`` and ``buildings``
  are missing if the player does not know them. They and ``deposits`` are as of the latest date.
* ``objects``: starbases, stations and megastructures from the day ``start`` to before the day ``end`` (null if that is
  open). ``planet`` is the index of the planet that one orbits. ``modules`` and ``buildings`` are those of starbases.

Lists of things in it are pairs ``[name, count]``. Objects are left out if the player's intel on their owner does
not reveal them.
"""
import collections
import json
from typing import Any, Dict, Hashable, Iterable, List, Optional

from stellarisdashboard import datamodel, game_info, serving_cache, visibility
from stellarisdashboard.dashboard_app import galaxy_payload

_SYSTEMS = serving_cache.GameCache(200)  # (game ID, state, system ID) -> JSON document


def _count(names: Iterable[str]) -> List[list]:
    return [[name, count] for name, count in sorted(collections.Counter(names).items())]


def _add_up(things) -> List[list]:
    counts = collections.Counter()
    for thing in things:
        counts[thing.name] += thing.count
    return [[name, count] for name, count in sorted(counts.items()) if count > 0]


def _planet(planet: datamodel.Planet, index_by_id: Dict[int, int], known: frozenset) -> Dict[str, Any]:
    result = dict(
        id=planet.planet_id,
        name=planet.rendered_name,
        planetClass=planet.planet_class,
        className=game_info.lookup_id_name(planet.planet_class, remove_prefix="pc"),
        size=planet.planet_size,
        orbit=planet.orbit,
        x=-planet.coordinate_x,
        y=-planet.coordinate_y,
        moonOf=index_by_id.get(planet.moon_of),
        created=planet.created_date,
        colonized=planet.colonized_date if visibility.ECONOMY in known else None,
        deposits=_add_up(d for d in planet.deposits if d.is_resource_deposit),
    )
    if visibility.COLONY_DETAILS in known:
        result.update(districts=_add_up(planet.districts), buildings=_add_up(planet.buildings))
    return result


def _object(
    row: datamodel.SystemObject, index_by_db_id: Dict[int, int], known: Dict[int, frozenset], owners: Dict[int, str]
) -> Optional[Dict[str, Any]]:
    needed = visibility.MILITARY if row.kind == "starbase" else visibility.ECONOMY
    if needed not in known.get(row.country_id, ()):
        return None
    description = row.db_description.text
    result = dict(
        kind=row.kind,
        planet=index_by_db_id.get(row.planet_id),
        owner=owners[row.country_id],
        x=-row.coordinate_x,
        y=-row.coordinate_y,
        start=row.start_date_days,
        end=row.end_date_days,
    )
    if row.kind == "starbase":
        level, _focus, modules, buildings = description.split("|")
        result.update(
            level=level.removeprefix("starbase_level_"),
            name=galaxy_payload.starbase_name(level),
            modules=_count(game_info.lookup_id_name(m, loc_prefix="sm_") for m in modules.split(",") if m),
            buildings=_count(game_info.lookup_id_name(b, loc_prefix="sb_") for b in buildings.split(",") if b),
        )
    else:
        result.update(type=description, name=game_info.lookup_id_name(description))
    return result


def build_payload(game_id: str, system_id: int) -> Optional[Dict[str, Any]]:
    """The details of a system, see the top of this file. None if there is no such system."""
    with datamodel.get_db_session(game_id) as session:
        system = session.get(datamodel.System, system_id)
        if system is None:
            return None
        known = galaxy_payload.known_information(session)
        # those without a class are gone
        planets = sorted((p for p in system.planets if p.planet_class), key=lambda p: p.planet_id)
        objects = (
            session.query(datamodel.SystemObject)
            .filter_by(system_id=system_id)
            .order_by(datamodel.SystemObject.system_object_id)
            .all()
        )
        owners = {
            c.country_id: c.rendered_name
            for c in session.query(datamodel.Country).filter(
                datamodel.Country.country_id.in_({row.country_id for row in objects})
            )
        }
        index_by_id = {p.planet_id_in_game: i for i, p in enumerate(planets)}
        index_by_db_id = {p.planet_id: i for i, p in enumerate(planets)}
        if system.country_id is None:
            known_of_owner = visibility.EVERYTHING if datamodel.effective_show_everything(session) else frozenset()
        else:
            known_of_owner = known.get(system.country_id, frozenset())
        shown_objects = (_object(row, index_by_db_id, known, owners) for row in objects)
        return dict(
            planets=[_planet(p, index_by_id, known_of_owner) for p in planets],
            objects=[o for o in shown_objects if o is not None],
        )


def get_system(game_id: str, state: Hashable, system_id: int) -> bytes:
    """The payload as JSON, "null" if there is no such system."""

    def build():
        return json.dumps(build_payload(game_id, system_id), separators=(",", ":")).encode()

    return _SYSTEMS.get_or_build((game_id, state, system_id), build)
