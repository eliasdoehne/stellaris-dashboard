import contextlib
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
from typing import Dict, List, Union, Optional, Iterable, Collection, Tuple

import sqlalchemy
from sqlalchemy import Column, Integer, String, ForeignKey, Float, Boolean, Enum
from sqlalchemy.ext.declarative import declarative_base
from sqlalchemy.orm import sessionmaker, relationship, scoped_session, selectinload

from alembic.autogenerate import produce_migrations
from alembic.migration import MigrationContext
from alembic.operations import Operations
from alembic.operations.ops import ModifyTableOps, CreateForeignKeyOp

from stellarisdashboard import config, game_info
from stellarisdashboard.i18n import N_, gettext as _, ngettext, pgettext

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
_ENGINES = {}
_SESSIONMAKERS = {}
_DB_LOCKS = {}  # per-game lock; under WAL only writers take it (see get_db_session)
_ENGINE_SETUP_LOCK = threading.Lock()  # guards lazy engine setup below
_SQLITE_BUSY_TIMEOUT_MS = 30_000


def _set_sqlite_pragmas(dbapi_connection, connection_record):
    # WAL lets readers and the single writer run concurrently; synchronous=NORMAL
    # cuts fsyncs (safe: the DB is re-derivable by re-parsing saves).
    cursor = dbapi_connection.cursor()
    # First, so that the statements below wait for locks where SQLite waits at all.
    cursor.execute(f"PRAGMA busy_timeout={_SQLITE_BUSY_TIMEOUT_MS}")
    # WAL is stored in the database file, so only a new (or non-WAL) database needs the switch.
    # It takes an exclusive lock, and when several processes open a new database at once SQLite
    # can answer SQLITE_BUSY at once instead of waiting. Retry until the busy timeout has passed.
    deadline = time.monotonic() + _SQLITE_BUSY_TIMEOUT_MS / 1000
    while True:
        try:
            if cursor.execute("PRAGMA journal_mode").fetchone()[0].lower() == "wal":
                break
            if cursor.execute("PRAGMA journal_mode=WAL").fetchone()[0].lower() == "wal":
                break
        except sqlite3.OperationalError as e:
            if "locked" not in str(e).lower():
                raise
            if time.monotonic() >= deadline:
                raise
        if time.monotonic() >= deadline:
            raise sqlite3.OperationalError("database is locked: could not switch to WAL mode")
        time.sleep(0.03)
    cursor.execute("PRAGMA synchronous=NORMAL")
    cursor.close()


_BEGIN_IMMEDIATE = "begin_immediate"  # key in Session.info, see _begin_immediate
_IS_OBSERVER_GAME = "is_observer_game"  # cached per-session by is_observer_game


def _begin_immediate(session, transaction, connection):
    # Runs for each new outer transaction of a session (also after a commit or rollback), not
    # for savepoints. pysqlite sends no BEGIN of its own before a SAVEPOINT or a SELECT, so a
    # write session would otherwise run reads in a deferred transaction with a WAL snapshot, and
    # its first write then fails at once with "database is locked" if another process committed
    # in between (the busy timeout does not apply to a stale snapshot). BEGIN IMMEDIATE takes the
    # write lock first and waits for it up to the busy timeout.
    if session.info.get(_BEGIN_IMMEDIATE) and not transaction.nested:
        connection.exec_driver_sql("BEGIN IMMEDIATE")


def _get_or_create_sessionmaker(game_id):
    if game_id not in _SESSIONMAKERS:
        with _ENGINE_SETUP_LOCK:
            if game_id not in _SESSIONMAKERS:  # double-checked
                _setup_engine(game_id)
    return _SESSIONMAKERS[game_id]


