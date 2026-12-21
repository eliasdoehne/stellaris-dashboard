"""
The SQL that creates a game database, generated from the models in datamodel.py.

The importer creates the databases, so it compiles in the generated file schema.sql. After changing the
models, run

    uv run python -m stellarisdashboard.schema
    uv sync --reinstall-package rust_parser

Every change of the SQL gives the databases another version (rust_parser.SCHEMA_VERSION). There are no
migrations: the dashboard ignores databases of other versions, and the importer renames such a database
and starts a new one.
"""

import pathlib

import sqlalchemy.dialects.sqlite
from sqlalchemy.schema import CreateIndex, CreateTable

from stellarisdashboard import datamodel

SCHEMA_FILE = pathlib.Path(__file__).parent / "parsing/rust_parser/src/importer/schema.sql"


def schema_sql() -> str:
    dialect = sqlalchemy.dialects.sqlite.dialect()
    # the tables reference each other in cycles, which SQLite allows; by name, the order is stable
    tables = sorted(datamodel.Base.metadata.tables.values(), key=lambda t: t.name)
    indexes = sorted((i for t in tables for i in t.indexes), key=lambda i: i.name)
    statements = [CreateTable(t) for t in tables] + [CreateIndex(i) for i in indexes]
    lines = "".join(f"{str(s.compile(dialect=dialect)).strip()};\n" for s in statements).splitlines()
    header = "-- Generated from datamodel.py by stellarisdashboard/schema.py, do not edit.\n"
    return header + "".join(f"{line.rstrip()}\n" for line in lines)


if __name__ == "__main__":
    SCHEMA_FILE.write_text(schema_sql(), encoding="utf-8", newline="\n")
