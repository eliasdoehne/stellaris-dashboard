import json

import pytest

from stellarisdashboard import datamodel
from test.importer_helpers import import_gamestate_dict, open_session


def _country_dict(
    name="Old Name",
    civics=("civic_a",),
    ethics=("ethic_a",),
    authority="auth_democratic",
    gov_type="gov_representative_democracy",
    country_type="default",
    preftl_age=None,
):
    c = {
        "type": country_type,
        "name": {"key": name},
        "ethos": {"ethic": list(ethics)},
        "government": {
            "civics": list(civics),
            "authority": authority,
            "type": gov_type,
        },
    }
    if preftl_age is not None:
        c["preftl_age"] = preftl_age
    return c


def _import_gov(db, country_dict, date_in_days, *, is_player=True):
    gs = {
        "date": datamodel.days_to_date(date_in_days),
        "country": {1: country_dict},
    }
    if is_player:
        gs["player"] = [{"name": "p", "country": 1}]
    import_gamestate_dict(db, gs)


def _event_types(db):
    with open_session(db) as session:
        return sorted(
            e.event_type.name
            for e in session.query(datamodel.HistoricalEvent)
            .filter(
                datamodel.HistoricalEvent.event_type.in_(
                    [
                        datamodel.HistoricalEventType.empire_renamed,
                        datamodel.HistoricalEventType.government_reform,
                        datamodel.HistoricalEventType.pre_ftl_age_change,
                    ]
                )
            )
            .all()
        )


def _governments(session):
    return (
        session.query(datamodel.Government)
        .order_by(datamodel.Government.start_date_days)
        .all()
    )


@pytest.fixture
def initial_db(tmp_path):
    db = tmp_path / "gov.db"
    _import_gov(db, _country_dict(), date_in_days=100)
    assert _event_types(db) == []  # the first government is not a reform
    return db


def test_unchanged_government_logs_nothing(initial_db):
    _import_gov(initial_db, _country_dict(), date_in_days=130)
    assert _event_types(initial_db) == []


def test_rename_only_logs_empire_renamed(initial_db):
    _import_gov(initial_db, _country_dict(name="New Name"), date_in_days=130)
    assert _event_types(initial_db) == ["empire_renamed"]
    with open_session(initial_db) as session:
        event = (
            session.query(datamodel.HistoricalEvent)
            .filter_by(event_type=datamodel.HistoricalEventType.empire_renamed)
            .one()
        )
        old_name, new_name = event.db_description.text.split("\n")
        assert json.loads(old_name) == {"key": "Old Name"}
        assert json.loads(new_name) == {"key": "New Name"}


@pytest.mark.parametrize(
    "changes",
    [
        dict(civics=("civic_a", "civic_b")),
        dict(ethics=("ethic_b",)),
        dict(authority="auth_oligarchic"),
        dict(gov_type="gov_executive_committee"),
    ],
)
def test_reform_only_logs_government_reform(initial_db, changes):
    _import_gov(initial_db, _country_dict(**changes), date_in_days=130)
    assert _event_types(initial_db) == ["government_reform"]


def test_rename_and_reform_logs_both(initial_db):
    _import_gov(initial_db, _country_dict(name="New Name", civics=("civic_b",)), date_in_days=130)
    assert _event_types(initial_db) == ["empire_renamed", "government_reform"]


SEVEN_CIVICS = [f"civic_{name}" for name in "abcdefg"]


def test_seven_civics_are_stored_and_seventh_change_is_a_reform(tmp_path):
    db = tmp_path / "seven.db"
    _import_gov(db, _country_dict(civics=SEVEN_CIVICS), date_in_days=100)
    with open_session(db) as session:
        (government,) = _governments(session)
        assert government.civics == set(SEVEN_CIVICS)
        assert government.civic_7 is not None
        assert government.civic_8 is None

    # same civics (in a different order) in a later save: nothing changes
    _import_gov(db, _country_dict(civics=SEVEN_CIVICS[::-1]), date_in_days=130)
    with open_session(db) as session:
        assert len(_governments(session)) == 1
    assert _event_types(db) == []

    # replacing the 7th civic (alphabetically) is a government reform
    changed_civics = SEVEN_CIVICS[:6] + ["civic_z"]
    _import_gov(db, _country_dict(civics=changed_civics), date_in_days=160)
    with open_session(db) as session:
        governments = _governments(session)
        assert len(governments) == 2
        assert governments[-1].civics == set(changed_civics)
    assert _event_types(db) == ["government_reform"]


def test_more_than_eight_civics_keeps_first_eight(tmp_path):
    db = tmp_path / "eight.db"
    civics = [f"civic_{i}" for i in range(10)]
    _import_gov(db, _country_dict(civics=civics), 100)
    _import_gov(db, _country_dict(civics=civics), 130)
    with open_session(db) as session:
        (government,) = _governments(session)
        assert government.civics == set(sorted(civics)[:8])
    assert _event_types(db) == []


@pytest.fixture
def steam_age_db(tmp_path):
    db = tmp_path / "primitive.db"
    _import_gov(
        db,
        _country_dict(country_type="primitive", preftl_age="steam_age"),
        date_in_days=100,
        is_player=False,
    )
    assert _event_types(db) == []  # the first age seen is not a change
    return db


def test_pre_ftl_age_change_replaces_rename_and_reform(steam_age_db):
    _import_gov(
        steam_age_db,
        _country_dict(
            country_type="primitive",
            preftl_age="industrial_age",
            name="New Name",
            civics=("civic_b",),
        ),
        date_in_days=130,
        is_player=False,
    )
    assert _event_types(steam_age_db) == ["pre_ftl_age_change"]
    with open_session(steam_age_db) as session:
        event = (
            session.query(datamodel.HistoricalEvent)
            .filter_by(event_type=datamodel.HistoricalEventType.pre_ftl_age_change)
            .one()
        )
        assert event.db_description.text == "steam_age|industrial_age"
        country = session.query(datamodel.Country).filter_by(country_id_in_game=1).one()
        assert country.pre_ftl_age == "industrial_age"
        # the new government is still recorded
        assert len(_governments(session)) == 2


def test_primitive_reform_without_age_change_is_kept(steam_age_db):
    _import_gov(
        steam_age_db,
        _country_dict(country_type="primitive", preftl_age="steam_age", civics=("civic_b",)),
        date_in_days=130,
        is_player=False,
    )
    assert _event_types(steam_age_db) == ["government_reform"]


@pytest.mark.parametrize(
    "description,regressed",
    [
        ("steam_age|industrial_age", False),
        ("atomic_age|stone_age", True),
        ("steam_age|modded_age", False),
    ],
)
def test_pre_ftl_age_description_verb(description, regressed):
    _old_age, _new_age, fell_back = datamodel.describe_pre_ftl_age_change(description)
    assert fell_back == regressed
