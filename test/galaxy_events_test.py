from stellarisdashboard import datamodel
from test.importer_helpers import import_gamestate_dict, import_gamestates, open_session


def flag(year, month=1, day=1):
    return ((year - 2200) * 360 + (month - 1) * 30 + day - 1 + 2617000) * 24


def flag_days(val):
    return val // 24 - 2617000


def _crisis_rows(db):
    with open_session(db) as session:
        events = session.query(datamodel.HistoricalEvent).filter_by(
            event_type=datamodel.HistoricalEventType.galactic_crisis
        )
        return sorted(
            (
                e.db_description.text,
                e.country.country_id_in_game if e.country else None,
                e.start_date_days,
                e.event_is_known_to_player,
            )
            for e in events
        )


def test_collect_galaxy_events(tmp_path):
    db = tmp_path / "gal.db"
    now = 260 * 360
    flags = {
        "extradimensional_invasion_happened": flag(2452, 6, 25),
        "crisis_stage_1": flag(2452, 6, 25),
        "crisis_stage_2": flag(2455),
        "voidworms_plague_crisis_started": flag(2308),
        "great_khan_dead": flag(2379, 12),
        "war_in_heaven_started": flag(2470),  # after the current date -> clamped to now
        "unrelated_flag": flag(2300),
    }
    countries = {
        3: {"type": "awakened_fallen_empire", "name": {"key": "A3"}, "last_changed_country_type": "2402.12.22"},
        5: {"type": "default", "name": {"key": "C5"}, "flags": {"declared_crisis": flag(2458, 3), "other": flag(2210)}},
        4: {"type": "awakened_fallen_empire", "name": {"key": "A4"}, "last_changed_country_type": "0.01.01"},
        25: {"type": "awakened_marauders", "name": {"key": "Khan"}},
        26: {"type": "voidworms", "name": {"key": "VW"}},
        620757096: {"type": "portal_holder", "name": {"key": "PH"}},
        671088712: {"type": "extradimensional", "name": {"key": "ED"}},
        99: "none",
    }
    import_gamestate_dict(db, {"date": datamodel.days_to_date(now), "flags": flags, "country": countries})
    rows = {(k, cid): dt for k, cid, dt, _ in _crisis_rows(db)}
    assert set(rows) == {
        ("unbidden_arrived", 671088712),
        ("crisis_stage_2", 671088712),
        ("voidworm_plague_started", 26),
        ("great_khan_died", 25),
        ("war_in_heaven_started", 3),
        ("war_in_heaven_started", 4),
        ("fallen_empire_awakened", 3),
        ("fallen_empire_awakened", 4),
        ("declared_crisis", 5),
    }
    assert rows[("unbidden_arrived", 671088712)] == flag_days(flag(2452, 6, 25))
    assert rows[("voidworm_plague_started", 26)] == 108 * 360
    assert rows[("war_in_heaven_started", 3)] == now
    assert rows[("war_in_heaven_started", 4)] == now
    assert rows[("fallen_empire_awakened", 3)] == 202 * 360 + 11 * 30 + 21
    assert rows[("fallen_empire_awakened", 4)] == now


def test_upstart_and_guardian_awakenings_are_told_apart(tmp_path):
    db = tmp_path / "awake.db"
    flags = {"sleepers_awake_happened": flag(2403), "guardians_of_the_galaxy_happened": flag(2502, 8)}
    countries = {
        1: {"type": "awakened_fallen_empire", "name": {"key": "A1"}, "flags": {"sleepers_awake_first_sleeper": flag(2403)}},
        2: {"type": "awakened_fallen_empire", "name": {"key": "A2"}, "flags": {"sleepers_awake_first_sleeper": flag(2502, 8)}},
        3: {"type": "awakened_fallen_empire", "name": {"key": "A3"}, "last_changed_country_type": "2420.01.01"},
    }
    import_gamestate_dict(db, {"date": datamodel.days_to_date(500 * 360), "flags": flags, "country": countries})
    rows = {(k, cid): dt for k, cid, dt, _ in _crisis_rows(db)}
    assert rows[("fallen_empire_awakened_upstart", 1)] == flag_days(flag(2403))
    assert rows[("fallen_empire_awakened_guardian", 2)] == flag_days(flag(2502, 8))
    assert ("fallen_empire_awakened", 3) in rows
    assert len(rows) == 3


