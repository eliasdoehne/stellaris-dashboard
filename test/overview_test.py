import json
import math

import pytest
from sqlalchemy import func

from stellarisdashboard import config, datamodel, visibility
from stellarisdashboard.dashboard_app import overview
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


def test_sparkline_breaks_at_unknown_values():
    spark = overview.sparkline([(0, 1.0), (360, 2.0), (720, None), (1080, 3.0)], "count")
    assert spark["path"].count("M") == 2
    assert spark["end"][0] == 100
    assert len(json.loads(spark["points"])) == 3
    assert overview.sparkline([(0, 1.0), (360, None)], "count") is None


def _old_series(session, country, since):
    """The sparkline query before the two-step sampling: one aggregate over all the rows."""
    CD = overview.CD
    first, last = (
        session.query(func.min(CD.date), func.max(CD.date))
        .filter(CD.country_id == country.country_id, CD.date >= since)
        .one()
    )
    if last is None:
        return []
    bucket = max(1, math.ceil((last - first + 1) / overview.SPARK_POINTS))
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
        game = datamodel.Game(game_name=game_id, player_country_name="United Nations")
        session.add(game)
        session.flush()
        species = datamodel.Species(game_id=game.game_id, species_id_in_game=1)
        countries = [
            datamodel.Country(game_id=game.game_id, country_name=f"c{i}", country_id_in_game=i, is_player=(i == 0))
            for i in range(3)
        ]
        session.add_all([species, *countries])
        session.flush()
        for n, date in enumerate(range(0, 3000, 25)):  # uneven: 120 monthly-ish samples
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
def test_two_step_sparkline_series_equals_the_aggregate_query(seeded_game, years):
    with datamodel.get_db_session(seeded_game) as session:
        for country in session.query(datamodel.Country).all():
            latest = session.query(func.max(overview.CD.date)).filter(overview.CD.country_id == country.country_id).scalar()
            since = latest - 360 * years if years is not None else -(2 ** 62)
            old = [tuple(r) for r in _old_series(session, country, since)]
            new = [tuple(r) for r in overview._series(session, country, since)]
            assert new == old
            assert 0 < len(new) <= overview.SPARK_POINTS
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
