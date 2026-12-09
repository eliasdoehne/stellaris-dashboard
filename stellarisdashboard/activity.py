"""
What the dashboard did since it started, for the Activity page: the log, the saves it imported
(with their timings), the state of the save watcher and how long the startup took.

Everything here is kept in memory, bounded, and lost when the dashboard stops. The import worker
processes send their log records and ImportResults to the dashboard process (import_worker), which
records them here. Each worker also stores its imports in the game's database (the import_log
table, see encode_import_details), so that a game's Activity page shows its import history across
restarts.

This module only depends on the standard library, so that config can install the log capture
before anything else is imported.
"""

import collections
import dataclasses
import json
import logging
import pathlib
import statistics
import threading
import time
import zlib
from typing import Any, Deque, Dict, Iterable, List, Optional, Tuple

# log records may name the game they are about with this attribute, e.g. extra={GAME_ATTR: game_id}
GAME_ATTR = "game_id"
# per-step progress records (a data processor started or finished), hidden from the log by default
DETAIL_ATTR = "activity_detail"
DETAIL = {DETAIL_ATTR: True}

MAX_LOG_ENTRIES = 5000
MAX_IMPORTS = 2000
_MAX_DETAIL_CHARS = 12000

# the log of one import, see ImportLogCollector
MAX_IMPORT_LOG_LINES = 200
_MAX_IMPORT_LOG_CHARS = 4000  # per message, with its traceback

# ActivityStore.startup_steps
STEP_GAME_TEXT = "game_text"
STEP_DATABASES = "databases"

# ImportRecord.source
SOURCE_WATCHER = "watcher"
SOURCE_IMPORT = "import"
SOURCE_REPROCESS = "reprocess"

# ImportRecord.outcome
OUTCOME_IMPORTED = "imported"
OUTCOME_PARTIAL = "partial"  # imported, but some data processors failed
OUTCOME_SKIPPED = "skipped"  # a gamestate of the same date was already in the database
OUTCOME_FAILED = "failed"


def game_extra(game_id: Optional[str], **more) -> Dict[str, Any]:
    """``extra`` for a log call about a game, so the Activity page of the game shows it."""
    return {GAME_ATTR: game_id, **more}


@dataclasses.dataclass(frozen=True)
class LogEntry:
    seq: int
    time: float
    level: int
    level_name: str
    logger: str
    message: str  # the first line
    detail: str  # further lines, e.g. a traceback
    game_id: Optional[str]
    is_detail: bool

    @property
    def is_problem(self) -> bool:
        return self.level >= logging.WARNING


