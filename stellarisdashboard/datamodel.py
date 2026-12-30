import contextlib
import datetime
import enum
import itertools
import json
import logging
import os
import pathlib
import re
import sqlite3
import threading
import time
from typing import Dict, Iterable, Iterator, List, Optional, Set, Tuple, Union

import sqlalchemy
from sqlalchemy import Column, Integer, String, ForeignKey, Float, Boolean, Enum
from sqlalchemy.ext.declarative import declarative_base
from sqlalchemy.orm import relationship

import rust_parser
from stellarisdashboard import config, game_info, visibility
from stellarisdashboard.i18n import N_, gettext as _, pgettext

logger = logging.getLogger(__name__)


def join_comma(items: Iterable[str]) -> str:
    """Joins names into a list shown to the player, with the language's list separator."""
    # Translators: separates the items of a list of names, e.g. "A, B, C"
    return pgettext("list separator", ", ").join(items)


def join_and(items: Iterable[str]) -> str:
    """Joins names into a list ending in "and", e.g. "A, B and C"."""
    items = list(items)
    if len(items) < 2:
        return "".join(items)
    # Translators: the last item of a list of names, e.g. "A, B and C".
    # %(others)s is the comma-separated list of all other items ("A, B").
    return _("%(others)s and %(last)s", others=join_comma(items[:-1]), last=items[-1])


Base = declarative_base()
_ENGINES: Dict[str, sqlalchemy.Engine] = {}
_ENGINES_LOCK = threading.Lock()
_IS_OBSERVER_GAME = "is_observer_game"  # cached per session by is_observer_game
_KNOWN_LEADERS = "known_leader_ids"  # by known_leader_ids


class OutdatedDatabaseError(Exception):
    """The database was created by another version of the dashboard, see schema.py."""


def _connect(db_file: pathlib.Path) -> sqlite3.Connection:
    """Open an existing database for reading. Only the importer writes, in its own process."""
    # not mode=ro: the first reader of a database in WAL mode has to create the -shm file
    uri = f"{db_file.absolute().as_uri()}?mode=rw"
    connection = sqlite3.connect(uri, uri=True, timeout=30, check_same_thread=False)
    try:
        if connection.execute("PRAGMA user_version").fetchone()[0] != rust_parser.SCHEMA_VERSION:
            raise OutdatedDatabaseError(db_file)
        connection.execute("PRAGMA query_only = ON")
    except BaseException:
        connection.close()  # on Windows, an open file cannot be renamed or deleted
        raise
    return connection


def _get_engine(game_id: str) -> sqlalchemy.Engine:
    with _ENGINES_LOCK:
        if game_id not in _ENGINES:
            db_file = config.CONFIG.db_path / f"{game_id}.db"
            engine = sqlalchemy.create_engine(f"sqlite:///{db_file}", creator=lambda: _connect(db_file))

            @sqlalchemy.event.listens_for(engine, "checkin")
            def close_if_disposed(_connection, record):
                # dispose() leaves out the connections in use, which would stay open in the old pool
                if _ENGINES.get(game_id) is not engine:
                    record.invalidate()

            _ENGINES[game_id] = engine
        return _ENGINES[game_id]


def dispose_engines():
    """Close all databases, e.g. after the output folder changed; they are opened again on use."""
    with _ENGINES_LOCK:
        engines = list(_ENGINES.values())
        _ENGINES.clear()
    for engine in engines:
        engine.dispose()
    GAME_INDEX.reset()


def dispose_engine(game_id: str) -> None:
    """Close the database of a game; it is opened again on use."""
    with _ENGINES_LOCK:
        engine = _ENGINES.pop(game_id, None)
    if engine is not None:
        engine.dispose()
    GAME_INDEX.invalidate(game_id)


@contextlib.contextmanager
def get_db_session(game_id: str) -> Iterator[sqlalchemy.orm.Session]:
    """A session for reading the database of a game."""
    with sqlalchemy.orm.Session(_get_engine(game_id)) as session:
        yield session


def is_observer_game(session) -> bool:
    """True for pure Observer Mode games (no player country and no other-player MP countries)."""
    cached = session.info.get(_IS_OBSERVER_GAME)
    if cached is not None:
        return cached
    game = session.query(Game).first()
    if game is None or game.player_country_name != "Observer Mode":
        if game is not None:
            session.info[_IS_OBSERVER_GAME] = False
        return False
    has_any = session.query(Country.country_id).first() is not None
    if not has_any:
        return False
    has_any_player = (
        session.query(Country.country_id)
        .filter(sqlalchemy.or_(Country.is_player.is_(True), Country.is_other_player.is_(True)))
        .first()
        is not None
    )
    result = not has_any_player
    session.info[_IS_OBSERVER_GAME] = result
    return result


def effective_show_everything(session=None, country: Optional["Country"] = None) -> bool:
    """True when global show_everything is enabled or the game is a pure Observer Mode game.

    Never opens a nested DB session: uses the passed session or object_session(country),
    falling back to config.CONFIG.show_everything if neither is available.
    """
    if config.CONFIG.show_everything:
        return True
    if session is None and country is not None:
        session = sqlalchemy.orm.object_session(country)
    if session is not None:
        return is_observer_game(session)
    return False


def known_leader_ids(session) -> frozenset:
    """The leaders in the events that the player knows of. They know no other leaders of other empires."""
    known = session.info.get(_KNOWN_LEADERS)
    if known is None:
        query = session.query(HistoricalEvent.leader_id).filter(HistoricalEvent.event_is_known_to_player).distinct()
        known = session.info[_KNOWN_LEADERS] = frozenset(leader_id for leader_id, in query)
    return known


@enum.unique
class Attitude(enum.Enum):
    is_player = enum.auto()

    unknown = enum.auto()
    neutral = enum.auto()
    wary = enum.auto()
    receptive = enum.auto()
    cordial = enum.auto()
    friendly = enum.auto()
    protective = enum.auto()
    unfriendly = enum.auto()
    rival = enum.auto()
    hostile = enum.auto()
    domineering = enum.auto()
    threatened = enum.auto()
    overlord = enum.auto()
    loyal = enum.auto()
    disloyal = enum.auto()
    dismissive = enum.auto()
    patronizing = enum.auto()
    angry = enum.auto()
    arrogant = enum.auto()
    imperious = enum.auto()
    belligerent = enum.auto()
    custodial = enum.auto()
    enigmatic = enum.auto()
    berserk = enum.auto()

    other = enum.auto()

    def __str__(self):
        return self.name.capitalize()


@enum.unique
class CombatType(enum.Enum):
    ships = enum.auto()
    armies = enum.auto()

    other = enum.auto()

    def __str__(self):
        return self.name


@enum.unique
class WarOutcome(enum.Enum):
    in_progress = enum.auto()
    truce = enum.auto()
    resolution_unknown = enum.auto()
    attacker_victory = enum.auto()
    defender_victory = enum.auto()

    def __str__(self):
        labels = {
            "in_progress": pgettext("war outcome", "In Progress"),
            "truce": pgettext("war outcome", "Truce"),
            "resolution_unknown": pgettext("war outcome", "Resolution Unknown"),
            "attacker_victory": pgettext("war outcome", "Attacker Victory"),
            "defender_victory": pgettext("war outcome", "Defender Victory"),
        }
        return labels.get(self.name) or game_info.convert_id_to_name(self.name)


@enum.unique
class HistoricalEventScope(enum.IntEnum):
    galaxy = 100
    country = 80
    leader = 30
    system = 20
    all = 0


class HistoricalEventType(enum.Enum):
    # tied to a specific leader:
    ruled_empire = enum.auto()
    governed_sector = enum.auto()
    councilor = enum.auto()
    faction_leader = enum.auto()
    leader_recruited = enum.auto()
    leader_died = enum.auto()  # TODO
    level_up = enum.auto()
    fleet_command = enum.auto()
    gained_trait = enum.auto()
    lost_trait = enum.auto()
    # more further down (to preserve auto enum):
    # - leader_changed_ethic
    # - leader_left_country
    # - governed_planet

    # empire progress:
    researched_technology = enum.auto()
    tradition = enum.auto()
    ascension_perk = enum.auto()
    edict = enum.auto()
    expanded_to_system = enum.auto()
    agenda_preparation = enum.auto()
    agenda_launch = enum.auto()

    # Planets and sectors:
    colonization = enum.auto()
    discovered_new_system = enum.auto()
    habitat_ringworld_construction = enum.auto()
    megastructure_construction = enum.auto()
    sector_creation = enum.auto()
    capital_relocation = enum.auto()
    planetary_unrest = enum.auto()  # TODO
    terraforming = enum.auto()
    planet_destroyed = enum.auto()  # TODO

    # related to internal politics:
    new_faction = enum.auto()
    government_reform = enum.auto()
    empire_renamed = enum.auto()
    species_rights_reform = enum.auto()  # TODO
    new_policy = enum.auto()
    changed_policy = enum.auto()

    # Galactic community and council
    joined_galactic_community = enum.auto()
    joined_galactic_council = enum.auto()
    left_galactic_community = enum.auto()
    left_galactic_council = enum.auto()
    voted_for_resolution = enum.auto()  # TODO
    voted_against_resolution = enum.auto()  # TODO

    # diplomacy:
    first_contact = enum.auto()
    non_aggression_pact = enum.auto()
    defensive_pact = enum.auto()
    formed_federation = enum.auto()
    commercial_pact = enum.auto()
    research_agreement = enum.auto()
    migration_treaty = enum.auto()
    embassy = enum.auto()

    closed_borders = enum.auto()
    received_closed_borders = enum.auto()
    sent_rivalry = enum.auto()
    received_rivalry = enum.auto()

    # envoys
    envoy_community = enum.auto()
    envoy_federation = enum.auto()
    envoy_improving_relations = enum.auto()
    envoy_harming_relations = enum.auto()

    # war
    war = enum.auto()
    peace = enum.auto()
    fleet_combat = enum.auto()
    army_combat = enum.auto()
    conquered_system = enum.auto()
    lost_system = enum.auto()
    founded_with_system = enum.auto()

    # more leader events
    leader_changed_ethic = enum.auto()
    leader_left_country = enum.auto()
    governed_planet = enum.auto()

    # exploration and discoveries:
    discovered_anomaly = enum.auto()
    researched_anomaly = enum.auto()
    excavated_dig_site = enum.auto()
    explored_astral_rift = enum.auto()
    acquired_relic = enum.auto()
    destroyed_leviathan = enum.auto()
    first_contact_process = enum.auto()
    espionage_operation = enum.auto()  # span of an operation; its storyline has the outcome
    espionage_operation_chapter = enum.auto()  # description: "<operation type>|<chapter>"
    spy_network = enum.auto()  # span in which a country has infiltrated the target
    espionage_asset = enum.auto()  # span in which an asset serves; description: "<asset type>|<name>"
    intel_report = enum.auto()  # span in which the player's report is valid; description: "<category>|<level>"
    pre_ftl_age_change = enum.auto()
    first_contact_stage = enum.auto()
    founded_federation = enum.auto()
    joined_federation = enum.auto()
    left_federation = enum.auto()
    dissolved_federation = enum.auto()
    galactic_crisis = enum.auto()  # end-game crises, Great Khan, Voidworm Plague, Fallen Empire awakenings

    # diplomacy and politics state:
    galactic_resolution_passed = enum.auto()
    galactic_custodian = enum.auto()
    became_subject = enum.auto()
    country_destroyed = enum.auto()
    federation_president = enum.auto()
    federation_level_up = enum.auto()
    crisis_level_up = enum.auto()  # crisis path levels (Become the Crisis, Defender of the Galaxy, ...)
    federation_renamed = enum.auto()  # description: the old name; the federation holds the new one

    # situations and special projects:
    situation = enum.auto()  # span of a situation storyline; description: the situation type
    situation_stage = enum.auto()  # description: "<situation type>|<0-based stage>"
    special_project = enum.auto()  # span; description: the project key, plus "|<outcome>" once it ended

    def __str__(self):
        return self.name

    @property
    def scope(self):
        if self in {
            HistoricalEventType.ruled_empire,
            HistoricalEventType.habitat_ringworld_construction,
            HistoricalEventType.megastructure_construction,
            HistoricalEventType.new_faction,
            HistoricalEventType.government_reform,
            HistoricalEventType.empire_renamed,
            HistoricalEventType.pre_ftl_age_change,
            HistoricalEventType.species_rights_reform,
            HistoricalEventType.first_contact,
            HistoricalEventType.non_aggression_pact,
            HistoricalEventType.defensive_pact,
            HistoricalEventType.formed_federation,
            HistoricalEventType.founded_federation,
            HistoricalEventType.joined_federation,
            HistoricalEventType.left_federation,
            HistoricalEventType.dissolved_federation,
            HistoricalEventType.migration_treaty,
            HistoricalEventType.research_agreement,
            HistoricalEventType.commercial_pact,
            HistoricalEventType.closed_borders,
            HistoricalEventType.received_closed_borders,
            HistoricalEventType.sent_rivalry,
            HistoricalEventType.received_rivalry,
            HistoricalEventType.joined_galactic_community,
            HistoricalEventType.joined_galactic_council,
            HistoricalEventType.left_galactic_community,
            HistoricalEventType.left_galactic_council,
            HistoricalEventType.war,
            HistoricalEventType.peace,
            HistoricalEventType.terraforming,
            HistoricalEventType.planet_destroyed,
            HistoricalEventType.envoy_community,
            HistoricalEventType.envoy_federation,
            HistoricalEventType.envoy_improving_relations,
            HistoricalEventType.envoy_harming_relations,
            HistoricalEventType.embassy,
            HistoricalEventType.galactic_crisis,
            HistoricalEventType.galactic_resolution_passed,
            HistoricalEventType.galactic_custodian,
            HistoricalEventType.became_subject,
            HistoricalEventType.country_destroyed,
            HistoricalEventType.federation_president,
            HistoricalEventType.federation_level_up,
            HistoricalEventType.federation_renamed,
        }:
            return HistoricalEventScope.galaxy
        elif self in {
            HistoricalEventType.discovered_new_system,
            HistoricalEventType.colonization,
            HistoricalEventType.fleet_command,
            HistoricalEventType.expanded_to_system,
            HistoricalEventType.capital_relocation,
            HistoricalEventType.sector_creation,
            HistoricalEventType.planetary_unrest,
            HistoricalEventType.governed_sector,
            HistoricalEventType.governed_planet,
            HistoricalEventType.councilor,
            HistoricalEventType.faction_leader,
            HistoricalEventType.leader_recruited,
            HistoricalEventType.leader_left_country,
            HistoricalEventType.leader_died,
            HistoricalEventType.researched_technology,
            HistoricalEventType.tradition,
            HistoricalEventType.ascension_perk,
            HistoricalEventType.edict,
            HistoricalEventType.conquered_system,
            HistoricalEventType.lost_system,
            HistoricalEventType.founded_with_system,
            HistoricalEventType.discovered_anomaly,
            HistoricalEventType.researched_anomaly,
            HistoricalEventType.excavated_dig_site,
            HistoricalEventType.explored_astral_rift,
            HistoricalEventType.acquired_relic,
            HistoricalEventType.destroyed_leviathan,
            HistoricalEventType.first_contact_process,
            HistoricalEventType.espionage_operation,
            HistoricalEventType.espionage_operation_chapter,
            HistoricalEventType.spy_network,
            HistoricalEventType.espionage_asset,
            HistoricalEventType.intel_report,
            HistoricalEventType.first_contact_stage,
            HistoricalEventType.crisis_level_up,
            HistoricalEventType.situation,
            HistoricalEventType.situation_stage,
            HistoricalEventType.special_project,
        }:
            return HistoricalEventScope.country
        elif self in {
            HistoricalEventType.level_up,
            HistoricalEventType.leader_changed_ethic,
        }:
            return HistoricalEventScope.leader
        elif self in {
            HistoricalEventType.fleet_combat,
            HistoricalEventType.army_combat,
        }:
            return HistoricalEventScope.system
        return HistoricalEventScope.all


