"""The ledger pages: the index of a game (rows, counts), the cached rows, ETags and failing rows.

They are checked on a synthetic game with all the kinds of rows the ledger groups: single events, mirrored first contact events, storylines (also first contacts seen from both
sides), runs of envoy assignments, events of several empires, leaders, systems and a hidden empire.
"""
import contextlib
import datetime
import html
import logging
import random
import re

import pytest
import sqlalchemy

from stellarisdashboard import config, datamodel, serving_cache
from stellarisdashboard.dashboard_app import flask_app, history_ledger, ledger_index, ledger_search, ledger_timeline as lt
from game_db import write_session

ET = datamodel.HistoricalEventType
GAME = "ledgercachegame"


def _add(session, *objects):
    session.add_all(objects)
    session.flush()
    return objects


@pytest.fixture(scope="module")
def game():
    """A synthetic game with some 1,800 events over 70 years, in the test output folder."""
    datamodel.dispose_engines()
    rng = random.Random(7)
    with write_session(GAME) as s:
        g, = _add(s, datamodel.Game(game_name=GAME, player_country_name="Alpha", db_galaxy_template="medium", db_galaxy_shape="elliptical", db_difficulty="normal", db_last_updated=datetime.datetime(2300, 1, 1)))
        for i in range(3):
            _add(s, datamodel.GameState(game_id=g.game_id, date=i * 360 * 30 + 100))
        _add(s, datamodel.GameState(game_id=g.game_id, date=70 * 360 + 30))
        countries = {}
        for n, (name, kind, player) in enumerate(
            [("Alpha", "default", True), ("Beta", "default", False), ("Gamma", "default", False),
             ("Delta", "default", False), ("Primitives", "primitive", False)], 1
        ):
            c, = _add(s, datamodel.Country(
                game_id=g.game_id, country_name=name, country_type=kind, is_player=player, is_other_player=False,
                country_id_in_game=n, first_player_contact_date=0))
            countries[name] = c.country_id
        systems = [_add(s, datamodel.System(game_id=g.game_id, name=f"System {i}", system_id_in_game=i, star_class="sc_g"))[0].system_id
                   for i in range(8)]
        species, = _add(s, datamodel.Species(game_id=g.game_id, species_name="Humans", species_class="HUM"))
        planet, = _add(s, datamodel.Planet(planet_name="Home", planet_class="pc_continental", planet_id_in_game=1,
                                           system_id=systems[0]))
        leaders = []
        for i in range(12):
            owner = list(countries.values())[i % 4]
            leaders.append(_add(s, datamodel.Leader(
                game_id=g.game_id, country_id=owner, first_name=f"Leader{i}", second_name='""', leader_traits="a|b",
                leader_class="official", date_hired=0,
                species_id=species.species_id, planet_id=planet.planet_id, creator_id=owner, gender="female",
                ethic="ethic_egalitarian", subclass="x", date_born=-3000, job="ruler", is_active=i % 5 != 0, last_date=None if i % 5 else 3000))[0].leader_id)
        descriptions = {t: _add(s, datamodel.SharedDescription(text=t))[0].description_id
                        for t in ("tech_a", "tech_b", "finished", "in_progress", "none")}

        def event(kind, year, month, country=None, target=None, leader=None, system=None, known=True, end=None,
                  description=None, storyline=None, stage=None):
            start = (year - 2200) * 360 + month * 30
            return datamodel.HistoricalEvent(
                event_type=kind, start_date_days=start, event_is_known_to_player=known, country_id=country,
                target_country_id=target, leader_id=leader, system_id=system, end_date_days=end,
                description_id=descriptions[description] if description else None, storyline_id=storyline,
                stage_index=stage)

        names = ["Alpha", "Beta", "Gamma", "Delta"]
        events = []
        for year in range(2200, 2270):
            for month in range(12):
                for _ in range(rng.choice([0, 1, 2, 3])):
                    c = countries[rng.choice(names)]
                    kind = rng.choice([ET.expanded_to_system, ET.discovered_new_system, ET.leader_recruited,
                                       ET.founded_with_system, ET.researched_technology, ET.level_up,
                                       ET.leader_died, ET.pre_ftl_age_change])
                    system = rng.choice(systems)
                    leader = rng.choice(leaders)
                    description = None
                    if kind == ET.researched_technology:
                        description = rng.choice(["tech_a", "tech_b"])
                    if kind == ET.pre_ftl_age_change:
                        c = countries["Primitives"]  # special countries show it anyway
                        description = "none"
                    if kind in (ET.level_up, ET.leader_died):
                        c = None
                    events.append(event(kind, year, month, c, leader=leader if kind != ET.expanded_to_system else None,
                                        system=system, known=rng.random() > 0.15,
                                        description=description))
        # a leader hired before the game started is listed in its first year, with its own year
        events.append(event(ET.leader_recruited, 2198, 5, countries["Alpha"], leader=leaders[1]))
        # events of a special country, which the ledger hides unless the setting is on
        for year in range(2210, 2215):
            events.append(event(ET.expanded_to_system, year, 3, countries["Primitives"], system=systems[0]))
        # runs of envoy assignments, rotating every year, and a gap that starts a new entry
        for who in ("Beta", "Gamma"):
            for target in ("Alpha", "Delta"):
                for i, year in enumerate([2210, 2211, 2212, 2213, 2230, 2231]):
                    events.append(event(
                        ET.envoy_improving_relations, year, 2, countries[who], countries[target],
                        leader=leaders[i % 4], end=None if year == 2231 else (year - 2200) * 360 + 359,
                        description="none"))
        # mirrored contact events (both directions), alone and next to a storyline
        for i, (a, b) in enumerate([("Alpha", "Beta"), ("Gamma", "Delta"), ("Beta", "Delta")]):
            for x, y in ((a, b), (b, a)):
                events.append(event(ET.first_contact, 2205 + i, 4, countries[x], countries[y], system=systems[i],
                                    description="finished"))
        for event_ in events:
            s.add(event_)
        s.flush()
        # first contact storylines seen from both sides (each side's own process), a dig site and a situation
        st = datamodel.StorylineType
        for pair, year in ((("Alpha", "Gamma"), 2220), (("Beta", "Delta"), 2224)):
            for x, y in (pair, pair[::-1]):
                line, = _add(s, datamodel.Storyline(
                    storyline_type=st.first_contact, state=datamodel.StorylineState.completed,
                    start_date_days=(year - 2200) * 360, end_date_days=(year - 2200) * 360 + 90,
                    country_id=countries[x], target_country_id=countries[y], system_id=systems[1]))
                s.add_all([
                    event(ET.first_contact_process, year, 0, countries[x], countries[y], storyline=line.storyline_id,
                          description="finished", end=(year - 2200) * 360 + 90),
                    event(ET.first_contact_stage, year, 1, countries[x], countries[y], storyline=line.storyline_id,
                          stage=1, description="none"),
                    event(ET.first_contact_stage, year, 2, countries[x], countries[y], storyline=line.storyline_id,
                          stage=2, description="none"),
                ])
        # a first contact that has just begun
        line, = _add(s, datamodel.Storyline(
            storyline_type=st.first_contact, state=datamodel.StorylineState.active, start_date_days=62 * 360,
            country_id=countries["Alpha"], target_country_id=countries["Delta"], system_id=systems[3]))
        s.add(event(ET.first_contact_process, 2262, 0, countries["Alpha"], countries["Delta"],
                    storyline=line.storyline_id))
        for i, year in enumerate((2240, 2250)):
            line, = _add(s, datamodel.Storyline(
                storyline_type=st.dig_site, state=datamodel.StorylineState.active, title="site",
                start_date_days=(year - 2200) * 360, country_id=countries["Alpha"], system_id=systems[2]))
            s.add_all([event(ET.excavated_dig_site, year + k, 0, countries["Alpha"], system=systems[2],
                             storyline=line.storyline_id, stage=k + 1, description="none") for k in range(3)])
        s.commit()
    yield dict(game_id=GAME, countries=countries, leaders=leaders, systems=systems)
    datamodel.dispose_engines()