class LogCapture(logging.Handler):
    """Keeps the most recent log records of this process in memory."""

    def __init__(self, capacity: int = MAX_LOG_ENTRIES):
        super().__init__()
        self._entries: Deque[LogEntry] = collections.deque(maxlen=capacity)
        self._seq = 0
        self._entries_lock = threading.Lock()
        # renders the traceback of local records; records of the import workers arrive pre-formatted
        self._formatter = logging.Formatter("%(message)s")

    def emit(self, record: logging.LogRecord) -> None:
        if _is_access_log(record):
            return  # one line per HTTP request: noise next to what the dashboard did
        try:
            text = self._formatter.format(record)
        except Exception:
            text = str(record.msg)
        first, _, rest = text.partition("\n")
        if len(rest) > _MAX_DETAIL_CHARS:
            rest = rest[:_MAX_DETAIL_CHARS] + "\n…"
        game_id = getattr(record, GAME_ATTR, None)
        with self._entries_lock:
            self._seq += 1
            self._entries.append(
                LogEntry(
                    seq=self._seq,
                    time=record.created,
                    level=record.levelno,
                    level_name=record.levelname,
                    logger=record.name,
                    message=first,
                    detail=rest.rstrip(),
                    game_id=str(game_id) if game_id is not None else None,
                    is_detail=bool(getattr(record, DETAIL_ATTR, False)) or _is_routine(record),
                )
            )

    @property
    def last_seq(self) -> int:
        return self._seq

    def entries(
        self,
        game_id: Optional[str] = None,
        after: int = 0,
        min_level: int = logging.NOTSET,
        include_details: bool = False,
        include_general: bool = True,
        query: str = "",
        limit: Optional[int] = None,
    ) -> List[LogEntry]:
        """
        Entries after the sequence number `after`, oldest first; with `limit`, the most recent ones.

        :param game_id: Only entries about this game and, with include_general, about no game.
        """
        query = query.casefold()
        with self._entries_lock:
            entries = list(self._entries)
        result = [
            e
            for e in entries
            if e.seq > after
            and e.level >= min_level
            and (include_details or not e.is_detail or e.is_problem)
            and (game_id is None or e.game_id == game_id or (include_general and e.game_id is None))
            and (not query or query in e.message.casefold() or query in e.logger.casefold())
        ]
        if limit is not None:
            result = result[-limit:]
        return result

    def problem_counts(self, game_id: Optional[str] = None) -> Tuple[int, int]:
        """(warnings, errors) in the kept entries, of the game if given."""
        with self._entries_lock:
            entries = list(self._entries)
        warnings = errors = 0
        for e in entries:
            if game_id is not None and e.game_id != game_id:
                continue
            if e.level >= logging.ERROR:
                errors += 1
            elif e.level >= logging.WARNING:
                warnings += 1
        return warnings, errors

    def clear(self) -> None:
        with self._entries_lock:
            self._entries.clear()


@dataclasses.dataclass(frozen=True)
class ProcessorTiming:
    processor: str
    seconds: float
    status: str  # "ok", "failed" or "skipped" (a dependency failed)


@dataclasses.dataclass(frozen=True)
class ImportRecord:
    seq: int
    game_id: str
    save_name: str
    save_path: str
    game_date: Optional[str]
    source: str
    outcome: str
    started_at: Optional[float]  # wall clock, when the worker took the job
    finished_at: float
    save_size: Optional[int]  # bytes
    parse_seconds: Optional[float]
    import_seconds: Optional[float]  # processors and commit
    commit_seconds: Optional[float]
    processors: Tuple[ProcessorTiming, ...]
    errors: Tuple[str, ...]  # one line per failure
    # what the import logged (ImportLogCollector): (ms since started_at, level, logger, text)
    log: Tuple[Tuple[int, int, str, str], ...] = ()
    log_dropped: int = 0  # messages beyond MAX_IMPORT_LOG_LINES
    log_id: Optional[int] = None  # its row in the game's import_log table, if it was stored

    @property
    def key(self) -> str:
        """Identifies the import on the page, whether it was read from the database or not."""
        return f"db-{self.log_id}" if self.log_id is not None else f"run-{self.seq}"

    def log_entries(self) -> List[LogEntry]:
        """The log of the import as entries of the page's log, oldest first."""
        start = self.started_at or self.finished_at
        entries = []
        for offset_ms, level, logger_name, text in self.log:
            first, _, rest = text.partition("\n")
            entries.append(
                LogEntry(
                    seq=0,
                    time=start + offset_ms / 1000,
                    level=level,
                    level_name=logging.getLevelName(level),
                    logger=logger_name,
                    message=first,
                    detail=rest.rstrip(),
                    game_id=self.game_id,
                    is_detail=False,
                )
            )
        return entries

    @property
    def total_seconds(self) -> Optional[float]:
        parts = [s for s in (self.parse_seconds, self.import_seconds) if s is not None]
        return sum(parts) if parts else None

    @property
    def processing_seconds(self) -> Optional[float]:
        """The time of the data processors: the import without the commit."""
        if self.import_seconds is None:
            return None
        return max(0.0, self.import_seconds - (self.commit_seconds or 0.0))

    @property
    def is_problem(self) -> bool:
        return self.outcome in (OUTCOME_FAILED, OUTCOME_PARTIAL)


