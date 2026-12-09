import logging
import pathlib
import sys

import pytest

from stellarisdashboard import activity, import_worker


@pytest.fixture(autouse=True)
def fresh_store():
    activity.STORE.reset()
    yield
    activity.STORE.reset()


def make_record(name="tester", level=logging.INFO, msg="hello", **attrs):
    record = logging.LogRecord(name, level, __file__, 1, msg, None, None)
    for key, value in attrs.items():
        setattr(record, key, value)
    return record


def result(game_id="game1", save="autosave_2200.02.01.sav", **fields):
    r = import_worker.ImportResult(game_id=game_id, save_file=pathlib.Path("saves") / game_id / save)
    for key, value in fields.items():
        setattr(r, key, value)
    return r


def test_log_capture_keeps_message_detail_and_game():
    log = activity.LogCapture()
    log.handle(make_record(msg="first line\nsecond line", game_id="g1"))
    try:
        raise ValueError("boom")
    except ValueError:
        record = make_record(level=logging.ERROR, msg="failed")
        record.exc_info = sys.exc_info()
    log.handle(record)
    log.handle(make_record(msg="step", **activity.DETAIL))
    first, error, step = log.entries(include_details=True)
    assert (first.message, first.detail, first.game_id) == ("first line", "second line", "g1")
    assert error.message == "failed" and "ValueError: boom" in error.detail and error.is_problem
    assert step.is_detail and not first.is_detail
    assert [e.seq for e in log.entries(include_details=True)] == [1, 2, 3]


def test_log_capture_filters():
    log = activity.LogCapture()
    log.handle(make_record(msg="general"))
    log.handle(make_record(msg="about g1", game_id="g1"))
    log.handle(make_record(msg="about g2", game_id="g2"))
    log.handle(make_record(msg="g1 step", game_id="g1", **activity.DETAIL))
    log.handle(make_record(level=logging.WARNING, msg="g1 warning", game_id="g1", **activity.DETAIL))
    log.handle(make_record(name="alembic.runtime.migration", msg="Context impl SQLiteImpl."))
    messages = lambda **kw: [e.message for e in log.entries(**kw)]
    # details are hidden unless they are problems; alembic's routine lines count as details
    assert messages() == ["general", "about g1", "about g2", "g1 warning"]
    assert "Context impl SQLiteImpl." in messages(include_details=True)
    assert messages(game_id="g1") == ["general", "about g1", "g1 warning"]
    assert messages(game_id="g1", include_general=False) == ["about g1", "g1 warning"]
    assert messages(min_level=logging.WARNING) == ["g1 warning"]
    assert messages(query="G2") == ["about g2"]
    assert messages(after=2) == ["about g2", "g1 warning"]
    assert messages(limit=1) == ["g1 warning"]
    assert log.problem_counts() == (1, 0)
    assert log.problem_counts("g2") == (0, 0)


def test_log_capture_is_bounded():
    log = activity.LogCapture(capacity=3)
    for i in range(5):
        log.handle(make_record(msg=str(i)))
    assert [e.message for e in log.entries()] == ["2", "3", "4"]
    assert log.last_seq == 5


def test_http_access_lines_are_not_captured_and_polling_is_not_logged_at_all():
    log = activity.LogCapture()
    access = '127.0.0.1 - - [09/Dec/2026 16:00:03] %s %s %s'

    def request(line):
        record = logging.LogRecord("werkzeug", logging.INFO, __file__, 1, access, (line, "200", "-"), None)
        log.handle(record)
        return activity._drop_polling_requests(record)

    assert request('"GET /settings/ HTTP/1.1"')  # still in the terminal
    assert not request('"GET /activity/chip?seen=3 HTTP/1.1"')
    assert not request('"GET /activity/log?after=5 HTTP/1.1"')
    log.handle(logging.LogRecord("werkzeug", logging.INFO, __file__, 1, " * Running on http://x", None, None))
    assert [e.message for e in log.entries()] == [" * Running on http://x"]


def test_capture_is_installed_on_the_root_logger():
    assert activity.LOG in logging.getLogger().handlers
    assert activity._drop_polling_requests in logging.getLogger("werkzeug").filters


