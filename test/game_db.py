"""Game databases with rows written by the tests. In the application, only the importer writes."""

import contextlib
import sqlite3

import rust_parser
import sqlalchemy

from stellarisdashboard import config


@contextlib.contextmanager
def write_session(game_id: str):
    """An ORM session that can write to the database of a game, which is created if necessary."""
    db_file = config.CONFIG.db_path / f"{game_id}.db"
    if not db_file.exists():
        db_file.parent.mkdir(parents=True, exist_ok=True)
        connection = sqlite3.connect(db_file)
        connection.executescript(
            f"{rust_parser.SCHEMA_SQL}; PRAGMA user_version = {rust_parser.SCHEMA_VERSION}; PRAGMA journal_mode = WAL;"
        )
        connection.close()
    engine = sqlalchemy.create_engine(f"sqlite:///{db_file}")
    try:
        with sqlalchemy.orm.Session(engine) as session:
            yield session
    finally:
        engine.dispose()