@pytest.fixture(autouse=True)
def fresh_caches():
    serving_cache.clear_all()
    datamodel.GAME_INDEX.invalidate()  # it may still show the saves that the previous test added
    yield
    serving_cache.clear_all()


def _get(url, **kwargs):
    response = flask_app.test_client().get(url, **kwargs)
    return response


def _urls(game):
    g = game["game_id"]
    cid = game["countries"]["Alpha"]
    urls = []
    for level in ("headlines", "highlights", "everything"):
        for order in ("", "&order=oldest"):
            urls.append(f"/history/{g}?level={level}{order}")
    urls += [
        f"/history/{g}?focus=player&level=everything",
        f"/history/{g}?country={game['countries']['Beta']}&level=highlights",
        f"/history/{g}?leader={game['leaders'][1]}&level=everything",
        f"/history/{g}?system={game['systems'][0]}&level=everything",
        f"/history/{g}?level=everything&cat=science&cat=expansion",
        f"/history/{g}?level=highlights&cat=diplomacy&order=oldest",
        f"/history/{g}?level=everything&before=2230",
        f"/history/{g}/preview/country/{cid}",
        f"/history/{g}/preview/leader/{game['leaders'][1]}",
        f"/history/{g}/preview/system/{game['systems'][0]}",
    ]
    return urls