@pytest.mark.parametrize(
    "fields, outcome",
    [
        (dict(parsed=True, imported=True), activity.OUTCOME_IMPORTED),
        (dict(parsed=True, imported=True, failures=[{"stage": "processor"}]), activity.OUTCOME_PARTIAL),
        (dict(parsed=True), activity.OUTCOME_SKIPPED),
        (dict(failures=[{"stage": "parse", "error": "x"}]), activity.OUTCOME_FAILED),
        (dict(parsed=True, error="worker died"), activity.OUTCOME_FAILED),
    ],
)
def test_outcome(fields, outcome):
    assert activity.outcome_of(result(**fields)) == outcome


def test_record_import_and_timing_summary():
    store = activity.STORE
    store.record_import(
        result(
            parsed=True, imported=True, game_date="2200.02.01", timings={"parse": 1.0, "import": 3.0},
            commit_seconds=0.5, processor_timings=[("leaders", 2.0, "ok"), ("wars", 0.4, "ok"), ("fleets", 0.0, "skipped")],
            started_at=100.0, finished_at=104.0, save_size=1234,
        ),
        activity.SOURCE_IMPORT,
    )
    store.record_import(
        result(save="b.sav", parsed=True, imported=True, timings={"parse": 2.0, "import": 1.0},
               processor_timings=[("leaders", 1.0, "ok"), ("wars", 0.1, "failed")],
               failures=[{"stage": "processor", "processor": "wars", "error": "KeyError: 'x'"}])
    )
    store.record_import(result("game2", parsed=True))
    first, second, third = store.imports()
    assert (first.source, first.outcome, first.total_seconds, first.processing_seconds) == ("import", "imported", 4.0, 2.5)
    assert (first.save_size, first.started_at, first.finished_at) == (1234, 100.0, 104.0)
    assert second.outcome == activity.OUTCOME_PARTIAL and second.errors == ("wars failed: KeyError: 'x'",)
    assert third.outcome == activity.OUTCOME_SKIPPED
    assert [r.game_id for r in store.imports("game1")] == ["game1", "game1"]
    assert store.last_import("game1") is second
    assert store.game_ids() == ["game2", "game1"]
    summary = activity.summarize_timings(store.imports())
    assert (summary["count"], summary["median"], summary["fastest"], summary["slowest"], summary["last"]) == (2, 3.5, 3.0, 4.0, 3.0)
    # average of the successful runs of each processor, slowest first
    assert [(name, mean, worst, n) for name, mean, worst, n in summary["processors"]] == [("leaders", 1.5, 2.0, 2), ("wars", 0.4, 0.4, 1)]


def test_after_import_records_the_result():
    import_worker.after_import(result(parsed=True, imported=True), activity.SOURCE_REPROCESS)
    assert [(r.game_id, r.source) for r in activity.STORE.imports()] == [("game1", "reprocess")]


def test_watcher_state(tmp_path):
    store = activity.STORE
    store.watcher_started(tmp_path)
    assert store.watcher.path_exists and store.watcher.started_at
    store.watcher_scanned(2, True)
    store.watcher_scanned(1, False)
    assert store.watcher.saves_seen == 3 and not store.watcher.path_exists and store.watcher.last_scan_at
    store.watcher_stopped()
    assert store.watcher.stopped


def _collect(collector, record):
    collector.handle(record)
    return collector.lines


def test_import_log_collector_keeps_the_messages_compactly():
    collector = activity.ImportLogCollector(started_at=100.0)
    record = make_record("stellarisdashboard.parsing.timeline", msg="Processed Gamestate")
    record.created = 101.25
    _collect(collector, record)
    try:
        raise ValueError("boom")
    except ValueError:
        failed = make_record("stellarisdashboard.parsing.timeline", logging.ERROR, "planets failed", exc_info=sys.exc_info())
    _collect(collector, failed)
    # left out: progress of the steps, the migration's routine lines and other threads' records
    _collect(collector, make_record(msg="Processing planets", **activity.DETAIL))
    _collect(collector, make_record("alembic.runtime.migration", msg="Context impl SQLiteImpl."))
    _collect(collector, make_record(msg="from elsewhere", thread=-1))
    # ... but a problem is kept even if it is a step's
    _collect(collector, make_record(level=logging.WARNING, msg="slow step", **activity.DETAIL))
    assert collector.lines[0] == (1250, logging.INFO, "parsing.timeline", "Processed Gamestate")
    assert collector.lines[1][3].startswith("planets failed\nTraceback")
    assert "ValueError: boom" in collector.lines[1][3]
    assert [line[3] for line in collector.lines[2:]] == ["slow step"]


