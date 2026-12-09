"""
The Activity page: what the dashboard did since it started, so nobody needs its terminal.

/activity/<game_id> shows one game: whether its saves are being imported, its imported saves
with their timings and logs, the slowest import steps, the game's log messages and where its data
is. /activity/ shows the same for the whole dashboard since it started, plus the save watcher, the
import workers and the startup. The topbar of every page has a small status chip that links here.

The data comes from stellarisdashboard.activity (in memory) and, for a game's imports, from the
game's database (datamodel.ImportLog, which keeps them across restarts). It is refreshed by
polling: the status part every few seconds, the imports when there is a new one, the log
incrementally.
"""

import dataclasses
import logging
import os
import platform
import sys
import time
from typing import Any, Dict, List, Optional, Tuple

import flask
import sqlalchemy
from flask import render_template, request
from markupsafe import escape

from stellarisdashboard import activity, bulk_import, config, datamodel, import_worker
from stellarisdashboard.dashboard_app import flask_app
from stellarisdashboard.i18n import gettext as _, ngettext, pgettext
from stellarisdashboard.parsing import save_copies
from stellarisdashboard.version import VERSION

logger = logging.getLogger(__name__)

MAX_LISTED_IMPORTS = 60
STORED_IMPORTS_READ = 200  # of a game's stored imports, the most recent ones are listed and timed
MAX_LOG_LINES = 600  # sent when the log is (re)loaded; polling then appends
MAX_LISTED_PROCESSORS = 10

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
        format_ago=format_ago,
        source_label=source_label,
        outcome_label=outcome_label,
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
    # on a game's page, if no save of the game was imported in this run: its last stored import
    earlier: Optional[activity.ImportRecord] = None

    @property
    def summary(self) -> str:
        """One line, e.g. for the tooltip of the topbar chip."""
        if self.running:
            return _("Importing %(save)s", save=self.running[0].save_file.name)
        if self.job is not None and self.job.is_active:
            return _("Importing saves: %(done)s of %(total)s", done=self.job.done, total=self.job.total)
        if self.waiting:
            return ngettext("%(num)s save waiting to be imported", "%(num)s saves waiting to be imported", len(self.waiting))
        if self.state == STATE_PROBLEM:
            return _("The last save had errors")
        if self.state == STATE_OFF:
            if self.watcher.started_at and not self.watcher.path_exists:
                return _("The save files folder was not found")
            return _("Not watching for new saves")
        if self.last is not None:
            return _("Up to date, last save imported %(ago)s", ago=format_ago(self.last.finished_at))
        return _("Watching for new saves")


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
    return Status(state, running, waiting, job, last, watcher, warnings, errors)