ENVOY_EVENT_TYPES = frozenset(
    {
        HistoricalEventType.envoy_community,
        HistoricalEventType.envoy_federation,
        HistoricalEventType.envoy_improving_relations,
        HistoricalEventType.envoy_harming_relations,
    }
)

def date_to_days(date_str: str) -> int:
    """Converts a date given in-game ("2200.03.01") to an integer counting the days passed since
    2200.01.01.

    :param date_str: Date in YYYY.MM.DD format
    :return: Days passed since 2200.01.01
    """
    y, m, d = map(int, date_str.split("."))
    return (y - 2200) * 360 + (m - 1) * 30 + d - 1


def days_to_date(days: float) -> str:
    """Converts an integer counting the days passed in-game since 2200.01.01 to a readable date in YYYY.MM.DD format
    (In Stellaris, there are 12 months with 30 days each)

    :param days: Days passed since 2200.01.01
    :return: Date in YYYY.MM.DD format
    """
    days = int(days)
    year_offset = days // 360
    year = 2200 + year_offset
    days -= 360 * year_offset
    month_offset = days // 30
    month = 1 + month_offset
    day = days - 30 * month_offset + 1
    return f"{year:04}.{month:02}.{day:02}"


class GameIndex:
    """The games in the database folder, the most recently written first, with some basic info about each.

    A game is read again once its .db or .db-wal file changed, which also notices imports by other processes.
    The files are checked at most every _SCAN_INTERVAL seconds, because a page asks several times, and right
    after invalidate().

    Databases that were created by another version of the dashboard are left out."""

    _SCAN_INTERVAL = 0.25
    _RETRY_INTERVAL = 10.0  # for databases that cannot be read

    def __init__(self):
        # held while databases are read, so that simultaneous requests read them once
        self._lock = threading.Lock()
        self.reset()

    def reset(self) -> None:
        with self._lock:
            self._folder: Optional[pathlib.Path] = None
            self._next_scan = float("-inf")
            self._games: Dict[str, Optional[Dict[str, str]]] = {}  # game ID -> info, None if there is none
            self._versions: Dict[str, tuple] = {}  # game ID -> the file stats that its info belongs to
            self._retry_at: Dict[str, float] = {}
            self._outdated: Set[str] = set()

    def invalidate(self, game_id: Optional[str] = None) -> None:
        """Read the game (or all games) again on the next access, whatever the files look like."""
        with self._lock:
            for stale in [game_id] if game_id is not None else list(self._versions):
                self._versions.pop(stale, None)
            self._next_scan = float("-inf")

    def available_games(self) -> Dict[str, Dict[str, str]]:
        with self._lock:
            self._refresh()
            return {game_id: info for game_id, info in self._games.items() if info is not None}

    def outdated_games(self) -> List[str]:
        with self._lock:
            self._refresh()
            return sorted(self._outdated)

    def _refresh(self) -> None:
        now = time.monotonic()
        folder = config.CONFIG.db_path
        if folder != self._folder:
            self._folder, self._games, self._versions, self._retry_at = folder, {}, {}, {}
            self._outdated = set()
        elif now < self._next_scan:
            return
        versions = self._scan(folder)
        self._outdated &= versions.keys()
        games = {}
        for game_id, version in versions.items():
            if game_id in self._games:
                games[game_id] = self._games[game_id]
            if self._versions.get(game_id) == version and now < self._retry_at.get(game_id, float("inf")):
                continue
            self._retry_at.pop(game_id, None)
            self._outdated.discard(game_id)
            try:
                games[game_id] = self._read_game(game_id)
            except OutdatedDatabaseError:
                games.pop(game_id, None)
                self._outdated.add(game_id)
                logger.warning(
                    f"The database of game {game_id} was created by another version of the dashboard "
                    f"and is not shown. Import the saves of the game again to see it."
                )
            except Exception:
                games.setdefault(game_id, None)
                logger.exception(f"Could not read the database of game {game_id}")
                self._retry_at[game_id] = now + self._RETRY_INTERVAL
        self._games, self._versions = games, versions
        self._next_scan = time.monotonic() + self._SCAN_INTERVAL

    @staticmethod
    def _scan(folder: pathlib.Path) -> Dict[str, tuple]:
        """game ID -> the stats of its database files, the most recently written first."""
        versions = {}
        for db_file in folder.glob("*.db"):
            try:
                db = db_file.stat()
            except OSError:
                continue  # deleted meanwhile
            if db.st_size == 0:
                continue  # the importer is just creating it
            try:
                wal = os.stat(f"{db_file}-wal")
                wal_version = (wal.st_mtime_ns, wal.st_size) if wal.st_size else None
            except OSError:
                wal_version = None
            versions[db_file.stem] = (db.st_mtime_ns, db.st_size, wal_version)
        return dict(sorted(versions.items(), key=lambda v: v[1][0], reverse=True))

    @staticmethod
    def _read_game(game_id: str) -> Optional[Dict[str, str]]:
        """The info about a game, None if nothing was imported yet."""
        with get_db_session(game_id) as session:
            row = session.query(
                Game,
                sqlalchemy.select(sqlalchemy.func.max(GameState.date)).scalar_subquery(),
                sqlalchemy.select(sqlalchemy.func.count(GameState.gamestate_id)).scalar_subquery(),
            ).first()
            if row is None or row[1] is None:
                return None
            game, latest_date, num_saves = row
            return dict(
                game_id=game_id,
                game_date=days_to_date(latest_date),
                num_saves=num_saves,
                country_name=game_info.render_name(game.player_country_name),
                difficulty=game.difficulty,
                galaxy=game.galaxy,
                last_updated=game.last_updated,
            )


GAME_INDEX = GameIndex()


def invalidate_game(game_id: str) -> None:
    """Make the next access read this game's database again, e.g. after a save was imported."""
    GAME_INDEX.invalidate(game_id)


def get_outdated_games() -> List[str]:
    """The IDs of the games whose database was created by another version of the dashboard."""
    return GAME_INDEX.outdated_games()


def get_available_games_dict() -> Dict[str, Dict[str, str]]:
    """Returns a dictionary mapping game id to some basic info about the game, newest database first."""
    return GAME_INDEX.available_games()


class Game(Base):
    """Root object representing an entire game."""

    __tablename__ = "game"
    game_id = Column(Integer, primary_key=True)
    game_name = Column(String(50))

    player_country_name = Column(String(100))
    db_galaxy_template = Column(String(100))
    db_galaxy_shape = Column(String(100))
    db_difficulty = Column(String(100))

    db_last_updated = Column(sqlalchemy.DateTime, default=None)

    systems = relationship(
        "System", back_populates="game", cascade="all,delete,delete-orphan"
    )
    countries = relationship(
        "Country", back_populates="game", cascade="all,delete,delete-orphan"
    )
    species = relationship(
        "Species", back_populates="game", cascade="all,delete,delete-orphan"
    )
    game_states = relationship(
        "GameState", back_populates="game", cascade="all,delete,delete-orphan"
    )
    wars = relationship(
        "War", back_populates="game", cascade="all,delete,delete-orphan"
    )
    leaders = relationship(
        "Leader", back_populates="game", cascade="all,delete,delete-orphan"
    )

    @property
    def galaxy(self):
        return f"{self.galaxy_template} · {self.galaxy_shape}"

    @property
    def galaxy_template(self):
        return game_info.lookup_key(self.db_galaxy_template)

    @property
    def galaxy_shape(self):
        return game_info.lookup_key(self.db_galaxy_shape)

    @property
    def difficulty(self):
        key = self.db_difficulty
        return game_info.lookup_key_if_known(f"DIFFICULTY_{key.upper()}") or game_info.lookup_key(key)

    @property
    def last_updated(self):
        """The time of the last import in local time, the database has it in UTC."""
        return f"{self.db_last_updated.replace(tzinfo=datetime.timezone.utc).astimezone():%Y.%m.%d %H:%M}"


class SharedDescription(Base):
    """Represents short descriptions like technology names that are likely to occur many times for various empires."""

    __tablename__ = "shared_description"
    description_id = Column(Integer, primary_key=True)

    text = Column(String(500), index=True)


class System(Base):
    """Represents a single star system/galactic_object."""

    __tablename__ = "system"
    system_id = Column(Integer, primary_key=True)
    game_id = Column(ForeignKey(Game.game_id))
    country_id = Column(ForeignKey("country.country_id"), index=True)

    name = Column(String(80))
    system_id_in_game = Column(Integer, index=True)
    star_class = Column(String(20))

    coordinate_x = Column(Float)
    coordinate_y = Column(Float)

    game = relationship("Game", back_populates="systems")
    country = relationship("Country", back_populates="systems")
    ownership_history = relationship(
        "SystemOwnership", back_populates="system", cascade="all,delete,delete-orphan"
    )
    planets = relationship(
        "Planet", back_populates="system", cascade="all,delete,delete-orphan"
    )

    # this could probably be done better....
    hyperlanes_one = relationship(
        "HyperLane", foreign_keys=lambda: [HyperLane.system_one_id]
    )
    hyperlanes_two = relationship(
        "HyperLane", foreign_keys=lambda: [HyperLane.system_two_id]
    )

    bypasses = relationship("Bypass", cascade="all,delete,delete-orphan")

    historical_events = relationship(
        "HistoricalEvent", back_populates="system", cascade="all,delete,delete-orphan"
    )

    @property
    def neighbors(self):
        for hl in self.hyperlanes_one:
            yield hl.system_two
        for hl in self.hyperlanes_two:
            yield hl.system_one

    @property
    def rendered_name(self):
        rendered = game_info.render_name(self.name)
        return rendered

    def __str__(self):
        return f'System "{self.name}" @ {self.coordinate_x}, {self.coordinate_y}'


