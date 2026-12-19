"""
The Activity page: what the dashboard did since it started, so nobody needs its terminal.

/activity/<game_id> shows one game: whether its saves are being imported, saves imported during
this session with their parse/import timings, the game's log messages and where its data is.
/activity/ shows the same for the whole dashboard since it started, plus the save watcher, the
import workers and startup timings. The topbar of every page has a small status chip that links here.

All Activity data lives in memory (stellarisdashboard.activity) with no extra database tables or
per-processor coupling, so it stays clean alongside the native Rust importer.
"""

import dataclasses
import hashlib
import io
import logging
import os
import platform
import re
import sys
import time
from typing import Any, Dict, List, Optional, Tuple

import flask
from flask import render_template, request
from markupsafe import escape

from stellarisdashboard import activity, bulk_import, config, datamodel, import_worker
from stellarisdashboard.dashboard_app import flask_app
from stellarisdashboard.i18n import gettext as _, ngettext, pgettext
from stellarisdashboard.parsing import save_copies
from stellarisdashboard.version import VERSION

logger = logging.getLogger(__name__)

MAX_LISTED_IMPORTS = 60
MAX_LOG_LINES = 600  # sent when the log is (re)loaded; polling then appends

# status of a game (or of the dashboard): the dot in the topbar chip and on the page
STATE_IMPORTING = "importing"
STATE_PROBLEM = "problem"
STATE_IDLE = "idle"  # watching, nothing to do
STATE_OFF = "off"  # not watching for saves

_LEVELS = {"all": logging.NOTSET, "problems": logging.WARNING}


# ----------------------------------------------------------------------------- formatting


def format_duration(seconds: Optional[float], whole: bool = False) -> str:
    """:param whole: Whole seconds, e.g. for a time that counts up while the page is open."""
    if seconds is None:
        return "–"
    if whole and seconds < 60:
        return f"{int(seconds)} s"
    if seconds < 1:
        return f"{seconds * 1000:.0f} ms"
    if seconds < 10:
        return f"{seconds:.2f} s"
    if seconds < 60:
        return f"{seconds:.1f} s"
    minutes, secs = divmod(int(round(seconds)), 60)
    if minutes < 60:
        return f"{minutes} min {secs} s"
    hours, minutes = divmod(minutes, 60)
    return f"{hours} h {minutes} min"


def format_bytes(size: Optional[int]) -> str:
    if size is None:
        return "–"
    value = float(size)
    for unit in ("B", "KB", "MB", "GB"):
        if value < 1024 or unit == "GB":
            return f"{value:.0f} {unit}" if unit == "B" or value >= 100 else f"{value:.1f} {unit}"
        value /= 1024
    return f"{size} B"


def format_clock(timestamp: Optional[float]) -> str:
    return time.strftime("%H:%M:%S", time.localtime(timestamp)) if timestamp else "–"


def format_when(timestamp: Optional[float], now: Optional[float] = None) -> str:
    """The time of day if `timestamp` is today, otherwise the date (and the time, if this year)."""
    if not timestamp:
        return "–"
    then, today = time.localtime(timestamp), time.localtime(now or time.time())
    if then[:3] == today[:3]:
        return time.strftime("%H:%M:%S", then)
    if then.tm_year == today.tm_year:
        return time.strftime("%m-%d %H:%M", then)
    return time.strftime("%Y-%m-%d", then)


def format_timestamp(timestamp: Optional[float]) -> str:
    return time.strftime("%Y-%m-%d %H:%M:%S", time.localtime(timestamp)) if timestamp else "–"


def format_iso(timestamp: Optional[float]) -> str:
    return time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(timestamp)) if timestamp else ""