def test_import_log_collector_is_bounded(monkeypatch):
    monkeypatch.setattr(activity, "MAX_IMPORT_LOG_LINES", 3)
    collector = activity.ImportLogCollector(started_at=0.0)
    for i in range(5):
        collector.handle(make_record(msg=f"line {i}"))
    assert [line[3] for line in collector.lines] == ["line 0", "line 1", "line 2"]
    assert collector.dropped == 2


def test_stored_import_details_round_trip():
    processors = [("planets", 1.2345, "ok"), ("systems", 0.5, "failed"), ("wars", 0.0, "skipped")]
    log = [(0, logging.INFO, "parsing.save_parser", "Reading save file"), (1500, logging.ERROR, "parsing.timeline", "x\nTraceback")]
    blob = activity.encode_import_details(processors, ["systems failed: KeyError"], log, 4, "/saves/game1/a.sav")
    assert len(blob) < 300
    details = activity.decode_import_details(blob)
    assert details["processors"] == (
        activity.ProcessorTiming("planets", 1.2345, "ok"),
        activity.ProcessorTiming("systems", 0.5, "failed"),
        activity.ProcessorTiming("wars", 0.0, "skipped"),
    )
    assert details["errors"] == ("systems failed: KeyError",)
    assert details["log"] == tuple(log)
    assert (details["log_dropped"], details["save_path"]) == (4, "/saves/game1/a.sav")
    # nothing stored, or something unreadable: empty details
    assert activity.decode_import_details(None)["log"] == ()
    assert activity.decode_import_details(b"garbage")["processors"] == ()


def test_record_of_a_stored_import():
    class Row:
        import_log_id = 7
        save_name = "a.sav"
        game_date = "2200.02.01"
        source = activity.SOURCE_REPROCESS
        outcome = activity.OUTCOME_PARTIAL
        started_at = 1000.0
        finished_at = 1004.0
        save_size = 1234
        parse_ms, import_ms, commit_ms = 1500, 2500, 250
        details = activity.encode_import_details(
            [("planets", 1.2, "ok")], ["planets failed: x"], [(1500, logging.WARNING, "t", "careful\nmore")]
        )

    r = activity.record_from_row(Row, "game1")
    assert (r.game_id, r.save_name, r.save_path, r.source, r.outcome) == ("game1", "a.sav", "a.sav", "reprocess", "partial")
    assert (r.parse_seconds, r.import_seconds, r.commit_seconds, r.total_seconds) == (1.5, 2.5, 0.25, 4.0)
    assert r.processors == (activity.ProcessorTiming("planets", 1.2, "ok"),)
    assert r.errors == ("planets failed: x",)
    assert (r.log_id, r.key) == (7, "db-7")
    [entry] = r.log_entries()
    assert (entry.time, entry.level_name, entry.message, entry.detail) == (1001.5, "WARNING", "careful", "more")


def test_recorded_import_keeps_its_log():
    record = activity.STORE.record_import(result(log=[(5, logging.INFO, "x", "hello")], log_dropped=1, log_id=3))
    assert record.log == ((5, logging.INFO, "x", "hello"),)
    assert (record.log_dropped, record.log_id, record.key) == (1, 3, "db-3")
    assert activity.STORE.record_import(result()).key == f"run-{activity.STORE.last_import_seq}"


def test_without_prefix():
    lines = [(0, 20, "t", "game1 2200.01.01 Processing Gamestate"), (1, 20, "t", "game1 2200.01.01   - Could not process x"), (2, 20, "t", "other")]
    assert [text for *_rest, text in activity.without_prefix(lines, "game1 2200.01.01")] == [
        "Processing Gamestate",
        "Could not process x",
        "other",
    ]