class Nebula(Base):
    """A nebula on the galaxy map. Its coordinates are like those of systems."""

    __tablename__ = "nebula"
    nebula_id = Column(Integer, primary_key=True)
    game_id = Column(ForeignKey(Game.game_id))

    name = Column(String(80))
    coordinate_x = Column(Float)
    coordinate_y = Column(Float)
    radius = Column(Float)


class SystemOwnership(Base):
    """Represent the timespan during which some empire owned a given system."""

    __tablename__ = "system_ownership"
    system_ownership_id = Column(Integer, primary_key=True)

    system_id = Column(ForeignKey(System.system_id), index=True)
    owner_country_id = Column(ForeignKey("country.country_id"))

    start_date_days = Column(Integer, index=True)
    end_date_days = Column(Integer, index=True)

    system = relationship("System", back_populates="ownership_history")
    country = relationship("Country")

    def __str__(self):
        return f"SystemOwnership of {self.system_name}: {self.start_date_days} - {self.end_date_days} -- {self.country_name}"

    @property
    def country_name(self):
        return self.country.country_name

    @property
    def system_name(self):
        return self.system.name


class HyperLane(Base):
    """
    Represent hyperlane connections between systems. While the HyperLane is
    represented as a directed edge, it should be interpreted as undirected.
    """

    __tablename__ = "hyperlane"
    hyperlane_id = Column(Integer, primary_key=True)

    system_one_id = Column(ForeignKey(System.system_id))
    system_two_id = Column(ForeignKey(System.system_id))

    system_one = relationship(
        "System",
        back_populates="hyperlanes_one",
        foreign_keys=[system_one_id],
    )
    system_two = relationship(
        "System",
        back_populates="hyperlanes_two",
        foreign_keys=[system_two_id],
    )


class Bypass(Base):
    """
    Represent bypasses.
    """

    __tablename__ = "bypass"
    bypass_id = Column(Integer, primary_key=True)

    system_id = Column(ForeignKey(System.system_id), nullable=False, index=True)
    bypass_type_description_id = Column(
        ForeignKey(SharedDescription.description_id), nullable=False
    )

    network_id = Column(Integer, nullable=False, index=True)
    is_active = Column(Boolean, nullable=False)

    system = relationship(System, back_populates="bypasses", foreign_keys=[system_id])
    db_description = relationship(SharedDescription)

    @property
    def name(self):
        bypass_type = game_info.lookup_id_name(self.db_description.text)
        name = f"{self.system.rendered_name} {bypass_type}"
        if self.is_active:
            return name
        # Translators: a bypass (wormhole, gateway, ...) that is not working; %(bypass)s is its name
        return _("%(bypass)s (inactive)", bypass=name)


class GameState(Base):
    """Represents the state of the game at a specific moment."""

    __tablename__ = "gamestate"
    gamestate_id = Column(Integer, primary_key=True)
    game_id = Column(ForeignKey(Game.game_id))
    date = Column(Integer, index=True, nullable=False)  # Days since 2200.1.1

    game = relationship("Game", back_populates="game_states")
    country_data = relationship(
        "CountryData", back_populates="game_state", cascade="all,delete,delete-orphan"
    )
    galactic_market_resources = relationship(
        "GalacticMarketResource",
        back_populates="game_state",
        cascade="all,delete,delete-orphan",
    )

    def __str__(self):
        return f"Gamestate of {self.game.game_name} @ {days_to_date(self.date)}"


class SaveImport(Base):
    """
    An import of a save file into this database, for the Activity page: one that added or replaced a gamestate,
    or that failed. Written by the importer together with the gamestate.
    """

    __tablename__ = "save_import"
    save_import_id = Column(Integer, primary_key=True)  # in the order of the imports
    finished_at = Column(Float, nullable=False)  # Unix time
    save_path = Column(String, nullable=False)
    date = Column(Integer)  # of the gamestate, None if it could not be read
    save_size = Column(Integer)  # bytes
    db_size = Column(Integer)  # bytes of this database after the import
    parse_seconds = Column(Float, nullable=False)
    import_seconds = Column(Float, nullable=False)
    failed_stage = Column(String(20))  # save_copies.STAGE_*, None if it was imported
    error = Column(String)

    @property
    def save_name(self) -> str:
        return pathlib.PurePath(self.save_path).name

    @property
    def game_date(self) -> Optional[str]:
        return days_to_date(self.date) if self.date is not None else None

    @property
    def total_seconds(self) -> float:
        return self.parse_seconds + self.import_seconds


class Country(Base):
    __tablename__ = "country"
    country_id = Column(Integer, primary_key=True)
    game_id = Column(ForeignKey(Game.game_id))
    capital_planet_id = Column(ForeignKey("planet.planet_id", use_alter=True))

    ruler_id = Column(ForeignKey("leader.leader_id", use_alter=True))

    is_player = Column(Boolean)
    is_other_player = Column(Boolean)
    country_name = Column(String(80))
    country_id_in_game = Column(Integer)
    first_player_contact_date = Column(Integer)
    country_type = Column(String(50))
    primary_color = Column(String(80))
    secondary_color = Column(String(80))
    origin = Column(String(80))
    pre_ftl_age = Column(String(40))  # technology age of primitive countries, e.g. "steam_age"
    crisis_level = Column(Integer)  # number of crisis levels reached in the latest save; None until seen

    # Not persisted: set by CountryProcessor for countries first seen in the current gamestate
    founded_in_gamestate = False

    game = relationship("Game", back_populates="countries")
    capital = relationship("Planet", foreign_keys=[capital_planet_id], post_update=True)

    ruler = relationship("Leader", foreign_keys=[ruler_id])

    governments = relationship(
        "Government", back_populates="country", cascade="all,delete,delete-orphan"
    )
    country_data = relationship(
        "CountryData",
        back_populates="country",
        cascade="all,delete,delete-orphan",
        order_by="CountryData.date",
    )
    political_factions = relationship(
        "PoliticalFaction", back_populates="country", cascade="all,delete,delete-orphan"
    )
    war_participation = relationship(
        "WarParticipant",
        back_populates="country",
        cascade="all,delete,delete-orphan",
        foreign_keys=lambda: [WarParticipant.country_id],
    )
    systems = relationship(System, back_populates="country")
    leaders = relationship(
        "Leader",
        back_populates="country",
        cascade="all,delete,delete-orphan",
        foreign_keys=lambda: [Leader.country_id],
    )

    traditions = relationship("Tradition", cascade="all,delete,delete-orphan")
    ascension_perks = relationship("AscensionPerk", cascade="all,delete,delete-orphan")
    technologies = relationship("Technology", cascade="all,delete,delete-orphan")

    council_agendas = relationship(
        "CouncilAgenda", back_populates="country", cascade="all,delete,delete-orphan"
    )
    policies = relationship("Policy", foreign_keys=lambda: [Policy.country_id])

    historical_events = relationship(
        "HistoricalEvent",
        back_populates="country",
        foreign_keys=lambda: [HistoricalEvent.country_id],
        cascade="all,delete,delete-orphan",
    )

    outgoing_relations = relationship(
        "DiplomaticRelation", foreign_keys=lambda: [DiplomaticRelation.country_id]
    )
    incoming_relations = relationship(
        "DiplomaticRelation",
        foreign_keys=lambda: [DiplomaticRelation.target_country_id],
    )

    @property
    def rendered_name(self):
        # the ID tells apart countries with the same name
        if self.is_unknown_empire():
            # Translators: stands for the name of an empire that the player has not met
            return _("Unknown empire")
        return f"{game_info.render_name_or_prettify(self.country_name)} ({self.country_id_in_game})"

    @property
    def rendered_type(self) -> str:
        if self.country_type == "default":
            # Translators: the type of a regular country, as opposed to e.g. "Fallen Empire" or "Primitive"
            return pgettext("country type", "Empire")
        if self.country_type == "enclave":
            return pgettext("country type", "Enclave")
        if self.country_type.startswith("guardian_"):
            # Translators: the type of a "country" that is a powerful space creature or station (a leviathan)
            return pgettext("country type", "Guardian")
        key = {
            "primal_mind": "NAME_Primal_Mind",
            "voidworms": "voidworms_plural",
            "mindwarden_enclave": "gov_mindwarden_enclave",
        }.get(self.country_type)
        return key and game_info.lookup_key_if_known(key) or game_info.lookup_id_name(self.country_type)

    def get_government_for_date(self, date_in_days) -> "Government":
        # could be slow, but fine for now
        for gov in self.governments:
            if gov.start_date_days <= date_in_days <= gov.end_date_days:
                return gov

    def get_current_government(self) -> Union["Government", None]:
        if not self.governments:
            return None
        return max(self.governments, key=lambda gov: gov.end_date_days)

    def is_real_country(self):
        return self.country_type in game_info.real_country_types()

    def is_crisis_country(self):
        return self.country_type in game_info.crisis_country_types()

    def is_hidden_country(self) -> bool:
        return visibility.is_hidden_country(
            self.is_player, self.is_other_player, self.first_player_contact_date,
            effective_show_everything(country=self), config.CONFIG.hide_other_players,
        )

    def is_unknown_empire(self) -> bool:
        return visibility.is_unknown_empire(
            self.is_real_country(), self.is_player, self.first_player_contact_date,
            effective_show_everything(country=self),
        )

    def revealed(self) -> frozenset:
        """What the player sees of the country's data at present, see visibility.py."""
        if self.is_hidden_country():
            return frozenset()
        if visibility.is_fully_visible(
            self.is_player, self.is_hidden_country(), effective_show_everything(country=self)
        ):
            return visibility.EVERYTHING
        row = (
            sqlalchemy.orm.object_session(self).query(*INTEL_COLUMNS).filter(CountryData.country_id == self.country_id)
            .order_by(CountryData.date.desc()).first()
        )
        return visibility.revealed(*row) if row is not None else frozenset()

    def diplo_relation_details(self):
        countries_by_relation = {}
        for relation in self.outgoing_relations:
            for key in relation.active_relations():
                if key not in countries_by_relation:
                    countries_by_relation[key] = []
                countries_by_relation[key].append(relation.target)
        return countries_by_relation


class Tradition(Base):
    __tablename__ = "tradition"
    tradition_id = Column(Integer, primary_key=True)
    country_id = Column(ForeignKey(Country.country_id), index=True)
    tradition_name_id = Column(ForeignKey(SharedDescription.description_id))

    db_description = relationship("SharedDescription")
    country = relationship("Country", back_populates="traditions")

    @property
    def name(self):
        return game_info.convert_id_to_name(self.db_description.text)


class AscensionPerk(Base):
    __tablename__ = "ascension_perk"
    tradition_id = Column(Integer, primary_key=True)
    country_id = Column(ForeignKey(Country.country_id), index=True)
    perk_name_id = Column(ForeignKey(SharedDescription.description_id))

    db_description = relationship("SharedDescription")
    country = relationship("Country", back_populates="ascension_perks")

    @property
    def name(self):
        return game_info.convert_id_to_name(self.db_description.text)


class Technology(Base):
    __tablename__ = "technology"
    technology_id = Column(Integer, primary_key=True)

    country_id = Column(ForeignKey(Country.country_id), index=True)
    technology_name_id = Column(ForeignKey(SharedDescription.description_id))
    is_completed = Column(Boolean, index=True, default=False)

    db_description = relationship("SharedDescription")
    country = relationship("Country", back_populates="technologies")

    @property
    def name(self):
        return game_info.convert_id_to_name(self.db_description.text)


