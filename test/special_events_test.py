from stellarisdashboard import datamodel
from stellarisdashboard.datamodel import HistoricalEventType, split_packed_description
from test.importer_helpers import import_gamestate_dict, import_gamestates, open_session


def test_split_packed_description():
    assert split_packed_description("site_ice_trauma|3") == ("site_ice_trauma", "3")
    assert split_packed_description("astral_rift.1100|a|b") == ("astral_rift.1100", "a|b")
    assert split_packed_description("r_dragon_trophy") == ("r_dragon_trophy", "")


def _timeline_events(*events):
    return [dict(zip(("definition", "data", "date"), e)) for e in events]


def test_collect_leviathan_kills_dedupes_and_tolerates_malformed(tmp_path):
    db = tmp_path / "lev.db"
    gs = {
        "date": "2305.01.01",
        "country": {
            1: {
                "type": "default",
                "name": {"key": "Killer"},
                "timeline_events": _timeline_events(
                    ("timeline_destroyed_leviathan", [1, 7], "2300.05.01"),
                    ("timeline_destroyed_leviathan", [1, 7], "2300.05.01"),
                    ("timeline_destroyed_leviathan", [1], "2301.01.01"),
                    ("timeline_destroyed_leviathan", ["none", 7], "2301.01.01"),
                    ("timeline_destroyed_leviathan", [1, 7], "garbage"),
                    ("timeline_war_won", [1, 2], "2302.01.01"),
                ),
            },
            7: {"type": "guardian_dragon", "name": {"key": "Dragon"}},
            2: {"type": "default", "name": {"key": "Other"}, "timeline_events": "none"},
            3: "none",
        },
    }
    import_gamestate_dict(db, gs)
    with open_session(db) as session:
        events = (
            session.query(datamodel.HistoricalEvent)
            .filter_by(event_type=HistoricalEventType.destroyed_leviathan)
            .order_by(datamodel.HistoricalEvent.start_date_days)
            .all()
        )
        got = [
            (
                e.country.country_id_in_game,
                e.target_country.country_id_in_game if e.target_country else None,
                e.start_date_days,
            )
            for e in events
        ]
        assert got == [
            (1, 7, (2300 - 2200) * 360 + 4 * 30),
            (1, None, (2301 - 2200) * 360),
        ]


def test_war_results_ignore_leviathan_events(tmp_path):
    db = tmp_path / "war_vs_lev.db"
    countries_base = {
        1: {"type": "default", "name": {"key": "A"}},
        2: {"type": "default", "name": {"key": "B"}},
        7: {"type": "guardian_dragon", "name": {"key": "Dragon"}},
    }
    import_gamestates(
        db,
        [
            {
                "date": "2300.01.01",
                "country": countries_base,
                "war": {
                    10: {
                        "name": {"key": "Test War"},
                        "start_date": "2300.01.01",
                        "attackers": [{"country": 1}],
                        "defenders": [{"country": 2}],
                    }
                },
            },
            {
                "date": "2303.01.01",
                "country": {
                    **countries_base,
                    1: {
                        "type": "default",
                        "name": {"key": "A"},
                        "timeline_events": _timeline_events(
                            ("timeline_destroyed_leviathan", [1, 7], "2300.05.01"),
                            ("timeline_war_won", [1, 2], "2302.01.01"),
                        ),
                    },
                },
                "war": {},
            },
        ],
    )
    with open_session(db) as session:
        war = session.query(datamodel.War).one()
        assert war.outcome == datamodel.WarOutcome.attacker_victory
        assert war.end_date_days == datamodel.date_to_days("2302.01.01")
