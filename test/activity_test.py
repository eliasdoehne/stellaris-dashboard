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


def test_log_capture_filters_and_routine_detection():
    log = activity.LogCapture()
    log.handle(make_record(msg="general"))
    log.handle(make_record(msg="about g1", game_id="g1"))
    log.handle(make_record(msg="about g2", game_id="g2"))
    log.handle(make_record(msg="g1 step", game_id="g1", **activity.DETAIL))
    log.handle(make_record(level=logging.WARNING, msg="g1 warning", game_id="g1", **activity.DETAIL))
    log.handle(make_record(name="alembic.runtime.migration", msg="Context impl SQLiteImpl."))
    log.handle(make_record(name="stellarisdashboard.parsing.timeline", msg="g1 2200.01.01   - Processing systems", game_id="g1"))
    log.handle(make_record(name="stellarisdashboard.parsing.timeline", msg="g1 2200.01.01         done (0.012 s)", game_id="g1"))
    log.handle(make_record(name="stellarisdashboard.parsing.timeline", level=logging.WARNING, msg="g1 2200.01.01   - Processing systems", game_id="g1"))
    messages = lambda **kw: [e.message for e in log.entries(**kw)]
    # details are hidden unless they are problems; alembic and timeline step lines count as details
    assert messages() == ["general", "about g1", "about g2", "g1 warning", "g1 2200.01.01   - Processing systems"]
    assert "Context impl SQLiteImpl." in messages(include_details=True)
    assert "g1 2200.01.01         done (0.012 s)" in messages(include_details=True)
    assert messages(game_id="g1") == ["general", "about g1", "g1 warning", "g1 2200.01.01   - Processing systems"]
    assert messages(game_id="g1", include_general=False) == ["about g1", "g1 warning", "g1 2200.01.01   - Processing systems"]
    assert messages(min_level=logging.WARNING) == ["g1 warning", "g1 2200.01.01   - Processing systems"]
    assert messages(query="G2") == ["about g2"]
    assert messages(after=2) == ["about g2", "g1 warning", "g1 2200.01.01   - Processing systems"]
    assert messages(limit=1) == ["g1 2200.01.01   - Processing systems"]
    assert log.problem_counts() == (2, 0)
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
            started_at=100.0, finished_at=104.0, save_size=1234,
        ),
        activity.SOURCE_IMPORT,
    )
    store.record_import(
        result(
            save="b.sav", parsed=True, imported=True, timings={"parse": 2.0, "import": 1.0},
            failures=[{"stage": "processor", "processor": "wars", "error": "KeyError: 'x'"}],
        )
    )
    store.record_import(result("game2", parsed=True))
    first, second, third = store.imports()
    assert (first.source, first.outcome, first.total_seconds) == ("import", "imported", 4.0)
    assert (first.save_size, first.started_at, first.finished_at) == (1234, 100.0, 104.0)
    assert first.key == f"run-{first.seq}"
    assert second.outcome == activity.OUTCOME_PARTIAL and second.errors == ("wars failed: KeyError: 'x'",)
    assert third.outcome == activity.OUTCOME_SKIPPED
    assert [r.game_id for r in store.imports("game1")] == ["game1", "game1"]
    assert store.last_import("game1") is second
    assert store.game_ids() == ["game2", "game1"]
    summary = activity.summarize_timings(store.imports())
    assert summary == dict(count=2, median=3.5, fastest=3.0, slowest=4.0, last=3.0)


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


def test_short_logger_name():
    assert activity.short_logger_name("stellarisdashboard.parsing.save_parser") == "parsing.save_parser"
    assert activity.short_logger_name("alembic.runtime.migration") == "alembic.runtime.migration"


def test_strip_game_prefix():
    assert activity.strip_game_prefix("game1 2200.01.01 Processed Gamestate", "game1") == "2200.01.01 Processed Gamestate"
    assert activity.strip_game_prefix("game10 2200.01.01 hello", "game1") == "game10 2200.01.01 hello"
    assert activity.strip_game_prefix("something else", "game1") == "something else"
    assert activity.strip_game_prefix("game1 hello", None) == "game1 hello"


def test_entries_with_seq_is_atomic():
    log = activity.LogCapture()
    log.handle(make_record(msg="first"))
    log.handle(make_record(msg="second"))
    entries, seq = log.entries_with_seq()
    assert [e.message for e in entries] == ["first", "second"]
    assert seq == 2
    # simulate a record arriving right after snapshot: older snapshot seq won't include it
    log.handle(make_record(msg="third"))
    after_entries, new_seq = log.entries_with_seq(after=seq)
    assert [e.message for e in after_entries] == ["third"]
    assert new_seq == 3


def test_per_game_import_seq():
    store = activity.STORE
    r1 = store.record_import(result("game1"))
    assert store.last_import_seq_for("game1") == r1.seq
    assert store.last_import_seq_for("game2") == 0
    r2 = store.record_import(result("game2"))
    assert store.last_import_seq_for("game1") == r1.seq
    assert store.last_import_seq_for("game2") == r2.seq
    assert store.last_import_seq_for(None) == r2.seq


def test_outcome_counts_survive_ring_buffer_eviction():
    store = activity.ActivityStore()
    store._imports = activity.collections.deque(maxlen=2)
    store.record_import(result("game1", save="a.sav", parsed=True, imported=True))
    store.record_import(result("game1", save="b.sav", parsed=True, imported=True))
    store.record_import(result("game1", save="c.sav", failures=[{"stage": "parse", "error": "x"}]))
    assert len(store.imports("game1")) == 2
    assert store.outcome_counts("game1") == {activity.OUTCOME_IMPORTED: 2, activity.OUTCOME_FAILED: 1}
    assert store.outcome_counts() == {activity.OUTCOME_IMPORTED: 2, activity.OUTCOME_FAILED: 1}
