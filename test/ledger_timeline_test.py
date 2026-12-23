import pytest

from stellarisdashboard.dashboard_app import flask_app, ledger_index, ledger_timeline
from stellarisdashboard.dashboard_app.event_registry import Category, Tier


@pytest.mark.parametrize(
    "value, expected",
    [
        ("12", 12),
        ("-12", -12),
        ("abc", None),
        (str(2 ** 63 - 1), 2 ** 63 - 1),
        (str(2 ** 63), None),
        (str(-(2 ** 63)), -(2 ** 63)),
        (str(-(2 ** 63) - 1), None),
    ],
)
def test_int_arg_stays_within_sqlite_integers(value, expected):
    with flask_app.test_request_context("/", query_string={"id": value}):
        assert ledger_timeline._int_arg("id") == expected
        assert ledger_timeline._int_arg("missing") is None


@pytest.mark.parametrize(
    "year, expected",
    [("2250", 2250), (str(2 ** 31), None), (str(2 ** 63 - 1), None), ("9" * 23, None)],
)
def test_year_arg_stays_small_enough_to_convert_to_days(year, expected):
    with flask_app.test_request_context("/", query_string={"year": year}):
        assert ledger_timeline.LedgerParams.from_request("game").year == expected


def test_events_from_before_the_game_count_as_its_first_year():
    assert ledger_index.year_of(-400) == 2200
    assert ledger_index.year_of(0) == 2200
    assert ledger_index.year_of(359) == 2200
    assert ledger_index.year_of(360) == 2201


@pytest.mark.parametrize("url_level, level", [
    (None, "highlights"), ("headlines", "headlines"), ("everything", "everything"), ("nonsense", "highlights"),
    ("notable", "highlights"), ("detailed", "everything"),  # in old bookmarks
])
def test_levels_of_the_url(url_level, level):
    with flask_app.test_request_context("/", query_string={"level": url_level} if url_level else {}):
        assert ledger_timeline.LedgerParams.from_request("game").level == level


def _row(pos, type, tier, category=Category.SCIENCE):
    return ledger_index.RowRef(f"e{pos}", category, tier, (), (pos,), pos, pos, ledger_index.SINGLE, type)


def _ranked(*rows_and_ranks):
    return [f"{ref.type}{ref.pos}" for ref in ledger_index.View({2200: list(rows_and_ranks)}).years[2200]]


def test_headlines_come_first_then_higher_ranks():
    war, own, other = _row(3, "war", Tier.HEADLINE), _row(2, "reform", Tier.MAJOR), _row(1, "reform", Tier.MAJOR)
    # the event of another empire has a lower rank than its tier, but a headline stays one
    assert _ranked((other, 2), (own, 3), (war, 3)) == ["war3", "reform2", "reform1"]


def test_kinds_of_events_take_turns_the_rare_ones_first():
    policies = [(_row(i, "policy", Tier.ROUTINE), 2) for i in range(3)]
    techs = [(_row(i, "tech", Tier.ROUTINE), 2) for i in (3, 4)]
    assert _ranked(*policies, *techs, (_row(5, "rift", Tier.ROUTINE), 2)) == [
        "rift5", "tech3", "policy0", "tech4", "policy1", "policy2"]


def _query(rows_per_year, headlines_per_year=None, level="highlights"):
    """A query on a view with that many rows per year."""
    query = object.__new__(ledger_timeline.LedgerQuery)
    query.params = ledger_timeline.LedgerParams(level=level)
    query.view = ledger_index.View({
        year: [(_row(i, "x", Tier.HEADLINE if i < (headlines_per_year or {}).get(year, 0) else Tier.ROUTINE), 2)
               for i in range(n)]
        for year, n in rows_per_year.items()
    })
    return query


def test_a_short_timeline_is_shown_completely():
    query = _query({2200: 42, 2201: 2, 2202: ledger_timeline.PAGE_EVENTS - 44})
    assert [query.shown_count(y) for y in (2200, 2201, 2202)] == [42, 2, 76]
    assert not query.has_levels() and query.more(2200) is None


def test_a_long_timeline_shows_the_highlights_of_every_year():
    query = _query({2200: 42, 2201: 2, 2202: 100, 2203: 30}, {2203: 12})
    assert [query.shown_count(y) for y in (2200, 2201, 2202, 2203)] == [8, 2, 8, 12]  # headlines are never cut
    assert query.has_levels()
    assert query.more(2202) == dict(level="everything", count=92, categories=[(Category.SCIENCE, 92)])
    assert query.more(2201) is None


def test_a_year_expands_to_the_next_level_that_shows_more():
    query = _query({2200: 42, 2201: 100}, {2200: 12, 2201: 3}, level="headlines")
    assert (query.more(2200)["level"], query.more(2200)["count"]) == ("everything", 30)
    assert (query.more(2201)["level"], query.more(2201)["count"]) == ("highlights", 5)
