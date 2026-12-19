import contextlib
import math
import sqlite3
import zipfile

import pytest
from rust_parser import rust_parser

import parser_test_cases


@pytest.mark.parametrize(
    "test_case",
    parser_test_cases.PARSER_TEST_CASES,
)
def test_save_parser_edge_case(test_case):
    data = parser_test_cases.PARSER_TEST_CASES[test_case]
    test_input = data["input"]
    result = rust_parser.parse_save_from_string(test_input)
    assert result == data["expected"]


def test_deep_recursion_depth():
    test_case_depth = 250
    test_input = (
        "".join(f"key_{i} = {{ " for i in range(test_case_depth))
        + "value=1234"
        + ("}" * test_case_depth)
    )
    rust_parser.parse_save_from_string(test_input)


def test_py_bridge_types_keys_colors_and_unicode():
    text = (
        '0=10 -5=2250.01.01 "42"="quoted" '
        'c1=rgb { 0.25 0.5 0.75 } c2=hsv { 1 2 3 } '
        'inf_word=infinity inf_val=inf nan_val=nan '
        'neg_inf=-inf pos_inf=+inf neg_nan=-nan pos_nan=+NaN '
        'same_int={ 1=a 01=b } '
        'empty_list={} empty_map={ valueless= } '
        r'esc="GATE \\" uni="ßäöü😂"'
    )
    res = rust_parser.parse_save_from_string(text)
    assert res[0] == 10 and type(res[0]) is int
    assert res[-5] == "2250.01.01" and type(res[-5]) is str
    assert res[42] == "quoted"
    assert res["c1"] == ("rgb", 0.25, 0.5, 0.75)
    assert res["c2"] == ("hsv", 1.0, 2.0, 3.0)
    assert res["inf_word"] == "infinity"
    assert math.isinf(res["inf_val"])
    assert math.isnan(res["nan_val"])
    assert res["neg_inf"] == "-inf"
    assert res["pos_inf"] == "+inf"
    assert res["neg_nan"] == "-nan"
    assert res["pos_nan"] == "+NaN"
    assert res["same_int"] == {1: ["a", "b"]}
    assert res["empty_list"] == []
    assert res["empty_map"] == {}
    assert res["esc"] == r"GATE \\"
    assert res["uni"] == "ßäöü😂"


def test_parse_save_from_string_rejects_malformed():
    for bad in ["", "   ", 'a="unterminated', "a={ b=1", "a=1 }", "a 1"]:
        with pytest.raises(ValueError):
            rust_parser.parse_save_from_string(bad)


def test_parse_save_file_zip_roundtrip_and_errors(tmp_path):
    sav = tmp_path / "synthetic.sav"
    with zipfile.ZipFile(sav, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        zf.writestr("meta", 'version="4.6.2"\ndate="2250.01.01"\n')
        zf.writestr("gamestate", 'date="2250.01.01"\ncountry={ 0={ name="UNE" fleet_size=12.5 } }\n')
    parsed = rust_parser.parse_save_file(str(sav))
    assert parsed == {"date": "2250.01.01", "country": {0: {"name": "UNE", "fleet_size": 12.5}}}

    missing_meta = tmp_path / "no_meta.sav"
    with zipfile.ZipFile(missing_meta, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        zf.writestr("gamestate", "a=1\n")
    with pytest.raises(ValueError):
        rust_parser.parse_save_file(str(missing_meta))

    for name, meta_s, gs_s in [
        ("empty_gs.sav", 'version="4.6.2"\n', ""),
        ("ws_gs.sav", 'version="4.6.2"\n', "  \n\t "),
        ("empty_meta.sav", "", "a=1\n"),
    ]:
        bad_sav = tmp_path / name
        with zipfile.ZipFile(bad_sav, "w", compression=zipfile.ZIP_DEFLATED) as zf:
            zf.writestr("meta", meta_s)
            zf.writestr("gamestate", gs_s)
        with pytest.raises(ValueError):
            rust_parser.parse_save_file(str(bad_sav))

    with pytest.raises(ValueError):
        rust_parser.parse_save_file(str(tmp_path / "does_not_exist.sav"))


def test_real_save(tmp_path):
    # Test a real save end to end
    from stellarisdashboard import cli, config
    from pathlib import Path
    config.CONFIG.debug_mode = True
    config.CONFIG.base_output_path = tmp_path
    cli.f_parse_saves(save_path="test/saves")
    db_files = list(tmp_path.glob('**/*.db'))
    assert len(db_files) > 0, f"When parsing saves, no output .db files were produced (output folder: {tmp_path})"

    # Guard against save format changes silently leaving parts of the data empty
    totals = dict(districts=0, buildings=0, ships=0, faction_support=0)
    for db_file in db_files:
        with contextlib.closing(sqlite3.connect(db_file)) as con:
            totals["districts"] += con.execute("SELECT COUNT(*) FROM planet_district").fetchone()[0]
            totals["buildings"] += con.execute("SELECT COUNT(*) FROM planet_building").fetchone()[0]
            totals["ships"] += con.execute(
                "SELECT COALESCE(SUM(ship_count_frigate + ship_count_corvette + ship_count_destroyer + ship_count_cruiser"
                " + ship_count_battleship + ship_count_titan + ship_count_colossus), 0) FROM country_data"
            ).fetchone()[0]
            totals["faction_support"] += con.execute("SELECT COUNT(*) FROM popstats_faction WHERE support > 0").fetchone()[0]
    for name, total in totals.items():
        assert total > 0, f"No {name} were extracted from the test saves"