def outcome_of(result) -> str:
    """The outcome of an import_worker.ImportResult."""
    if result.imported:
        return OUTCOME_PARTIAL if result.failures else OUTCOME_IMPORTED
    if result.parsed and not result.failures and not result.error:
        return OUTCOME_SKIPPED
    return OUTCOME_FAILED


@dataclasses.dataclass
class WatcherState:
    """The live save watcher (cli.f_monitor_saves), if this process runs one."""

    save_path: Optional[str] = None
    started_at: Optional[float] = None
    last_scan_at: Optional[float] = None
    saves_seen: int = 0  # new saves found since the start
    path_exists: bool = False
    stopped: bool = False


class ActivityStore:
    def __init__(self):
        self.started_at = time.time()
        self._lock = threading.Lock()
        self._imports: Deque[ImportRecord] = collections.deque(maxlen=MAX_IMPORTS)
        self._import_seq = 0
        self.watcher = WatcherState()
        # what the startup did: (step, seconds, ok), e.g. loading the game's text
        self.startup_steps: List[Tuple[str, float, bool]] = []

    # ---- imports

    def record_import(self, result, source: str = SOURCE_WATCHER) -> ImportRecord:
        """Record an import_worker.ImportResult."""
        timings = getattr(result, "timings", {}) or {}
        processors = tuple(
            ProcessorTiming(name, float(seconds), status)
            for name, seconds, status in (getattr(result, "processor_timings", None) or [])
        )
        save_file = pathlib.Path(result.save_file)
        with self._lock:
            self._import_seq += 1
            record = ImportRecord(
                seq=self._import_seq,
                game_id=result.game_id,
                save_name=save_file.name,
                save_path=str(save_file),
                game_date=result.game_date,
                source=source,
                outcome=outcome_of(result),
                started_at=getattr(result, "started_at", None),
                finished_at=getattr(result, "finished_at", None) or time.time(),
                save_size=getattr(result, "save_size", None),
                parse_seconds=timings.get("parse"),
                import_seconds=timings.get("import"),
                commit_seconds=getattr(result, "commit_seconds", None),
                processors=processors,
                errors=tuple(result.error_messages()),
                log=tuple(tuple(line) for line in (getattr(result, "log", None) or [])),
                log_dropped=getattr(result, "log_dropped", 0) or 0,
                log_id=getattr(result, "log_id", None),
            )
            self._imports.append(record)
        return record

    @property
    def last_import_seq(self) -> int:
        return self._import_seq

    def imports(self, game_id: Optional[str] = None) -> List[ImportRecord]:
        """The recorded imports, oldest first."""
        with self._lock:
            records = list(self._imports)
        if game_id is not None:
            records = [r for r in records if r.game_id == game_id]
        return records

    def last_import(self, game_id: Optional[str] = None) -> Optional[ImportRecord]:
        with self._lock:
            for record in reversed(self._imports):
                if game_id is None or record.game_id == game_id:
                    return record
        return None

    def game_ids(self) -> List[str]:
        """The games with recorded imports, most recent first."""
        seen = {}
        for record in reversed(self.imports()):
            seen.setdefault(record.game_id, None)
        return list(seen)

    # ---- the watcher and the startup

    def watcher_started(self, save_path) -> None:
        self.watcher = WatcherState(
            save_path=str(save_path) if save_path is not None else None,
            started_at=time.time(),
            path_exists=save_path is not None and pathlib.Path(save_path).is_dir(),
        )

    def watcher_scanned(self, new_saves: int, path_exists: bool) -> None:
        w = self.watcher
        w.last_scan_at = time.time()
        w.saves_seen += new_saves
        w.path_exists = path_exists

    def watcher_stopped(self) -> None:
        self.watcher.stopped = True

    def record_startup_step(self, step: str, seconds: float, ok: bool = True) -> None:
        with self._lock:
            self.startup_steps.append((step, seconds, ok))

    def reset(self) -> None:
        """Forget everything (for the tests)."""
        with self._lock:
            self._imports.clear()
            self.startup_steps = []
        self.watcher = WatcherState()
        self.started_at = time.time()
        LOG.clear()


