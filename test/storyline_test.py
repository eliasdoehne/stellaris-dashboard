from stellarisdashboard import datamodel
from stellarisdashboard.datamodel import StorylineState, StorylineType
from stellarisdashboard import game_info
from importer_helpers import import_gamestate_dict, import_gamestates, open_session


def _situation_gs(date: str, progress: float, last_month: float, active: bool = True):
    gs = {
        "date": date,
        "country": {1: {"type": "default", "name": {"key": "Empire"}}},
    }
    if active:
        gs["situations"] = {
            "situations": {
                10: {
                    "type": "situation_test",
                    "country": 1,
                    "stage": 0,
                    "progress": progress,
                    "last_month_progress": last_month,
                    "stage_durations": [{"start": 0.0, "end": 100.0}],
                }
            }
        }
    else:
        gs["situations"] = {"situations": {}}
    return gs


def test_situation_outcome_follows_the_progress_to_an_end_of_the_bar(tmp_path):
    cases = [
        (99.0, 2.0, "2300.02.01", StorylineState.completed),
        (3.0, -5.0, "2300.02.01", StorylineState.failed),
        (50.0, 1.0, "2300.02.01", StorylineState.abandoned),
        # long save gap (12 months) projects only a few months (3 max)
        (40.0, 5.0, "2301.01.01", StorylineState.abandoned),
        (85.0, 5.0, "2301.01.01", StorylineState.completed),
    ]
    for i, (prog, monthly, end_date, expected) in enumerate(cases):
        db = tmp_path / f"sit_{i}.db"
        import_gamestates(
            db,
            [
                _situation_gs("2300.01.01", prog, monthly, active=True),
                _situation_gs(end_date, 0.0, 0.0, active=False),
            ],
        )
        with open_session(db) as session:
            sl = session.query(datamodel.Storyline).filter_by(storyline_type=StorylineType.situation).one()
            assert sl.state == expected, f"case {i}: got {sl.state}, expected {expected}"


def _dig_site_gs(num_chapters: int, excavating: bool):
    gs = {
        "date": "2300.01.01",
        "galactic_object": {10: {"name": {"key": "Sol"}, "planet": [1]}},
        "planets": {"planet": {1: {"planet_class": "pc_continental", "name": {"key": "Earth"}}}},
        "country": {1: {"type": "default", "name": {"key": "Empire"}}},
        "archaeological_sites": {
            "sites": {
                5: {
                    "type": "site_test",
                    "location": {"id": 1},
                    "excavator_fleet": 20 if excavating else 4294967295,
                    "completed": [
                        {"country": 1, "date": f"2299.0{i + 1}.01"} for i in range(num_chapters)
                    ],
                }
            }
        },
    }
    if excavating:
        gs["fleet"] = {20: {"name": {"key": "Science Ship"}, "ships": []}}
    return gs


def test_dig_site_state_completed_active_paused_and_unknown_stages(tmp_path):
    # Completed when all chapters done (stage_count=3)
    for idx, (chapters, excavating, stages, expected) in enumerate(
        [
            (3, False, {"site_test": 3}, StorylineState.completed),
            (4, True, {"site_test": 3}, StorylineState.completed),
            (1, True, {"site_test": 3}, StorylineState.active),
            (1, False, {"site_test": 3}, StorylineState.paused),
            (5, True, {}, StorylineState.active),
            (5, False, {}, StorylineState.paused),
        ]
    ):
        db = tmp_path / f"dig_{idx}.db"
        import_gamestate_dict(db, _dig_site_gs(chapters, excavating), dig_site_stages=stages)
        with open_session(db) as session:
            sl = session.query(datamodel.Storyline).filter_by(storyline_type=StorylineType.dig_site).one()
            assert sl.state == expected


def test_astral_rift_and_first_contact_storyline_states(tmp_path):
    for status, expected in [
        ("in_progress", StorylineState.active),
        ("finished", StorylineState.completed),
        ("waiting_for_explorer", StorylineState.paused),
    ]:
        db = tmp_path / f"rift_{status}.db"
        gs = {
            "date": "2300.01.01",
            "galactic_object": {10: {"name": {"key": "Sol"}}},
            "country": {1: {"type": "default", "name": {"key": "Empire"}}},
            "astral_rifts": {
                "rifts": {
                    1: {
                        "type": "garden",
                        "explorer": 1,
                        "status": status,
                        "coordinate": {"origin": 10},
                        "completed": [{"event_id": "astral_rift.1", "date": "2299.01.01"}],
                    }
                }
            },
        }
        import_gamestate_dict(db, gs)
        with open_session(db) as session:
            sl = session.query(datamodel.Storyline).filter_by(storyline_type=StorylineType.astral_rift).one()
            assert sl.state == expected

    for status, expected in [
        ("in_progress", StorylineState.active),
        ("finished", StorylineState.completed),
        ("aborted", StorylineState.abandoned),
    ]:
        db = tmp_path / f"fc_{status}.db"
        gs = {
            "date": "2300.01.01",
            "country": {
                1: {"type": "default", "name": {"key": "A"}},
                2: {"type": "default", "name": {"key": "B"}},
            },
            "first_contacts": {
                "contacts": {
                    1: {
                        "owner": 1,
                        "country": 2,
                        "date": "2299.01.01",
                        "status": status,
                        "stage": "default_stage_1",
                    }
                }
            },
        }
        import_gamestate_dict(db, gs)
        with open_session(db) as session:
            sl = session.query(datamodel.Storyline).filter_by(storyline_type=StorylineType.first_contact).one()
            assert sl.state == expected


SITE_SCRIPT = """
# a comment line
site_one = {
    stages = 3 # trailing comment
    stage = { difficulty = 5 }
    icon = "GFX_one"
}
site_two = {
    stage = {
        stages = 9
    }
    stages = 4
}
site_three = { icon = x }
"""


def test_common_block_fields_reads_own_fields_only(monkeypatch):
    monkeypatch.setattr(game_info, "_read_common_scripts", lambda subdir: [SITE_SCRIPT])
    game_info.clear_game_info_caches()
    try:
        fields = game_info._common_block_fields
        assert fields("sites", "stages") == {"site_one": "3", "site_two": "4"}
        assert fields("sites", "difficulty") == {}  # nested
        assert fields("sites", "icon") == {"site_one": "GFX_one", "site_three": "x"}
    finally:
        game_info.clear_game_info_caches()
