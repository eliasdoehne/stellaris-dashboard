from stellarisdashboard import datamodel
from test.importer_helpers import import_gamestates, open_session


def _run_truce_matching(tmp_path, wars_spec, truces_spec):
    """
    wars_spec: list of (war_id, attackers, defenders)
    truces_spec: dict of {truce_id: [country_ids]}
    Returns {war_id: outcome_name} after the wars disappear and the truces appear.
    """
    all_cids = set()
    for _, atk, dfn in wars_spec:
        all_cids.update(atk)
        all_cids.update(dfn)
    for cids in truces_spec.values():
        all_cids.update(cids)

    countries_save1 = {cid: {"type": "default", "name": {"key": f"C{cid}"}} for cid in sorted(all_cids)}
    wars_save1 = {
        wid: {
            "name": {"key": f"War {wid}"},
            "start_date": "2300.01.01",
            "attackers": [{"country": c} for c in atk],
            "defenders": [{"country": c} for c in dfn],
        }
        for wid, atk, dfn in wars_spec
    }

    # Build relations with truce IDs on save 2 (each country in a truce references the truce_id)
    countries_save2 = {
        cid: {"type": "default", "name": {"key": f"C{cid}"}, "relations_manager": {"relation": []}}
        for cid in sorted(all_cids)
    }
    truce_block = {}
    for tid, cids in truces_spec.items():
        truce_block[tid] = {"truce_type": "war", "start_date": "2301.01.01"}
        for i, c1 in enumerate(cids):
            other = cids[(i + 1) % len(cids)]
            countries_save2[c1]["relations_manager"]["relation"].append(
                {"country": other, "truce": tid}
            )

    db = tmp_path / "truce.db"
    import_gamestates(
        db,
        [
            {"date": "2300.06.01", "country": countries_save1, "war": wars_save1},
            {"date": "2302.01.01", "country": countries_save2, "war": {}, "truce": truce_block},
        ],
    )
    with open_session(db) as session:
        return {
            w.war_id_in_game: (w.outcome, w.end_date_days)
            for w in session.query(datamodel.War).all()
        }


def test_exact_match(tmp_path):
    res = _run_truce_matching(tmp_path, [(1, [1, 2], [3])], {10: [3, 2, 1]})
    assert res[1] == (datamodel.WarOutcome.truce, datamodel.date_to_days("2301.01.01"))


def test_multi_party_war_matches_by_leaders(tmp_path):
    res = _run_truce_matching(tmp_path, [(1, [1, 2, 3], [4, 5, 6])], {10: [1, 4, 5]})
    assert res[1][0] == datamodel.WarOutcome.truce


def test_truce_missing_one_leader_does_not_match(tmp_path):
    res1 = _run_truce_matching(tmp_path / "a", [(1, [1, 2], [3, 4])], {10: [1, 2, 4]})
    res2 = _run_truce_matching(tmp_path / "b", [(1, [1, 2], [3, 4])], {10: [2, 3, 4]})
    assert res1[1][0] == datamodel.WarOutcome.resolution_unknown
    assert res2[1][0] == datamodel.WarOutcome.resolution_unknown


def test_candidate_with_largest_overlap_wins(tmp_path):
    res_a = _run_truce_matching(tmp_path / "a", [(1, [1], [4]), (2, [1, 2, 3], [4, 5])], {10: [1, 2, 3, 4]})
    assert res_a[2][0] == datamodel.WarOutcome.truce
    assert res_a[1][0] == datamodel.WarOutcome.resolution_unknown

    res_b = _run_truce_matching(tmp_path / "b", [(2, [1, 2, 3], [4, 5]), (1, [1], [4])], {10: [1, 2, 3, 4]})
    assert res_b[2][0] == datamodel.WarOutcome.truce
    assert res_b[1][0] == datamodel.WarOutcome.resolution_unknown


def test_each_war_is_resolved_once(tmp_path):
    res = _run_truce_matching(tmp_path / "a", [(1, [1, 2], [3]), (2, [1], [3])], {10: [1, 2, 3], 11: [1, 3]})
    assert res[1][0] == datamodel.WarOutcome.truce
    assert res[2][0] == datamodel.WarOutcome.truce


def test_no_match(tmp_path):
    res = _run_truce_matching(tmp_path / "a", [(1, [1, 2], [3])], {10: [7, 8]})
    assert res[1][0] == datamodel.WarOutcome.resolution_unknown
