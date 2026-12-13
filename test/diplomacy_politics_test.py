from stellarisdashboard import datamodel
from stellarisdashboard.datamodel import SUBJECT_PRESET_VARIANT_RE, HistoricalEventType, date_to_days
from test.importer_helpers import import_gamestate_dict, import_gamestates, open_session


def _days(year, month=1, day=1):
    return (year - 2200) * 360 + (month - 1) * 30 + (day - 1)


_COUNTRIES = {
    i: {"type": "default", "name": {"key": f"C{i}"}}
    for i in (1, 5, 7, 8, 9)
}


def test_passed_resolutions_skips_unpassed_and_malformed(tmp_path):
    db = tmp_path / "galcom.db"
    gs = {
        "date": "2305.01.01",
        "country": _COUNTRIES,
        "galactic_community": {"members": [1, 5, 7, 8, 9]},
        "resolution": {
            0: {"type": "resolution_b", "pass_date": "2260.12.30", "country": 5},
            1: {"type": "resolution_a", "pass_date": "2250.01.01"},  # proposer gone
            2: {"type": "resolution_c", "country": 5},  # never passed
            3: {"type": "resolution_d", "pass_date": "garbage"},
            4: "none",
            5: {"type": "resolution_custodian", "pass_date": "2300.01.01", "country": 5, "target": 9},
        },
    }
    import_gamestate_dict(db, gs)
    with open_session(db) as session:
        events = (
            session.query(datamodel.HistoricalEvent)
            .filter_by(event_type=HistoricalEventType.galactic_resolution_passed)
            .order_by(datamodel.HistoricalEvent.start_date_days)
            .all()
        )
        got = [
            (
                e.db_description.text,
                e.start_date_days,
                e.country.country_id_in_game if e.country else None,
                e.target_country.country_id_in_game if e.target_country else None,
            )
            for e in events
        ]
        assert got == [
            ("resolution_b", _days(2260, 12, 30), 5, None),
            ("resolution_custodian", _days(2300), 5, 9),
        ]


def test_custodian_and_emperor_role_and_start_dates(tmp_path):
    db = tmp_path / "custodian.db"
    resolutions = {
        0: {"type": "resolution_galacticreforms_nominate_custodian", "pass_date": "2440.01.01", "country": 1, "target": 8},
        1: {"type": "resolution_custodian_form_empire", "pass_date": "2460.01.01", "country": 8},
        2: {"type": "resolution_galacticreforms_nominate_custodian", "pass_date": "2480.01.01", "country": 1, "target": 9},
    }
    import_gamestates(
        db,
        [
            {
                "date": "2450.01.01",
                "country": _COUNTRIES,
                "galactic_community": {"members": [1, 8, 9], "leader": 8},
                "resolution": {0: resolutions[0]},
            },
            {
                "date": "2470.01.01",
                "country": _COUNTRIES,
                "galactic_community": {"members": [1, 8, 9], "leader": 8},
                "resolution": {0: resolutions[0], 1: resolutions[1]},
            },
            {
                "date": "2490.01.01",
                "country": _COUNTRIES,
                "galactic_community": {"members": [1, 8, 9], "leader": 9},
                "resolution": resolutions,
            },
        ],
    )
    with open_session(db) as session:
        events = (
            session.query(datamodel.HistoricalEvent)
            .filter_by(event_type=HistoricalEventType.galactic_custodian)
            .order_by(datamodel.HistoricalEvent.start_date_days)
            .all()
        )
        got = [
            (e.country.country_id_in_game, e.db_description.text, e.start_date_days, e.end_date_days)
            for e in events
        ]
        assert got == [
            (8, "custodian", _days(2440), _days(2460)),
            (8, "emperor", _days(2460), _days(2480)),
            (9, "custodian", _days(2480), None),
        ]


def test_subject_preset_variants_reduce_to_the_base_preset():
    for preset in ("preset_vassal_mean_02", "preset_vassal_oppressive_ai", "preset_vassal_balanced", "preset_vassal"):
        assert SUBJECT_PRESET_VARIANT_RE.sub("", preset) == "preset_vassal"