# ----------------------------------------------------------------------------- the log of an import


def short_logger_name(name: str) -> str:
    return name[len("stellarisdashboard.") :] if name.startswith("stellarisdashboard.") else name


class ImportLogCollector(logging.Handler):
    """
    Collects what one import logs, compactly: the messages, without the per-step progress (the
    timings of the steps are kept anyway) and without the routine lines of the database migration.
    Used by the import worker around each job, in the thread that runs the job.
    """

    def __init__(self, started_at: float):
        super().__init__()
        self.started_at = started_at
        self.lines: List[Tuple[int, int, str, str]] = []
        self.dropped = 0
        self._thread = threading.get_ident()
        self._formatter = logging.Formatter("%(message)s")

    def emit(self, record: logging.LogRecord) -> None:
        if record.thread != self._thread or _is_routine(record):
            return
        if getattr(record, DETAIL_ATTR, False) and record.levelno < logging.WARNING:
            return
        if len(self.lines) >= MAX_IMPORT_LOG_LINES:
            self.dropped += 1
            return
        try:
            text = self._formatter.format(record)
        except Exception:
            text = str(record.msg)
        if len(text) > _MAX_IMPORT_LOG_CHARS:
            text = text[:_MAX_IMPORT_LOG_CHARS] + "\n…"
        offset_ms = max(0, round((record.created - self.started_at) * 1000))
        self.lines.append((offset_ms, record.levelno, short_logger_name(record.name), text.rstrip()))


def without_prefix(lines: List[Tuple[int, int, str, str]], prefix: str) -> List[Tuple[int, int, str, str]]:
    """
    The lines without the prefix the import's messages start with, e.g. "<game ID> <date>" (the
    import names its game and save already), and without the indentation of the terminal.
    """
    result = []
    for offset_ms, level, logger_name, text in lines:
        if prefix and text.startswith(prefix):
            text = text[len(prefix) :].lstrip(" -")
        result.append((offset_ms, level, logger_name, text))
    return result


# status of a processor in the stored details; "ok" is left out
_STATUS_CODES = {"failed": 1, "skipped": 2}
_STATUS_NAMES = {code: name for name, code in _STATUS_CODES.items()}


def encode_import_details(
    processors: Iterable[Tuple[str, float, str]],
    errors: Iterable[str],
    log: Iterable[Tuple[int, int, str, str]],
    log_dropped: int = 0,
    save_path: str = "",
) -> bytes:
    """
    The details of an import for its row in the import_log table: the timing of each data
    processor (in ms), the errors and the log, as zlib-compressed JSON (about 1-2 KB per import).
    """
    data: Dict[str, Any] = {"v": 1}
    if save_path:
        data["f"] = save_path
    procs = []
    for name, seconds, status in processors:
        item = [name, round(seconds * 1000, 1)]
        if status in _STATUS_CODES:
            item.append(_STATUS_CODES[status])
        procs.append(item)
    if procs:
        data["p"] = procs
    errors = list(errors)
    if errors:
        data["e"] = errors
    log = [list(line) for line in log]
    if log:
        data["l"] = log
    if log_dropped:
        data["x"] = log_dropped
    return zlib.compress(json.dumps(data, separators=(",", ":"), ensure_ascii=False).encode("utf-8"), 9)


def decode_import_details(blob: Optional[bytes]) -> Dict[str, Any]:
    """The inverse of encode_import_details; empty details if the blob is missing or unreadable."""
    result: Dict[str, Any] = dict(save_path="", processors=(), errors=(), log=(), log_dropped=0)
    if not blob:
        return result
    try:
        data = json.loads(zlib.decompress(blob).decode("utf-8"))
        result["save_path"] = str(data.get("f", ""))
        result["processors"] = tuple(
            ProcessorTiming(str(item[0]), float(item[1]) / 1000, _STATUS_NAMES.get(item[2], "ok") if len(item) > 2 else "ok")
            for item in data.get("p", ())
        )
        result["errors"] = tuple(str(e) for e in data.get("e", ()))
        result["log"] = tuple((int(o), int(lv), str(name), str(text)) for o, lv, name, text in data.get("l", ()))
        result["log_dropped"] = int(data.get("x", 0))
    except Exception:
        logging.getLogger(__name__).warning("Could not read the details of a stored import", exc_info=True)
    return result