class Government(Base):
    """
    Representation of a country's government, as specified by the country name,
    the government type (flavor text, e.g. "executive committee"), the governing
    authority (e.g. "Democracy"), the date range, as well as the governing ethics
    and civics.
    """

    __tablename__ = "government"
    gov_id = Column(Integer, primary_key=True)

    country_id = Column(ForeignKey(Country.country_id), index=True)

    start_date_days = Column(Integer, index=True)
    end_date_days = Column(Integer)

    gov_name = Column(String(100))
    gov_type = Column(String(80))
    personality = Column(String(80))
    authority = Column(String(80))

    ethics_1 = Column(String(80))
    ethics_2 = Column(String(80))
    ethics_3 = Column(String(80))
    ethics_4 = Column(String(80))
    ethics_5 = Column(String(80))

    civic_1 = Column(String(80))
    civic_2 = Column(String(80))
    civic_3 = Column(String(80))
    civic_4 = Column(String(80))
    civic_5 = Column(String(80))
    civic_6 = Column(String(80))
    civic_7 = Column(String(80))
    civic_8 = Column(String(80))

    country = relationship("Country", back_populates="governments")

    # one entry per civic_N column above
    CIVIC_COLUMNS = tuple(f"civic_{i}" for i in range(1, 9))

    @property
    def civics(self):
        return {getattr(self, column) for column in self.CIVIC_COLUMNS} - {None}

    @property
    def ethics(self):
        civics = {
            self.ethics_1,
            self.ethics_2,
            self.ethics_3,
            self.ethics_4,
            self.ethics_5,
        }
        return civics - {None}

    def get_reform_description_lines(self, old_gov: "Government") -> List[str]:
        """One sentence per kind of change from the old government to this one."""
        lines = []

        if old_gov.gov_type != self.gov_type:
            lines.append(
                # Translators: %(old)s and %(new)s are government types
                _(
                    'Type changed from "%(old)s" to "%(new)s".',
                    old=game_info.lookup_id_name(old_gov.gov_type, remove_prefix="gov"),
                    new=game_info.lookup_id_name(self.gov_type, remove_prefix="gov"),
                )
            )

        if old_gov.authority != self.authority:
            lines.append(
                # Translators: %(old)s and %(new)s are authorities, e.g. "Democratic"
                _(
                    "Authority changed from %(old)s to %(new)s.",
                    old=game_info.lookup_id_name(old_gov.authority, remove_prefix="auth"),
                    new=game_info.lookup_id_name(self.authority, remove_prefix="auth"),
                )
            )

        def names(ids, prefix):
            return join_comma(
                sorted(game_info.lookup_id_name(i, remove_prefix=prefix) for i in ids)
            )

        removed_civics = old_gov.civics - self.civics
        if removed_civics:
            # Translators: %(civics)s is a comma-separated list of civics
            lines.append(_("Removed civics %(civics)s.", civics=names(removed_civics, "civic")))
        new_civics = self.civics - old_gov.civics
        if new_civics:
            # Translators: %(civics)s is a comma-separated list of civics
            lines.append(_("Adopted civics %(civics)s.", civics=names(new_civics, "civic")))
        removed_ethics = old_gov.ethics - self.ethics
        if removed_ethics:
            # Translators: %(ethics)s is a comma-separated list of ethics
            lines.append(_("Abandoned ethics %(ethics)s.", ethics=names(removed_ethics, "ethic")))
        new_ethics = self.ethics - old_gov.ethics
        if new_ethics:
            # Translators: %(ethics)s is a comma-separated list of ethics
            lines.append(_("Embraced ethics %(ethics)s.", ethics=names(new_ethics, "ethic")))
        return lines

    def __str__(self):
        return f"{self.authority} {self.gov_type} {self.civics} {self.ethics}"


class Policy(Base):
    __tablename__ = "policy"

    policy_id = Column(Integer, primary_key=True)
    country_id = Column(ForeignKey(Country.country_id), nullable=False, index=True)

    policy_date = Column(Integer)
    is_active = Column(Boolean)

    policy_name_id = Column(ForeignKey(SharedDescription.description_id), index=True)
    selected_id = Column(ForeignKey(SharedDescription.description_id), index=True)

    country_model = relationship(
        Country,
        back_populates="policies",
        foreign_keys=[country_id],
    )

    policy_name = relationship(SharedDescription, foreign_keys=[policy_name_id])
    selected = relationship(SharedDescription, foreign_keys=[selected_id])


class CouncilAgenda(Base):
    __tablename__ = "council_agenda"

    agenda_id = Column(Integer, primary_key=True)
    country_id = Column(ForeignKey(Country.country_id), nullable=False, index=True)

    start_date = Column(Integer)
    launch_date = Column(Integer)
    cooldown_date = Column(Integer)

    is_resolved = Column(Boolean)

    name_id = Column(ForeignKey(SharedDescription.description_id), index=True)

    country = relationship(
        Country, foreign_keys=[country_id], back_populates="council_agendas"
    )
    db_name = relationship(SharedDescription, foreign_keys=[name_id])

    @property
    def rendered_name(self) -> str:
        return game_info.lookup_key(f"council_agenda_{self.db_name.text}_name")


class DiplomaticRelation(Base):
    __tablename__ = "diplomatic_relation"

    diplo_relation_id = Column(Integer, primary_key=True)

    country_id = Column(ForeignKey(Country.country_id), nullable=False, index=True)
    target_country_id = Column(
        ForeignKey(Country.country_id), nullable=False, index=True
    )

    rivalry = Column(Boolean, default=False)
    defensive_pact = Column(Boolean, default=False)
    federation = Column(Boolean, default=False)
    non_aggression_pact = Column(Boolean, default=False)
    closed_borders = Column(Boolean, default=False)
    communications = Column(Boolean, default=False)
    migration_treaty = Column(Boolean, default=False)
    commercial_pact = Column(Boolean, default=False)
    neighbor = Column(Boolean, default=False)
    research_agreement = Column(Boolean, default=False)
    embassy = Column(Boolean, default=False)

    owner = relationship(
        Country,
        back_populates="outgoing_relations",
        foreign_keys=[country_id],
    )
    target = relationship(
        Country,
        back_populates="incoming_relations",
        foreign_keys=[target_country_id],
    )

    _dict_key_attr_mapping = dict(
        rivalries="rivalry",
        defensive_pacts="defensive_pact",
        federations="federation",
        non_aggression_pacts="non_aggression_pact",
        closed_borders="closed_borders",
        communications="communications",
        migration_treaties="migration_treaty",
        commercial_pacts="commercial_pact",
        neighbors="neighbor",
        research_agreements="research_agreement",
        embassies="embassy",
    )

    def is_active(self, key: str) -> bool:
        if key in self._dict_key_attr_mapping:
            return getattr(self, self._dict_key_attr_mapping[key])
        else:
            logger.warning(f"Queried unknown diplo relation key {key}")
            return False

    def active_relations(self) -> Iterable[str]:
        for key in self._dict_key_attr_mapping:
            if self.is_active(key):
                yield key


class CountryData(Base):
    """Representation of the state of a single country at a specific time."""

    __tablename__ = "country_data"
    # (country_id, date) serves the Overview's latest-date and chart queries; the single-column
    # ix_country_data_country_id stays for the other queries. Mirrored in the Rust importer's schema.
    __table_args__ = (sqlalchemy.Index("ix_country_data_country_id_date", "country_id", "date"),)
    country_data_id = Column(Integer, primary_key=True)
    country_id = Column(ForeignKey(Country.country_id), index=True)
    game_state_id = Column(ForeignKey(GameState.gamestate_id), index=True)

    date = Column(Integer, index=True, nullable=False)

    victory_rank = Column(Integer)
    victory_score = Column(Float)
    economy_power = Column(Float)
    tech_power = Column(Float)

    military_power = Column(Float)
    fleet_size = Column(Float)
    empire_size = Column(Float)
    empire_cohesion = Column(Float)

    tech_count = Column(Integer)
    owned_planets = Column(Integer)
    controlled_systems = Column(Integer)

    net_energy = Column(Float, nullable=False, default=0.0)
    net_minerals = Column(Float, nullable=False, default=0.0)
    net_alloys = Column(Float, nullable=False, default=0.0)
    net_consumer_goods = Column(Float, nullable=False, default=0.0)
    net_food = Column(Float, nullable=False, default=0.0)
    net_unity = Column(Float, nullable=False, default=0.0)
    net_influence = Column(Float, nullable=False, default=0.0)
    net_physics_research = Column(Float, nullable=False, default=0.0)
    net_society_research = Column(Float, nullable=False, default=0.0)
    net_engineering_research = Column(Float, nullable=False, default=0.0)
    net_trade = Column(Float, nullable=False, default=0.0)
    net_biomass = Column(Float, nullable=False, default=0.0)

    ship_count_frigate = Column(Integer, nullable=False, default=0)
    ship_count_corvette = Column(Integer, default=0)
    ship_count_destroyer = Column(Integer, default=0)
    ship_count_cruiser = Column(Integer, default=0)
    ship_count_battleship = Column(Integer, default=0)
    ship_count_titan = Column(Integer, default=0)
    ship_count_colossus = Column(Integer, default=0)

    # Diplomacy towards player
    attitude_towards_player = Column(Enum(Attitude))
    has_embassy_with_player = Column(Boolean)
    has_research_agreement_with_player = Column(Boolean)
    has_sensor_link_with_player = Column(Boolean)
    has_rivalry_with_player = Column(Boolean)
    has_defensive_pact_with_player = Column(Boolean)
    has_migration_treaty_with_player = Column(Boolean)
    has_federation_with_player = Column(Boolean)
    has_non_aggression_pact_with_player = Column(Boolean)
    has_closed_borders_with_player = Column(Boolean)
    has_communications_with_player = Column(Boolean)
    has_commercial_pact_with_player = Column(Boolean)
    is_player_neighbor = Column(Boolean)
    is_subject_of_player = Column(Boolean)

    # What the player knows of the country: the intel (0 to 100, None without contact or a player), and per category the
    # level (visibility.NONE to FULL) that follows from it and from the reports that are valid on the date
    intel = Column(Float)
    government_intel = Column(Integer, nullable=False, default=0)
    diplomacy_intel = Column(Integer, nullable=False, default=0)
    economy_intel = Column(Integer, nullable=False, default=0)
    technology_intel = Column(Integer, nullable=False, default=0)
    military_intel = Column(Integer, nullable=False, default=0)
    infiltration = Column(Integer)  # level of the player's spy network in the country, None without one

    has_galactic_market_access = Column(Boolean, default=False)

    country = relationship("Country", back_populates="country_data")
    game_state = relationship("GameState", back_populates="country_data")

    budget = relationship("BudgetItem", cascade="all,delete,delete-orphan")

    internal_market_resources = relationship(
        "InternalMarketResource",
        back_populates="country_data",
        cascade="all,delete,delete-orphan",
    )

    pop_stats_species = relationship(
        "PopStatsBySpecies",
        back_populates="country_data",
        cascade="all,delete,delete-orphan",
    )
    pop_stats_faction = relationship(
        "PopStatsByFaction",
        back_populates="country_data",
        cascade="all,delete,delete-orphan",
    )
    pop_stats_job = relationship(
        "PopStatsByJob",
        back_populates="country_data",
        cascade="all,delete,delete-orphan",
    )
    pop_stats_stratum = relationship(
        "PopStatsByStratum",
        back_populates="country_data",
        cascade="all,delete,delete-orphan",
    )
    pop_stats_ethos = relationship(
        "PopStatsByEthos",
        back_populates="country_data",
        cascade="all,delete,delete-orphan",
    )
    pop_stats_planets = relationship(
        "PlanetStats", back_populates="country_data", cascade="all,delete,delete-orphan"
    )


# What visibility.revealed() takes, for queries
INTEL_COLUMNS = [getattr(CountryData, column) for column in visibility.INTEL_COLUMNS]


class GalacticMarketResource(Base):
    """
    Market data for a single resource at a specific time.
    The name of the resource and its
    """

    __tablename__ = "galactic_market_resource"
    galactic_market_resource_id = Column(Integer, primary_key=True)
    game_state_id = Column(ForeignKey(GameState.gamestate_id), index=True)
    country_data_id = Column(ForeignKey(CountryData.country_data_id), index=True)

    # position encodes the resource, matching the order in common/strategic_resources/00_strategic_resources.txt
    resource_index = Column(Integer)
    availability = Column(Integer)  # 0 or 1

    fluctuation = Column(Float)

    # Buy volume: Sum over all countries
    resources_bought = Column(Float)
    resources_sold = Column(Float)

    game_state = relationship(
        "GameState",
        back_populates="galactic_market_resources",
    )


class InternalMarketResource(Base):
    __tablename__ = "internal_market_resource"
    internal_market_resource_id = Column(Integer, primary_key=True)
    country_data_id = Column(ForeignKey(CountryData.country_data_id), index=True)

    # internal market resources are stored by name
    resource_name_id = Column(ForeignKey(SharedDescription.description_id), index=True)

    fluctuation = Column(Float)

    country_data = relationship(
        "CountryData", back_populates="internal_market_resources"
    )
    resource_name = relationship("SharedDescription")