def test_president_start_date_uses_exact_date_only_when_plausible(tmp_path):
    db = tmp_path / "fed_pres.db"
    import_gamestates(
        db,
        [
            {
                "date": "2290.01.01",
                "country": _COUNTRIES,
                "federation": {
                    0: {
                        "name": {"key": "Fed"},
                        "members": [1, 5],
                        "leader": 1,
                        "start_date": "2250.01.01",
                        "federation_progression": {
                            "federation_type": "default_federation",
                            "levels": 1,
                        },
                    }
                },
            },
            {
                "date": "2300.05.01",
                "country": _COUNTRIES,
                "federation": {
                    0: {
                        "name": {"key": "Fed"},
                        "members": [1, 5],
                        "leader": 5,
                        "start_date": "2250.01.01",
                        "federation_progression": {
                            "federation_type": "default_federation",
                            "levels": 1,
                            "last_succession_date": "2295.03.04",
                        },
                    }
                },
            },
            # Implausible future succession date falls back to save date
            {
                "date": "2305.01.01",
                "country": _COUNTRIES,
                "federation": {
                    0: {
                        "name": {"key": "Fed"},
                        "members": [1, 5],
                        "leader": 1,
                        "start_date": "2250.01.01",
                        "federation_progression": {
                            "federation_type": "default_federation",
                            "levels": 1,
                            "last_succession_date": "2399.01.01",
                        },
                    }
                },
            },
        ],
    )
    with open_session(db) as session:
        events = (
            session.query(datamodel.HistoricalEvent)
            .filter_by(event_type=HistoricalEventType.federation_president)
            .order_by(datamodel.HistoricalEvent.start_date_days)
            .all()
        )
        got = [(e.country.country_id_in_game, e.start_date_days, e.end_date_days) for e in events]
        assert got == [
            (1, date_to_days("2290.01.01"), date_to_days("2295.03.04")),
            (5, date_to_days("2295.03.04"), date_to_days("2305.01.01")),
            (1, date_to_days("2305.01.01"), None),
        ]


def test_megastructure_stages_end_to_end(tmp_path):
    db = tmp_path / "mega.db"
    gs_base = {
        "galactic_object": {10: {"name": {"key": "Sol"}, "starbases": [0]}},
        "starbase_mgr": {"starbases": {0: {"level": "starbase_level_outpost", "station": 100}}},
        "ships": {100: {"fleet": 200}},
        "fleet": {200: {"ships": [100]}},
        "country": {
            1: {
                "type": "default",
                "name": {"key": "C1"},
                "fleets_manager": {"owned_fleets": [{"fleet": 200}]},
                "timeline_events": [
                    {"definition": "timeline_megastructure", "data": [1, 1], "date": "2300.01.01"},
                    {"definition": "timeline_megastructure", "data": [1, 2], "date": "2300.01.01"},
                    {"definition": "timeline_megastructure", "data": [1, 3], "date": "2300.01.01"},
                ],
            }
        },
    }
    import_gamestates(
        db,
        [
            {
                **gs_base,
                "date": "2300.01.01",
                "megastructures": {
                    1: {"type": "dyson_sphere_0", "coordinate": {"origin": 10}},
                    2: {"type": "hyper_relay", "coordinate": {"origin": 10}},
                    3: {"type": "dyson_sphere_ruined", "coordinate": {"origin": 10}},
                },
            },
            {
                **gs_base,
                "date": "2310.01.01",
                "megastructures": {
                    1: {"type": "dyson_sphere_5", "coordinate": {"origin": 10}},
                    2: {"type": "hyper_relay", "coordinate": {"origin": 10}},
                    3: {"type": "dyson_sphere_ruined", "coordinate": {"origin": 10}},
                },
            },
        ],
    )
    with open_session(db) as session:
        events = (
            session.query(datamodel.HistoricalEvent)
            .filter_by(event_type=HistoricalEventType.megastructure_construction)
            .all()
        )
        assert len(events) == 1
        assert events[0].db_description.text == "dyson_sphere_5|1"
        assert events[0].start_date_days == date_to_days("2300.01.01")
        assert events[0].end_date_days == date_to_days("2310.01.01")