def _fragments(game, page):
    """The htmx fragments a page links: the pager and a few "+ N more" and "Show fewer"."""
    urls = [html.unescape(m) for m in re.findall(r'hx-get="(/history/[^"]+)"', page)]
    return urls[:6]


def _all_responses(game):
    result = {}
    for url in _urls(game):
        response = _get(url)
        assert response.status_code == 200, url
        result[url] = response.get_data(as_text=True)
        if "/preview/" in url:
            continue
        for fragment in _fragments(game, result[url]):
            response = _get(fragment)
            assert response.status_code == 200, fragment
            result[fragment] = response.get_data(as_text=True)
            for nested in _fragments(game, result[fragment])[:2]:
                result[nested] = _get(nested).get_data(as_text=True)
    return result


# ---- the pages and the rows

def test_pages_are_the_same_with_cold_and_warm_caches(game):
    cold = {}
    for url in _urls(game):
        serving_cache.clear_all()
        cold[url] = _get(url).get_data(as_text=True)
    serving_cache.clear_all()
    _all_responses(game)
    warm = _all_responses(game)  # rows rendered for one page are used by the others
    assert {url: warm[url] for url in cold} == cold
    # the fixture really holds the interesting rows
    joined = "".join(warm.values())
    for marker in ("ledger-story", "story-stages", "ledger-span", "is-new", "ledger-date-year", "ledger-pager",
                   "ledger-more", "ledger-fewer", "textlink", "focus", "ledger-facts"):
        assert marker in joined, marker


def test_no_row_falls_back_on_the_synthetic_game(game, caplog):
    with caplog.at_level(logging.ERROR):
        _all_responses(game)
    assert not caplog.records


def _totals():
    """year -> its rows in the galaxy view, from the index."""
    with datamodel.get_db_session(GAME) as session:
        view = ledger_index.get_index(session, GAME, serving_cache.game_state(session, GAME)).view(None)
    return {year: len(refs) for year, refs in view.years.items()}


def _sections(page):
    """year -> the HTML of its section, in page order."""
    return {int(y): s for y, s in re.findall(r'<section class="ledger-year" id="y(\d+)">(.*?)</section>', page, re.DOTALL)}


def _quiet(page):
    """(years, number of rows) of the lines for years without a row at this level."""
    result = []
    for years, n in re.findall(r'ledger-quiet-years">([^<]+)</span>\s*(\d+) smaller', page):
        first, _, last = years.partition("–")
        result.append((range(int(first), int(last or first) + 1), int(n)))
    return result


def _hidden(section):
    more = re.search(r"\+ (\d+) more in", section)
    return int(more.group(1)) if more else 0


@pytest.mark.parametrize("order", ["", "&order=oldest"])
@pytest.mark.parametrize("level", ["headlines", "highlights", "everything"])
def test_the_pages_account_for_every_year_and_row(game, level, order):
    """Following the pager shows each year once: with rows, or summed up in a line."""
    url, seen = f"/history/{GAME}?level={level}{order}", []
    totals = _totals()
    while url:
        page = _get(url).get_data(as_text=True)
        for year, section in _sections(page).items():
            seen.append(year)
            assert f"{totals[year]} event" in section
            rows = section.count('<li class="ledger-item')
            assert 0 < rows <= totals[year]
            if level == "everything":
                assert rows == totals[year]
            if level == "highlights":
                assert rows >= min(totals[year], lt.YEAR_HIGHLIGHTS)
                assert rows + _hidden(section) == totals[year]
        for years, n in _quiet(page):
            assert level == "headlines"
            years = [y for y in years if y in totals]
            seen += years
            assert n == sum(totals[y] for y in years)
        pager = re.search(r'id="ledger-pager" href="([^"]+)"', page)
        url = html.unescape(pager.group(1)) if pager else None
    assert sorted(seen) == sorted(totals)