class BudgetItem(Base):
    __tablename__ = "budget_item"
    budget_item_id = Column(Integer, primary_key=True)

    country_data_id = Column(ForeignKey(CountryData.country_data_id), index=True)
    budget_item_description_id = Column(
        ForeignKey(SharedDescription.description_id)
    )  # e.g. "trade_routes", "ships", etc

    net_energy = Column(Float, default=0.0)
    net_minerals = Column(Float, default=0.0)
    net_food = Column(Float, default=0.0)

    net_alloys = Column(Float, default=0.0)
    net_consumer_goods = Column(Float, default=0.0)
    net_trade = Column(Float, default=0.0)

    net_volatile_motes = Column(Float, default=0.0)
    net_exotic_gases = Column(Float, default=0.0)
    net_rare_crystals = Column(Float, default=0.0)
    net_living_metal = Column(Float, default=0.0)
    net_zro = Column(Float, default=0.0)
    net_dark_matter = Column(Float, default=0.0)
    net_nanites = Column(Float, default=0.0)
    net_minor_artifacts = Column(Float, default=0.0)
    net_astral_threads = Column(Float, default=0.0)
    net_biomass = Column(Float, default=0.0)

    net_physics_research = Column(Float, default=0.0)
    net_society_research = Column(Float, default=0.0)
    net_engineering_research = Column(Float, default=0.0)

    net_unity = Column(Float, default=0.0)
    net_influence = Column(Float, default=0.0)

    country_data = relationship("CountryData", back_populates="budget")
    db_budget_item_name = relationship("SharedDescription")

    @property
    def name(self) -> str:
        return self.db_budget_item_name.text


class Species(Base):
    """Represents a species in a game. Not tied to any specific time."""

    __tablename__ = "species"
    species_id = Column(Integer, primary_key=True)
    game_id = Column(ForeignKey(Game.game_id))
    species_id_in_game = Column(Integer)
    home_planet_id = Column(ForeignKey("planet.planet_id"))

    species_name = Column(String(80))
    species_class = Column(String(20))
    parent_species_id_in_game = Column(Integer)

    game = relationship("Game", back_populates="species")
    db_traits = relationship(
        "SpeciesTrait", back_populates="species", cascade="all,delete,delete-orphan"
    )

    @property
    def traits(self):
        return set(t.name for t in self.db_traits)

    @property
    def rendered_name(self):
        rendered = game_info.render_name(self.species_name)
        return rendered


class SpeciesTrait(Base):
    __tablename__ = "species_trait"
    trait_id = Column(Integer, primary_key=True)

    description_id = Column(ForeignKey(SharedDescription.description_id))
    species_id = Column(ForeignKey(Species.species_id), index=True)

    species = relationship(Species, back_populates="db_traits")
    db_name = relationship(SharedDescription)

    @property
    def name(self) -> str:
        return self.db_name.text


class PoliticalFaction(Base):
    """Represents a single political faction in a game. Not tied to any specific time."""

    __tablename__ = "political_faction"
    faction_id = Column(Integer, primary_key=True)

    country_id = Column(ForeignKey(Country.country_id), index=True)

    faction_name = Column(String(80))
    faction_id_in_game = Column(Integer, index=True)
    faction_type_description_id = Column(ForeignKey(SharedDescription.description_id))

    db_faction_type = relationship("SharedDescription")
    country = relationship("Country", back_populates="political_factions")
    historical_events = relationship(
        "HistoricalEvent", back_populates="faction", cascade="all,delete,delete-orphan"
    )

    @property
    def rendered_type(self):
        return game_info.lookup_faction_type(str(self.db_faction_type.text))
    
    @property
    def rendered_name(self):
        return game_info.render_name_or_prettify(self.faction_name)


# war names that the game gives to several simultaneous wars
SHARED_WAR_NAME_KEYS = ("NAME_The_War_in_Heaven",)


class War(Base):
    """Wars are represented by a list of participants and a list of combat events."""

    __tablename__ = "war"
    war_id = Column(Integer, primary_key=True)
    game_id = Column(ForeignKey(Game.game_id))

    war_id_in_game = Column(Integer)
    name = Column(String(100), nullable=True)
    start_date_days = Column(Integer, index=True)
    end_date_days = Column(Integer)

    attacker_war_exhaustion = Column(Float, nullable=False, default=0)
    defender_war_exhaustion = Column(Float, nullable=False, default=0)

    outcome = Column(Enum(WarOutcome))

    game = relationship("Game", back_populates="wars")
    combat = relationship(
        "Combat", back_populates="war", cascade="all,delete,delete-orphan"
    )
    participants = relationship(
        "WarParticipant", back_populates="war", cascade="all,delete,delete-orphan"
    )

    @property
    def ingame_name(self) -> Optional[str]:
        """The war's name as shown in the game, or None if it is unknown, or can name an empire that the player has
        not met."""
        if not self.name:
            return None
        rendered = game_info.render_name(self.name)
        if not rendered or rendered == game_info.NameRenderer.default_name:
            return None
        if not self.name_is_shared:
            main_parties = (self._main_party(attackers) for attackers in (True, False))
            if any(p is not None and p.country.is_unknown_empire() for p in main_parties):
                return None
        return rendered

    @property
    def rendered_name(self):
        name = self.ingame_name
        if name and self.name_is_shared:
            # Translators: name of a war that several wars share, followed by the main
            # empires of both sides, e.g. "War in Heaven (Empire A vs Empire B)".
            return _(
                "%(name)s (%(attackers)s vs %(defenders)s)",
                name=name,
                attackers=self._main_party_name(True),
                defenders=self._main_party_name(False),
            )
        # Translators: name of a war without a name in the game: the empires on both sides,
        # e.g. "Empire A, Empire B vs Empire C". %(attackers)s and %(defenders)s are lists of empires.
        return name or _(
            "%(attackers)s vs %(defenders)s",
            attackers=join_comma(a.country.rendered_name for a in self.attackers),
            defenders=join_comma(d.country.rendered_name for d in self.defenders),
        )

    @property
    def name_is_shared(self) -> bool:
        """True for names that several wars bear at once, like the three wars of the War in Heaven."""
        try:
            return json.loads(self.name).get("key") in SHARED_WAR_NAME_KEYS
        except (TypeError, ValueError, AttributeError):
            return False

    def _main_party(self, attackers: bool) -> Optional["WarParticipant"]:
        """The primary participant of a side (the first one if none is marked primary)."""
        side = sorted(
            (p for p in self.participants if bool(p.is_attacker) == attackers),
            key=lambda p: (p.call_type != "primary", p.warparticipant_id or 0),
        )
        return side[0] if side else None

    def _main_party_name(self, attackers: bool) -> str:
        party = self._main_party(attackers)
        return party.country.rendered_name if party is not None else "?"

    @property
    def attackers(self) -> Iterable["WarParticipant"]:
        for p in self.participants:
            if p.is_attacker:
                yield p

    @property
    def defenders(self):
        for p in self.participants:
            if not p.is_attacker:
                yield p

    @property
    def start_date(self):
        if self.start_date_days is not None:
            return days_to_date(self.start_date_days)
        return None

    @property
    def end_date(self):
        if self.end_date_days is not None:
            return days_to_date(self.end_date_days)
        return None


class WarParticipant(Base):
    __tablename__ = "war_participant"
    warparticipant_id = Column(Integer, primary_key=True)

    war_id = Column(ForeignKey(War.war_id), index=True)
    country_id = Column(ForeignKey(Country.country_id), index=True)
    caller_country_id = Column(ForeignKey(Country.country_id))
    is_attacker = Column(Boolean)
    war_goal = Column(String(80))
    call_type = Column(String(80))

    war = relationship("War", back_populates="participants")

    country = relationship(
        "Country", back_populates="war_participation", foreign_keys=[country_id]
    )
    caller_country = relationship("Country", foreign_keys=[caller_country_id])

    combat_participation = relationship(
        "CombatParticipant", back_populates="war_participant"
    )

    def get_war_goal(self):
        if self.war_goal is None:
            return _("Unknown")
        return game_info.lookup_id_name(self.war_goal, remove_prefix="wg", loc_prefix="war_goal_")


class Combat(Base):
    __tablename__ = "combat"
    combat_id = Column(Integer, primary_key=True)

    system_id = Column(ForeignKey(System.system_id), nullable=False)
    planet_id = Column(ForeignKey("planet.planet_id"))
    war_id = Column(ForeignKey(War.war_id), nullable=False)

    date = Column(Integer, nullable=False, index=True)

    attacker_victory = Column(Boolean)
    attacker_war_exhaustion = Column(Float, nullable=False, default=0.0)
    defender_war_exhaustion = Column(Float, nullable=False, default=0.0)

    combat_type = Column(Enum(CombatType), nullable=False)

    system = relationship("System")
    planet = relationship("Planet")
    war = relationship("War", back_populates="combat")

    participants = relationship("CombatParticipant")

    @property
    def attackers(self):
        return [p for p in self.participants if p.is_attacker]

    @property
    def defenders(self):
        return [p for p in self.participants if not p.is_attacker]

    def involved_countries(self) -> Iterable[Country]:
        for cp in itertools.chain(self.attackers, self.defenders):
            yield cp.country


class CombatParticipant(Base):
    """
    CombatParticipants have their own model, because a single combat engagement may have
    more than two combatants, and the attacker in a single combat may be the defender in the
    overall war.
    """

    __tablename__ = "combat_participant"
    combat_participant_id = Column(Integer, primary_key=True)

    combat_id = Column(ForeignKey(Combat.combat_id), index=True)
    war_participant_id = Column(
        ForeignKey(WarParticipant.warparticipant_id), index=True
    )

    is_attacker = Column(Boolean)

    war_participant = relationship(
        "WarParticipant", back_populates="combat_participation"
    )
    combat = relationship("Combat", back_populates="participants")

    @property
    def country(self):
        return self.war_participant.country


# trait names the game fills in by scripted loc (common/scripted_loc) -> the loc key of its default text
class Leader(Base):
    __tablename__ = "leader"

    leader_id = Column(Integer, primary_key=True)
    game_id = Column(ForeignKey(Game.game_id))
    country_id = Column(ForeignKey(Country.country_id), nullable=True)
    leader_id_in_game = Column(Integer, index=True)

    first_name = Column(String(80))
    second_name = Column(String(80))

    # background info
    creator_id = Column(ForeignKey(Country.country_id))
    planet_id = Column(ForeignKey("planet.planet_id"))
    ethic = Column(String(80))
    job = Column(String(80))

    species_id = Column(ForeignKey(Species.species_id))
    leader_class = Column(String(80))
    gender = Column(String(20))
    last_level = Column(Integer)

    subclass = Column(String())  # optional
    leader_traits = Column(String())  # comma-separated

    date_hired = Column(Integer)  # The date when this leader was first encountered
    date_born = Column(Integer)  # estimated birthday
    last_date = Column(Integer)  # estimated death / dismissal
    is_active = Column(Boolean, index=True)
    fleet_id = Column(ForeignKey("fleet.fleet_id"), nullable=True)

    game = relationship("Game", back_populates="leaders")
    country = relationship(
        "Country", back_populates="leaders", foreign_keys=[country_id], post_update=True
    )
    creator = relationship("Country", foreign_keys=[creator_id], post_update=True)
    planet = relationship("Planet", foreign_keys=[planet_id], post_update=True)
    species = relationship("Species")
    fleet_command = relationship("Fleet", back_populates="commander")
    historical_events = relationship(
        "HistoricalEvent", back_populates="leader", cascade="all,delete,delete-orphan"
    )

    @property
    def rendered_name(self):
        rendered_first = game_info.render_name(self.first_name)
        rendered_second = ""
        if self.second_name and self.second_name != '""':
            rendered_second = " " + game_info.render_name(self.second_name)
        rendered = f"{rendered_first}{rendered_second}"
        return rendered

    @property
    def rendered_traits(self) -> List[str]:
        return [self.render_trait(t) for t in sorted(self.leader_traits.split("|"))]

    def render_trait(self, text: str):
        key = text.rstrip("_0123456789")
        template = game_info.loc_template(key)
        if template and "[" in template:
            facts, values = self._scripted_loc_context()
            description = game_info.render_loc_text(template, facts, values)
            description = description or game_info.convert_id_to_name(key.removeprefix("leader_trait_"))
        else:
            description = game_info.lookup_key(key)
        level = text.removeprefix(key).lstrip("_")
        if level:
            description = f"{description} ({level})"
        return description

    def _scripted_loc_context(self) -> tuple[dict, dict]:
        """What the game's scripted localisation asks about this leader: trigger facts and values."""
        owner = self.country or self.creator
        government = owner.get_current_government() if owner is not None else None
        owner_facts, values = {}, {}
        if government is not None:
            owner_facts = {
                "is_gestalt": "ethic_gestalt_consciousness" in government.ethics,
                "is_hive_empire": government.authority == "auth_hive_mind",
                "is_machine_empire": government.authority == "auth_machine_intelligence",
                "is_imperial_authority": government.authority == "auth_imperial",
                "is_wilderness_empire": owner.origin == "origin_wilderness",
            }
            title = game_info.ruler_title(government.gov_type)
            if title:
                values["owner.GetRulerTitle"] = title
        traits = set(self.leader_traits.split("|"))
        facts = {
            "is_ruler": self.country is not None and self == self.country.ruler,
            "has_trait": traits | {trait.removeprefix("leader_") for trait in traits},
            "owner": owner_facts if owner is not None else None,
        }
        return facts, values


