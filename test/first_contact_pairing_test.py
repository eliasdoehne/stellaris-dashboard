from types import SimpleNamespace

from stellarisdashboard import datamodel
from stellarisdashboard.dashboard_app import event_grouping

ET = datamodel.HistoricalEventType
SS = datamodel.StorylineState
PLAYER = SimpleNamespace(is_player=True)
AI = SimpleNamespace(is_player=False)


def _event(country_id, target_id, day, event_type=ET.first_contact, status=None, country=AI):
    return SimpleNamespace(
        event_type=event_type,
        country_id=country_id,
        target_country_id=target_id,
        start_date_days=day,
        storyline_id=None,
        country=country,
        db_description=SimpleNamespace(text=status) if status else None,
    )


def _storyline(country_id, target_id, start, end):
    return SimpleNamespace(
        storyline_type=datamodel.StorylineType.first_contact,
        country_id=country_id,
        target_country_id=target_id,
        start_date_days=start,
        end_date_days=end,
    )


def test_mirrored_contact_events_are_shown_from_the_players_side():
    ai_side, player_side = _event(2, 1, 100), _event(1, 2, 100, country=PLAYER)
    assert event_grouping.shown_contact([ai_side, player_side]) is player_side


def test_the_finished_side_of_mirrored_processes_is_shown():
    aborted = _event(1, 2, 100, ET.first_contact_process, "aborted", country=PLAYER)
    finished = _event(2, 1, 100, ET.first_contact_process, "finished")
    assert event_grouping.shown_contact([aborted, finished]) is finished


def test_the_contact_is_made_once_either_side_makes_it():
    assert event_grouping.combined_contact_state([SS.abandoned, SS.completed]) == SS.completed
    assert event_grouping.combined_contact_state([SS.abandoned, SS.active]) == SS.active
    assert event_grouping.combined_contact_state([SS.abandoned]) == SS.abandoned


def test_stages_name_their_side_unless_both_reached_them_together():
    stages = [
        ((0, 1), {"index": 1, "detail": "contact detected"}, "A"),
        ((0, 1), {"index": 1, "detail": "contact detected"}, "B"),
        ((50, 2), {"index": 2, "detail": "investigation progressed"}, "B"),
    ]
    labelled = [stage for _, stage, _ in event_grouping.label_contact_stages(stages)]
    assert labelled == [
        {"index": 1, "detail": "contact detected"},
        {"index": 2, "detail": "investigation progressed", "country": "B"},
    ]


def test_lines_from_both_sides_drop_their_numbers():
    stages = [
        ((0, 1), {"index": 1, "detail": "contact detected"}, "A"),
        ((0, 1), {"index": 1, "detail": "contact detected"}, "B"),
        ((50, 2), {"index": 2, "detail": "investigation progressed"}, "A"),
        ((60, 2), {"index": 2, "detail": "investigation progressed"}, "B"),
        ((70, 3), {"index": 3}, "B"),  # nothing else to show
    ]
    labelled = [stage for _, stage, _ in event_grouping.label_contact_stages(stages)]
    assert labelled == [
        {"detail": "contact detected"},
        {"detail": "investigation progressed", "country": "A"},
        {"detail": "investigation progressed", "country": "B"},
        {"index": 3, "country": "B"},
    ]


def test_both_sides_of_a_first_contact_share_a_row():
    a, b = _storyline(1, 2, 100, 200), _storyline(2, 1, 150, 300)
    assert event_grouping.group_storylines([a, b]) == [[a, b]]


def test_separate_contacts_and_other_storylines_get_their_own_rows():
    early, late = _storyline(1, 2, 100, 200), _storyline(2, 1, 900, None)
    third_party, same_side = _storyline(1, 3, 100, 200), _storyline(1, 2, 150, 160)
    rift = SimpleNamespace(storyline_type=datamodel.StorylineType.astral_rift)
    storylines = [early, third_party, rift, late, same_side]
    assert event_grouping.group_storylines(storylines) == [[s] for s in storylines]
