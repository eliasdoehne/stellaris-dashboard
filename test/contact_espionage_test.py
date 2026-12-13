import re

from stellarisdashboard import datamodel
from stellarisdashboard.dashboard_app.event_registry import render_sentence
from stellarisdashboard.datamodel import (
    HistoricalEventType,
    date_to_days,
    render_espionage_description,
)
from test.importer_helpers import import_gamestate_dict, import_gamestates, open_session

START = date_to_days("2243.05.16")

_COUNTRIES = {
    1: {"type": "default", "name": {"key": "Alpha"}},
    2: {"type": "default", "name": {"key": "Beta"}},
}


def _fc_gs(date: str, status: str, completed=None):
    contact = {
        "owner": 1,
        "country": 2,
        "date": "2243.05.16",
        "status": status,
        "stage": "caravaneers_stage_2",
    }
    if completed is not None:
        contact["completed"] = completed
    return {
        "date": date,
        "country": _COUNTRIES,
        "first_contacts": {"contacts": {0: contact}},
    }


def _fc_event(db):
    with open_session(db) as session:
        ev = (
            session.query(datamodel.HistoricalEvent)
            .filter_by(event_type=HistoricalEventType.first_contact_process)
            .one()
        )
        return ev.start_date_days, ev.end_date_days, ev.db_description.text


def test_first_contact_end_day_open_while_in_progress(tmp_path):
    db = tmp_path / "fc_open.db"
    completed = [{"stage": "caravaneers_stage_1", "date": "2244.05.13"}]
    import_gamestate_dict(db, _fc_gs("2245.01.01", "in_progress", completed))
    assert _fc_event(db) == (START, None, "in_progress")


def test_first_contact_end_day_is_last_completed_stage(tmp_path):
    db = tmp_path / "fc_fin.db"
    completed = [
        {"stage": "caravaneers_stage_1", "date": "2244.05.13"},
        {"stage": "caravaneers_stage_2", "date": "2245.08.01"},
    ]
    import_gamestate_dict(db, _fc_gs("2246.01.01", "finished", completed))
    assert _fc_event(db) == (START, date_to_days("2245.08.01"), "finished")

    db2 = tmp_path / "fc_abort.db"
    import_gamestate_dict(db2, _fc_gs("2246.01.01", "aborted", completed[0]))
    assert _fc_event(db2) == (START, date_to_days("2244.05.13"), "aborted")


def test_first_contact_end_day_falls_back_to_start(tmp_path):
    for i, completed in enumerate((None, "none", [], [{"date": "garbage"}, {"stage": "x"}])):
        db = tmp_path / f"fc_fb_{i}.db"
        import_gamestate_dict(db, _fc_gs("2246.01.01", "finished", completed))
        assert _fc_event(db) == (START, START, "finished")


def test_first_contact_end_day_of_process_seen_open_is_before_the_save(tmp_path):
    db = tmp_path / "fc_seen_open.db"
    completed = [{"stage": "caravaneers_stage_2", "date": "2244.05.13"}]
    save_day = date_to_days("2245.08.01")
    import_gamestates(
        db,
        [
            _fc_gs("2244.06.01", "in_progress", completed),
            _fc_gs("2245.08.01", "finished", completed),
        ],
    )
    assert _fc_event(db) == (START, save_day - 1, "finished")

    db2 = tmp_path / "fc_late.db"
    late = [{"stage": "x", "date": "2245.08.01"}]
    import_gamestates(
        db2,
        [
            _fc_gs("2244.06.01", "in_progress", completed),
            _fc_gs("2245.08.01", "finished", late),
        ],
    )
    assert _fc_event(db2) == (START, save_day, "finished")


def test_first_contact_process_sentence_depends_on_status():
    class Named:
        def __init__(self, name):
            self.name = name

    country, target = Named("Alpha"), Named("Beta")
    links = {country: "Alpha", target: "Beta"}

    def sentence(status):
        event = dict(
            event_type="first_contact_process",
            country=country,
            target_country=target,
            start_date="2243.05.16",
            end_date=None,
            is_active=True,
            contact_status=status,
        )
        return " ".join(re.sub(r"<[^>]+>", "", str(render_sentence(event, links))).split())

    assert sentence("finished").endswith("The Alpha made first contact with the Beta.")
    assert sentence("in_progress").endswith("The Alpha began first contact with the Beta.")
    assert sentence("aborted").endswith("The Alpha abandoned first contact with the Beta.")
    assert sentence("").endswith("The Alpha made first contact with the Beta.")


def _log(*entries):
    return [{"date": date, "info": info} for date, info in entries]


def _espionage_gs(date: str, op: dict):
    return {
        "date": date,
        "country": _COUNTRIES,
        "spy_networks": {10: {"owner": 1}},
        "espionage_operations": {
            "operations": {
                100: {
                    "spy_network": 10,
                    "target": {"type": "country", "id": 2},
                    **op,
                }
            }
        },
    }


def _espionage_events(db, event_type=HistoricalEventType.espionage_operation):
    with open_session(db) as session:
        return [
            (e.start_date_days, e.end_date_days, e.db_description.text)
            for e in session.query(datamodel.HistoricalEvent)
            .filter_by(event_type=event_type)
            .order_by(datamodel.HistoricalEvent.start_date_days)
            .all()
        ]


def test_espionage_start_and_one_off_completion(tmp_path):
    db = tmp_path / "esp_oneoff.db"
    # Running op (info < 10) starts on first roll, open end_date
    import_gamestate_dict(
        db,
        _espionage_gs(
            "2290.04.25",
            {
                "type": "operation_gather_information",
                "log": _log(("2289.06.22", 0), ("2290.04.22", 9)),
            },
        ),
    )
    assert _espionage_events(db) == [
        (date_to_days("2289.06.22"), None, "operation_gather_information|100")
    ]
    assert _espionage_events(db, HistoricalEventType.completed_espionage_operation) == []

    # Reaching full info (10) completes the one-off operation on the first roll reaching 10
    import_gamestate_dict(
        db,
        _espionage_gs(
            "2290.07.01",
            {
                "type": "operation_gather_information",
                "log": _log(("2289.06.22", 0), ("2290.04.22", 9), ("2290.05.22", 10), ("2290.06.22", 10)),
            },
        ),
    )
    assert _espionage_events(db, HistoricalEventType.completed_espionage_operation) == [
        (date_to_days("2290.05.22"), None, "operation_gather_information")
    ]


def test_espionage_repeatable_operation_uses_completed_list(tmp_path):
    db = tmp_path / "esp_rep.db"
    import_gamestate_dict(
        db,
        _espionage_gs(
            "2300.01.01",
            {
                "type": "operation_extort_favors",
                "log": _log(("2299.05.06", 10)),
                "completed": [{"date": "2299.06.06"}, {"date": "garbage"}, {"date": "2299.11.06"}],
            },
        ),
    )
    assert _espionage_events(db, HistoricalEventType.completed_espionage_operation) == [
        (date_to_days("2299.06.06"), None, "operation_extort_favors"),
        (date_to_days("2299.11.06"), None, "operation_extort_favors"),
    ]


def test_render_espionage_description():
    assert render_espionage_description("operation_steal_technology|822083587") == "Steal Technology"
    assert render_espionage_description("operation_gather_information") == "Gather Information"