class Planet(Base):
    __tablename__ = "planet"
    planet_id = Column(Integer, primary_key=True)

    planet_name = Column(String(50))
    planet_class = Column(String(20))
    # negative for the pseudo-planets of nomad arkship colonies, see save_format.arkship_planet_id
    planet_id_in_game = Column(Integer, index=True)
    # for arkship colonies, the last known system of the carrying ship (null if never known)
    system_id = Column(ForeignKey(System.system_id), nullable=True, index=True)
    colonized_date = Column(Integer)
    created_date = Column(Integer)  # null if it was in the first save

    planet_size = Column(Integer)
    orbit = Column(Float, nullable=False, default=0.0)  # radius around the star, or around the planet of a moon
    coordinate_x = Column(Float, nullable=False, default=0.0)  # relative to the centre of the system
    coordinate_y = Column(Float, nullable=False, default=0.0)
    moon_of = Column(Integer)  # planet_id_in_game

    historical_events = relationship(
        "HistoricalEvent", back_populates="planet", cascade="all,delete,delete-orphan"
    )
    system = relationship("System", back_populates="planets")

    districts = relationship("PlanetDistrict", back_populates="planet")
    deposits = relationship("PlanetDeposit", back_populates="planet")
    buildings = relationship("PlanetBuilding", back_populates="planet")
    modifiers = relationship("PlanetModifier", back_populates="planet")

    # Add some integer attributes so we can cheaply detect updates
    districts_hash = Column(Integer, default=0)
    deposits_hash = Column(Integer, default=0)
    buildings_hash = Column(Integer, default=0)
    modifiers_hash = Column(Integer, default=0)

    @property
    def rendered_name(self):
        rendered = game_info.render_name(self.planet_name)
        return rendered

    @property
    def planetclass(self):
        return game_info.lookup_key(self.planet_class)


class PlanetDistrict(Base):
    __tablename__ = "planet_district"
    district_id = Column(Integer, primary_key=True)

    planet_id = Column(ForeignKey(Planet.planet_id), nullable=False, index=True)
    description_id = Column(
        ForeignKey(SharedDescription.description_id), nullable=False
    )

    db_description = relationship("SharedDescription")
    count = Column(Integer, default=0)

    planet = relationship(Planet, back_populates="districts")

    @property
    def name(self):
        return game_info.lookup_id_name(self.db_description.text, "district")


class SystemObject(Base):
    """
    A starbase, station or megastructure, during the time in which it was as described here. When it is upgraded
    or gets another owner, another row begins on the day on which this one ends.
    """

    __tablename__ = "system_object"
    system_object_id = Column(Integer, primary_key=True)

    system_id = Column(ForeignKey(System.system_id), nullable=False, index=True)
    planet_id = Column(ForeignKey(Planet.planet_id))  # that it orbits; null for starbases
    country_id = Column(ForeignKey("country.country_id"))  # the owner

    kind = Column(String(20), nullable=False)  # starbase, station or megastructure
    object_id_in_game = Column(Integer, nullable=False)
    # stations: the ship size. Megastructures: the type. Starbases: level|type|modules|buildings
    description_id = Column(ForeignKey(SharedDescription.description_id), nullable=False)
    coordinate_x = Column(Float, nullable=False)  # like those of planets
    coordinate_y = Column(Float, nullable=False)

    start_date_days = Column(Integer)  # null if it was in the first save
    end_date_days = Column(Integer)

    db_description = relationship("SharedDescription")


_RESOURCE_DEPOSIT_SUFFIXES = frozenset(str(i) for i in range(31))


class PlanetDeposit(Base):
    __tablename__ = "planet_deposit"
    deposit_id = Column(Integer, primary_key=True)

    planet_id = Column(ForeignKey(Planet.planet_id), nullable=False, index=True)
    description_id = Column(
        ForeignKey(SharedDescription.description_id), nullable=False
    )

    db_description = relationship("SharedDescription")
    count = Column(Integer, default=0)

    planet = relationship(Planet, back_populates="deposits")

    @property
    def name(self):
        return game_info.lookup_id_name(self.db_description.text, "d")

    @property
    def is_resource_deposit(self):
        # resource deposits carry a numeric amount suffix, e.g. "d_energy_10";
        # a single rpartition beats 31 endswith checks on this hot render path
        _, sep, suffix = self.db_description.text.rpartition("_")
        return bool(sep) and suffix in _RESOURCE_DEPOSIT_SUFFIXES


class PlanetBuilding(Base):
    __tablename__ = "planet_building"
    building_id = Column(Integer, primary_key=True)

    planet_id = Column(ForeignKey(Planet.planet_id), nullable=False, index=True)
    description_id = Column(
        ForeignKey(SharedDescription.description_id), nullable=False
    )

    db_description = relationship("SharedDescription")
    count = Column(Integer, default=0)

    planet = relationship(Planet, back_populates="buildings")

    @property
    def name(self):
        return game_info.lookup_id_name(self.db_description.text, "building")


class PlanetModifier(Base):
    __tablename__ = "planet_modifier"
    modifier_id = Column(Integer, primary_key=True)

    planet_id = Column(ForeignKey(Planet.planet_id), nullable=False, index=True)
    description_id = Column(
        ForeignKey(SharedDescription.description_id), nullable=False
    )

    expiry_date = Column(Integer)
    db_description = relationship("SharedDescription")

    planet = relationship(Planet, back_populates="modifiers")

    @property
    def name(self):
        # the localisation key lacks the modifier's prefix
        modifier = self.db_description.text.removeprefix("pm_")
        return game_info.lookup_key_if_known(f"{modifier}_planet") or game_info.lookup_id_name(modifier, "pm")


class PopStatsBySpecies(Base):
    __tablename__ = "popstats_species"
    pop_stats_species_id = Column(Integer, primary_key=True)
    country_data_id = Column(ForeignKey(CountryData.country_data_id), index=True)
    species_id = Column(ForeignKey(Species.species_id))

    pop_count = Column(Integer)
    happiness = Column(Float)
    power = Column(Float)
    crime = Column(Float)

    country_data = relationship("CountryData", back_populates="pop_stats_species")
    species = relationship("Species")


class PopStatsByFaction(Base):
    __tablename__ = "popstats_faction"
    pop_stats_faction_id = Column(Integer, primary_key=True)
    country_data_id = Column(ForeignKey(CountryData.country_data_id), index=True)
    faction_id = Column(ForeignKey(PoliticalFaction.faction_id))

    pop_count = Column(Integer)
    happiness = Column(Float)
    power = Column(Float)
    crime = Column(Float)

    faction_approval = Column(Float, default=0.0)
    support = Column(Float, default=0.0)

    country_data = relationship("CountryData", back_populates="pop_stats_faction")
    faction = relationship("PoliticalFaction")


class PopStatsByJob(Base):
    __tablename__ = "popstats_job"
    pop_stats_job_id = Column(Integer, primary_key=True)
    country_data_id = Column(ForeignKey(CountryData.country_data_id), index=True)
    job_description_id = Column(ForeignKey(SharedDescription.description_id))

    pop_count = Column(Integer)
    happiness = Column(Float)
    power = Column(Float)
    crime = Column(Float)

    db_job_description = relationship(SharedDescription)
    country_data = relationship("CountryData", back_populates="pop_stats_job")


class PopStatsByStratum(Base):
    __tablename__ = "popstats_stratum"
    pop_stats_stratum_id = Column(Integer, primary_key=True)
    country_data_id = Column(ForeignKey(CountryData.country_data_id), index=True)
    stratum_description_id = Column(ForeignKey(SharedDescription.description_id))

    pop_count = Column(Integer)
    happiness = Column(Float)
    power = Column(Float)
    crime = Column(Float)

    db_stratum_description = relationship(SharedDescription)
    country_data = relationship("CountryData", back_populates="pop_stats_stratum")

    @property
    def stratum(self) -> str:
        return self.db_stratum_description.text


class PopStatsByEthos(Base):
    __tablename__ = "popstats_ethos"
    pop_stats_stratum_id = Column(Integer, primary_key=True)
    country_data_id = Column(ForeignKey(CountryData.country_data_id), index=True)
    ethos_description_id = Column(ForeignKey(SharedDescription.description_id))

    pop_count = Column(Integer)
    happiness = Column(Float)
    power = Column(Float)
    crime = Column(Float)

    db_ethos_description = relationship(SharedDescription)
    country_data = relationship("CountryData", back_populates="pop_stats_ethos")

    @property
    def ethos(self) -> str:
        return self.db_ethos_description.text


class PlanetStats(Base):
    __tablename__ = "planetstats"
    planet_stats_id = Column(Integer, primary_key=True)
    countrydata_id = Column(ForeignKey(CountryData.country_data_id), index=True)

    planet_id = Column(ForeignKey(Planet.planet_id))

    pop_count = Column(Integer)
    happiness = Column(Float)
    power = Column(Float)
    crime = Column(Float)

    free_amenities = Column(Float)
    free_housing = Column(Float)
    stability = Column(Float)

    planet = relationship(Planet)
    country_data = relationship(CountryData, back_populates="pop_stats_planets")


class Fleet(Base):
    __tablename__ = "fleet"
    fleet_id = Column(Integer, primary_key=True)

    fleet_id_in_game = Column(Integer, nullable=False, index=True)
    is_civilian_fleet = Column(Boolean, nullable=False)
    name = Column(String(80))

    commander = relationship(Leader)

    @property
    def rendered_name(self):
        rendered = game_info.render_name(self.name)
        return rendered


def split_packed_description(text: str) -> Tuple[str, str]:
    """Splits a "<key>|<value>" description into its two parts; the value is empty if there is none."""
    key, _, value = text.partition("|")
    return key, value


def render_dig_site_description(text: str) -> str:
    """Renders a "<site type>|<chapter>" description, e.g. "Under the Ice (chapter 3)"."""
    site_type, chapter = split_packed_description(text)
    name = game_info.lookup_id_name(site_type, remove_prefix="site")
    if not chapter:
        return name
    # Translators: a dig site and the chapter of its excavation, e.g. "Under the Ice (chapter 3)"
    return _("%(name)s (chapter %(chapter)s)", name=name, chapter=chapter)


def describe_tradition(key: str) -> Tuple[str, str]:
    """What a tradition event did and the name of what it concerns: ("adopt", tradition tree) for adopting a
    tree, ("finish", tree) for completing one, else ("single", tradition), e.g. ("finish", "Discovery Traditions")."""
    if key.endswith("_adopt"):
        return "adopt", game_info.lookup_key(key)
    if key.endswith("_finish"):
        # "Discovery Traditions Finished" -> "Discovery Traditions"
        tree = game_info.lookup_key_if_known(key.removesuffix("_finish") + "_adopt")
        return "finish", tree or game_info.lookup_key(key)
    return "single", game_info.lookup_key(key)


def render_policy_name(policy: str) -> str:
    return game_info.lookup_key_if_known(f"policy_{policy}") or game_info.convert_id_to_name(policy)


def render_astral_rift_description(text: str) -> str:
    """Renders a "<rift type>|<step event id>" description, e.g. "The Corridors: Rift Anomaly"."""
    rift_type, event_id = split_packed_description(text)
    name = game_info.lookup_key_if_known(f"astral_rift_{rift_type}")
    name = name or game_info.convert_id_to_name(rift_type)
    title = game_info.lookup_key_if_known(f"{event_id}.name") if event_id else None
    if not title or title == name:
        # the ledger quotes this description, so quotes within it become single ones
        return name.replace('"', "'")
    # Translators: an astral rift and the name of the event of its exploration, e.g. "The Corridors: Rift Anomaly"
    return _("%(name)s: %(title)s", name=name, title=title).replace('"', "'")


# Technology ages of primitive (pre-FTL) countries, oldest first
PRE_FTL_AGES = (
    "stone_age",
    "bronze_age",
    "iron_age",
    "late_medieval_age",
    "renaissance_age",
    "steam_age",
    "industrial_age",
    "machine_age",
    "atomic_age",
    "early_space_age",
)


def describe_pre_ftl_age_change(text: str) -> Tuple[str, str, bool]:
    """Splits an "<old age>|<new age>" description into the localised names of both ages and
    whether the country regressed, e.g. ("Steam Age", "Industrial Age", False)."""
    old_age, new_age = split_packed_description(text)
    regressed = (
        old_age in PRE_FTL_AGES
        and new_age in PRE_FTL_AGES
        and PRE_FTL_AGES.index(new_age) < PRE_FTL_AGES.index(old_age)
    )
    return game_info.lookup_id_name(old_age), game_info.lookup_id_name(new_age), regressed