def _setup_engine(game_id):
    db_file = config.CONFIG.db_path / f"{game_id}.db"
    if not db_file.exists():
        logger.info(f"Creating database for game {game_id} in file {db_file}.")
    engine = sqlalchemy.create_engine(
        f"sqlite:///{db_file}",
        echo=False,
        connect_args={"timeout": _SQLITE_BUSY_TIMEOUT_MS / 1000},
    )
    sqlalchemy.event.listen(engine, "connect", _set_sqlite_pragmas)

    # auto-migrate the DB
    # based on https://alembic.sqlalchemy.org/en/latest/cookbook.html#run-alembic-operation-objects-directly-as-in-from-autogenerate
    with engine.connect() as connection:
        mc = MigrationContext.configure(connection)
        migrations = produce_migrations(mc, Base.metadata)
        if engine.name == "sqlite" and not migrations.upgrade_ops.is_empty():
            # The dashboard and the import worker process can open a new or outdated database
            # at the same time. Take the write lock, then look again: if the other process
            # migrated in the meantime there is nothing left to do. The common case of nothing
            # to migrate takes no lock, so opening a database never waits for a running import.
            connection.commit()
            connection.exec_driver_sql("BEGIN IMMEDIATE")
            mc = MigrationContext.configure(connection)
            migrations = produce_migrations(mc, Base.metadata)
        operations = Operations(mc)
        use_batch = engine.name == "sqlite"
        stack = [migrations.upgrade_ops]
        while stack:
            elem = stack.pop(0)
            if use_batch and isinstance(elem, ModifyTableOps):
                with operations.batch_alter_table(
                    elem.table_name, schema=elem.schema
                ) as batch_ops:
                    for table_elem in elem.ops:
                        if isinstance(table_elem, CreateForeignKeyOp):
                            # see alembic bug about constraint names: https://github.com/sqlalchemy/alembic/issues/1195
                            table_elem.constraint_name = table_elem.local_cols[0]
                        batch_ops.invoke(table_elem)
            elif hasattr(elem, "ops"):
                stack.extend(elem.ops)
            else:
                operations.invoke(elem)
        # Commit the migration: under SQLAlchemy 2.0 a Connection rolls back on
        # block exit unless committed, which silently discarded the schema
        # changes for pre-existing DBs (new columns never landed).
        connection.commit()

    _ENGINES[game_id] = engine
    session_factory = sessionmaker(bind=engine)
    sqlalchemy.event.listen(session_factory, "after_begin", _begin_immediate)
    _SESSIONMAKERS[game_id] = scoped_session(session_factory)
    _DB_LOCKS[game_id] = threading.Lock()


def dispose_engines():
    """Forget all engines and session makers, e.g. after the output folder changed; they are set up again on use."""
    with _ENGINE_SETUP_LOCK:
        for engine in _ENGINES.values():
            engine.dispose()
        _ENGINES.clear()
        _SESSIONMAKERS.clear()
        _DB_LOCKS.clear()
    GAME_INDEX.reset()


def warm_up_databases():
    """Run the lazy engine setup (including auto-migration) for all existing game databases."""
    for game_id in get_known_games():
        try:
            _get_or_create_sessionmaker(game_id)
        except Exception:
            logger.exception(f"Failed to warm up database for game {game_id}")


@contextlib.contextmanager
def get_db_session(game_id, write: bool = False) -> sqlalchemy.orm.Session:
    # write=True serializes on the per-game lock in this process and takes SQLite's write lock
    # when each transaction begins (BEGIN IMMEDIATE, see _begin_immediate), so another process
    # that writes the same game waits instead of failing. Readers rely on WAL snapshots
    # so they don't block while the parser ingests, and begin deferred.
    session_factory = _get_or_create_sessionmaker(game_id)
    lock = _DB_LOCKS[game_id] if write else contextlib.nullcontext()
    with lock:
        s = session_factory()  # a scoped session: the same Session object for this thread
        s.info[_BEGIN_IMMEDIATE] = write
        try:
            yield s
        finally:
            s.close()
            s.info.pop(_BEGIN_IMMEDIATE, None)
            s.info.pop(_IS_OBSERVER_GAME, None)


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

    def reveals_military_info(self) -> bool:
        return self in {
            Attitude.friendly,
            Attitude.loyal,
            Attitude.disloyal,
            Attitude.overlord,
            Attitude.is_player,
        }

    def reveals_technology_info(self) -> bool:
        return self.reveals_military_info() or (
            self in {Attitude.protective, Attitude.disloyal}
        )

    def reveals_economy_info(self) -> bool:
        return self.reveals_technology_info() or (
            self in {Attitude.cordial, Attitude.receptive}
        )

    def reveals_demographic_info(self) -> bool:
        return self.reveals_economy_info() or (
            self in {Attitude.neutral, Attitude.wary}
        )

    def is_known(self) -> bool:
        return self != Attitude.unknown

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
    espionage_operation = enum.auto()
    completed_espionage_operation = enum.auto()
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
            HistoricalEventType.completed_espionage_operation,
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

