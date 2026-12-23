import datetime
import json
import math

import pytest
from sqlalchemy import func

from stellarisdashboard import config, datamodel, visibility
from stellarisdashboard.dashboard_app import flask_app, overview
from game_db import write_session


def _kpi(style="count", higher_is_better=True):
    return overview.Kpi("k", "K", None, visibility.ECONOMY, "plot", style, higher_is_better)


@pytest.mark.parametrize(
    "value, style, expected",
    [
        (1284, "count", "1,284"),
        (12_940, "count", "12.9K"),
        (412_000, "count", "412K"),
        (4_200_000, "count", "4.2M"),
        (48.84, "income", "+48.8"),
        (-304.8, "income", "−305"),
        (0.01, "income", "0"),
        (3, "rank", "#3"),
    ],
)
def test_format_value(value, style, expected):
    assert overview.format_value(value, style) == expected


def test_delta_of_a_count_is_a_percentage():
    assert overview.format_delta(_kpi(), 200, 250) == dict(text="+25%", arrow="up", tone="good")
    assert overview.format_delta(_kpi(), 200, 195) == dict(text="−2.5%", arrow="down", tone="bad")


def test_delta_of_an_income_is_absolute():
    assert overview.format_delta(_kpi("income"), -20, 30) == dict(text="+50", arrow="up", tone="good")


def test_a_smaller_rank_is_better():
    assert overview.format_delta(_kpi("rank", False), 5, 3) == dict(text="2 places", arrow="up", tone="good")
    assert overview.format_delta(_kpi("rank", False), 3, 4)["tone"] == "bad"


def test_neutral_and_unchanged_deltas():
    assert overview.format_delta(_kpi(higher_is_better=None), 100, 120)["tone"] == "neutral"
    assert overview.format_delta(_kpi(), 100, 100) == dict(text="±0", arrow="", tone="neutral")


def test_chart_breaks_at_unknown_values():
    chart = overview.tile_chart([(0, 1.0), (360, 2.0), (720, None), (1080, 3.0)], "count")
    assert chart["path"].count("M") == 2
    assert chart["end"] == [100, 0]
    assert len(json.loads(chart["points"])) == 3
    assert chart["x_ticks"] == [(0, "2200"), (pytest.approx(33.33, abs=0.01), "2201"), (pytest.approx(66.67, abs=0.01), "2202"), (100, "2203")]
    assert overview.tile_chart([(0, 1.0), (360, None)], "count") is None


@pytest.mark.parametrize(
    "values, style, expected",
    [
        ([2503, 2980], "count", ["2,400", "2,600", "2,800", "3,000"]),
        ([43, 43], "count", ["42", "43", "44"]),
        ([0, 0], "count", ["0", "1"]),
        ([21_000, 21_040], "count", ["20,800", "21,000", "21,200", "21,400"]),
        ([900_000, 1_250_000], "count", ["0.9M", "1.0M", "1.1M", "1.2M", "1.3M"]),
        ([2_500_000, 2_500_000], "count", ["2.46M", "2.48M", "2.50M", "2.52M", "2.54M"]),
        ([500.0, 500.0001], "income", ["495", "500", "505", "510"]),
        ([-24.5, 13], "income", ["−30", "−20", "−10", "0", "10", "20"]),
        ([0.12, 0.31], "income", ["0.10", "0.15", "0.20", "0.25", "0.30", "0.35"]),
        ([1, 1], "rank", ["#1", "#2"]),
        ([1, 9], "rank", ["#2", "#4", "#6", "#8", "#10"]),
    ],
)
def test_ticks_are_round_and_around_the_values(values, style, expected):
    lo, hi, ticks = overview.y_axis(values, style)
    assert overview._tick_texts(ticks, style) == expected
    assert lo <= min(values) and max(values) <= hi


def test_ticks_differ_and_fit_for_values_of_any_size():
    for exponent in range(-5, 10):
        for low, high in ((1, 1), (1, 1.0001), (1, 1.7), (-3, 2), (-1, -1), (0, 9)):
            values = [low * 10.0 ** exponent, high * 10.0 ** exponent]
            lo, hi, ticks = overview.y_axis(values, "income")
            texts = overview._tick_texts(ticks, "income")
            assert len(set(texts)) == len(texts) >= 2
            assert lo <= values[0] and values[1] <= hi


def test_a_single_known_value_is_a_dot():
    assert overview.tile_chart([(0, 10), (360, None), (720, 20)], "count")["path"].count("h0") == 2