def _ms_to_seconds(ms: Optional[int]) -> Optional[float]:
    return ms / 1000 if ms is not None else None


def record_from_row(row, game_id: str) -> ImportRecord:
    """An ImportRecord of a row of the import_log table (datamodel.ImportLog)."""
    details = decode_import_details(row.details)
    return ImportRecord(
        seq=0,
        game_id=game_id,
        save_name=row.save_name,
        save_path=details["save_path"] or row.save_name,
        game_date=row.game_date,
        source=row.source,
        outcome=row.outcome,
        started_at=row.started_at,
        finished_at=row.finished_at,
        save_size=row.save_size,
        parse_seconds=_ms_to_seconds(row.parse_ms),
        import_seconds=_ms_to_seconds(row.import_ms),
        commit_seconds=_ms_to_seconds(row.commit_ms),
        processors=details["processors"],
        errors=details["errors"],
        log=details["log"],
        log_dropped=details["log_dropped"],
        log_id=row.import_log_id,
    )


def summarize_timings(records: Iterable[ImportRecord]) -> Dict[str, Any]:
    """Typical timings of the imported saves among `records`."""
    imported = [r for r in records if r.outcome in (OUTCOME_IMPORTED, OUTCOME_PARTIAL)]
    totals = [r.total_seconds for r in imported if r.total_seconds is not None]
    per_processor: Dict[str, List[float]] = {}
    for r in imported:
        for p in r.processors:
            if p.status == "ok":
                per_processor.setdefault(p.processor, []).append(p.seconds)
    slowest = sorted(
        ((name, statistics.fmean(values), max(values), len(values)) for name, values in per_processor.items()),
        key=lambda item: -item[1],
    )
    return dict(
        count=len(imported),
        median=statistics.median(totals) if totals else None,
        fastest=min(totals) if totals else None,
        slowest=max(totals) if totals else None,
        last=totals[-1] if totals else None,
        processors=slowest,
    )


def _is_routine(record: logging.LogRecord) -> bool:
    # the database migration (alembic) logs a dozen lines each time a game's database is opened
    return record.levelno < logging.WARNING and record.name.startswith("alembic")


def _is_access_log(record: logging.LogRecord) -> bool:
    # werkzeug logs each request as '127.0.0.1 - - [date] "GET /path HTTP/1.1" 200 -'
    return record.name == "werkzeug" and record.levelno < logging.WARNING and " - - [" in str(record.msg)


# requests the open pages repeat every few seconds to stay up to date
_POLLING_REQUESTS = ('"GET /activity/chip', '"GET /activity/status', '"GET /activity/imports', '"GET /activity/log?')


def _drop_polling_requests(record: logging.LogRecord) -> bool:
    """Filter for the werkzeug logger: no access log line for the polling of the open pages."""
    if not _is_access_log(record):
        return True
    try:
        message = record.getMessage()  # the request line is an argument
    except Exception:
        return True
    return not any(request in message for request in _POLLING_REQUESTS)


LOG = LogCapture()
STORE = ActivityStore()


def install_log_capture(logger: Optional[logging.Logger] = None) -> None:
    """Capture the records of the (root) logger. Idempotent."""
    logger = logger or logging.getLogger()
    if LOG not in logger.handlers:
        logger.addHandler(LOG)
    werkzeug_logger = logging.getLogger("werkzeug")
    if _drop_polling_requests not in werkzeug_logger.filters:
        werkzeug_logger.addFilter(_drop_polling_requests)


def remove_log_capture(logger: Optional[logging.Logger] = None) -> None:
    logger = logger or logging.getLogger()
    if LOG in logger.handlers:
        logger.removeHandler(LOG)