# marked here, translated where they are displayed
FIRST_CONTACT_STAGE_LABELS = {
    "starter": N_("contact detected"),
    "progress": N_("investigation progressed"),
    "question": N_("complications arose"),
    "success": N_("communications established"),
    "fail": N_("communications failed"),
}
FIRST_CONTACT_APPROACHES = {
    "hostile": N_("hostile"),
    "proactive": N_("proactive"),
    "cautious": N_("cautious"),
}


def render_first_contact_stage(stage: str, values: Optional[dict] = None) -> str:
    """A first contact stage by the game's text for it, else by its role in the game files, plus the approach."""
    label = game_info.first_contact_stage_summary(stage, values or {})
    if not label:
        role_label = FIRST_CONTACT_STAGE_LABELS.get(game_info.first_contact_stage_role(stage))
        label = _(role_label) if role_label else game_info.convert_id_to_name(stage, remove_prefix="default")
    approach = next((a for a in FIRST_CONTACT_APPROACHES if a in stage.split("_")), None)
    if approach is None:
        return label
    # Translators: a stage of a first contact and the approach taken, e.g. "communications established (cautious)"
    return _("%(stage)s (%(approach)s)", stage=label, approach=_(FIRST_CONTACT_APPROACHES[approach]))


def render_resolution_description(resolution_type: str) -> str:
    """Renders a resolution type as its quoted name, e.g. '"The Readied Shield"'."""
    name = game_info.lookup_key_if_known(resolution_type) or game_info.convert_id_to_name(
        resolution_type, remove_prefix="resolution"
    )
    return f'"{name}"'


SUBJECT_PRESET_VARIANT_RE = re.compile(r"_(oppressive|balanced|benevolent|mean_\d+|nice_\d+)(_ai)?$")


def render_subject_type(preset: str) -> str:
    """Renders an agreement preset as its subject type, e.g. "preset_vassal_mean_02" -> "Vassal"."""
    if not preset:
        # Translators: a country that is subject of another one, as in "The X became a subject of the Y."
        return _("subject")
    for key in (preset, SUBJECT_PRESET_VARIANT_RE.sub("", preset)):
        name = game_info.lookup_key_if_known(key)
        if name:
            return name
    return game_info.convert_id_to_name(SUBJECT_PRESET_VARIANT_RE.sub("", preset), remove_prefix="preset")


# family final keys whose own loc key is not the structure's name -> id to render instead
MEGASTRUCTURE_DISPLAY_IDS = {"dyson_gun_3": "dyson_gun_0", "ring_world_3_intermediate": "ring_world"}


def render_megastructure_description(text: str) -> str:
    """Renders a "<megastructure type>|<megastructure id>" description, e.g. "Dyson Sphere"."""
    megastructure_type, _ = split_packed_description(text)
    megastructure_type = MEGASTRUCTURE_DISPLAY_IDS.get(megastructure_type, megastructure_type)
    return game_info.lookup_key_if_known(megastructure_type) or game_info.convert_id_to_name(
        megastructure_type
    )


def crisis_level_name(level_key: str) -> str:
    """The name of a crisis level, e.g. "crisis_level_2" -> "Risk"."""
    return game_info.lookup_key_if_known(level_key) or game_info.convert_id_to_name(level_key, remove_prefix="crisis")


def render_crisis_level(level_key: str) -> str:
    """Renders a crisis level key as a phrase, e.g. "crisis_level_2" -> '"Risk"-level threat to the galaxy'."""
    name = crisis_level_name(level_key)
    if level_key.startswith("crisis_defender_"):
        # Translators: %(name)s is the name of a crisis level, as in "The X became a "..."-rank Defender of the Galaxy."
        return _('"%(name)s"-rank Defender of the Galaxy', name=name)
    # Translators: %(name)s is the name of a crisis level, as in "The X became a "Risk"-level threat to the galaxy."
    return _('"%(name)s"-level threat to the galaxy', name=name)


def render_espionage_description(text: str) -> str:
    """Renders an operation type, optionally packed as "<type>|<operation id>", e.g. "Steal Technology"."""
    operation_type, _ = split_packed_description(text)
    return game_info.lookup_key_if_known(operation_type) or game_info.convert_id_to_name(
        operation_type, remove_prefix="operation"
    )


def render_asset_type(asset_type: str) -> str:
    """The kind of an espionage asset, e.g. "asset_junior_officer" -> "Junior Officer"."""
    return game_info.lookup_key_if_known(asset_type) or game_info.convert_id_to_name(asset_type, remove_prefix="asset")


def render_asset_name(asset_type: str, name: Optional[str]) -> str:
    """The name of an espionage asset; its kind if it has none."""
    return game_info.render_name(name) if name else render_asset_type(asset_type)


def intel_category_name(category: str) -> str:
    """The name of a category of intel (visibility.INTEL_CATEGORIES)."""
    names = {
        # Translators: the five categories of intel on another empire in the game
        "government": pgettext("intel category", "Government"),
        "diplomacy": pgettext("intel category", "Diplomacy"),
        "economy": pgettext("intel category", "Economy"),
        "technology": pgettext("intel category", "Technology"),
        "military": pgettext("intel category", "Military"),
    }
    return names.get(category) or game_info.convert_id_to_name(category)


def intel_level_name(level: int) -> str:
    """The name of a level of intel (visibility.NONE to FULL)."""
    # Translators: the levels of intel on another empire in the game, from the lowest to the highest
    names = [pgettext("intel level", "None"), pgettext("intel level", "Low"), pgettext("intel level", "Medium"),
             pgettext("intel level", "High"), pgettext("intel level", "Full")]
    return names[max(0, min(level, len(names) - 1))]


def render_special_project(text: str) -> str:
    """Renders a "<project key>[|<outcome>]" description as the project's name, "…" for its unknown targets."""
    key, _ = split_packed_description(text)
    return game_info.lookup_key_if_known(key, unresolved="…") or game_info.convert_id_to_name(key.lower())


class StorylineType(enum.Enum):
    dig_site = enum.auto()
    astral_rift = enum.auto()
    first_contact = enum.auto()
    situation = enum.auto()
    espionage_operation = enum.auto()

    def __str__(self):
        return self.name


class StorylineState(enum.Enum):
    active = enum.auto()
    paused = enum.auto()
    completed = enum.auto()
    failed = enum.auto()
    abandoned = enum.auto()
    ended = enum.auto()  # it is over, but the saves don't tell how

    def __str__(self):
        return self.name


class Storyline(Base):
    """
    A multi-stage arc (a dig site, an astral rift, a first contact, a situation, an espionage operation) that groups
    historical events.

    Its events link back through HistoricalEvent.storyline_id: events with a stage_index are the
    arc's stages (chapters, steps), an event without one is an arc-level record that the
    storyline itself summarises (e.g. the first_contact_process span).
    """

    __tablename__ = "storyline"
    storyline_id = Column(Integer, primary_key=True)

    storyline_type = Column(Enum(StorylineType), nullable=False, index=True)
    storyline_id_in_game = Column(Integer, index=True)  # dig site, rift, contact, situation or operation id in the save
    title = Column(String(80))  # raw key: site, rift, situation or operation type; rendered by rendered_title
    state = Column(Enum(StorylineState), nullable=False)
    outcome = Column(String(80))  # raw key of the final stage, if known
    start_date_days = Column(Integer, nullable=False, index=True)
    end_date_days = Column(Integer)
    # situations: the filled share of the progress bar and its last monthly change, as last seen
    progress = Column(Float)
    progress_per_month = Column(Float)

    country_id = Column(ForeignKey(Country.country_id), index=True)
    target_country_id = Column(ForeignKey(Country.country_id))
    leader_id = Column(ForeignKey(Leader.leader_id), index=True)  # assigned scientist or envoy
    system_id = Column(ForeignKey(System.system_id))
    planet_id = Column(ForeignKey(Planet.planet_id))

    country = relationship(Country, foreign_keys=[country_id])
    target_country = relationship(Country, foreign_keys=[target_country_id])
    leader = relationship(Leader)
    system = relationship(System)
    planet = relationship(Planet)
    events = relationship(
        "HistoricalEvent",
        back_populates="storyline",
        order_by="(HistoricalEvent.start_date_days, HistoricalEvent.stage_index)",
    )

    @property
    def rendered_title(self) -> str:
        """The arc's subject: the dig site, rift or situation name, or the contacted country."""
        if self.storyline_type == StorylineType.dig_site:
            return game_info.lookup_id_name(self.title or "", remove_prefix="site")
        elif self.storyline_type == StorylineType.astral_rift:
            return render_astral_rift_description(self.title or "")
        elif self.storyline_type == StorylineType.situation:
            return game_info.situation_name(self.title or "")
        elif self.storyline_type == StorylineType.espionage_operation:
            return render_espionage_description(self.title or "")
        elif self.storyline_type == StorylineType.first_contact and self.target_country is not None:
            return self.target_country.rendered_name
        return game_info.convert_id_to_name(self.title or str(self.storyline_type))

    @property
    def stages(self) -> List["HistoricalEvent"]:
        return [e for e in self.events if e.stage_index is not None]


class SpyNetwork(Base):
    """
    The infiltration of one country by another, from its first progress until it has faded completely.

    The history of the player's networks is in CountryData.infiltration of the target.
    """

    __tablename__ = "spy_network"
    spy_network_id = Column(Integer, primary_key=True)
    spy_network_id_in_game = Column(Integer, index=True)
    country_id = Column(ForeignKey(Country.country_id), nullable=False, index=True)
    target_country_id = Column(ForeignKey(Country.country_id), nullable=False)
    leader_id = Column(ForeignKey(Leader.leader_id))  # the envoy who builds it at present, None without one
    progress = Column(Float, nullable=False)  # points from the save, which give the infiltration level
    infiltration = Column(Integer, nullable=False)  # level, 0 to 100, in the latest save
    start_date_days = Column(Integer, nullable=False)
    end_date_days = Column(Integer)  # None while it exists

    country = relationship(Country, foreign_keys=[country_id])
    target_country = relationship(Country, foreign_keys=[target_country_id])
    leader = relationship(Leader)


class EspionageAsset(Base):
    """An asset that a country has in another one. It can outlast the spy network."""

    __tablename__ = "espionage_asset"
    espionage_asset_id = Column(Integer, primary_key=True)
    espionage_asset_id_in_game = Column(Integer, index=True)
    country_id = Column(ForeignKey(Country.country_id), nullable=False, index=True)
    target_country_id = Column(ForeignKey(Country.country_id), nullable=False)
    asset_type = Column(String(80), nullable=False)  # raw key, e.g. "asset_junior_officer"
    name = Column(String(500))  # dump_name() of the save's name, None for assets without one
    start_date_days = Column(Integer, nullable=False)
    end_date_days = Column(Integer)  # when it was lost, None while it serves
    operation_id = Column(ForeignKey(Storyline.storyline_id))  # the operation it is assigned to at present

    country = relationship(Country, foreign_keys=[country_id])
    target_country = relationship(Country, foreign_keys=[target_country_id])
    operation = relationship(Storyline)

    @property
    def rendered_type(self) -> str:
        return render_asset_type(self.asset_type)

    @property
    def rendered_name(self) -> str:
        return render_asset_name(self.asset_type, self.name)


class Federation(Base):
    """A federation; the in-game ID is reused after dissolution, so the founding date is part of its identity."""

    __tablename__ = "federation"
    federation_id = Column(Integer, primary_key=True)
    federation_id_in_game = Column(Integer, index=True)
    name = Column(String(500))  # dump_name() of the save's name
    start_date_days = Column(Integer, index=True)  # founding date from the save
    end_date_days = Column(Integer)  # dissolution; None while it exists
    federation_type = Column(String(80))  # e.g. "military_federation"; None until seen
    level = Column(Integer)  # level in the latest save; None until seen

    memberships = relationship(
        "FederationMembership",
        back_populates="federation",
        cascade="all,delete,delete-orphan",
        order_by="FederationMembership.start_date_days",
    )

    @property
    def rendered_name(self) -> str:
        return game_info.render_name(self.name)

    @property
    def rendered_title(self) -> str:
        """The type and name, e.g. 'Martial Alliance "Star Security Organization"'."""
        rendered_type = game_info.lookup_key_if_known(self.federation_type) if self.federation_type else None
        if rendered_type:
            return f'{rendered_type} "{self.rendered_name}"'
        # Translators: %(name)s is the name of a federation
        return _('"%(name)s" federation', name=self.rendered_name)

    def members_at(self, date_days: int, associates: bool = False) -> List["Country"]:
        """The full members (or associate members) on the given date."""
        return [
            m.country
            for m in self.memberships
            if m.start_date_days <= date_days
            and (m.end_date_days is None or m.end_date_days >= date_days)
            and bool(m.is_associate) == associates
        ]