def test_a_second_upstart_is_not_a_guardian(tmp_path):
    db = tmp_path / "upstart2.db"
    flags = {"sleepers_awake_happened": flag(2403), "guardians_of_the_galaxy_happened": flag(2502, 8)}
    countries = {
        1: {"type": "awakened_fallen_empire", "name": {"key": "A1"}, "flags": {"sleepers_awake_first_sleeper": flag(2403)}},
        2: {"type": "awakened_fallen_empire", "name": {"key": "A2"}, "flags": {"sleepers_awake_first_sleeper": flag(2450)}},
    }
    import_gamestate_dict(db, {"date": datamodel.days_to_date(500 * 360), "flags": flags, "country": countries})
    assert {k for k, _, _, _ in _crisis_rows(db)} == {"fallen_empire_awakened_upstart"}


def test_rival_roll_events(tmp_path):
    db = tmp_path / "rival.db"
    flags = {
        "sleepers_awake_happened": flag(2340, 11),
        "no_war_in_heaven": flag(2340, 11),
        "sleepers_awake_rival_waking": flag(2348, 8),
    }
    countries = {
        1: {"type": "awakened_fallen_empire", "name": {"key": "A1"}, "flags": {"sleepers_awake_first_sleeper": flag(2340, 11)}},
        2: {"type": "awakened_fallen_empire", "name": {"key": "A2"}, "flags": {"sleepers_awake_ancient_rival": flag(2341, 3)}},
        3: {"type": "fallen_empire", "name": {"key": "F3"}},
    }
    import_gamestate_dict(db, {"date": datamodel.days_to_date(400 * 360), "flags": flags, "country": countries})
    rows = {(k, cid): dt for k, cid, dt, _ in _crisis_rows(db)}
    assert set(rows) == {
        ("fallen_empire_awakened_upstart", 1),
        ("war_in_heaven_ruled_out", 1),
        ("war_in_heaven_rival_chosen", 2),
        ("ancient_rival_woke", 2),
    }
    assert rows[("war_in_heaven_rival_chosen", 2)] == flag_days(flag(2341, 3))
    assert rows[("ancient_rival_woke", 2)] == flag_days(flag(2348, 8))


def test_events_without_a_carrier_are_dropped(tmp_path):
    db = tmp_path / "nocarrier.db"
    flags = {
        "no_war_in_heaven": flag(2340, 11),
        "sleepers_awake_rival_waking": flag(2348, 8),
        "war_in_heaven_nonaligned_league": flag(2351, 7),
        "fallen_empire_lost_war": flag(2502, 8),
    }
    countries = {
        1: {"type": "awakened_fallen_empire", "name": {"key": "A1"}},
        2: {"type": "fallen_empire", "name": {"key": "F2"}},
    }
    import_gamestate_dict(db, {"date": datamodel.days_to_date(400 * 360), "flags": flags, "country": countries})
    assert {k for k, _, _, _ in _crisis_rows(db)} == {"fallen_empire_awakened"}


