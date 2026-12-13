from stellarisdashboard import datamodel
from test.importer_helpers import import_gamestate_dict, open_session

STARPORT = "starbase_level_starport"
ANCHOR = "starbase_level_exd"
CITADEL = "starbase_level_deep_space_citadel_1"
RING = "starbase_level_orbital_ring_tier_1"
WAYSTATION = "starbase_level_waystation_3"


def _choose_owner(tmp_path, starbases, previous_owner=None):
    """Run the Rust importer on a single system with the given [(level, owner_cid)] starbases."""
    countries = {
        cid: {"type": "default", "name": {"key": f"C{cid}"}, "fleets_manager": {"owned_fleets": []}}
        for cid in sorted({owner for _, owner in starbases if owner is not None} | ({previous_owner} if previous_owner is not None else set()))
    }
    sb_mgr = {}
    ships = {}
    fleets = {}
    sb_ids = []
    for idx, (level, owner) in enumerate(starbases):
        sb_id = 10 + idx
        ship_id = 100 + idx
        fleet_id = 200 + idx
        sb_ids.append(sb_id)
        sb_mgr[sb_id] = {"level": level, "station": ship_id}
        ships[ship_id] = {"fleet": fleet_id}
        fleets[fleet_id] = {"ships": [ship_id]}
        if owner is not None:
            countries[owner]["fleets_manager"]["owned_fleets"].append({"fleet": fleet_id})

    sys_entry = {"name": {"key": "Sol"}, "starbases": sb_ids}
    if previous_owner is not None:
        sys_entry["previous_owner"] = previous_owner

    gs = {
        "date": "2300.01.01",
        "galactic_object": {0: sys_entry},
        "starbase_mgr": {"starbases": sb_mgr},
        "ships": ships,
        "fleet": fleets,
        "country": countries,
    }
    db = tmp_path / "sys_owner.db"
    import_gamestate_dict(db, gs)
    with open_session(db) as session:
        sys_row = session.query(datamodel.System).filter_by(system_id_in_game=0).one()
        return sys_row.country.country_id_in_game if sys_row.country else None


def test_single_starbase(tmp_path):
    assert _choose_owner(tmp_path, [(STARPORT, 1)], previous_owner=None) == 1


def test_no_starbases(tmp_path):
    assert _choose_owner(tmp_path, [], previous_owner=None) is None


def test_foreign_citadel_does_not_own_system(tmp_path):
    assert _choose_owner(tmp_path / "a", [(STARPORT, 1), (CITADEL, 2)], previous_owner=2) == 1
    assert _choose_owner(tmp_path / "b", [(CITADEL, 2), (STARPORT, 1)], previous_owner=None) == 1


def test_foreign_rings_do_not_own_system(tmp_path):
    starbases = [(STARPORT, 1), (RING, 2), (RING, 1), (RING, 2)]
    assert _choose_owner(tmp_path, starbases, previous_owner=2) == 1


def test_crisis_anchor_beats_orphaned_citadel_and_ring(tmp_path):
    starbases = [(ANCHOR, 9), (CITADEL, 3), (RING, 3)]
    assert _choose_owner(tmp_path, starbases, previous_owner=3) == 9


def test_waystations_and_unresolved_owners_are_skipped(tmp_path):
    assert _choose_owner(tmp_path / "a", [(WAYSTATION, 5), (STARPORT, 1)], previous_owner=None) == 1
    assert _choose_owner(tmp_path / "b", [(STARPORT, None), (CITADEL, 2)], previous_owner=None) == 2
    assert _choose_owner(tmp_path / "c", [(WAYSTATION, 5)], previous_owner=None) is None


def test_system_with_only_secondary_starbases_goes_to_the_first(tmp_path):
    assert _choose_owner(tmp_path, [(CITADEL, 2), (RING, 3)], previous_owner=None) == 2


def test_conflict_prefers_owner_other_than_previous_owner(tmp_path):
    assert _choose_owner(tmp_path / "a", [(STARPORT, 1), (ANCHOR, 2)], previous_owner=1) == 2
    assert _choose_owner(tmp_path / "b", [(STARPORT, 1), (ANCHOR, 2)], previous_owner=2) == 1
    assert _choose_owner(tmp_path / "c", [(STARPORT, 1), (ANCHOR, 2)], previous_owner=None) == 1
