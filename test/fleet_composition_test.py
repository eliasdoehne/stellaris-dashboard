import pytest

from stellarisdashboard import datamodel
from importer_helpers import import_gamestate_dict, open_session

HULL_COLS = {
    "frigate": "ship_count_frigate",
    "corvette": "ship_count_corvette",
    "destroyer": "ship_count_destroyer",
    "cruiser": "ship_count_cruiser",
    "battleship": "ship_count_battleship",
    "titan": "ship_count_titan",
    "colossus": "ship_count_colossus",
}


@pytest.mark.parametrize(
    "ship_size, expected",
    [
        ("frigate", "frigate"),
        ("corvette", "corvette"),
        ("destroyer", "destroyer"),
        ("cruiser", "cruiser"),
        ("battleship", "battleship"),
        ("titan", "titan"),
        ("colossus", "colossus"),
        # fallen empire hulls
        ("small_ship_fallen_empire", "destroyer"),
        ("large_ship_fallen_empire", "battleship"),
        ("massive_ship_fallen_empire", "titan"),
        # NPC hulls
        ("ancient_corvette", "corvette"),
        ("ancient_destroyer", "destroyer"),
        ("pirate_corvette", "corvette"),
        ("pirate_destroyer", "destroyer"),
        ("pirate_cruiser", "cruiser"),
        ("marauder_corvette", "corvette"),
        ("marauder_galleon", "battleship"),
        ("crystal_ship_small_blue", "corvette"),
        ("crystal_ship_medium_red_elite", "destroyer"),
        ("crystal_ship_large_green", "cruiser"),
        ("crystal_splitter_ship_large_blue", "cruiser"),
        ("voidworms_medium", "destroyer"),
        ("voidworms_titan", "titan"),
        # BioGenesis and Overlord bioships
        ("mauler_stage_2", "corvette"),
        ("weaver_stage_1", "destroyer"),
        ("harbinger_stage_3", "cruiser"),
        ("stinger_stage_0", "battleship"),
        ("bio_titan", "titan"),
        ("offspring_corvette", "corvette"),
        ("offspring_harbinger_stage_2", "cruiser"),
        # not counted
        ("science", None),
        ("military_station_small", None),
        ("space_whale_3", None),
        ("space_amoeba", None),
        ("crystal_station_large", None),
        ("voidworm_nest", None),
        ("unknown_stage_1", None),
        ("npc_warship_01", None),
        ("mauler_stage_x", None),
        (None, None),
    ],
)
def test_fleet_composition_hull(tmp_path, ship_size, expected):
    design = {"growth_stages": [{"ship_size": ship_size}]} if ship_size is not None else {}
    gs = {
        "date": "2200.01.01",
        "ship_design": {1: design},
        "ships": {10: {"fleet": 20, "ship_design_implementation": {"design": 1, "growth_stage": 0}}},
        "fleet": {20: {"name": {"key": "Fleet"}, "ships": [10]}},
        "country": {
            0: {
                "type": "default",
                "name": {"key": "Empire"},
                "fleets_manager": {"owned_fleets": [{"fleet": 20}]},
            }
        },
        "player": [{"name": "p", "country": 0}],
    }
    db = tmp_path / "fleet.db"
    # the built-in rules only: the game files would add hulls, if the game is installed
    import_gamestate_dict(db, gs, ship_size_hulls={})
    with open_session(db) as session:
        cd = session.query(datamodel.CountryData).one()
        counts = {hull: getattr(cd, col) for hull, col in HULL_COLS.items()}
        expected_counts = {hull: (1 if hull == expected else 0) for hull in HULL_COLS}
        assert counts == expected_counts
