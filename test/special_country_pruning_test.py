from importer_helpers import import_gamestates, open_session

from stellarisdashboard import datamodel


def test_routine_events_are_dropped_only_for_special_countries(tmp_path):
    def gamestate(date, names):
        return {
            "date": date,
            "player": [{"name": "p", "country": 0}],
            "country": {
                i: {
                    "type": country_type,
                    "name": {"key": name},
                    "active_policies": [{"policy": "diplomatic_stance", "selected": "stance_a", "date": date}],
                }
                for i, (country_type, name) in enumerate(names)
            },
        }

    db = tmp_path / "g.db"
    import_gamestates(
        db,
        [
            gamestate("2200.01.01", [("default", "empire"), ("pirate", "pirates")]),
            gamestate("2201.01.01", [("default", "empire 2"), ("pirate", "pirates 2")]),
        ],
    )
    ET = datamodel.HistoricalEventType
    with open_session(db) as session:
        stored = {
            (e.country.country_type, e.event_type)
            for e in session.query(datamodel.HistoricalEvent)
            if e.event_type in (ET.new_policy, ET.empire_renamed)
        }
    assert stored == {
        ("default", ET.new_policy),
        ("default", ET.empire_renamed),
        ("pirate", ET.empire_renamed),
    }