def test_a_year_expands_and_collapses_in_place(game):
    page = _get(f"/history/{GAME}").get_data(as_text=True)
    year, section = next((y, s) for y, s in _sections(page).items() if _hidden(s))
    more = html.unescape(re.search(r'ledger-more".*?hx-get="([^"]+)"', section, re.DOTALL).group(1))
    expanded = _get(more).get_data(as_text=True)
    assert expanded.count('<li class="ledger-item') == _totals()[year] and not _hidden(expanded)
    assert expanded.count(" is-new") == _hidden(section)
    fewer = html.unescape(re.search(r'ledger-fewer".*?hx-get="([^"]+)"', expanded, re.DOTALL).group(1))
    assert _sections(_get(fewer).get_data(as_text=True))[year].split() == section.split()
    # without JavaScript, the link opens the year as a page
    link = html.unescape(re.search(r'ledger-more".*?href="([^"]+)"', section, re.DOTALL).group(1))
    assert _sections(_get(link).get_data(as_text=True))[year].count('<li class="ledger-item') == _totals()[year]


def test_a_filter_with_few_rows_shows_them_all(game):
    page = _get(f"/history/{GAME}?cat=diplomacy").get_data(as_text=True)
    assert _sections(page) and "ledger-more" not in page
    assert page.count('<li class="ledger-item') == _get(
        f"/history/{GAME}?cat=diplomacy&level=everything").get_data(as_text=True).count('<li class="ledger-item')


def test_both_sides_of_a_contact_share_a_row(game):
    page = _get(f"/history/{GAME}?level=everything&year=2220&cat=diplomacy").get_data(as_text=True)
    assert page.count('<details class="ledger-story">') == 1


def test_a_storyline_without_stages_does_not_expand(game):
    page = _get(f"/history/{GAME}?level=everything&year=2262&cat=diplomacy").get_data(as_text=True)
    assert page.count('class="story-state state-active"') == 1
    assert "<details class=\"ledger-story\">" not in page


def test_events_of_special_countries_need_the_setting(game, monkeypatch):
    url = f"/history/{GAME}?country={game['countries']['Primitives']}&level=everything&cat=expansion"
    assert 'class="ledger-item' not in _get(url).get_data(as_text=True)
    monkeypatch.setattr(config.CONFIG, "show_all_country_types", True)
    assert _get(url).get_data(as_text=True).count('<li class="ledger-item') == 5


def test_unknown_events_need_show_everything(game, monkeypatch):
    def count():
        with datamodel.get_db_session(GAME) as session:
            return len(ledger_index.get_index(session, GAME, serving_cache.game_state(session, GAME)).evs)

    known = count()
    monkeypatch.setattr(config.CONFIG, "show_everything", True)
    assert count() > known


@contextlib.contextmanager
def _counted_queries():
    queries = []

    def count(_connection, _cursor, statement, *_args):
        queries.append(statement)

    sqlalchemy.event.listen(sqlalchemy.Engine, "before_cursor_execute", count)
    try:
        yield queries
    finally:
        sqlalchemy.event.remove(sqlalchemy.Engine, "before_cursor_execute", count)


@pytest.mark.parametrize("query, rows", [("level=everything", 100), ("level=everything&cat=diplomacy", 5)])
def test_the_number_of_queries_does_not_depend_on_the_number_of_rows(game, query, rows):
    with _counted_queries() as queries:
        page = _get(f"/history/{GAME}?{query}").get_data(as_text=True)
    assert page.count('<li class="ledger-item') > rows
    assert len(queries) < 25, "\n".join(queries)


# ---- keys and invalidation

def _cached_rows():
    return history_ledger._ROWS.keys()


def _states():
    return {state for _game_id, state, _ref in _cached_rows()}


def _count_builds(monkeypatch):
    calls = []
    original = ledger_index.LedgerIndex.build
    monkeypatch.setattr(ledger_index.LedgerIndex, "build", classmethod(
        lambda cls, session: calls.append(1) or original.__func__(cls, session)))
    return calls


