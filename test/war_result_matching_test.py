from stellarisdashboard import datamodel
from test.importer_helpers import import_gamestates, open_session


def _run_war_results(tmp_path, wars_spec, timeline_events_by_country, save2_day=200):
    """
    wars_spec: list of (war_id, attackers, defenders, last_seen_day)
    timeline_events_by_country: dict of {cid: [(definition, data, date_str), ...]}
    """
    all_cids = set(timeline_events_by_country)
    for _, atk, dfn, _ in wars_spec:
        all_cids.update(atk)
        all_cids.update(dfn)

    base_countries = {cid: {"type": "default", "name": {"key": f"C{cid}"}} for cid in sorted(all_cids)}
    # Group wars by last_seen_day so each save shows active wars up to their last_seen_day
    dates = sorted({ls for _, _, _, ls in wars_spec})
    saves = []
    for d in dates:
        active = {
            wid: {
                "name": {"key": f"War {wid}"},
                "start_date": datamodel.days_to_date(ls),
                "attackers": [{"country": c} for c in atk],
                "defenders": [{"country": c} for c in dfn],
            }
            for wid, atk, dfn, ls in wars_spec
            if ls >= d
        }
        saves.append({"date": datamodel.days_to_date(d), "country": base_countries, "war": active})

    save2_countries = {}
    for cid, cdict in base_countries.items():
        c = dict(cdict)
        if cid in timeline_events_by_country:
            c["timeline_events"] = [
                {"definition": defn, "data": data, "date": dt}
                for defn, data, dt in timeline_events_by_country[cid]
            ]
        save2_countries[cid] = c
    saves.append({"date": datamodel.days_to_date(save2_day), "country": save2_countries, "war": {}})

    db = tmp_path / "wars.db"
    import_gamestates(db, saves)
    with open_session(db) as session:
        return {
            w.war_id_in_game: (w.outcome, w.end_date_days)
            for w in session.query(datamodel.War).all()
        }


def test_attacker_and_defender_victory(tmp_path):
    res = _run_war_results(
        tmp_path,
        [(1, [1, 2], [3], 100), (2, [4], [5], 100)],
        {
            2: [("timeline_war_won", [2, 3], datamodel.days_to_date(150))],
            5: [("timeline_war_won", [5, 4], datamodel.days_to_date(160))],
        },
        save2_day=200,
    )
    assert res[1] == (datamodel.WarOutcome.attacker_victory, 150)
    assert res[2] == (datamodel.WarOutcome.defender_victory, 160)


def test_result_must_be_in_time_window(tmp_path):
    # War active on day 100 stores last_seen = 99 (today - 1): result at day 99 is ignored
    res_eq = _run_war_results(
        tmp_path / "eq",
        [(1, [1], [2], 100)],
        {1: [("timeline_war_won", [1, 2], datamodel.days_to_date(99))]},
        save2_day=200,
    )
    assert res_eq[1][0] == datamodel.WarOutcome.resolution_unknown

    # After current save (201 > 200): ignored
    res_future = _run_war_results(
        tmp_path / "fut",
        [(1, [1], [2], 100)],
        {1: [("timeline_war_won", [1, 2], datamodel.days_to_date(201))]},
        save2_day=200,
    )
    assert res_future[1][0] == datamodel.WarOutcome.resolution_unknown

    # Within (100, 200]: matches
    res_ok = _run_war_results(
        tmp_path / "ok",
        [(1, [1], [2], 100)],
        {1: [("timeline_war_won", [1, 2], datamodel.days_to_date(101))]},
        save2_day=200,
    )
    assert res_ok[1] == (datamodel.WarOutcome.attacker_victory, 101)


def test_winner_and_loser_must_be_on_opposite_sides(tmp_path):
    res1 = _run_war_results(
        tmp_path / "same",
        [(1, [1, 2], [3], 100)],
        {1: [("timeline_war_won", [1, 2], datamodel.days_to_date(150))]},
        save2_day=200,
    )
    assert res1[1][0] == datamodel.WarOutcome.resolution_unknown

    res2 = _run_war_results(
        tmp_path / "other",
        [(1, [1, 2], [3], 100)],
        {1: [("timeline_war_won", [1, 9], datamodel.days_to_date(150))]},
        save2_day=200,
    )
    assert res2[1][0] == datamodel.WarOutcome.resolution_unknown


def test_earliest_result_and_each_result_used_once(tmp_path):
    res = _run_war_results(
        tmp_path,
        [(1, [1], [2], 100), (2, [1], [2], 100)],
        {
            1: [("timeline_war_won", [1, 2], datamodel.days_to_date(150))],
            2: [("timeline_war_won", [2, 1], datamodel.days_to_date(120))],
        },
        save2_day=200,
    )
    outcomes = sorted(res.values(), key=lambda x: x[1])
    assert outcomes == [
        (datamodel.WarOutcome.defender_victory, 120),
        (datamodel.WarOutcome.attacker_victory, 150),
    ]


def test_war_lost_and_first_war_won_and_malformed_entries(tmp_path):
    d = datamodel.days_to_date(150)
    res = _run_war_results(
        tmp_path,
        [(1, [1], [2], 100), (2, [1], [3], 100)],
        {
            1: [
                ("timeline_first_war_won", [1, 3], d),
                ("timeline_war_won", [1], d),
                ("timeline_war_won", [1, "x"], d),
                ("timeline_war_won", [1, 2], "none"),
                ("other_event", [1, 2], d),
            ],
            2: [("timeline_war_lost", [2, 1], d)],
        },
        save2_day=200,
    )
    assert res[1] == (datamodel.WarOutcome.attacker_victory, 150)
    assert res[2] == (datamodel.WarOutcome.attacker_victory, 150)
