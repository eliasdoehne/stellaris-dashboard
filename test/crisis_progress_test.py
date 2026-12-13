from stellarisdashboard import datamodel
from stellarisdashboard.dashboard_app.event_registry import REGISTRY
from stellarisdashboard.datamodel import HistoricalEventScope, HistoricalEventType, render_crisis_level
from test.importer_helpers import import_gamestates, open_session


def _gs(date: str, crisis_block):
    country = {"type": "default", "name": {"key": "Empire"}}
    if crisis_block is not None:
        country["crisis_progression"] = crisis_block
    return {
        "date": date,
        "country": {0: country},
        "player": [{"name": "p", "country": 0}],
    }


def _crisis_events(session):
    return [
        (e.start_date_days, e.db_description.text)
        for e in session.query(datamodel.HistoricalEvent)
        .filter_by(event_type=HistoricalEventType.crisis_level_up)
        .order_by(datamodel.HistoricalEvent.historical_event_id)
        .all()
    ]


def test_crisis_progression_first_sighting_baseline_and_level_ups(tmp_path):
    db = tmp_path / "crisis.db"
    # First sighting with 1 level sets baseline only (no event); later saves emit newly unlocked levels
    import_gamestates(
        db,
        [
            _gs("2300.01.01", {"path": "behemoth_path", "level": "crisis_behemoth_level_1"}),
            _gs(
                "2301.01.01",
                {
                    "path": "behemoth_path",
                    "level": ["crisis_behemoth_level_1", "crisis_behemoth_level_2", "crisis_behemoth_level_3"],
                },
            ),
            # No new levels -> no new events
            _gs(
                "2302.01.01",
                {
                    "path": "behemoth_path",
                    "level": ["crisis_behemoth_level_1", "crisis_behemoth_level_2", "crisis_behemoth_level_3"],
                },
            ),
        ],
    )
    with open_session(db) as session:
        c = session.query(datamodel.Country).filter_by(country_id_in_game=0).one()
        assert c.crisis_level == 3
        d2301 = datamodel.date_to_days("2301.01.01")
        assert _crisis_events(session) == [
            (d2301, "crisis_behemoth_level_2"),
            (d2301, "crisis_behemoth_level_3"),
        ]


def test_crisis_progression_path_without_levels_then_level_1(tmp_path):
    db = tmp_path / "crisis_zero.db"
    # Path block with no levels stores 0, so level 1 unlocked later DOES emit an event
    import_gamestates(
        db,
        [
            _gs("2300.01.01", {"path": "hyperthermia_path"}),
            _gs("2301.01.01", {"path": "hyperthermia_path", "level": "crisis_hyperthermia_level_1"}),
        ],
    )
    with open_session(db) as session:
        c = session.query(datamodel.Country).filter_by(country_id_in_game=0).one()
        assert c.crisis_level == 1
        assert _crisis_events(session) == [
            (datamodel.date_to_days("2301.01.01"), "crisis_hyperthermia_level_1"),
        ]


def test_crisis_progression_missing_or_none_keeps_none(tmp_path):
    db = tmp_path / "crisis_none.db"
    import_gamestates(
        db,
        [
            _gs("2300.01.01", None),
            _gs("2301.01.01", "none"),
        ],
    )
    with open_session(db) as session:
        c = session.query(datamodel.Country).filter_by(country_id_in_game=0).one()
        assert c.crisis_level is None
        assert _crisis_events(session) == []


def test_render_crisis_level():
    assert "§" not in render_crisis_level("crisis_level_2")
    assert render_crisis_level("crisis_level_2").endswith("-level threat to the galaxy")
    assert render_crisis_level("crisis_defender_level_2").endswith("-rank Defender of the Galaxy")


def test_crisis_level_up_is_a_country_event_with_a_ledger_entry():
    assert HistoricalEventType.crisis_level_up.scope == HistoricalEventScope.country
    assert REGISTRY["crisis_level_up"].sentence