def test_the_index_is_built_once_per_database_state(game, monkeypatch):
    builds = _count_builds(monkeypatch)
    for _ in range(3):
        assert _get(f"/history/{GAME}").status_code == 200
        assert _get(f"/history/{GAME}?level=everything&order=oldest").status_code == 200
    assert len(builds) == 1


def test_a_new_gamestate_or_event_makes_a_new_index(game, monkeypatch):
    builds = _count_builds(monkeypatch)
    _get(f"/history/{GAME}")
    assert len(_states()) == 1
    with write_session(GAME) as s:
        s.add(datamodel.GameState(game_id=s.query(datamodel.Game).one().game_id, date=71 * 360))
        s.commit()
    try:
        _get(f"/history/{GAME}")
        assert len(builds) == 2
        # the rows of the old state are not reused: the key holds the state
        assert len(_states()) == 2
    finally:
        with write_session(GAME) as s:
            s.query(datamodel.GameState).filter(datamodel.GameState.date == 71 * 360).delete()
            s.commit()


@pytest.mark.parametrize("setting", ["show_all_country_types", "hide_other_players", "show_everything",
                                     "stellaris_language"])
def test_settings_are_part_of_the_keys(game, monkeypatch, setting):
    builds = _count_builds(monkeypatch)
    _get(f"/history/{GAME}")
    old = getattr(config.CONFIG, setting)
    setattr(config.CONFIG, setting, "l_german" if setting == "stellaris_language" else not old)
    try:
        _get(f"/history/{GAME}")
        assert len(builds) == 2
        assert len(_states()) == 2
    finally:
        setattr(config.CONFIG, setting, old)


def test_the_ui_locale_is_part_of_the_keys(game, monkeypatch):
    url = f"/history/{GAME}?level=everything"
    english = _get(url).get_data(as_text=True)
    monkeypatch.setattr(config.CONFIG, "stellaris_language", "l_german")
    assert _get(url).get_data(as_text=True) != english
    monkeypatch.setattr(config.CONFIG, "stellaris_language", "l_english")
    assert _get(url).get_data(as_text=True) == english


def test_the_prewarm_leaves_the_recently_viewed_pages_ready(game, monkeypatch):
    monkeypatch.setattr(history_ledger, "_VIEWED", serving_cache.RecentViews())
    monkeypatch.setattr(ledger_search, "_VIEWED", serving_cache.RecentViews())

    def after_import():
        serving_cache.game_imported(GAME)
        ledger_search._prewarm(GAME)
        history_ledger._prewarm(GAME)

    after_import()
    assert not _cached_rows() and len(ledger_search._INDEXES) == 0  # nobody looks at the ledger or searches
    viewed = [f"/history/{GAME}", f"/history/{GAME}?focus=player"]
    for url in viewed:
        _get(url)
    _get(f"/history/{GAME}?part=page&before=2230")  # a part of a page
    _get(f"/history/{GAME}/search?q=a")
    after_import()
    builds = _count_builds(monkeypatch)
    rows = _cached_rows()
    assert rows and len(ledger_search._INDEXES) == 1
    for url in viewed:
        _get(url)
    assert len(_cached_rows()) == len(rows) and not builds
    # preparing a page is no view
    history_ledger._VIEWED = serving_cache.RecentViews()
    _get(viewed[0])
    seen = dict(history_ledger._VIEWED._pages[GAME])
    history_ledger._prewarm(GAME)
    assert history_ledger._VIEWED._pages[GAME] == seen


def test_the_page_says_whether_its_rows_changed(game):
    def rows_of(url):
        return re.search(r'<div class="ledger" data-rows="(\w+)">', _get(url).get_data(as_text=True)).group(1)

    urls = [f"/history/{GAME}?level=everything{args}" for args in ("", "&before=2225")]
    before = [rows_of(url) for url in urls]
    assert before[0] != before[1]
    serving_cache.game_imported(GAME)
    assert [rows_of(url) for url in urls] == before


# ---- ETags

