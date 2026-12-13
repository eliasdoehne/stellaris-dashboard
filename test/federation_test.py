import json

from stellarisdashboard import datamodel
from test.importer_helpers import import_gamestate_dict, open_session

ET = datamodel.HistoricalEventType
D = datamodel.date_to_days

COUNTRIES = {
    i: {"type": "default", "name": {"key": f"c{i}"}}
    for i in range(1, 6)
}


def _fed(members, start_date, associates=()):
    return {
        "name": {"key": "Fed"},
        "members": list(members),
        "associates": list(associates),
        "leader": members[0],
        "start_date": start_date,
    }


def _save(db, date, federations, extra_countries=None):
    countries = dict(COUNTRIES)
    if extra_countries:
        countries.update(extra_countries)
    import_gamestate_dict(
        db,
        {"date": date, "country": countries, "federation": federations},
        game_id="g",
    )


def _events(session, event_type):
    events = session.query(datamodel.HistoricalEvent).filter_by(event_type=event_type)
    return sorted((e.country.country_id_in_game, e.start_date_days) for e in events)


def _ids(countries):
    return sorted(c.country_id_in_game for c in countries)


def test_founding_since_last_save(tmp_path):
    db = tmp_path / "fed.db"
    _save(db, "2300.01.01", {})
    _save(db, "2300.06.01", {0: _fed([1, 2], "2300.03.01")})
    start = D("2300.03.01")
    with open_session(db) as session:
        assert _events(session, ET.founded_federation) == [(1, start), (2, start)]
        fed = session.query(datamodel.Federation).one()
        assert (fed.start_date_days, fed.end_date_days) == (start, None)
        assert {m.start_date_days for m in fed.memberships} == {start}
        fed_events = (
            session.query(datamodel.HistoricalEvent)
            .filter(datamodel.HistoricalEvent.event_type == ET.founded_federation)
            .all()
        )
        assert all(e.federation is fed for e in fed_events)


def test_joins_leaves_and_role_changes(tmp_path):
    db = tmp_path / "fed.db"
    start = "2300.03.01"
    _save(db, "2300.01.01", {})
    _save(db, "2300.04.01", {0: _fed([1, 2], start)})
    _save(db, "2300.05.01", {0: _fed([1, 2, 3], start, [4])})
    _save(db, "2300.06.01", {0: _fed([1, 3, 4], start)})
    with open_session(db) as session:
        assert _events(session, ET.joined_federation) == [
            (3, D("2300.05.01")),
            (4, D("2300.05.01")),
            (4, D("2300.06.01")),
        ]
        assert _events(session, ET.left_federation) == [(2, D("2300.06.01"))]
        fed = session.query(datamodel.Federation).one()
        assert _ids(fed.members_at(D("2300.04.15"))) == [1, 2]
        assert _ids(fed.members_at(D("2300.05.15"))) == [1, 2, 3]
        assert _ids(fed.members_at(D("2300.05.15"), associates=True)) == [4]
        assert _ids(fed.members_at(D("2300.07.01"))) == [1, 3, 4]
        assert fed.members_at(D("2300.07.01"), associates=True) == []
        two = [m for m in fed.memberships if m.country.country_id_in_game == 2]
        assert two[0].end_date_days == D("2300.06.01") - 1


def test_dissolution(tmp_path):
    db = tmp_path / "fed.db"
    _save(db, "2300.01.01", {})
    _save(db, "2300.04.01", {0: _fed([1, 2], "2300.03.01")})
    _save(db, "2300.05.01", {0: "none"})
    today = D("2300.05.01")
    with open_session(db) as session:
        assert _events(session, ET.dissolved_federation) == [(1, today), (2, today)]
        fed = session.query(datamodel.Federation).one()
        assert fed.end_date_days == today - 1
        assert all(m.end_date_days == today - 1 for m in fed.memberships)


def test_id_reuse_dissolves_old_and_founds_new(tmp_path):
    db = tmp_path / "fed.db"
    _save(db, "2300.01.01", {})
    _save(db, "2300.04.01", {0: _fed([1, 2], "2300.03.01")})
    _save(db, "2300.08.01", {0: _fed([3, 4], "2300.07.01")})
    today = D("2300.08.01")
    with open_session(db) as session:
        assert _events(session, ET.dissolved_federation) == [(1, today), (2, today)]
        assert _events(session, ET.founded_federation) == [
            (1, D("2300.03.01")),
            (2, D("2300.03.01")),
            (3, D("2300.07.01")),
            (4, D("2300.07.01")),
        ]
        old, new = session.query(datamodel.Federation).order_by(datamodel.Federation.start_date_days)
        assert old.end_date_days == today - 1 and new.end_date_days is None
        assert _ids(new.members_at(today)) == [3, 4]


def test_federation_predating_tracking_records_memberships_without_events(tmp_path):
    db = tmp_path / "fed.db"
    _save(db, "2300.01.01", {0: _fed([1, 2], "2250.01.01", [3])})
    with open_session(db) as session:
        assert session.query(datamodel.HistoricalEvent).count() == 0
        fed = session.query(datamodel.Federation).one()
        assert fed.start_date_days == D("2250.01.01")
        assert _ids(fed.members_at(D("2300.01.01"))) == [1, 2]
        assert _ids(fed.members_at(D("2300.01.01"), associates=True)) == [3]


def test_diplomacy_processor_no_longer_logs_formed_federation(tmp_path):
    db = tmp_path / "fed_diplo.db"
    _save(
        db,
        "2300.01.01",
        {},
        extra_countries={
            1: {
                "type": "default",
                "name": {"key": "c1"},
                "relations_manager": {"relation": [{"country": 2, "alliance": "yes"}]},
            }
        },
    )
    with open_session(db) as session:
        rel = session.query(datamodel.DiplomaticRelation).one()
        assert rel.federation is True
        assert _events(session, ET.formed_federation) == []

    _save(
        db,
        "2300.02.01",
        {},
        extra_countries={
            1: {
                "type": "default",
                "name": {"key": "c1"},
                "relations_manager": {"relation": [{"country": 2, "alliance": "no"}]},
            }
        },
    )
    with open_session(db) as session:
        rel = session.query(datamodel.DiplomaticRelation).one()
        assert rel.federation is False
        assert _events(session, ET.formed_federation) == []


def test_rename_records_one_event_on_the_president_with_the_old_name(tmp_path):
    db = tmp_path / "fed_rename.db"
    start = "2300.03.01"
    old, new = {"key": "NAME_Mutual_Assistance_Pact"}, {"key": "NAME_League_of_Non-Aligned_Powers"}
    _save(db, "2300.01.01", {})
    _save(db, "2300.04.01", {0: {**_fed([1, 2], start, [3]), "name": old}})
    _save(db, "2300.05.01", {0: {**_fed([1, 2], start, [3]), "name": old}})
    with open_session(db) as session:
        assert _events(session, ET.federation_renamed) == []

    _save(db, "2300.06.01", {0: {**_fed([1, 2], start, [3]), "name": new}})
    day = D("2300.06.01")
    with open_session(db) as session:
        assert _events(session, ET.federation_renamed) == [(1, day)]  # one event, on the president
        fed = session.query(datamodel.Federation).one()
        assert json.loads(fed.name) == new
        renamed = session.query(datamodel.HistoricalEvent).filter_by(event_type=ET.federation_renamed)
        assert {json.loads(e.db_description.text)["key"] for e in renamed} == {old["key"]}