def test_a_country_without_a_rank_has_a_page(seeded_game):
    with write_session(seeded_game) as session:
        session.query(datamodel.CountryData).update({"victory_rank": 0})
        session.commit()
    datamodel.GAME_INDEX.invalidate()
    response = flask_app.test_client().get(f"/overview/{seeded_game}?span=all")
    assert response.status_code == 200
    assert "#0" not in response.text
    assert response.text.count('class="act-plot"') > 2


def test_the_best_rank_is_on_top():
    chart = overview.tile_chart([(0, 5), (360, 1)], "rank")
    assert chart["end"] == [100, 0]
    assert overview.tile_chart([(0, 5), (360, 9)], "count")["end"][1] < 50


def test_the_zero_line_is_only_marked_between_other_values():
    assert overview.tile_chart([(0, -10), (360, 10)], "income")["zero"] == 50
    assert overview.tile_chart([(0, 0), (360, 10)], "income")["zero"] is None


def _old_series(session, country, since):
    """The query of the charts before the two-step sampling: one aggregate over all the rows."""
    CD = overview.CD
    first, last = (
        session.query(func.min(CD.date), func.max(CD.date))
        .filter(CD.country_id == country.country_id, CD.date >= since)
        .one()
    )
    if last is None:
        return []
    bucket = max(1, math.ceil((last - first + 1) / overview.CHART_POINTS))
    return (
        session.query(func.max(CD.date).label("date"), *overview._row_columns())
        .filter(CD.country_id == country.country_id, CD.date >= since)
        .group_by((CD.date - first) // bucket)
        .order_by(func.max(CD.date))
        .all()
    )


@pytest.fixture
def seeded_game(tmp_path, monkeypatch):
    monkeypatch.setattr(config.CONFIG, "base_output_path", tmp_path / "out")
    datamodel.dispose_engines()
    game_id = "overview_game"
    with write_session(game_id) as session:
        game = datamodel.Game(
            game_name=game_id, player_country_name="United Nations", db_galaxy_template="medium",
            db_galaxy_shape="elliptical", db_difficulty="ensign", db_last_updated=datetime.datetime(2300, 1, 1),
        )
        session.add(game)
        session.flush()
        species = datamodel.Species(game_id=game.game_id, species_id_in_game=1)
        countries = [
            datamodel.Country(game_id=game.game_id, country_name=f"c{i}", country_id_in_game=i, country_type="default", is_player=(i == 0), first_player_contact_date=0)
            for i in range(3)
        ]
        session.add_all([species, *countries])
        session.flush()
        for n, date in enumerate(range(0, 3000, 10)):  # more than CHART_POINTS samples
            gs = datamodel.GameState(game_id=game.game_id, date=date)
            session.add(gs)
            session.flush()
            for i, country in enumerate(countries):
                if i == 2 and n < 50:
                    continue  # appears late
                cd = datamodel.CountryData(
                    country_id=country.country_id,
                    game_state_id=gs.gamestate_id,
                    date=date,
                    victory_rank=1 + (n + i) % 5,
                    economy_power=n * 3.5 + i,
                    military_power=(n * 7) % 101 + i,
                    tech_count=n,
                    net_energy=n - 40.5,
                )
                session.add(cd)
                session.flush()
                for k in range(1 + n % 3):
                    session.add(datamodel.PopStatsBySpecies(country_data_id=cd.country_data_id, species_id=species.species_id, pop_count=n + k + i))
        session.commit()
    yield game_id
    datamodel.dispose_engines()


@pytest.mark.parametrize("years", [None, 1, 3, 10, 0])
def test_two_step_series_equals_the_aggregate_query(seeded_game, years):
    with datamodel.get_db_session(seeded_game) as session:
        for country in session.query(datamodel.Country).all():
            latest = session.query(func.max(overview.CD.date)).filter(overview.CD.country_id == country.country_id).scalar()
            since = latest - 360 * years if years is not None else -(2 ** 62)
            old = [tuple(r) for r in _old_series(session, country, since)]
            new = [tuple(r) for r in overview._series(session, country, since)]
            assert new == old
            assert 0 < len(new) <= overview.CHART_POINTS
    with datamodel.get_db_session(seeded_game) as session:
        country = session.query(datamodel.Country).first()
        assert overview._series(session, country, 10 ** 9) == []


def test_country_data_has_the_country_and_date_index(seeded_game):
    with datamodel.get_db_session(seeded_game) as session:
        indexes = {row[1]: row[2] for row in session.connection().exec_driver_sql("PRAGMA index_list(country_data)")}
        assert "ix_country_data_country_id_date" in indexes
        assert "ix_country_data_country_id" in indexes  # the single-column index stays
        cols = [row[2] for row in session.connection().exec_driver_sql("PRAGMA index_info(ix_country_data_country_id_date)")]
        assert cols == ["country_id", "date"]