def test_one_carrier_is_picked_by_the_closest_date(tmp_path):
    db = tmp_path / "closest.db"
    flags = {"no_war_in_heaven": flag(2340, 11), "fallen_empire_lost_war": flag(2450, 3)}
    countries = {
        1: {"type": "awakened_fallen_empire", "name": {"key": "A1"}, "flags": {"sleepers_awake_first_sleeper": flag(2380)}},
        2: {"type": "awakened_fallen_empire", "name": {"key": "A2"}, "flags": {"sleepers_awake_first_sleeper": flag(2340, 11)}},
        5: {"type": "fallen_empire", "name": {"key": "F5"}, "flags": {"fallen_empire_lost_war": flag(2455)}},
        6: {"type": "fallen_empire", "name": {"key": "F6"}, "flags": {"fallen_empire_lost_war": flag(2450, 3)}},
        7: {"type": "fallen_empire", "name": {"key": "F7"}, "flags": {"fallen_empire_lost_war": flag(2470)}},
    }
    import_gamestate_dict(db, {"date": datamodel.days_to_date(400 * 360), "flags": flags, "country": countries})
    pairs = {(k, cid) for k, cid, _, _ in _crisis_rows(db)}
    assert ("war_in_heaven_ruled_out", 2) in pairs
    assert ("fallen_empire_lost_war", 6) in pairs
    assert len([p for p in pairs if p[0] in ("war_in_heaven_ruled_out", "fallen_empire_lost_war")]) == 2


def test_league_events_go_to_the_league_leader(tmp_path):
    db = tmp_path / "league.db"
    flags = {
        "war_in_heaven_nonaligned_league": flag(2351, 7),
        "war_in_heaven_nonaligned_league_war": flag(2352, 5),
    }
    countries = {
        7: {"type": "default", "name": {"key": "L7"}, "flags": {"war_in_heaven_league_leader": flag(2351, 7)}},
        8: {"type": "default", "name": {"key": "L8"}, "flags": {"formed_nonaligned_league": flag(2351, 8)}},
    }
    import_gamestate_dict(db, {"date": datamodel.days_to_date(400 * 360), "flags": flags, "country": countries})
    rows = {(k, cid): dt for k, cid, dt, _ in _crisis_rows(db)}
    assert set(rows) == {("nonaligned_league_formed", 7), ("nonaligned_league_war", 7)}
    assert rows[("nonaligned_league_war", 7)] == flag_days(flag(2352, 5))


def test_processor_keeps_one_awakening_per_country_and_hides_the_rival_roll(tmp_path):
    db = tmp_path / "dedup.db"
    # First save: country 2 wakes as generic fallen_empire_awakened
    import_gamestate_dict(
        db,
        {
            "date": "2340.01.01",
            "country": {
                1: {"type": "fallen_empire", "name": {"key": "A1"}},
                2: {"type": "awakened_fallen_empire", "name": {"key": "A2"}, "last_changed_country_type": "2340.01.01"},
            },
        },
        game_id="g",
    )
    # Second save: sleepers_awake_happened + no_war_in_heaven with country 1 and 2 both flagged
    flags = {"sleepers_awake_happened": flag(2340, 11), "no_war_in_heaven": flag(2340, 11)}
    c1 = {"type": "awakened_fallen_empire", "name": {"key": "A1"}, "flags": {"sleepers_awake_first_sleeper": flag(2340, 11)}}
    c2 = {"type": "awakened_fallen_empire", "name": {"key": "A2"}, "flags": {"sleepers_awake_first_sleeper": flag(2340, 11)}}
    import_gamestates(
        db,
        [
            {"date": "2341.01.01", "flags": flags, "country": {1: c1, 2: c2}},
        ],
        game_id="g",
    )
    stored = [(k, cid, known) for k, cid, _, known in _crisis_rows(db)]
    assert [row for row in stored if row[1] == 2 and row[0].startswith("fallen_empire_awakened")] == [
        ("fallen_empire_awakened", 2, True)
    ]
    assert ("fallen_empire_awakened_upstart", 1, True) in stored
    assert ("war_in_heaven_ruled_out", 1, False) in stored

    # The carrier disappears: nothing moves to another country and nothing is added
    import_gamestate_dict(db, {"date": "2341.02.01", "flags": flags, "country": {2: c2}}, game_id="g")
    assert [(k, cid, known) for k, cid, _, known in _crisis_rows(db)] == stored