# Routine events that are not stored for special (non-"real") countries, see drop_special_country_events.
SPECIAL_COUNTRY_SKIPPED_EVENT_TYPES = frozenset(
    {
        HistoricalEventType.new_policy,
        HistoricalEventType.changed_policy,
        HistoricalEventType.leader_recruited,
        HistoricalEventType.leader_died,
        HistoricalEventType.level_up,
        HistoricalEventType.gained_trait,
        HistoricalEventType.lost_trait,
        HistoricalEventType.ruled_empire,
        HistoricalEventType.governed_sector,
        HistoricalEventType.councilor,
        HistoricalEventType.faction_leader,
        HistoricalEventType.fleet_command,
        HistoricalEventType.researched_technology,
        HistoricalEventType.tradition,
        HistoricalEventType.ascension_perk,
        HistoricalEventType.edict,
        HistoricalEventType.agenda_preparation,
        HistoricalEventType.agenda_launch,
        HistoricalEventType.leader_left_country,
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


def get_last_modified_time(path: pathlib.Path) -> int:
    return path.stat().st_mtime


class GameIndex:
    """Process-wide index of the game databases: the data of get_available_games_dict() and the ids that
    get_known_games() lists, newest database first.

    Each request stats every game's .db and .db-wal file (about 10 us per game) and queries only the games
    whose stat key changed since they were last read, with a single combined query. That also notices
    imports by another process, because those change the WAL. after_import() marks a game stale at once
    (invalidate), and dispose_engines() forgets everything (reset).

    A page calls this several times per request, so the folder is scanned at most every
    _MIN_SCAN_INTERVAL seconds; invalidated games are re-read at once regardless."""

    _MIN_SCAN_INTERVAL = 0.25
    _FAILURE_BACKOFF_SECONDS = 10.0

    def __init__(self):
        self._lock = threading.RLock()
        # Serializes actual DB refreshes so callers wait behind one reader instead of seeing stale
        # data or piling onto a cold start. Lock order is always `_refresh_lock` -> `_lock`.
        self._refresh_lock = threading.Lock()
        self._entries: Dict[str, Tuple[Optional[tuple], Optional[Dict[str, str]]]] = {}
        self._failed: Dict[str, Tuple[tuple, float]] = {}  # game_id -> (stat_key, retry_after)
        self._order: List[str] = []
        self._dir: Optional[pathlib.Path] = None
        self._last_scan = float("-inf")
        self._has_invalidated = False
        self._generation = 0
        self._invalidation_gen = 0
        self._game_gen: Dict[str, int] = {}

    @staticmethod
    def _stat_key(db_file: str, db_stat) -> tuple:
        try:
            wal = os.stat(db_file + "-wal")
            wal_key = (wal.st_mtime_ns, wal.st_size)
        except OSError:
            wal_key = None
        return (db_stat.st_mtime_ns, db_stat.st_size, wal_key)

    def reset(self) -> None:
        with self._lock:
            self._entries = {}
            self._failed = {}
            self._order = []
            self._dir = None
            self._last_scan = float("-inf")
            self._has_invalidated = False
            self._generation += 1
            self._game_gen = {}

    def invalidate(self, game_id: Optional[str] = None) -> None:
        """Re-read the game (or all games) on the next access, whatever the files look like."""
        with self._lock:
            self._invalidation_gen += 1
            if game_id is not None:
                self._game_gen[game_id] = self._game_gen.get(game_id, 0) + 1
                self._failed.pop(game_id, None)
                if game_id in self._entries:
                    self._entries[game_id] = (None, self._entries[game_id][1])
            else:
                self._generation += 1
                self._failed.clear()
                for gid in list(self._entries):
                    self._entries[gid] = (None, self._entries[gid][1])
            self._has_invalidated = True

    def _scan(self) -> List[Tuple[int, str, str, tuple]]:
        """(mtime_ns, game id, path, stat key) of the game databases that exist."""
        found = []
        try:
            with os.scandir(config.CONFIG.db_path) as it:
                for entry in it:
                    if not entry.name.endswith(".db") or not entry.is_file():
                        continue
                    try:
                        st = entry.stat()
                    except OSError:
                        continue  # vanished meanwhile
                    found.append((st.st_mtime_ns, entry.name[:-3], entry.path, self._stat_key(entry.path, st)))
        except OSError:
            pass  # no database folder yet
        found.sort(key=lambda f: f[0], reverse=True)
        return found

    def refresh(self) -> None:
        db_dir = config.CONFIG.db_path
        now = time.monotonic()
        with self._lock:
            if (
                self._dir == db_dir
                and not self._has_invalidated
                and now - self._last_scan < self._MIN_SCAN_INTERVAL
            ):
                return

        # Serialize refreshes so concurrent callers after a cold start or invalidate() wait for the
        # single in-flight reader rather than reading stale cached entries or duplicating DB work.
        with self._refresh_lock:
            db_dir = config.CONFIG.db_path
            now = time.monotonic()
            with self._lock:
                if (
                    self._dir == db_dir
                    and not self._has_invalidated
                    and now - self._last_scan < self._MIN_SCAN_INTERVAL
                ):
                    return
                if self._dir != db_dir:
                    self._entries = {}
                    self._failed = {}
                    self._order = []
                    self._dir = db_dir
                    self._generation += 1
                    self._game_gen = {}
                gen = self._generation
                inv_gen = self._invalidation_gen
                found = self._scan()
                seen = set()
                to_read = []
                for _mtime, game_id, _path, key in found:
                    seen.add(game_id)
                    entry = self._entries.get(game_id)
                    if entry is not None and entry[0] == key:
                        continue
                    failed = self._failed.get(game_id)
                    if failed is not None and failed[0] == key and now < failed[1]:
                        continue
                    to_read.append((game_id, key, self._game_gen.get(game_id, 0)))

            # Perform SQLite I/O outside self._lock so readers using cached entries do not block.
            results = [(game_id, key, item_gen, self._read_game(game_id)) for game_id, key, item_gen in to_read]
            done_at = time.monotonic()
            with self._lock:
                if self._dir != db_dir or self._generation != gen:
                    return
                for game_id in [g for g in self._entries if g not in seen]:
                    del self._entries[game_id]
                    self._game_gen.pop(game_id, None)
                for game_id in [g for g in self._failed if g not in seen]:
                    del self._failed[game_id]
                self._order = [game_id for _mtime, game_id, _path, _key in found]
                for game_id, key, item_gen, outcome in results:
                    if self._game_gen.get(game_id, 0) != item_gen:
                        continue
                    ok, info = outcome
                    if ok:
                        self._entries[game_id] = (key, info)
                        self._failed.pop(game_id, None)
                    else:
                        self._failed[game_id] = (key, done_at + self._FAILURE_BACKOFF_SECONDS)
                self._last_scan = done_at
                if self._invalidation_gen == inv_gen:
                    self._has_invalidated = False

    @staticmethod
    def _read_game(game_id: str) -> Tuple[bool, Optional[Dict[str, str]]]:
        try:
            with get_db_session(game_id) as session:
                row = session.query(
                    Game,
                    sqlalchemy.select(sqlalchemy.func.max(GameState.date)).scalar_subquery(),
                    sqlalchemy.select(sqlalchemy.func.count(GameState.gamestate_id)).scalar_subquery(),
                ).first()
                if row is None or row[1] is None:
                    return True, None  # genuine empty database (no game or no gamestate yet)
                game, latest_date, num_saves = row
                return True, dict(
                    game_id=game_id,
                    game_date=days_to_date(latest_date),
                    num_saves=num_saves,
                    country_name=game_info.render_name(game.player_country_name),
                    difficulty=game.difficulty,
                    galaxy=game.galaxy,
                    last_updated=game.last_updated,
                )
        except Exception:
            logger.exception(f"Could not read the database of game {game_id}")
            return False, None

    def known_games(self, prefix: str = "") -> List[str]:
        self.refresh()
        with self._lock:
            return [g for g in self._order if g.startswith(prefix)]

    def available_games(self) -> Dict[str, Dict[str, str]]:
        self.refresh()
        with self._lock:
            return {g: self._entries[g][1] for g in self._order if g in self._entries and self._entries[g][1] is not None}


GAME_INDEX = GameIndex()


def get_known_games(game_name_prefix: str = "") -> List[str]:
    """Ids of the games that have a database, the most recently written first."""
    return GAME_INDEX.known_games(game_name_prefix)


def clear_available_games_cache():
    """Make the next get_available_games_dict() call read all the databases again."""
    GAME_INDEX.invalidate()


def invalidate_game(game_id: str) -> None:
    """Make the next access read this game's database again, e.g. after a save was imported."""
    GAME_INDEX.invalidate(game_id)


def get_available_games_dict() -> Dict[str, Dict[str, str]]:
    """Returns a dictionary mapping game id to some basic info about the game, newest database first."""
    return GAME_INDEX.available_games()


def count_gamestates_since(game_name: str, date: float) -> int:
    with get_db_session(game_name) as session:
        return session.query(GameState).filter(GameState.date > date).count()


def get_gamestates_since(game_name: str, date: float):
    with get_db_session(game_name) as session:
        game = session.query(Game).one()
        for gs in (
            session.query(GameState)
            .filter(GameState.game == game, GameState.date > date)
            .order_by(GameState.date)
            # eager-load to avoid an N+1 lazy SELECT per country per gamestate
            .options(
                selectinload(GameState.country_data).selectinload(CountryData.country)
            )
            .all()
        ):
            yield gs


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
        return f"{self.galaxy_template} {self.galaxy_shape}"

    @property
    def galaxy_template(self):
        return game_info.lookup_key(self.db_galaxy_template)

    @property
    def galaxy_shape(self):
        return game_info.lookup_key(self.db_galaxy_shape)

    @property
    def difficulty(self):
        return game_info.lookup_key(self.db_difficulty)

    @property
    def last_updated(self):
        return f"{self.db_last_updated:%Y.%m.%d %H:%M}"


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

    def get_owner_country_at(self, time_in_days: int) -> Optional["Country"]:
        """
        Get the (database) country ID of the empire that owned this system.

        :param time_in_days:
        :return: Database country ID
        """
        if not self.ownership_history and self.country is None:
            return None
        # could be slow, but fine for now
        for ownership in sorted(
            self.ownership_history, key=lambda oh: oh.start_date_days
        ):
            start = ownership.start_date_days or float("-inf")
            end = ownership.end_date_days or float("inf")
            if start <= time_in_days <= end:
                return ownership.country
            elif ownership.start_date_days > time_in_days:
                return None
        return self.country

    @property
    def rendered_name(self):
        rendered = game_info.render_name(self.name)
        return rendered

    def __str__(self):
        return f'System "{self.name}" @ {self.coordinate_x}, {self.coordinate_y}'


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


# Countries of the galaxy-wide crises: special countries without routine data whose events and
# conquests are still shown in the ledger.
CRISIS_COUNTRY_TYPES = frozenset(
    {
        "extradimensional",
        "extradimensional_2",
        "extradimensional_3",
        "swarm",
        "ai_empire",
        "synth_queen_storm",
        "synth_queen",
        "awakened_synth_queen",
        "gray_goo",
        "voidworms_crisis",
        "awakened_marauders",
    }
)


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
        return f"{game_info.render_name_or_prettify(self.country_name)} ({self.country_id_in_game})"

    @property
    def rendered_type(self) -> str:
        if self.country_type == "default":
            # Translators: the type of a regular country, as opposed to e.g. "Fallen Empire" or "Primitive"
            return pgettext("country type", "Empire")
        return game_info.lookup_id_name(self.country_type)

    def get_government_for_date(self, date_in_days) -> "Government":
        # could be slow, but fine for now
        for gov in self.governments:
            if gov.start_date_days <= date_in_days <= gov.end_date_days:
                return gov

    def get_current_government(self) -> Union["Government", None]:
        if not self.governments:
            return None
        return max(self.governments, key=lambda gov: gov.end_date_days)

    def get_most_recent_data(self) -> Union["CountryData", None]:
        if not self.country_data:
            return None
        return self.country_data[-1]

    def has_met_player(self) -> bool:
        return self.is_player or self.first_player_contact_date is not None

    def is_real_country(self):
        return (
            self.country_type == "default"
            or self.country_type == "fallen_empire"
            or self.country_type == "awakened_fallen_empire"
        )

    def is_crisis_country(self):
        return self.country_type in CRISIS_COUNTRY_TYPES

    def is_hidden_country(self):
        if self.is_other_player and config.CONFIG.hide_other_players:
            return True
        if not self.has_met_player() and not effective_show_everything(country=self):
            return True
        return False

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
    communations = Column(Boolean, default=False)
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
        communations="communations",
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

    def toggle(self, key: str):
        if key in self._dict_key_attr_mapping:
            current_state = self.is_active(key)
            setattr(self, self._dict_key_attr_mapping[key], not current_state)
        else:
            logger.warning(f"Attempted toggling unknown diplo relation key {key}")

    def active_relations(self) -> Iterable[str]:
        for key in self._dict_key_attr_mapping:
            if self.is_active(key):
                yield key


class CountryData(Base):
    """Representation of the state of a single country at a specific time."""

    __tablename__ = "country_data"
    # (country_id, date) serves the Overview's latest-date and sparkline queries; the single-column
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
    # Unused since Stellaris 4.x (the survey data is gone), kept for existing databases
    exploration_progress = Column(Integer)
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
    net_trade = Column(Float, nullable=False, default=0.0, server_default="0.0") # server_default is needed for alembic automigration
    net_biomass = Column(Float, nullable=False, default=0.0, server_default="0.0") # server_default is needed for alembic automigration

    ship_count_frigate = Column(Integer, nullable=False, default=0, server_default="0") # server_default is needed for alembic automigration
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

    def show_geography_info(self):
        return self.country.is_player or self.attitude_towards_player.is_known()

    def show_tech_info(self):
        return (
            self.country.is_player
            or self.has_research_agreement_with_player
            or self.attitude_towards_player.reveals_technology_info()
        )

    def show_economic_info(self):
        return (
            self.country.is_player
            or self.has_sensor_link_with_player
            or self.attitude_towards_player.reveals_economy_info()
        )

    def show_demographic_info(self):
        return (
            self.country.is_player
            or self.attitude_towards_player.reveals_demographic_info()
            or self.has_sensor_link_with_player
            or self.has_migration_treaty_with_player
        )

    def show_military_info(self):
        return (
            self.country.is_player
            or self.has_sensor_link_with_player
            or self.attitude_towards_player.reveals_military_info()
            or self.has_defensive_pact_with_player
            or self.has_federation_with_player
        )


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
        """The war's name as shown in the game, or None if it is unknown."""
        if not self.name:
            return None
        rendered = game_info.render_name(self.name)
        if not rendered or rendered == game_info.NameRenderer.default_name:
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

    def _main_party_name(self, attackers: bool) -> str:
        """The primary participant of a side (the first one if none is marked primary)."""
        side = sorted(
            (p for p in self.participants if bool(p.is_attacker) == attackers),
            key=lambda p: (p.call_type != "primary", p.warparticipant_id or 0),
        )
        return side[0].country.rendered_name if side else "?"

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

    @property
    def rendered_call_type(self) -> str:
        return (self.call_type or "unknown").replace("_", " ")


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

    def involved_country_ids(self) -> Collection[int]:
        return {cp.country_id for cp in itertools.chain(self.attackers, self.defenders)}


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
        return game_info.lookup_id_name(self.db_description.text.removeprefix("pm_"), "pm")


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

    @property
    def job_description(self) -> str:
        return self.db_job_description.text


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

    migration = Column(Float)  # unused since 4.x, kept for existing DBs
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


def render_special_project(text: str) -> str:
    """Renders a "<project key>[|<outcome>]" description as the project's name."""
    key, _ = split_packed_description(text)
    return game_info.lookup_key_if_known(key) or game_info.convert_id_to_name(key.lower())


class StorylineType(enum.Enum):
    dig_site = enum.auto()
    astral_rift = enum.auto()
    first_contact = enum.auto()
    situation = enum.auto()

    def __str__(self):
        return self.name


class StorylineState(enum.Enum):
    active = enum.auto()
    paused = enum.auto()
    completed = enum.auto()
    failed = enum.auto()
    abandoned = enum.auto()

    def __str__(self):
        return self.name


class Storyline(Base):
    """
    A multi-stage arc (a dig site, an astral rift, a first contact, a situation) that groups historical events.

    Its events link back through HistoricalEvent.storyline_id: events with a stage_index are the
    arc's stages (chapters, steps), an event without one is an arc-level record that the
    storyline itself summarises (e.g. the first_contact_process span).
    """

    __tablename__ = "storyline"
    storyline_id = Column(Integer, primary_key=True)

    storyline_type = Column(Enum(StorylineType), nullable=False, index=True)
    storyline_id_in_game = Column(Integer, index=True)  # dig site, rift, contact or situation id in the save
    title = Column(String(80))  # raw key: site, rift or situation type; rendered by rendered_title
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
        elif self.storyline_type == StorylineType.first_contact and self.target_country is not None:
            return self.target_country.rendered_name
        return game_info.convert_id_to_name(self.title or str(self.storyline_type))

    @property
    def stages(self) -> List["HistoricalEvent"]:
        return [e for e in self.events if e.stage_index is not None]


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
    storyline_id = Column(ForeignKey(Storyline.storyline_id), nullable=True)
    stage_index = Column(Integer)  # 1-based position among the storyline's stages
    # a named table-level index: a column-level one would be built on alembic's batch temp table
    __table_args__ = (sqlalchemy.Index("ix_historical_event_storyline_id", "storyline_id"),)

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
            HistoricalEventType.completed_espionage_operation,
        ):
            return render_espionage_description(self.db_description.text)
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
            values["This.ContactCountry.GetName"] = game_info.render_name_or_prettify(self.target_country.country_name)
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


def is_dropped_special_country_event(session, obj) -> bool:
    """True for a pending object that drop_special_country_events discards at the next flush:
    a routine event (SPECIAL_COUNTRY_SKIPPED_EVENT_TYPES) of a special country.

    Lookups that do not flush first (parsing/stored_rows.py) use it to not find such an event,
    as a query after the flush would not."""
    if (
        not isinstance(obj, HistoricalEvent)
        or obj.event_type not in SPECIAL_COUNTRY_SKIPPED_EVENT_TYPES
    ):
        return False
    country = obj.country
    if country is None and obj.country_id is not None:
        country = session.get(Country, obj.country_id)
    return country is not None and not country.is_real_country()


def drop_special_country_events(session, flush_context, instances):
    """before_flush hook: discard pending routine events of special countries."""
    for obj in list(session.new):
        if not is_dropped_special_country_event(session, obj):
            continue
        # detach from the back-populated collections so the flush doesn't see them
        for rel in ("country", "leader", "system", "planet", "faction"):
            if rel in obj.__dict__:
                setattr(obj, rel, None)
        if obj in session:  # detaching may already have expunged it
            session.expunge(obj)
