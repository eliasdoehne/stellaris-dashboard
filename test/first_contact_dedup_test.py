from stellarisdashboard import datamodel
from test.importer_helpers import import_gamestate_dict, import_gamestates, open_session

ET = datamodel.HistoricalEventType


def _gs(date: str, communicating: bool, with_process: bool = False):
    rel = [{"country": 2, "communications": "yes"}] if communicating else []
    gs = {
        "date": date,
        "country": {
            1: {"type": "default", "name": {"key": "c1"}, "relations_manager": {"relation": rel}},
            2: {"type": "default", "name": {"key": "c2"}},
        },
    }
    if with_process:
        # stored in the opposite direction of the communications flag
        gs["first_contacts"] = {
            "contacts": {
                0: {
                    "owner": 2,
                    "country": 1,
                    "date": "2299.09.20",
                    "status": "finished",
                    "stage": "default_end_stage",
                }
            }
        }
    return gs


def test_communications_without_a_process_log_first_contact(tmp_path):
    db = tmp_path / "fc1.db"
    import_gamestate_dict(db, _gs("2300.01.01", communicating=True))
    with open_session(db) as session:
        events = session.query(datamodel.HistoricalEvent).filter_by(event_type=ET.first_contact).all()
        assert len(events) == 1


def test_communications_covered_by_a_process_log_no_first_contact(tmp_path):
    db = tmp_path / "fc2.db"
    import_gamestates(
        db,
        [
            _gs("2300.01.01", communicating=False, with_process=True),
            _gs("2300.02.01", communicating=True, with_process=True),
            _gs("2300.03.01", communicating=False, with_process=True),
        ],
    )
    with open_session(db) as session:
        events = session.query(datamodel.HistoricalEvent).filter_by(event_type=ET.first_contact).all()
        assert events == []