def test_pages_and_fragments_answer_conditional_requests(game):
    for url in (f"/history/{GAME}", f"/history/{GAME}?level=everything&order=oldest",
                f"/history/{GAME}?country={game['countries']['Beta']}"):
        first = _get(url)
        etag = first.headers["ETag"]
        assert first.headers["Cache-Control"] == "no-cache"
        again = _get(url, headers={"If-None-Match": etag})
        assert again.status_code == 304 and again.get_data() == b""
        assert _get(url, headers={"If-None-Match": '"other"'}).status_code == 200
        for fragment in _fragments(game, first.get_data(as_text=True))[:2]:
            r = _get(fragment)
            assert r.headers["ETag"] != etag
            assert _get(fragment, headers={"If-None-Match": r.headers["ETag"]}).status_code == 304
    # different urls, different tags
    assert _get(f"/history/{GAME}").headers["ETag"] != _get(f"/history/{GAME}?level=everything").headers["ETag"]


def test_the_etag_follows_the_database_and_the_settings(game):
    url = f"/history/{GAME}?level=highlights"
    etag = _get(url).headers["ETag"]
    old = config.CONFIG.hide_other_players
    config.CONFIG.hide_other_players = not old
    try:
        assert _get(url, headers={"If-None-Match": etag}).status_code == 200
    finally:
        config.CONFIG.hide_other_players = old
    with write_session(GAME) as s:
        s.add(datamodel.GameState(game_id=s.query(datamodel.Game).one().game_id, date=72 * 360))
        s.commit()
    try:
        assert _get(url, headers={"If-None-Match": etag}).status_code == 200
    finally:
        with write_session(GAME) as s:
            s.query(datamodel.GameState).filter(datamodel.GameState.date == 72 * 360).delete()
            s.commit()
        datamodel.invalidate_game(GAME)


# ---- one failing row must not take the page down

def test_a_failing_row_becomes_a_plain_line(game, caplog, monkeypatch):
    with datamodel.get_db_session(GAME) as session:
        victim = session.query(datamodel.HistoricalEvent).filter_by(event_type=ET.leader_recruited).first()
        victim_id, victim_year = victim.historical_event_id, ledger_index.year_of(victim.start_date_days)
    original = datamodel.HistoricalEvent.description_fields

    def broken(self):
        if self.historical_event_id == victim_id:
            raise RuntimeError("no government covers the date")
        return original.fget(self)

    monkeypatch.setattr(datamodel.HistoricalEvent, "description_fields", property(broken))
    url = f"/history/{GAME}?level=everything&year={victim_year}&part=year"
    with caplog.at_level(logging.ERROR):
        text = _get(url).get_data(as_text=True)
    assert "Leader recruited" in text  # the minimal line, with the kind of event
    assert any("Failed to show the ledger row" in r.getMessage() for r in caplog.records)
    # the other rows of the year are all there, and the failed one is not cached
    monkeypatch.undo()
    fixed = _get(url).get_data(as_text=True)
    assert text.count('<li class="ledger-item') == fixed.count('<li class="ledger-item')
    assert text != fixed


@pytest.mark.parametrize("method, year", [("_stage_dict", 2240), ("_combine_contact_sides", 2220)])
def test_a_failing_storyline_becomes_a_plain_line(game, caplog, monkeypatch, method, year):
    def broken(self, *args):
        raise RuntimeError("boom")

    monkeypatch.setattr(history_ledger.EventTemplateDictBuilder, method, broken)
    with caplog.at_level(logging.ERROR):
        response = _get(f"/history/{GAME}?level=everything&year={year}&part=year")
    assert response.status_code == 200 and caplog.records
    assert '<li class="ledger-item' in response.get_data(as_text=True)


def test_a_row_failing_to_render_becomes_a_plain_line(game, caplog, monkeypatch):
    original = history_ledger._ledger_row

    def broken(ref, item):
        if item.get("event_type") == "leader_recruited":
            raise ValueError("boom")
        return original(ref, item)

    monkeypatch.setattr(history_ledger, "_ledger_row", broken)
    with caplog.at_level(logging.ERROR):
        response = _get(f"/history/{GAME}?level=everything")
    assert response.status_code == 200
    assert "Leader recruited" in response.get_data(as_text=True)
    assert any("Failed to show the ledger row" in r.getMessage() for r in caplog.records)
    # a row that failed is not cached: after the fix it renders properly
    monkeypatch.undo()
    fixed = _get(f"/history/{GAME}?level=everything").get_data(as_text=True)
    serving_cache.clear_all()
    assert fixed == _get(f"/history/{GAME}?level=everything").get_data(as_text=True)
