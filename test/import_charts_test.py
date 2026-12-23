import json
import pathlib

import pytest

from stellarisdashboard import activity, datamodel, import_worker
from stellarisdashboard.dashboard_app import activity_page, import_charts


@pytest.fixture
def store():
    return activity.ActivityStore()


def add(store, date, game_id="game1", **fields):
    values = dict(imported=True, parse_seconds=0.2, import_seconds=0.05, save_size=2 * 1024**2, db_size=8 * 1024**2)
    result = import_worker.ImportResult(game_id, pathlib.Path(f"autosave_{date}.sav"), game_date=date, **{**values, **fields})
    return store.record_import(result)


def charts(store, order=("game1", "game2", "game3", "game4")):
    return import_charts.import_charts(
        store.imports(), list(order), {"game1": "Empire"}, activity_page.format_duration, activity_page.format_bytes
    )


def days(*dates):
    return [datamodel.date_to_days(d) for d in dates]


def test_no_charts_without_imported_saves(store):
    assert charts(store) is None
    add(store, "2210.01.01", imported=False)
    add(store, "2210.02.01", imported=False, failed_stage="parse", error="bad")
    assert charts(store) is None


def test_values_of_the_saves(store):
    add(store, "2200.01.01", save_size=1024**2, db_size=None)
    add(store, "2210.01.01", parse_seconds=0.4)
    result = charts(store)
    assert [c["value"] for c in result["charts"]] == ["2.0 MB", "450 ms", "8.0 MB"]
    first, second = json.loads(result["points"])
    assert first[:4] == [0, 0, "2200.01.01", "autosave_2200.01.01.sav"]
    assert first[4] == [[50, "1.0 MB"], [58.33, "250 ms"], [None, "–"]]
    assert first[5] == ["200 ms", "50 ms"]
    assert second[0] == 100
    assert result["games"] == [dict(game_id="game1", name="Empire", color=0)]


def test_saves_are_in_the_order_of_the_game_and_the_last_import_of_a_date_counts(store):
    add(store, "2220.01.01")
    add(store, "2210.01.01", parse_seconds=9)
    latest = add(store, "2210.01.01", parse_seconds=3)
    result = charts(store)
    assert [p[2] for p in json.loads(result["points"])] == ["2210.01.01", "2220.01.01"]
    assert (result["latest"], result["latest_save"]) == (0, latest)
    assert result["charts"][1]["value"] == "3.05 s"


def test_a_single_save(store):
    add(store, "2210.03.05")
    result = charts(store)
    assert result["x_ticks"] == [(50, "2210.03.05")]
    assert result["charts"][0]["series"][0]["dots"] == "M50.00 0.00h0"


def test_games_keep_their_color_and_further_ones_share_one(store):
    for game in ("game4", "game2", "game1", "game3"):
        add(store, "2210.01.01", game)
    assert [(g["game_id"], g["color"]) for g in charts(store)["games"]] == [
        ("game1", 0), ("game2", 1), ("game3", 2), ("game4", 3)
    ]


def test_a_long_session_is_drawn_as_medians_with_their_range(store):
    for month in range(600):
        add(store, datamodel.days_to_date(30 * month), import_seconds=0, parse_seconds=0.4 if month % 3 == 0 else 0.1)
    result = charts(store)
    (series,) = result["charts"][1]["series"]
    assert series["line"].count("L") == import_charts.NUM_MEDIANS - 1
    assert {point.split()[1] for point in series["line"][1:].split("L")} == {"75.00"}
    assert series["band"] and series["dots"] is None
    assert len(json.loads(result["points"])) == 600  # the pointer still finds each save


def test_rare_slow_imports_do_not_squeeze_a_long_line(store):
    for month in range(600):
        add(store, datamodel.days_to_date(30 * month), import_seconds=0, parse_seconds=9 if month == 300 else 0.1)
    result = charts(store)
    assert result["charts"][1]["y_ticks"][-1] == (0, "100 ms")
    assert json.loads(result["points"])[300][4][1] == [0, "9.00 s"]  # at the top of the plot


def test_recent_imports_are_the_last_ones_in_the_order_of_import(store):
    dates = [datamodel.days_to_date(360 * year) for year in range(25)]
    for date in dates[5:] + dates[:5]:
        add(store, date, parse_seconds=0.3, import_seconds=0.1)
    result = charts(store)
    points = json.loads(result["points"])
    bars = result["recent"]["bars"]
    assert [points[bar["save"]][2] for bar in bars] == dates[10:] + dates[:5]
    assert bars[0]["parse_height"] == pytest.approx(75) and bars[0]["update_height"] == pytest.approx(25)
    assert [text for _x, text in result["recent"]["x_ticks"]] == ["2214.01", "2219.01", "2224.01", "2204.01"]


def test_histogram_counts_every_import(store):
    for i in range(100):
        add(store, "2210.01.01", import_seconds=0, parse_seconds=0.1 + 0.001 * i)
    result = charts(store)
    histogram = result["histogram"]
    assert histogram["total"] == sum(b["count"] for b in histogram["bins"]) == 100
    assert (result["median"], histogram["bins"][0]["text"]) == ("150 ms", "100–110 ms")
    assert json.loads(result["points"])[0][6] == len(histogram["bins"]) - 1  # the last import was the slowest


def test_histogram_of_slow_outliers():
    histogram = import_charts.Histogram([0.1 + 0.001 * (i % 50) for i in range(500)] + [20, 30])
    assert histogram.has_outliers
    assert histogram.counts[-1] == 2 and histogram.bin_of(30) == histogram.num_bins - 1
    assert histogram.bin_text(histogram.num_bins - 1) == "> 150 ms"


@pytest.mark.parametrize("values", [[0.178], [0.2, 0.2], [0.0], [3, 4], [0.001, 90]])
def test_histogram_of_few_imports(values):
    histogram = import_charts.Histogram(values)
    assert import_charts.MIN_BINS <= histogram.num_bins <= import_charts.MAX_BINS + 1
    assert sum(histogram.counts) == len(values)
    assert 0 <= histogram.as_chart()["median_x"] <= 100


@pytest.mark.parametrize(
    "first, last, expected",
    [
        ("2200.02.01", "2320.01.01", ["2200", "2250", "2300"]),
        ("2203.05.01", "2211.01.01", ["2204", "2206", "2208", "2210"]),
        ("2300.01.01", "2300.08.01", ["2300.01", "2300.03", "2300.05", "2300.07"]),
        ("2300.01.05", "2300.01.20", ["2300.01.05", "2300.01.20"]),
    ],
)
def test_dates_of_the_x_axis(first, last, expected):
    start, end, ticks = import_charts.x_axis(*days(first, last))
    assert [text for _day, text in ticks] == expected
    assert start <= days(first)[0] and end >= days(last)[0]
    assert all(start <= day <= end for day, _text in ticks)


@pytest.mark.parametrize(
    "highest, expected",
    [(0, [0, 1]), (5.2, [0, 2, 4, 6]), (8, [0, 2, 4, 6, 8]), (8.7, [0, 2.5, 5, 7.5, 10]), (303, [0, 100, 200, 300, 400]), (1, [0, 0.25, 0.5, 0.75, 1])],
)
def test_ticks_of_the_y_axis(highest, expected):
    assert import_charts.y_ticks(highest) == pytest.approx(expected)


def test_ticks_of_counts_are_whole_numbers():
    assert import_charts.y_ticks(1, whole=True) == [0, 1]
    assert import_charts.y_ticks(9, whole=True) == [0, 3, 6, 9]