def page_status(game_id: Optional[str]) -> Status:
    """The status for the card of the Activity page (the chip uses get_status, which is cheaper)."""
    status = get_status(game_id)
    if game_id and status.last is None:
        status.earlier = _last_stored_import(game_id)
    return status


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
    return dict(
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
    """The imports, newest first, with the segments of their timing bars (as % of the longest)."""
    shown = list(reversed(records))[:MAX_LISTED_IMPORTS]
    longest = max((r.total_seconds or 0 for r in shown), default=0) or 1
    rows = []
    for r in shown:
        segments = []
        for key, label, seconds in (
            ("parse", _("Reading the save"), r.parse_seconds),
            ("process", _("Processing the data"), r.processing_seconds),
            ("commit", _("Writing to the database"), r.commit_seconds),
        ):
            if seconds:
                segments.append(dict(key=key, label=label, seconds=seconds, width=100 * seconds / longest))
        processors = sorted((p for p in r.processors if p.status != "skipped"), key=lambda p: -p.seconds)
        slowest = processors[0].seconds if processors else 0
        rows.append(
            dict(
                record=r,
                segments=segments,
                processors=[
                    dict(p=p, width=100 * p.seconds / slowest if slowest else 0)
                    for p in processors[:MAX_LISTED_PROCESSORS]
                ],
                more_processors=max(0, len(processors) - MAX_LISTED_PROCESSORS),
                skipped=[p.processor for p in r.processors if p.status == "skipped"],
            )
        )
    return rows


def _count_outcomes(records: List[activity.ImportRecord]) -> Dict[str, int]:
    counts: Dict[str, int] = {}
    for r in records:
        counts[r.outcome] = counts.get(r.outcome, 0) + 1
    return counts


def _kpis(game_id: Optional[str], counts: Dict[str, int], summary: Dict[str, Any], db: Optional[Dict[str, Any]]):
    imported, partial = counts.get(activity.OUTCOME_IMPORTED, 0), counts.get(activity.OUTCOME_PARTIAL, 0)
    failed, skipped = counts.get(activity.OUTCOME_FAILED, 0), counts.get(activity.OUTCOME_SKIPPED, 0)
    tiles = []
    if db is not None:
        tiles.append(dict(
            label=_("Gamestates in the database"),
            value=f"{db['num_gamestates']:,}",
            meta=f"{db['first_date']} – {db['last_date']}" if db["first_date"] else "",
        ))
        tiles.append(dict(label=_("Database size"), value=format_bytes(db["db_size"]), meta=""))
    else:
        tiles.append(dict(label=_("Games"), value=str(len(datamodel.get_available_games_dict())), meta=""))
    meta = []
    if partial or failed:
        meta.append(ngettext("%(num)s with errors", "%(num)s with errors", partial + failed))
    if skipped:
        meta.append(ngettext("%(num)s already imported", "%(num)s already imported", skipped))
    tiles.append(dict(
        label=_("Saves imported") if game_id else _("Saves imported since the start"),
        value=str(imported + partial),
        meta=" · ".join(meta),
        tone="neg" if partial or failed else "",
    ))
    tiles.append(dict(
        # Translators: the median time to import a save, a tile on the Activity page
        label=_("Typical import time"),
        value=format_duration(summary["median"]),
        meta=_("last %(last)s · slowest %(slowest)s", last=format_duration(summary["last"]), slowest=format_duration(summary["slowest"]))
        if summary["count"] else "",
    ))
    return tiles


def _processor_bars(summary: Dict[str, Any]) -> List[Dict[str, Any]]:
    processors = summary["processors"][:MAX_LISTED_PROCESSORS]
    longest = max((mean for _name, mean, _max, _n in processors), default=0) or 1
    return [
        dict(name=name, mean=mean, worst=worst, n=n, width=100 * mean / longest)
        for name, mean, worst, n in processors
    ]


def _stored_imports(game_id: str) -> Tuple[List[activity.ImportRecord], Dict[str, int]]:
    """
    The most recent imports stored in the game's database, oldest first, and the number of all
    stored imports per outcome.
    """
    if not (config.CONFIG.db_path / f"{game_id}.db").exists():
        return [], {}
    try:
        with datamodel.get_db_session(game_id) as session:
            rows = (
                session.query(datamodel.ImportLog)
                .order_by(datamodel.ImportLog.import_log_id.desc())
                .limit(STORED_IMPORTS_READ)
                .all()
            )
            counts = dict(
                session.query(datamodel.ImportLog.outcome, sqlalchemy.func.count())
                .group_by(datamodel.ImportLog.outcome)
                .all()
            )
            return [activity.record_from_row(row, game_id) for row in reversed(rows)], counts
    except Exception:
        logger.warning(f"Could not read the stored imports of {game_id}", exc_info=True)
        return [], {}


def _last_stored_import(game_id: str) -> Optional[activity.ImportRecord]:
    if not (config.CONFIG.db_path / f"{game_id}.db").exists():
        return None
    try:
        with datamodel.get_db_session(game_id) as session:
            row = session.query(datamodel.ImportLog).order_by(datamodel.ImportLog.import_log_id.desc()).first()
            return activity.record_from_row(row, game_id) if row is not None else None
    except Exception:
        logger.warning(f"Could not read the stored imports of {game_id}", exc_info=True)
        return None


def game_imports(game_id: str) -> Tuple[List[activity.ImportRecord], Dict[str, int]]:
    """
    The game's recent imports, oldest first: those stored in its database and those of this run
    that were not stored (e.g. the worker died, or the game has no database). Also the number of
    all of them per outcome.
    """
    stored, counts = _stored_imports(game_id)
    unstored = [r for r in activity.STORE.imports(game_id) if r.log_id is None]
    for outcome, n in _count_outcomes(unstored).items():
        counts[outcome] = counts.get(outcome, 0) + n
    records = sorted(stored + unstored, key=lambda r: r.finished_at)
    return records, counts


def _imports_context(game_id: Optional[str]) -> Dict[str, Any]:
    if game_id:
        records, counts = game_imports(game_id)
    else:
        records = activity.STORE.imports()
        counts = _count_outcomes(records)
    summary = activity.summarize_timings(records)
    db = _database_facts(game_id) if game_id else None
    return dict(
        game_id=game_id or "",
        imports_seq=activity.STORE.last_import_seq,
        kpis=_kpis(game_id, counts, summary, db),
        rows=_timing_rows(records),
        num_imports=sum(counts.values()),
        processor_bars=_processor_bars(summary),
        summary=summary,
        show_game_column=game_id is None,
        stored_limit=datamodel.ImportLog.MAX_STORED_IMPORTS,
    )


def _dashboard_facts() -> List[Dict[str, Any]]:
    c = config.CONFIG
    log_file = c.base_output_path / "log.txt"
    steps = {
        activity.STEP_GAME_TEXT: _("Loading the game's text"),
        activity.STEP_DATABASES: _("Opening the databases"),
    }
    startup = [
        (steps.get(step, step), format_duration(seconds) if ok else _("failed after %(duration)s", duration=format_duration(seconds)))
        for step, seconds, ok in activity.STORE.startup_steps
    ]
    pool = import_worker.current_import_worker()
    return [
        dict(label=_("Version"), value=VERSION),
        dict(label=_("Running since"), value=f"{time.strftime('%Y-%m-%d %H:%M', time.localtime(activity.STORE.started_at))} ({format_duration(time.time() - activity.STORE.started_at)})"),
        *[dict(label=label, value=value) for label, value in startup],
        dict(label=_("Import worker processes"), value=str(pool.size if pool else c.threads)),
        dict(label=_("Log level"), value=c.log_level, href="/settings/#setting-log_level"),
        dict(label=_("Log file"), value=str(log_file) if c.log_to_file else _("Off"), mono=c.log_to_file, href="/settings/#setting-log_to_file"),
        dict(label=_("Settings file"), value=str(config.settings_file_path()), mono=True),
        dict(label=_("Output folder"), value=str(c.base_output_path), mono=True),
        dict(label=_("Save files folder"), value=str(c.save_file_path), mono=True, ok=c.save_file_path_is_valid, href="/settings/#setting-save_file_path"),
        dict(label=_("Stellaris install folder"), value=str(c.stellaris_install_path), mono=True, ok=c.stellaris_install_path_is_valid, href="/settings/#setting-stellaris_install_path"),
        dict(label=_("Stellaris user data folder"), value=str(c.stellaris_user_data_path), mono=True, ok=c.stellaris_user_data_path_is_valid, href="/settings/#setting-stellaris_user_data_path"),
        dict(label=_("Python"), value=f"{platform.python_version()} · {platform.system()} {platform.release()}" + (" · frozen" if getattr(sys, "frozen", False) else "")),
    ]


def _game_facts(game_id: str, game: Optional[Dict[str, Any]]) -> List[Dict[str, Any]]:
    db = _database_facts(game_id)
    saves = _save_folder_facts(game_id)
    kept = save_copies.list_kept_copies(game_id)
    facts = [dict(label=_("Game ID"), value=game_id, mono=True)]
    if game:
        facts.append(dict(label=_("Galaxy"), value=f"{game['galaxy']} · {game['difficulty']}"))
        facts.append(dict(label=_("Last written"), value=str(game["last_updated"])))
    facts.append(dict(label=_("Database file"), value=db["db_file"], mono=True))
    if saves["folder"]:
        facts.append(dict(label=_("Save folder"), value=saves["folder"], mono=True))
        missing = saves["num_missing"]
        facts.append(dict(
            label=_("Saves in the folder"),
            value=str(saves["num_saves"])
            + (" · " + ngettext("%(num)s not imported", "%(num)s not imported", missing) if missing else ""),
            href="/import/" if missing else None,
            ok=not missing,
            warn_only=True,
        ))
    else:
        facts.append(dict(label=_("Save folder"), value=_("Not found in the save files folder"), ok=False, warn_only=True))
    facts.append(dict(
        label=_("Kept copies of failed saves"),
        value=str(len(kept)),
        href="/import/#failed-saves" if kept else None,
        ok=not kept,
        warn_only=True,
    ))
    return facts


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
    scope = None
    game = None
    if game_id:
        scope = _resolve_game(game_id)
        if scope is None:
            return render_template("404_page.html", game_not_found=True, missing_game=game_id)
        game = _game_info(scope)
    context = dict(
        scope=scope,
        status=page_status(scope),
        facts=_game_facts(scope, game) if scope else _dashboard_facts(),
        games=_games_list() if scope is None else [],
        log=_log_context(scope),
        **_imports_context(scope),
    )
    if scope:
        context.update(
            game_name=scope,
            country=game["country_name"] if game else scope,
            current_date=game["game_date"] if game else "",
        )
    return render_template("activity_page.html", **context)


@flask_app.route("/activity/status")
def activity_status():
    """The status card, polled while the page is open."""
    scope = request.args.get("game") or None
    return render_template("_activity_status.html", scope=scope, status=page_status(scope))


@flask_app.route("/activity/imports")
def activity_imports():
    """The imports, polled while the page is open: 204 (keep what is shown) unless there are new ones."""
    scope = request.args.get("game") or None
    known = request.args.get("known", type=int)
    if known is not None and known == activity.STORE.last_import_seq:
        return "", 204
    return render_template("_activity_imports.html", scope=scope, **_imports_context(scope))


def _log_filters():
    args = request.args
    return dict(
        game_id=args.get("game") or None,
        level=args.get("level") if args.get("level") in _LEVELS else "all",
        details=args.get("details") == "1",
        general=args.get("general", "0" if args.get("game") else "1") == "1",
        query=args.get("q", "").strip()[:200],
    )


def _log_entries(filters, after: int = 0, limit: Optional[int] = MAX_LOG_LINES):
    return activity.LOG.entries(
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
    return dict(
        entries=_log_entries(filters),
        last_seq=activity.LOG.last_seq,
        max_lines=MAX_LOG_LINES,
        capacity=activity.MAX_LOG_ENTRIES,
    )


@flask_app.route("/activity/log")
def activity_log():
    """Log lines: with `after`, those newer than that sequence number (to append), otherwise the latest."""
    filters = _log_filters()
    after = request.args.get("after", type=int)
    entries = _log_entries(filters, after=after or 0)
    response = flask_app.make_response(
        render_template("_activity_log_lines.html", entries=entries, scope=filters["game_id"])
    )
    response.headers["X-Log-Seq"] = str(activity.LOG.last_seq)
    return response


@flask_app.route("/activity/log.txt")
def activity_log_text():
    """The log as text, with the filters of the page, e.g. to attach to a bug report."""
    filters = _log_filters()
    lines = []
    for e in _log_entries(filters, limit=None):
        stamp = time.strftime("%Y-%m-%d %H:%M:%S", time.localtime(e.time))
        lines.append(f"{stamp} - {e.logger} - {e.level_name} - {e.message}")
        if e.detail:
            lines.append(e.detail)
    name = f"stellaris-dashboard-log{'-' + filters['game_id'] if filters['game_id'] else ''}.txt"
    response = flask_app.make_response("\n".join(lines) + "\n")
    response.headers["Content-Type"] = "text/plain; charset=utf-8"
    response.headers["Content-Disposition"] = f'attachment; filename="{name}"'
    return response


@flask_app.route("/activity/chip")
def activity_chip():
    """The topbar status chip, polled on every page. New problems since `seen` also show a toast."""
    chip = run_chip(request.args.get("game") or None, request.args.get("date") or None, request.args.get("seen", type=int))
    html = render_template("_run_chip.html", chip=chip)
    if chip["problems"]:
        r = chip["problems"][-1]
        message = _("%(save)s of %(game)s: %(result)s", save=r.save_name, game=r.game_id, result=outcome_label(r.outcome))
        html += (
            '<div id="toast-slot" hx-swap-oob="innerHTML">'
            f'<div class="toast toast--error" role="status">{escape(message)}</div></div>'
        )
    return html
