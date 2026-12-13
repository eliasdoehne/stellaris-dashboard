"""Compare the native import's slice with the same rows written by the Python import.

Usage: python compare.py <python-built game db> <native-built game db>

Rows are matched by their natural keys (in-game country id, date, budget line name), not by
primary keys, and floats are compared with a relative tolerance: the Python import sums
budget lines in the parser's (random) dict order.
"""
import math
import sqlite3
import sys

COUNTRY_COLUMNS = [
    "is_player", "is_other_player", "country_name", "country_type", "primary_color",
    "secondary_color", "origin", "first_player_contact_date",
]
# columns written by CountryDataProcessor (ship counts and exploration come from other processors)
COUNTRY_DATA_COLUMNS = [
    "victory_rank", "victory_score", "economy_power", "tech_power", "military_power",
    "fleet_size", "empire_size", "empire_cohesion", "tech_count", "owned_planets",
    "controlled_systems", "net_energy", "net_minerals", "net_alloys", "net_consumer_goods",
    "net_food", "net_unity", "net_influence", "net_physics_research", "net_society_research",
    "net_engineering_research", "net_trade", "net_biomass", "attitude_towards_player",
    "has_embassy_with_player", "has_research_agreement_with_player", "has_sensor_link_with_player",
    "has_rivalry_with_player", "has_defensive_pact_with_player", "has_migration_treaty_with_player",
    "has_federation_with_player", "has_non_aggression_pact_with_player",
    "has_closed_borders_with_player", "has_communications_with_player",
    "has_commercial_pact_with_player", "is_player_neighbor", "has_galactic_market_access",
]
BUDGET_COLUMNS = [
    "net_energy", "net_minerals", "net_food", "net_alloys", "net_consumer_goods", "net_trade",
    "net_volatile_motes", "net_exotic_gases", "net_rare_crystals", "net_living_metal", "net_zro",
    "net_dark_matter", "net_nanites", "net_minor_artifacts", "net_astral_threads", "net_biomass",
    "net_physics_research", "net_society_research", "net_engineering_research", "net_unity",
    "net_influence",
]


def rows(db, sql):
    con = sqlite3.connect(db)
    out = {}
    for r in con.execute(sql):
        key, values = tuple(r[:-len_values[0]]), r[-len_values[0]:]
        assert key not in out, f"duplicate key {key}"
        out[key] = values
    return out


len_values = [0]


def same(a, b):
    if isinstance(a, float) or isinstance(b, float):
        if a is None or b is None:
            return a is b
        return math.isclose(a, b, rel_tol=1e-9, abs_tol=1e-9)
    return a == b


def compare(name, py_db, native_db, key_sql, columns, from_sql):
    len_values[0] = len(columns)
    sql = f"SELECT {key_sql}, {', '.join('t.' + c for c in columns)} {from_sql}"
    py, nat = rows(py_db, sql), rows(native_db, sql)
    missing, extra = py.keys() - nat.keys(), nat.keys() - py.keys()
    diffs = {}
    for key in py.keys() & nat.keys():
        for col, a, b in zip(columns, py[key], nat[key]):
            if not same(a, b):
                diffs.setdefault(col, []).append((key, a, b))
    ok = not (missing or extra or diffs)
    print(f"{name}: {len(py)} rows (python) vs {len(nat)} (native): "
          f"{'identical' if ok else 'DIFFERENT'}")
    for k in list(missing)[:3]:
        print("   missing in native:", k)
    for k in list(extra)[:3]:
        print("   extra in native:", k)
    for col, ds in diffs.items():
        print(f"   {col}: {len(ds)} differences, e.g. {ds[:2]}")
    return ok


def main(py_db, native_db):
    results = [
        compare("game", py_db, native_db, "t.game_name",
                ["player_country_name", "db_galaxy_template", "db_galaxy_shape", "db_difficulty"],
                "FROM game t"),
        compare("country", py_db, native_db, "t.country_id_in_game", COUNTRY_COLUMNS,
                "FROM country t"),
        compare("country_data", py_db, native_db, "c.country_id_in_game, t.date",
                COUNTRY_DATA_COLUMNS,
                "FROM country_data t JOIN country c ON c.country_id = t.country_id"),
        compare("budget_item", py_db, native_db, "c.country_id_in_game, cd.date, d.text",
                BUDGET_COLUMNS,
                "FROM budget_item t JOIN country_data cd ON cd.country_data_id = t.country_data_id "
                "JOIN country c ON c.country_id = cd.country_id "
                "JOIN shared_description d ON d.description_id = t.budget_item_description_id"),
    ]
    sys.exit(0 if all(results) else 1)


if __name__ == "__main__":
    main(*sys.argv[1:3])