class FederationMembership(Base):
    """A country's (full or associate) membership in a federation."""

    __tablename__ = "federation_membership"
    federation_membership_id = Column(Integer, primary_key=True)
    federation_id = Column(
        ForeignKey(Federation.federation_id), nullable=False, index=True
    )
    country_id = Column(ForeignKey(Country.country_id), nullable=False, index=True)
    is_associate = Column(Boolean, nullable=False, default=False)
    start_date_days = Column(Integer, nullable=False)
    end_date_days = Column(Integer)

    federation = relationship(Federation, back_populates="memberships")
    country = relationship(Country)


class HistoricalEvent(Base):
    """
    This class represents various historical events used for the text ledger.
    The event_type specifies which event is encoded, depending on which
    certain columns may be null.
    """

    __tablename__ = "historical_event"
    historical_event_id = Column(Integer, primary_key=True)

    event_type = Column(Enum(HistoricalEventType), nullable=False, index=True)
    start_date_days = Column(Integer, nullable=False, index=True)
    event_is_known_to_player = Column(Boolean, nullable=False, default=False)

    # Any of the following columns may be undefined, depending on the event type.
    country_id = Column(ForeignKey(Country.country_id), index=True)
    leader_id = Column(ForeignKey(Leader.leader_id), nullable=True, index=True)
    war_id = Column(ForeignKey(War.war_id), nullable=True)
    combat_id = Column(ForeignKey(Combat.combat_id), nullable=True)
    system_id = Column(ForeignKey(System.system_id), nullable=True)
    planet_id = Column(ForeignKey(Planet.planet_id), nullable=True)
    faction_id = Column(ForeignKey(PoliticalFaction.faction_id), nullable=True)
    description_id = Column(ForeignKey(SharedDescription.description_id), nullable=True)
    target_country_id = Column(ForeignKey(Country.country_id), nullable=True)
    fleet_id = Column(ForeignKey(Fleet.fleet_id), nullable=True)
    federation_id = Column(ForeignKey(Federation.federation_id), nullable=True)
    end_date_days = Column(Integer)
    storyline_id = Column(ForeignKey(Storyline.storyline_id), nullable=True, index=True)
    stage_index = Column(Integer)  # 1-based position among the storyline's stages

    country = relationship(
        Country, back_populates="historical_events", foreign_keys=[country_id]
    )
    target_country = relationship(Country, foreign_keys=[target_country_id])
    war = relationship(War)
    combat = relationship(Combat)
    leader = relationship(Leader, back_populates="historical_events")
    system = relationship(System, back_populates="historical_events")
    planet = relationship(Planet, back_populates="historical_events")
    faction = relationship(PoliticalFaction, back_populates="historical_events")
    fleet = relationship(Fleet)
    federation = relationship(Federation)
    db_description = relationship(SharedDescription)
    storyline = relationship(Storyline, back_populates="events")

    def __str__(self):
        start_date = days_to_date(self.start_date_days)
        text = f"{start_date} (A): {str(self.event_type)} {self.description}"
        if self.end_date_days:
            end_date = days_to_date(self.end_date_days)
            text = (
                f"{start_date} - {end_date}: {str(self.event_type)} {self.description}"
            )
        return text

    @property
    def description(self) -> str:
        """A brief description associated with the event, e.g. technology name or changes in government reform."""
        if self.event_type == HistoricalEventType.tradition:
            return describe_tradition(self.db_description.text)[1]
        elif self.event_type == HistoricalEventType.researched_technology:
            return game_info.lookup_key(self.db_description.text)
        elif self.event_type == HistoricalEventType.edict:
            return game_info.lookup_key("edict_" + self.db_description.text)
        elif self.event_type == HistoricalEventType.ascension_perk:
            return game_info.lookup_key(self.db_description.text)
        elif self.event_type == HistoricalEventType.government_reform:
            old_gov = self.country.get_government_for_date(self.start_date_days - 1)
            new_gov = self.country.get_government_for_date(self.start_date_days)
            return " ".join(new_gov.get_reform_description_lines(old_gov))
        elif self.event_type == HistoricalEventType.empire_renamed:
            # the ledger sentence uses description_fields
            fields = self.description_fields
            return f"{fields['old_name']} -> {fields['new_name']}"
        elif self.event_type == HistoricalEventType.terraforming:
            fields = self.description_fields
            return f"{fields['old_class']} -> {fields['new_class']}"
        elif self.event_type in [
            HistoricalEventType.envoy_federation,
            HistoricalEventType.formed_federation,
            HistoricalEventType.governed_sector,
        ]:
            return game_info.lookup_key(self.db_description.text)
        elif self.event_type in [HistoricalEventType.war]:
            # how the country entered the war, e.g. "primary"; the ledger sentence depends on it
            return self.db_description.text
        elif self.event_type == HistoricalEventType.councilor:
            return game_info.lookup_key(self.db_description.text)
        elif self.event_type == HistoricalEventType.new_policy:
            fields = self.description_fields
            return f"{fields['policy']}: {fields['selected']}"
        elif self.event_type == HistoricalEventType.changed_policy:
            fields = self.description_fields
            return f"{fields['policy']}: {fields['old_choice']} -> {fields['new_choice']}"
        elif self.event_type in (
            HistoricalEventType.agenda_launch,
            HistoricalEventType.agenda_preparation,
        ):
            return game_info.lookup_key(
                f"council_agenda_{self.db_description.text}_name"
            )
        elif self.event_type in (
            HistoricalEventType.gained_trait,
            HistoricalEventType.lost_trait,
        ):
            return self.leader.render_trait(self.db_description.text)
        elif self.event_type in (
            HistoricalEventType.discovered_anomaly,
            HistoricalEventType.researched_anomaly,
        ):
            return game_info.lookup_anomaly_category(self.db_description.text)
        elif self.event_type == HistoricalEventType.acquired_relic:
            return game_info.lookup_id_name(self.db_description.text, remove_prefix="r")
        elif self.event_type == HistoricalEventType.excavated_dig_site:
            return render_dig_site_description(self.db_description.text)
        elif self.event_type == HistoricalEventType.explored_astral_rift:
            return render_astral_rift_description(self.db_description.text)
        elif self.event_type in (
            HistoricalEventType.espionage_operation,
            HistoricalEventType.espionage_operation_chapter,
        ):
            return render_espionage_description(self.db_description.text)
        elif self.event_type == HistoricalEventType.spy_network:
            return ""
        elif self.event_type == HistoricalEventType.espionage_asset:
            return self.description_fields["asset"]
        elif self.event_type == HistoricalEventType.intel_report:
            fields = self.description_fields
            return f"{fields['intel_category']}: {fields['intel_level']}"
        elif self.event_type == HistoricalEventType.pre_ftl_age_change:
            old_age, new_age, _regressed = describe_pre_ftl_age_change(self.db_description.text)
            return f"{old_age} -> {new_age}"
        elif self.event_type == HistoricalEventType.first_contact_process:
            return self.db_description.text if self.db_description else ""
        elif self.event_type == HistoricalEventType.first_contact_stage and self.db_description:
            return render_first_contact_stage(self.db_description.text, self._first_contact_loc_values())
        elif self.event_type == HistoricalEventType.galactic_resolution_passed:
            return render_resolution_description(self.db_description.text)
        elif self.event_type == HistoricalEventType.galactic_custodian:
            role = self.db_description.text if self.db_description else "custodian"
            return game_info.lookup_key(f"galactic_{role}")
        elif self.event_type == HistoricalEventType.became_subject:
            return render_subject_type(self.db_description.text if self.db_description else "")
        elif self.event_type == HistoricalEventType.country_destroyed:
            # why the country ceased to exist ("war" or "subject"); the ledger sentence depends on it
            return self.db_description.text if self.db_description else ""
        elif self.event_type == HistoricalEventType.federation_level_up:
            return self.db_description.text if self.db_description else ""
        elif self.event_type == HistoricalEventType.federation_renamed:
            return game_info.render_name(self.db_description.text) if self.db_description else ""
        elif self.event_type == HistoricalEventType.federation_president:
            return ""
        elif self.event_type == HistoricalEventType.crisis_level_up:
            return render_crisis_level(self.db_description.text)
        elif self.event_type == HistoricalEventType.megastructure_construction:
            return render_megastructure_description(self.db_description.text)
        elif self.event_type in (HistoricalEventType.situation, HistoricalEventType.situation_stage):
            return game_info.situation_name(split_packed_description(self.db_description.text)[0])
        elif self.event_type == HistoricalEventType.special_project:
            return render_special_project(self.db_description.text)
        elif self.db_description:
            return game_info.lookup_key(self.db_description.text)
        else:
            return _("Unknown Event")

    @property
    def description_fields(self) -> Dict[str, object]:
        """The parts of the description that the ledger sentence of some event types is built from,
        so that translators can phrase the whole sentence. Empty for other event types."""
        text = self.db_description.text if self.db_description else ""
        if self.event_type == HistoricalEventType.war:
            return dict(call_type=text)
        elif self.event_type == HistoricalEventType.empire_renamed:
            old_name, new_name = text.split("\n")
            return dict(old_name=game_info.render_name(old_name), new_name=game_info.render_name(new_name))
        elif self.event_type == HistoricalEventType.terraforming:
            current_pc, target_pc = text.split(",")
            return dict(old_class=game_info.lookup_key(current_pc), new_class=game_info.lookup_key(target_pc))
        elif self.event_type == HistoricalEventType.new_policy:
            name, selected = text.split("|")
            return dict(
                policy=render_policy_name(name),
                selected=game_info.lookup_key(selected),
            )
        elif self.event_type == HistoricalEventType.changed_policy:
            name, old, new = text.split("|")
            return dict(
                policy=render_policy_name(name),
                old_choice=game_info.lookup_key(old),
                new_choice=game_info.lookup_key(new),
            )
        elif self.event_type == HistoricalEventType.tradition:
            kind, name = describe_tradition(text)
            return dict(tradition_kind=kind, tradition=name)
        elif self.event_type == HistoricalEventType.crisis_level_up:
            return dict(crisis_level=crisis_level_name(text), crisis_defender=text.startswith("crisis_defender_"))
        elif self.event_type == HistoricalEventType.pre_ftl_age_change:
            old_age, new_age, regressed = describe_pre_ftl_age_change(text)
            return dict(old_age=old_age, new_age=new_age, regressed=regressed)
        elif self.event_type == HistoricalEventType.first_contact_process:
            return dict(contact_status=text)
        elif self.event_type == HistoricalEventType.country_destroyed:
            return dict(cause=text)
        elif self.event_type == HistoricalEventType.galactic_crisis:
            return dict(crisis_key=text)
        elif self.event_type == HistoricalEventType.special_project:
            return dict(project_outcome=split_packed_description(text)[1])
        elif self.event_type == HistoricalEventType.situation_stage:
            return dict(stage_number=self.stage_index, stage_name=self.stage_detail)
        elif self.event_type == HistoricalEventType.espionage_asset:
            asset_type, name = split_packed_description(text)
            type_name = render_asset_type(asset_type)
            return dict(asset=render_asset_name(asset_type, name), asset_type=type_name)
        elif self.event_type == HistoricalEventType.intel_report:
            category, level = split_packed_description(text)
            return dict(intel_category=intel_category_name(category), intel_level=intel_level_name(int(level)))
        return {}

    @property
    def stage_detail(self) -> Optional[str]:
        """What a storyline stage adds to its arc: a rift step's name, a first contact stage's role; else None."""
        text = self.db_description.text if self.db_description else ""
        if self.event_type == HistoricalEventType.explored_astral_rift:
            _, event_id = split_packed_description(text)
            return game_info.lookup_key_if_known(f"{event_id}.name") if event_id else None
        elif self.event_type == HistoricalEventType.first_contact_stage and text:
            return render_first_contact_stage(text, self._first_contact_loc_values())
        elif self.event_type == HistoricalEventType.situation_stage:
            situation_type, stage = split_packed_description(text)
            return game_info.situation_stage_name(situation_type, int(stage)) if stage.isdigit() else None
        return None

    def _first_contact_loc_values(self) -> dict:
        """What the game's first contact texts ask about this event."""
        values = {}
        if self.target_country is not None:
            country = self.target_country
            values["This.ContactCountry.GetName"] = (
                country.rendered_name if country.is_unknown_empire()
                else game_info.render_name_or_prettify(country.country_name))
        if self.system is not None:
            values["This.System.GetName"] = self.system.rendered_name
        return values

    def involved_countries(self):
        if self.country_id is not None:
            yield self.country
        if self.target_country_id is not None:
            yield self.target_country
        if self.combat_id is not None:
            yield from self.combat.involved_countries()
