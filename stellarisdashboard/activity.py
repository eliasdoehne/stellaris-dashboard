"""
What the dashboard did since it started, for the Activity page: the log, the saves it imported
(with their parse/import timings), the state of the save watcher and how long startup took.

Everything here is kept in memory, bounded, and lost when the dashboard stops. The import worker
processes send their log records and ImportResults to the dashboard process (import_worker), which
records them here — with zero database writes from the Activity layer.

This module only depends on the standard library, so that config can install the log capture
before anything else is imported.
"""

import collections
import dataclasses
import logging
import pathlib
import statistics
import threading
import time
from typing import Any, Deque, Dict, Iterable, List, Optional, Tuple

# log records may name the game they are about with this attribute, e.g. extra={GAME_ATTR: game_id}
GAME_ATTR = "game_id"
# per-step progress records, hidden from the log by default
DETAIL_ATTR = "activity_detail"
DETAIL = {DETAIL_ATTR: True}

MAX_LOG_ENTRIES = 5000
MAX_IMPORTS = 2000
_MAX_DETAIL_CHARS = 12000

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


def short_logger_name(name: str) -> str:
    return name[len("stellarisdashboard.") :] if name.startswith("stellarisdashboard.") else name


def strip_game_prefix(message: str, game_id: Optional[str]) -> str:
    """Drop a leading ``"<game_id> "`` when the row already identifies the game."""
    if game_id:
        prefix = f"{game_id} "
        if message.startswith(prefix):
            return message[len(prefix) :]
    return message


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

    def entries_with_seq(
        self,
        game_id: Optional[str] = None,
        after: int = 0,
        min_level: int = logging.NOTSET,
        include_details: bool = False,
        include_general: bool = True,
        query: str = "",
        limit: Optional[int] = None,
    ) -> Tuple[List[LogEntry], int]:
        """
        Snapshot entries with ``after < seq <= snapshot_seq`` atomically under the lock so callers
        never miss a record logged between reading entries and reading ``last_seq``.
        """
        query = query.casefold()
        with self._entries_lock:
            seq = self._seq
            entries = list(self._entries)
        result = [
            e
            for e in entries
            if after < e.seq <= seq
            and e.level >= min_level
            and (include_details or not e.is_detail or e.is_problem)
            and (game_id is None or e.game_id == game_id or (include_general and e.game_id is None))
            and (not query or query in e.message.casefold() or query in e.logger.casefold())
        ]
        if limit is not None:
            result = result[-limit:]
        return result, seq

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
        return self.entries_with_seq(
            game_id=game_id,
            after=after,
            min_level=min_level,
            include_details=include_details,
            include_general=include_general,
            query=query,
            limit=limit,
        )[0]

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

    def game_ids(self) -> set:
        """Game IDs that have appeared in captured log records."""
        with self._entries_lock:
            return {e.game_id for e in self._entries if e.game_id is not None}

    def clear(self) -> None:
        with self._entries_lock:
            self._entries.clear()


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
    import_seconds: Optional[float]
    errors: Tuple[str, ...]  # one line per failure

    @property
    def key(self) -> str:
        """Identifies the import on the page when refreshing the table."""
        return f"run-{self.seq}"

    @property
    def total_seconds(self) -> Optional[float]:
        parts = [s for s in (self.parse_seconds, self.import_seconds) if s is not None]
        return sum(parts) if parts else None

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
        self._game_import_seq: Dict[str, int] = {}
        self._outcome_counts: Dict[str, int] = {}
        self._game_outcome_counts: Dict[str, Dict[str, int]] = {}
        self.watcher = WatcherState()
        # what the startup did: (step, seconds, ok), e.g. loading the game's text
        self.startup_steps: List[Tuple[str, float, bool]] = []

    # ---- imports

    def record_import(self, result, source: str = SOURCE_WATCHER) -> ImportRecord:
        """Record an import_worker.ImportResult."""
        timings = getattr(result, "timings", {}) or {}
        save_file = pathlib.Path(result.save_file)
        with self._lock:
            self._import_seq += 1
            outcome = outcome_of(result)
            record = ImportRecord(
                seq=self._import_seq,
                game_id=result.game_id,
                save_name=save_file.name,
                save_path=str(save_file),
                game_date=result.game_date,
                source=source,
                outcome=outcome,
                started_at=getattr(result, "started_at", None),
                finished_at=getattr(result, "finished_at", None) or time.time(),
                save_size=getattr(result, "save_size", None),
                parse_seconds=timings.get("parse"),
                import_seconds=timings.get("import"),
                errors=tuple(result.error_messages()),
            )
            self._imports.append(record)
            self._game_import_seq[record.game_id] = self._import_seq
            self._outcome_counts[outcome] = self._outcome_counts.get(outcome, 0) + 1
            game_counts = self._game_outcome_counts.setdefault(record.game_id, {})
            game_counts[outcome] = game_counts.get(outcome, 0) + 1
        return record

    @property
    def last_import_seq(self) -> int:
        return self._import_seq

    def last_import_seq_for(self, game_id: Optional[str] = None) -> int:
        with self._lock:
            if game_id is None:
                return self._import_seq
            return self._game_import_seq.get(game_id, 0)

    def outcome_counts(self, game_id: Optional[str] = None) -> Dict[str, int]:
        """Uncapped session outcome counts (survive ring-buffer eviction)."""
        with self._lock:
            if game_id is None:
                return dict(self._outcome_counts)
            return dict(self._game_outcome_counts.get(game_id, {}))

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
            self._game_import_seq.clear()
            self._outcome_counts.clear()
            self._game_outcome_counts.clear()
            self.startup_steps = []
        self.watcher = WatcherState()
        self.started_at = time.time()
        LOG.clear()


def summarize_timings(records: Iterable[ImportRecord]) -> Dict[str, Any]:
    """Typical timings of the imported saves among `records`."""
    imported = [r for r in records if r.outcome in (OUTCOME_IMPORTED, OUTCOME_PARTIAL)]
    totals = [r.total_seconds for r in imported if r.total_seconds is not None]
    return dict(
        count=len(imported),
        median=statistics.median(totals) if totals else None,
        fastest=min(totals) if totals else None,
        slowest=max(totals) if totals else None,
        last=totals[-1] if totals else None,
    )


def _is_routine(record: logging.LogRecord) -> bool:
    if record.levelno >= logging.WARNING:
        return False
    # the database migration (alembic) logs a dozen lines each time a game's database is opened
    if record.name.startswith("alembic"):
        return True
    # per-processor progress lines from the Python importer, hidden without touching timeline.py
    if record.name == "stellarisdashboard.parsing.timeline":
        msg = str(record.msg)
        return "   - Processing " in msg or "         done (" in msg
    return False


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
