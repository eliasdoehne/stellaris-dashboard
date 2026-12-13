"""Shared test helpers for driving the native Rust SQLite importer from Python dicts."""

from __future__ import annotations

import contextlib
import pathlib
from typing import Any, Dict, Iterable, Optional, Set

import rust_parser
import sqlalchemy
import sqlalchemy.orm

from stellarisdashboard import datamodel


def _format_scalar(v: Any) -> str:
    if isinstance(v, bool):
        return "yes" if v else "no"
    if isinstance(v, int):
        return str(v)
    if isinstance(v, float):
        return repr(v)
    s = str(v)
    escaped = s.replace("\\", "\\\\").replace('"', '\\"')
    return f'"{escaped}"'


def _format_key(k: Any) -> str:
    if isinstance(k, int):
        return str(k)
    s = str(k)
    if s and all(c.isalnum() or c in "_.-" for c in s):
        return s
    escaped = s.replace("\\", "\\\\").replace('"', '\\"')
    return f'"{escaped}"'


def _serialize_value(v: Any, indent: int = 0) -> str:
    pad = "\t" * indent
    if isinstance(v, dict):
        if not v:
            return "{}"
        lines = ["{"]
        for k, val in v.items():
            if val is None:
                continue
            fk = _format_key(k)
            if isinstance(val, list):
                if not val:
                    lines.append(f"{pad}\t{fk}={{}}")
                elif all(not isinstance(item, (dict, list)) for item in val):
                    items = " ".join(_format_scalar(item) for item in val)
                    lines.append(f"{pad}\t{fk}={{ {items} }}")
                elif all(isinstance(item, dict) for item in val):
                    # Check whether this should be a Clausewitz list of anonymous blocks `{ {...} {...} }`
                    # or repeated keys `k={...} k={...}`: in Clausewitz, both parse identically for
                    # `for_each_map_or_list` (anonymous block list `{ {...} {...} }` works everywhere!).
                    lines.append(f"{pad}\t{fk}={{")
                    for item in val:
                        lines.append(f"{pad}\t\t{_serialize_value(item, indent + 2)}")
                    lines.append(f"{pad}\t}}")
                else:
                    lines.append(f"{pad}\t{fk}={{")
                    for item in val:
                        lines.append(f"{pad}\t\t{_serialize_value(item, indent + 2)}")
                    lines.append(f"{pad}\t}}")
            else:
                lines.append(f"{pad}\t{fk}={_serialize_value(val, indent + 1)}")
        lines.append(f"{pad}}}")
        return "\n".join(lines)
    if isinstance(v, list):
        if not v:
            return "{}"
        if all(not isinstance(item, (dict, list)) for item in v):
            return "{ " + " ".join(_format_scalar(item) for item in v) + " }"
        lines = ["{"]
        for item in v:
            lines.append(f"{pad}\t{_serialize_value(item, indent + 1)}")
        lines.append(f"{pad}}}")
        return "\n".join(lines)
    return _format_scalar(v)


def dict_to_clausewitz(gamestate: Dict[str, Any]) -> str:
    """Serialize a Python gamestate dictionary to valid Clausewitz text."""
    lines = []
    for k, v in gamestate.items():
        if v is None:
            continue
        fk = _format_key(k)
        if isinstance(v, list):
            if not v:
                lines.append(f"{fk}={{}}")
            elif all(not isinstance(item, (dict, list)) for item in v):
                items = " ".join(_format_scalar(item) for item in v)
                lines.append(f"{fk}={{ {items} }}")
            else:
                lines.append(f"{fk}={{")
                for item in v:
                    lines.append(f"\t{_serialize_value(item, 1)}")
                lines.append("}")
        else:
            lines.append(f"{fk}={_serialize_value(v, 0)}")
    return "\n".join(lines) + "\n"


def import_gamestate_dict(
    db_path: pathlib.Path,
    gamestate: Dict[str, Any],
    *,
    game_id: str = "test_game",
    replace_existing: bool = False,
    dig_site_stages: Optional[Dict[str, int]] = None,
    hidden_situations: Optional[Set[str]] = None,
    mp_username: Optional[str] = None,
) -> Dict[str, Any]:
    """Import a Python gamestate dict into `db_path` via the native Rust importer."""
    gs = dict(gamestate)
    gs.setdefault("date", "2200.01.01")
    gs.setdefault("galaxy", {})
    text = dict_to_clausewitz(gs)
    imp = rust_parser.CampaignImporter(
        str(db_path),
        game_id,
        dig_site_stages=dig_site_stages,
        hidden_situations=hidden_situations,
        mp_username=mp_username,
    )
    try:
        return imp.import_gamestate_str(text, replace_existing=replace_existing)
    finally:
        imp.close()


def import_gamestates(
    db_path: pathlib.Path,
    gamestates: Iterable[Dict[str, Any]],
    *,
    game_id: str = "test_game",
    dig_site_stages: Optional[Dict[str, int]] = None,
    hidden_situations: Optional[Set[str]] = None,
    mp_username: Optional[str] = None,
) -> list[Dict[str, Any]]:
    """Import a sequence of gamestate dicts into `db_path` reusing one CampaignImporter."""
    imp = rust_parser.CampaignImporter(
        str(db_path),
        game_id,
        dig_site_stages=dig_site_stages,
        hidden_situations=hidden_situations,
        mp_username=mp_username,
    )
    outcomes = []
    try:
        for gamestate in gamestates:
            gs = dict(gamestate)
            gs.setdefault("date", "2200.01.01")
            gs.setdefault("galaxy", {})
            outcomes.append(imp.import_gamestate_str(dict_to_clausewitz(gs)))
    finally:
        imp.close()
    return outcomes


@contextlib.contextmanager
def open_session(db_path: pathlib.Path):
    """Open a SQLAlchemy session on `db_path` and cleanly dispose the engine on exit (Windows-safe)."""
    engine = sqlalchemy.create_engine(f"sqlite:///{db_path}")
    Session = sqlalchemy.orm.sessionmaker(bind=engine)
    session = Session()
    try:
        yield session
    finally:
        session.close()
        engine.dispose()