def format_ago(timestamp: Optional[float], now: Optional[float] = None) -> str:
    if not timestamp:
        return ""
    seconds = max(0, int((now or time.time()) - timestamp))
    if seconds < 10:
        # Translators: how long ago something happened
        return _("just now")
    if seconds < 60:
        return ngettext("%(num)s second ago", "%(num)s seconds ago", seconds)
    if seconds < 3600:
        return ngettext("%(num)s minute ago", "%(num)s minutes ago", seconds // 60)
    if seconds < 86400:
        return ngettext("%(num)s hour ago", "%(num)s hours ago", seconds // 3600)
    return ngettext("%(num)s day ago", "%(num)s days ago", seconds // 86400)


def source_label(source: str) -> str:
    return {
        # Translators: how a save was imported, shown in the list of imports on the Activity page
        activity.SOURCE_WATCHER: pgettext("import source", "New save"),
        activity.SOURCE_IMPORT: pgettext("import source", "Import Saves"),
        activity.SOURCE_REPROCESS: pgettext("import source", "Reprocessed"),
    }.get(source, source)


def outcome_label(outcome: str) -> str:
    return {
        # Translators: result of importing a save, shown in the list of imports on the Activity page
        activity.OUTCOME_IMPORTED: pgettext("import result", "Imported"),
        # Translators: result of importing a save: imported, but some of its data could not be read
        activity.OUTCOME_PARTIAL: pgettext("import result", "Partly imported"),
        # Translators: result of importing a save whose date was already imported
        activity.OUTCOME_SKIPPED: pgettext("import result", "Already imported"),
        activity.OUTCOME_FAILED: pgettext("import result", "Failed"),
    }.get(outcome, outcome)


@flask_app.context_processor
def inject_activity_helpers():
    return dict(
        format_duration=format_duration,
        format_bytes=format_bytes,
        format_clock=format_clock,
        format_when=format_when,
        format_timestamp=format_timestamp,
        format_iso=format_iso,
        format_ago=format_ago,
        source_label=source_label,
        outcome_label=outcome_label,
        short_logger_name=activity.short_logger_name,
        strip_game_prefix=activity.strip_game_prefix,
        run_chip=run_chip,
        now=time.time,
    )


# ----------------------------------------------------------------------------- live status


@dataclasses.dataclass
class Status:
    state: str
    running: List[import_worker.QueuedJob]
    waiting: List[import_worker.QueuedJob]
    job: Optional[bulk_import.ImportJob]  # the Import Saves job, if it concerns this scope
    last: Optional[activity.ImportRecord]
    watcher: activity.WatcherState
    warnings: int
    errors: int
    keep_failed_saves: bool = True

    @property
    def summary(self) -> str:
        """One line, e.g. for the tooltip of the topbar chip."""
        if self.running:
            return _("Importing %(save)s", save=self.running[0].save_file.name)
        if self.job is not None and self.job.is_active:
            return _("Importing %(done)s/%(total)s", done=self.job.done, total=self.job.total)
        if self.waiting:
            return ngettext("%(num)s queued", "%(num)s queued", len(self.waiting))
        if self.state == STATE_PROBLEM:
            return _("Last import failed")
        if self.state == STATE_OFF:
            if self.watcher.started_at and not self.watcher.path_exists:
                return _("Save folder not found")
            return _("Not watching")
        if self.last is not None:
            return _("Up to date (%(ago)s)", ago=format_ago(self.last.finished_at))
        return _("Watching")


def _job_concerns(job: Optional[bulk_import.ImportJob], game_id: Optional[str]) -> bool:
    if job is None:
        return False
    if game_id is None:
        return True
    return job.game_id == game_id or game_id in (job.reprocess_game_ids or [])


def get_status(game_id: Optional[str] = None) -> Status:
    pool = import_worker.current_import_worker()
    jobs = [j for j in (pool.snapshot() if pool else []) if game_id is None or j.game_id == game_id]
    running = [j for j in jobs if j.state == import_worker.QueuedJob.RUNNING]
    waiting = [j for j in jobs if j.state != import_worker.QueuedJob.RUNNING]
    job = bulk_import.get_current_job()
    if not _job_concerns(job, game_id):
        job = None
    last = activity.STORE.last_import(game_id)
    watcher = activity.STORE.watcher
    watching = watcher.started_at is not None and not watcher.stopped and watcher.path_exists
    warnings, errors = activity.LOG.problem_counts(game_id)
    if running or waiting or (job is not None and job.is_active):
        state = STATE_IMPORTING
    elif last is not None and last.is_problem:
        state = STATE_PROBLEM
    elif not watching:
        state = STATE_OFF
    else:
        state = STATE_IDLE
    return Status(state, running, waiting, job, last, watcher, warnings, errors, keep_failed_saves=bool(config.CONFIG.keep_failed_saves))


def run_chip(game_id: Optional[str] = None, date: Optional[str] = None, seen: Optional[int] = None) -> Dict[str, Any]:
    """The status chip in the topbar. `date` is the game's date shown by the page."""
    status = get_status(game_id or None)
    last = status.last
    if game_id and last is not None and last.game_date and last.outcome != activity.OUTCOME_FAILED:
        if not date or last.game_date > date:
            date = last.game_date  # imported after the page was rendered
    seq = activity.STORE.last_import_seq
    fresh = problems = []
    if seen is not None and seq > seen:
        new = [r for r in activity.STORE.imports(game_id or None) if r.seq > seen]
        fresh = [r for r in new if r.outcome in (activity.OUTCOME_IMPORTED, activity.OUTCOME_PARTIAL)]
        problems = [r for r in new if r.is_problem]
    labels = {
        STATE_IMPORTING: _("Importing"),
        STATE_PROBLEM: _("Import errors"),
        # Translators: status in the topbar: the dashboard waits for new saves
        STATE_IDLE: _("Watching"),
        STATE_OFF: _("Not watching"),
    }
    chip = dict(
        game_id=game_id or "",
        date=date or "",
        state=status.state,
        label=labels[status.state],
        title=status.summary,
        seq=seq,
        fresh=bool(fresh),
        problems=problems,
        href=flask.url_for("activity_page", game_id=game_id) if game_id else flask.url_for("activity_page"),
    )
    chip["version"] = chip_version(chip)
    return chip


def chip_version(chip: Dict[str, Any]) -> str:
    """A short fingerprint of what the chip shows. The chip sends the one it was rendered with, and a poll
    that finds the same one has nothing to swap."""
    shown = (chip["href"], chip["state"], chip["label"], chip["title"], chip["date"], chip["seq"], chip["fresh"])
    return hashlib.blake2s(repr(shown).encode(), digest_size=6).hexdigest()


# ----------------------------------------------------------------------------- page data


def _game_info(game_id: str) -> Optional[Dict[str, Any]]:
    return datamodel.get_available_games_dict().get(game_id)


def _database_facts(game_id: str) -> Dict[str, Any]:
    db_file = config.CONFIG.db_path / f"{game_id}.db"
    facts: Dict[str, Any] = dict(db_file=str(db_file), db_size=None, num_gamestates=0, first_date=None, last_date=None)
    if not db_file.exists():
        return facts
    size = 0
    for suffix in ("", "-wal", "-shm"):
        try:
            size += os.path.getsize(f"{db_file}{suffix}")
        except OSError:
            pass
    facts["db_size"] = size
    try:
        with datamodel.get_db_session(game_id) as session:
            query = session.query(datamodel.GameState.date)
            first = query.order_by(datamodel.GameState.date.asc()).first()
            last = query.order_by(datamodel.GameState.date.desc()).first()
            facts["num_gamestates"] = session.query(datamodel.GameState.gamestate_id).count()
            facts["first_date"] = datamodel.days_to_date(first[0]) if first else None
            facts["last_date"] = datamodel.days_to_date(last[0]) if last else None
    except Exception:
        logger.warning(f"Could not read the database of {game_id}", exc_info=True)
    return facts


def _save_folder_facts(game_id: str) -> Dict[str, Any]:
    save_path = config.CONFIG.save_file_path
    facts: Dict[str, Any] = dict(folder=None, num_saves=0, num_missing=0)
    if save_path is None or not save_path.is_dir():
        return facts
    folder = save_path / game_id
    if not folder.is_dir():
        return facts
    facts["folder"] = str(folder)
    try:
        plan = bulk_import.get_import_plan(game_id, save_path)
    except bulk_import.ImportRefused:
        return facts
    except Exception:
        logger.warning(f"Could not list the saves of {game_id}", exc_info=True)
        return facts
    facts["num_saves"] = plan.num_saves
    facts["num_missing"] = len(plan.to_import)
    return facts


def _timing_rows(records: List[activity.ImportRecord]) -> List[Dict[str, Any]]:
    """The imports, newest first, with 2-stage timing bars (as % of the longest)."""
    shown = list(reversed(records))[:MAX_LISTED_IMPORTS]
    longest = max((r.total_seconds or 0 for r in shown), default=0) or 1
    rows = []
    for r in shown:
        segments = []
        for key, label, seconds in (
            ("parse", _("Parse"), r.parse_seconds),
            ("import", _("Import"), r.import_seconds),
        ):
            if seconds:
                segments.append(dict(key=key, label=label, seconds=seconds, width=100 * seconds / longest))
        rows.append(dict(record=r, segments=segments))
    return rows


def _kpis(
    game_id: Optional[str],
    counts: Dict[str, int],
    summary: Dict[str, Any],
    db: Optional[Dict[str, Any]] = None,
    saves: Optional[Dict[str, Any]] = None,
) -> List[Dict[str, Any]]:
    imported, partial = counts.get(activity.OUTCOME_IMPORTED, 0), counts.get(activity.OUTCOME_PARTIAL, 0)
    failed, skipped = counts.get(activity.OUTCOME_FAILED, 0), counts.get(activity.OUTCOME_SKIPPED, 0)
    meta = []
    if partial or failed:
        meta.append(ngettext("%(num)s with errors", "%(num)s with errors", partial + failed))
    if skipped:
        meta.append(ngettext("%(num)s already imported", "%(num)s already imported", skipped))
    tiles = []
    if game_id and db is not None:
        tiles.append(dict(
            label=_("Gamestates"),
            value=f"{db['num_gamestates']:,}",
            meta=f"{db['first_date']} – {db['last_date']}" if db["first_date"] else "",
        ))
        db_meta = ""
        db_tone = ""
        db_href = None
        if saves and saves["folder"] and saves["num_missing"]:
            db_meta = ngettext("%(num)s save not imported", "%(num)s saves not imported", saves["num_missing"])
            db_tone = "warn"
            db_href = "/import/"
        tiles.append(dict(
            label=_("Database"),
            value=format_bytes(db["db_size"]),
            meta=db_meta,
            tone=db_tone,
            href=db_href,
        ))
    else:
        available = len(datamodel.get_available_games_dict())
        active = len(activity.STORE.game_ids())
        tiles.append(dict(
            label=_("Games"),
            value=str(available),
            meta=ngettext("%(num)s active", "%(num)s active", active) if active else "",
        ))
    tiles.append(dict(
        label=_("Session imports"),
        value=str(imported + partial),
        meta=" · ".join(meta),
        tone="neg" if partial or failed else "",
    ))
    tiles.append(dict(
        # Translators: the median time to import a save, a tile on the Activity page
        label=_("Import time"),
        value=format_duration(summary["median"]),
        meta=_("last %(last)s · max %(slowest)s", last=format_duration(summary["last"]), slowest=format_duration(summary["slowest"]))
        if summary["count"] else "",
    ))
    return tiles


def _imports_context(
    game_id: Optional[str],
    db: Optional[Dict[str, Any]] = None,
    saves: Optional[Dict[str, Any]] = None,
) -> Dict[str, Any]:
    records = activity.STORE.imports(game_id)
    counts = activity.STORE.outcome_counts(game_id)
    summary = activity.summarize_timings(records)
    if game_id:
        if db is None:
            db = _database_facts(game_id)
        if saves is None:
            saves = _save_folder_facts(game_id)
    return dict(
        game_id=game_id or "",
        imports_seq=activity.STORE.last_import_seq_for(game_id),
        kpis=_kpis(game_id, counts, summary, db=db, saves=saves),
        rows=_timing_rows(records),
        num_imports=sum(counts.values()),
        show_game_column=game_id is None,
        keep_failed_saves=bool(config.CONFIG.keep_failed_saves),
    )


def _dashboard_facts() -> List[Dict[str, Any]]:
    c = config.CONFIG
    log_file = c.base_output_path / "log.txt"
    steps = {
        activity.STEP_GAME_TEXT: _("Load game text"),
        activity.STEP_DATABASES: _("Open databases"),
    }
    startup = [
        (steps.get(step, step), format_duration(seconds) if ok else _("failed (%(duration)s)", duration=format_duration(seconds)))
        for step, seconds, ok in activity.STORE.startup_steps
    ]
    pool = import_worker.current_import_worker()
    return [
        dict(label=_("Version"), value=VERSION),
        dict(label=_("Running since"), value=f"{time.strftime('%Y-%m-%d %H:%M', time.localtime(activity.STORE.started_at))} ({format_duration(time.time() - activity.STORE.started_at)})"),
        *[dict(label=label, value=value) for label, value in startup],
        dict(label=_("Import workers"), value=str(pool.size if pool else c.threads)),
        dict(label=_("Log level"), value=c.log_level, href="/settings/#setting-log_level"),
        dict(label=_("Log file"), value=str(log_file) if c.log_to_file else _("Off"), path=c.log_to_file, href="/settings/#setting-log_to_file"),
        dict(label=_("Settings file"), value=str(config.settings_file_path()), path=True),
        dict(label=_("Output folder"), value=str(c.base_output_path), path=True),
        dict(label=_("Save folder"), value=str(c.save_file_path), path=True, ok=c.save_file_path_is_valid, href="/settings/#setting-save_file_path"),
        dict(label=_("Stellaris install"), value=str(c.stellaris_install_path), path=True, ok=c.stellaris_install_path_is_valid, href="/settings/#setting-stellaris_install_path"),
        dict(label=_("Stellaris user data"), value=str(c.stellaris_user_data_path), path=True, ok=c.stellaris_user_data_path_is_valid, href="/settings/#setting-stellaris_user_data_path"),
        dict(label=_("Python"), value=f"{platform.python_version()} · {platform.system()} {platform.release()}" + (" · frozen" if getattr(sys, "frozen", False) else "")),
    ]


def _game_fact_groups(
    game_id: str,
    game: Optional[Dict[str, Any]],
    db: Dict[str, Any],
    saves: Dict[str, Any],
) -> Tuple[List[Dict[str, Any]], List[Dict[str, Any]]]:
    db_facts = [dict(label=_("Game ID"), value=game_id, mono=True, copyable=True)]
    if game:
        db_facts.append(dict(label=_("Galaxy"), value=f"{game['galaxy']} · {game['difficulty']}"))
        db_facts.append(dict(label=_("Last written"), value=str(game["last_updated"])))
    db_facts.append(dict(label=_("Database file"), value=db["db_file"], path=True))

    save_facts: List[Dict[str, Any]] = []
    if saves["folder"]:
        save_facts.append(dict(label=_("Save folder"), value=saves["folder"], path=True))
        missing = saves["num_missing"]
        save_facts.append(dict(
            label=_("Files in folder"),
            value=str(saves["num_saves"])
            + (" · " + ngettext("%(num)s not imported", "%(num)s not imported", missing) if missing else ""),
            href="/import/" if missing else None,
            ok=not missing,
            warn_only=True,
        ))
    else:
        save_facts.append(dict(label=_("Save folder"), value=_("Not found"), ok=False, warn_only=True))
    kept = save_copies.list_kept_copies(game_id)
    save_facts.append(dict(
        label=_("Failed save copies"),
        value=str(len(kept)),
        href="/import/#failed-saves" if kept else None,
        ok=not kept,
        warn_only=True,
    ))
    return db_facts, save_facts


def _games_list() -> List[Dict[str, Any]]:
    games = datamodel.get_available_games_dict()
    ids = list(dict.fromkeys(activity.STORE.game_ids() + list(games)))
    result = []
    for game_id in ids:
        records = activity.STORE.imports(game_id)
        game = games.get(game_id)
        result.append(dict(
            game_id=game_id,
            name=game["country_name"] if game else game_id,
            date=game["game_date"] if game else "",
            imported=sum(1 for r in records if r.outcome in (activity.OUTCOME_IMPORTED, activity.OUTCOME_PARTIAL)),
            problems=sum(1 for r in records if r.is_problem),
            href=flask.url_for("activity_page", game_id=game_id),
        ))
    return result


def _known_game(game_id: str) -> Optional[str]:
    """Exact match against recorded, active, logged, or available games only (no prefix/glob/path traversal)."""
    if game_id in activity.STORE.game_ids() or game_id in datamodel.get_available_games_dict():
        return game_id
    pool = import_worker.current_import_worker()
    if pool and any(j.game_id == game_id for j in pool.snapshot()):
        return game_id
    if game_id in activity.LOG.game_ids():
        return game_id
    return None


def _resolve_game(game_id: str) -> Optional[str]:
    """The game ID, also of a game that has no database yet but was imported (or failed) in this run."""
    if game_id in activity.STORE.game_ids():
        return game_id
    matches = datamodel.get_known_games(game_id)
    return matches[0] if matches else None


# ----------------------------------------------------------------------------- routes


@flask_app.route("/activity/")
@flask_app.route("/activity")
@flask_app.route("/activity/<game_id>")
def activity_page(game_id=""):
    shell_game = None
    game = None
    if game_id:
        shell_game = _resolve_game(game_id)
        if shell_game is None:
            return render_template("404_page.html", game_not_found=True, missing_game=game_id)
        game = _game_info(shell_game)
    show_all = bool(shell_game and request.args.get("scope") == "all")
    data_scope = None if show_all else shell_game
    db = None
    saves = None
    game_db_facts: List[Dict[str, Any]] = []
    game_save_facts: List[Dict[str, Any]] = []
    if data_scope:
        db = _database_facts(data_scope)
        saves = _save_folder_facts(data_scope)
        game_db_facts, game_save_facts = _game_fact_groups(data_scope, game, db, saves)
    context = dict(
        scope=data_scope,
        status=get_status(data_scope),
        facts=[] if data_scope else _dashboard_facts(),
        game_db_facts=game_db_facts,
        game_save_facts=game_save_facts,
        games=_games_list() if data_scope is None else [],
        log=_log_context(data_scope),
        **_imports_context(data_scope, db=db, saves=saves),
    )
    if shell_game:
        context.update(
            game_name=shell_game,
            country=game["country_name"] if game else shell_game,
            current_date=game["game_date"] if game else "",
        )
    return render_template("activity_page.html", **context)


@flask_app.route("/activity/status")
def activity_status():
    """The status card, polled while the page is open."""
    raw_game = request.args.get("game") or ""
    if raw_game:
        scope = _known_game(raw_game)
        if scope is None:
            return "", 404
    else:
        scope = None
    return render_template("_activity_status.html", scope=scope, status=get_status(scope))


@flask_app.route("/activity/imports")
def activity_imports():
    """The imports, polled while the page is open: 204 (keep what is shown) unless there are new ones."""
    raw_game = request.args.get("game") or ""
    if raw_game:
        scope = _known_game(raw_game)
        if scope is None:
            return "", 404
    else:
        scope = None
    known = request.args.get("known", type=int)
    if known is not None and known == activity.STORE.last_import_seq_for(scope):
        return "", 204
    return render_template("_activity_imports.html", scope=scope, **_imports_context(scope))


def _log_filters(scope: Optional[str] = None):
    args = request.args
    return dict(
        game_id=scope,
        level=args.get("level") if args.get("level") in _LEVELS else "all",
        details=args.get("details") == "1",
        general=args.get("general", "0" if scope else "1") == "1",
        query=args.get("q", "").strip()[:200],
    )


def _log_entries_with_seq(filters, after: int = 0, limit: Optional[int] = MAX_LOG_LINES):
    return activity.LOG.entries_with_seq(
        game_id=filters["game_id"],
        after=after,
        min_level=_LEVELS[filters["level"]],
        include_details=filters["details"],
        include_general=filters["general"],
        query=filters["query"],
        limit=limit,
    )


def _log_context(scope: Optional[str]) -> Dict[str, Any]:
    # a game's page starts with the game's own messages; the whole dashboard's with all
    filters = dict(game_id=scope, level="all", details=False, general=scope is None, query="")
    entries, last_seq = _log_entries_with_seq(filters)
    return dict(
        entries=entries,
        last_seq=last_seq,
        max_lines=MAX_LOG_LINES,
        capacity=activity.MAX_LOG_ENTRIES,
    )


@flask_app.route("/activity/log")
def activity_log():
    """Log lines: with `after`, those newer than that sequence number (to append), otherwise the latest."""
    raw_game = request.args.get("game") or ""
    if raw_game:
        scope = _known_game(raw_game)
        if scope is None:
            return "", 404
    else:
        scope = None
    filters = _log_filters(scope)
    after = request.args.get("after", type=int)
    entries, last_seq = _log_entries_with_seq(filters, after=after or 0)
    response = flask_app.make_response(
        render_template("_activity_log_lines.html", entries=entries, scope=filters["game_id"])
    )
    response.headers["X-Log-Seq"] = str(last_seq)
    return response


@flask_app.route("/activity/log.txt")
def activity_log_text():
    """The log as text, with the filters of the page, e.g. to attach to a bug report."""
    raw_game = request.args.get("game") or ""
    if raw_game:
        scope = _known_game(raw_game)
        if scope is None:
            return "", 404
    else:
        scope = None
    filters = _log_filters(scope)
    entries, _ = _log_entries_with_seq(filters, limit=None)
    lines = []
    for e in entries:
        stamp = time.strftime("%Y-%m-%d %H:%M:%S", time.localtime(e.time))
        lines.append(f"{stamp} - {e.logger} - {e.level_name} - {e.message}")
        if e.detail:
            lines.append(e.detail)
    safe_game = re.sub(r"[\r\n/\\]+", "_", scope) if scope else ""
    name = f"stellaris-dashboard-log{'-' + safe_game if safe_game else ''}.txt"
    payload = ("\n".join(lines) + "\n").encode("utf-8")
    return flask.send_file(io.BytesIO(payload), mimetype="text/plain; charset=utf-8", as_attachment=True, download_name=name)


@flask_app.route("/activity/chip")
def activity_chip():
    """The topbar status chip, polled on every page. New problems since `seen` also show a toast."""
    raw_game = request.args.get("game") or ""
    if raw_game:
        scope = _known_game(raw_game)
        if scope is None:
            return "", 204
    else:
        scope = None
    chip = run_chip(scope, request.args.get("date") or None, request.args.get("seen", type=int))
    if not chip["problems"] and request.args.get("v") == chip["version"]:
        return "", 204  # the chip on the page already shows this; htmx does not swap on 204
    html = render_template("_run_chip.html", chip=chip)
    if chip["problems"]:
        r = chip["problems"][-1]
        message = _("%(save)s of %(game)s: %(result)s", save=r.save_name, game=r.game_id, result=outcome_label(r.outcome))
        html += (
            '<div id="toast-slot" hx-swap-oob="innerHTML">'
            f'<div class="toast toast--error" role="status">{escape(message)}</div></div>'
        )
    return html
