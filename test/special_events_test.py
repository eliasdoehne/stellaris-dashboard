import pytest

from stellarisdashboard import datamodel
from stellarisdashboard.datamodel import HistoricalEventType, split_packed_description
from importer_helpers import import_gamestate_dict, import_gamestates, open_session

SUBJECT, OVERLORD, REBELS, COLONY = 1, 2, 3, 20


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


@pytest.mark.parametrize("restart", [False, True])
@pytest.mark.parametrize(
    "new_owner, cause, target",
    [(OVERLORD, "subject", OVERLORD), (None, "subject", OVERLORD), (REBELS, None, None)],
    ids=["integrated", "planet_without_owner", "lost_to_rebels"],
)
@pytest.mark.parametrize("carrier", ["planet", "ship"])
def test_cause_of_the_end_of_a_subject(tmp_path, carrier, new_owner, cause, target, restart):
    def gamestate(date, colony_owner, subject_exists=True):
        countries = {
            cid: {"type": "default", "name": {"key": f"Country {cid}"}, "owned_planets": [cid]}
            for cid in (OVERLORD, REBELS)
        }
        if subject_exists:
            countries[SUBJECT] = {
                "type": "default",
                "name": {"key": "Subject"},
                "overlord": OVERLORD,
                "capital": COLONY,
                "owned_planets": [],
            }
        if colony_owner is not None:
            countries[colony_owner]["owned_planets"].append(COLONY)
        # the planet that has the ID of the colony belongs to nobody
        return {
            "date": date,
            "country": countries,
            "galactic_object": {10: {"planet": [COLONY, 30]}},
            "planets": {
                "planet": {
                    COLONY: {"name": {"key": "Empty"}, "planet_class": "pc_barren"},
                    30: {"name": {"key": "Capital"}, "planet_class": "pc_arid", "colony": COLONY},
                }
            },
            "colony": {COLONY: {"carrier": {"type": carrier, "reference": 30}}},
            "ships": {30: {"fleet": 40, "coordinate": {"origin": 10}}},
            "fleet": {40: {"name": {"key": "Ark"}, "ships": [30]}},
        }

    gamestates = [
        gamestate("2300.01.01", SUBJECT),
        gamestate("2300.02.01", new_owner),  # it has lost its last planet, but still exists
        gamestate("2300.03.01", new_owner, subject_exists=False),
    ]
    db = tmp_path / "subject.db"
    if restart:
        for gs in gamestates:
            import_gamestate_dict(db, gs)
    else:
        import_gamestates(db, gamestates)

    with open_session(db) as session:
        event = session.query(datamodel.HistoricalEvent).filter_by(event_type=HistoricalEventType.country_destroyed).one()
        assert event.country.country_id_in_game == SUBJECT
        assert (event.db_description.text if event.db_description else None) == cause
        assert (event.target_country.country_id_in_game if event.target_country else None) == target
