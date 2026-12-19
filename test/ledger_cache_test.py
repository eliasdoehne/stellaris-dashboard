"""The ledger caches: the index of a game (rows, counts), the rendered row HTML, ETags and invalidation.

Everything is checked against the uncached path on a synthetic game with all the kinds of rows the ledger
groups: single events, mirrored first contact events, storylines (also first contacts seen from both
sides), runs of envoy assignments, events of several empires, leaders, systems and a hidden empire.
"""
import collections
import datetime
import html
import logging
import random
import re
import threading

import pytest

from stellarisdashboard import config, datamodel, ledger_cache
from stellarisdashboard.dashboard_app import flask_app, history_ledger, ledger_index, ledger_timeline as lt
from stellarisdashboard.dashboard_app.event_registry import Category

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
    with datamodel.get_db_session(GAME, write=True) as s:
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
    ledger_cache.clear_all()
    ledger_cache.set_enabled(True)
    yield
    ledger_cache.set_enabled(True)
    ledger_cache.clear_all()


def _get(url, **kwargs):
    response = flask_app.test_client().get(url, **kwargs)
    return response


def _urls(game):
    g = game["game_id"]
    cid = game["countries"]["Alpha"]
    urls = []
    for level in ("headlines", "notable", "detailed", "everything"):
        for order in ("", "&order=oldest"):
            urls.append(f"/history/{g}?level={level}{order}")
    urls += [
        f"/history/{g}?focus=player&level=everything",
        f"/history/{g}?country={game['countries']['Beta']}&level=detailed",
        f"/history/{g}?leader={game['leaders'][1]}&level=everything",
        f"/history/{g}?system={game['systems'][0]}&level=everything",
        f"/history/{g}?level=everything&cat=science&cat=expansion",
        f"/history/{g}?level=detailed&cat=diplomacy&order=oldest",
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


# ---- parity of the pages

def test_pages_are_identical_with_and_without_the_cache(game):
    ledger_cache.set_enabled(False)
    reference = _all_responses(game)
    assert len(reference) > 30
    ledger_cache.set_enabled(True)
    cold = _all_responses(game)  # the first request of each row renders it
    warm = _all_responses(game)  # then every row comes from the cache
    assert set(cold) == set(reference) == set(warm)
    for url, expected in reference.items():
        assert cold[url] == expected, url
        assert warm[url] == expected, url
    assert ledger_cache.row_bytes() > 0
    # the fixture really holds the interesting rows
    joined = "".join(reference.values())
    for marker in ("ledger-story", "story-stages", "ledger-span", "is-new", "ledger-date-year", "ledger-pager",
                   "ledger-more", "ledger-fewer", "textlink", "focus", "ledger-facts"):
        assert marker in joined, marker


def test_no_row_falls_back_on_the_synthetic_game(game, caplog):
    with caplog.at_level(logging.ERROR):
        _all_responses(game)
    assert not [r for r in caplog.records if "Failed to" in r.getMessage()]


# ---- the index against the SQL counts

def _foci(game):
    c = game["countries"]
    return [None, ("country", c["Alpha"]), ("country", c["Beta"]), ("leader", game["leaders"][1]),
            ("leader", game["leaders"][0]), ("system", game["systems"][0]), ("system", game["systems"][2]),
            ("war", 1), ("planet", 1)]


@pytest.mark.parametrize("show_all_types", [False, True])
def test_index_rows_match_the_sql_counts(game, show_all_types):
    old = config.CONFIG.show_all_country_types
    config.CONFIG.show_all_country_types = show_all_types
    try:
        with flask_app.test_request_context(f"/history/{GAME}"), datamodel.get_db_session(GAME) as session:
            index = ledger_index.current_index(session, GAME)
            for focus in _foci(game):
                for level, _, tier in lt.LEVELS:
                    params = lt.LedgerParams(game_id=GAME, level=level, focus_kind=focus and focus[0],
                                             focus_id=focus and focus[1])
                    query = lt.LedgerQuery(session, GAME, params)
                    expected = query._count_rows(query._clause(frozenset(Category), tier))
                    rows = index.view(focus, level).rows
                    for name in ("counts", "storylines", "envoy_events"):
                        want = {k: v for k, v in getattr(expected, name).items() if v}
                        got = {k: v for k, v in getattr(rows, name).items() if v}
                        assert got == want, (focus, level, name)
                    # the listing holds each counted row once
                    listed = collections.Counter(
                        (year, ref.category) for year, refs in index.view(focus, level).listing.items() for ref in refs)
                    assert listed == +rows.counts
    finally:
        config.CONFIG.show_all_country_types = old


def test_index_row_keys_match_the_sql_ones(game):
    with flask_app.test_request_context(f"/history/{GAME}"), datamodel.get_db_session(GAME) as session:
        for focus in _foci(game)[:4]:
            for level, previous in (("notable", "headlines"), ("detailed", "notable"), ("everything", "detailed")):
                for cats in (frozenset(Category), frozenset({Category.DIPLOMACY, Category.SCIENCE})):
                    params = lt.LedgerParams(game_id=GAME, level=level, categories=cats, focus_kind=focus and focus[0],
                                             focus_id=focus and focus[1])
                    indexed = lt.LedgerQuery(session, GAME, params)
                    ledger_cache.set_enabled(False)
                    plain = lt.LedgerQuery(session, GAME, params)
                    ledger_cache.set_enabled(True)
                    for year in range(2200, 2271):
                        assert indexed.row_keys(year, previous) == plain.row_keys(year, previous), (focus, level, year)


def test_index_events_match_the_sql_events(game):
    with flask_app.test_request_context(f"/history/{GAME}"), datamodel.get_db_session(GAME) as session:
        for focus in _foci(game)[:5]:
            for level in ("notable", "everything"):
                params = lt.LedgerParams(game_id=GAME, level=level, focus_kind=focus and focus[0],
                                         focus_id=focus and focus[1])
                indexed = lt.LedgerQuery(session, GAME, params)
                ledger_cache.set_enabled(False)
                plain = lt.LedgerQuery(session, GAME, params)
                ledger_cache.set_enabled(True)
                years = indexed.window(indexed.year_counts())
                assert [e.historical_event_id for e in indexed.events(years)] == [
                    e.historical_event_id for e in plain.events(years)]


# ---- keys and invalidation

def _count_builds(monkeypatch):
    calls = []
    original = ledger_index.LedgerIndex.build
    monkeypatch.setattr(ledger_index.LedgerIndex, "build", classmethod(
        lambda cls, session, key: calls.append(key) or original.__func__(cls, session, key)))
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
    row_count = len(ledger_cache._ROWS)
    assert row_count > 0
    with datamodel.get_db_session(GAME, write=True) as s:
        s.add(datamodel.GameState(game_id=s.query(datamodel.Game).one().game_id, date=71 * 360))
        s.commit()
    try:
        _get(f"/history/{GAME}")
        assert len(builds) == 2
        # the rows of the old state are not reused: the key holds the state
        assert len({k[1] for k in ledger_cache._ROWS}) == 2
    finally:
        with datamodel.get_db_session(GAME, write=True) as s:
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
        assert len({k[1] for k in ledger_cache._ROWS}) == 2
    finally:
        setattr(config.CONFIG, setting, old)


def test_the_ui_locale_is_part_of_the_keys(game):
    old = config.CONFIG.dashboard_language
    _get(f"/history/{GAME}")
    english = {k[1] for k in ledger_cache._ROWS}
    try:
        config.CONFIG.dashboard_language = "de"
        german = _get(f"/history/{GAME}?level=everything").get_data(as_text=True)
        assert {k[1] for k in ledger_cache._ROWS} > english
        config.CONFIG.dashboard_language = old
        # and back: English is rendered again, not served the German rows
        again = _get(f"/history/{GAME}?level=everything").get_data(as_text=True)
        ledger_cache.set_enabled(False)
        assert again == _get(f"/history/{GAME}?level=everything").get_data(as_text=True)
        assert german != again
    finally:
        config.CONFIG.dashboard_language = old


def test_the_index_cache_keeps_the_latest_games():
    ledger_cache.clear_all()
    for i in range(ledger_cache.MAX_INDEX_GAMES + 2):
        ledger_cache.put_index(f"g{i}", "key", object())
    assert ledger_cache.get_index("g0", "key") is None
    assert ledger_cache.get_index(f"g{ledger_cache.MAX_INDEX_GAMES + 1}", "key") is not None
    assert ledger_cache.get_index(f"g{ledger_cache.MAX_INDEX_GAMES + 1}", "other state") is None


def test_the_row_cache_is_bounded(monkeypatch):
    monkeypatch.setattr(ledger_cache, "MAX_ROW_BYTES", 10_000)
    for i in range(200):
        ledger_cache.put_row(("g", "s", f"e{i}", (i,)), ledger_cache.CachedRow("x" * 500, "a", 1, f"e{i}", frozenset()))
    assert 0 < ledger_cache.row_bytes() <= 10_000
    assert ledger_cache.get_row(("g", "s", "e0", (0,))) == (False, None)
    assert ledger_cache.get_row(("g", "s", "e199", (199,)))[0]
    ledger_cache.clear_game("g")
    assert ledger_cache.row_bytes() == 0


def test_after_import_drops_the_game_and_rebuilds_in_the_background(game):
    from stellarisdashboard import import_worker

    _get(f"/history/{GAME}")
    assert ledger_cache._INDEXES and ledger_cache._ROWS
    done = threading.Event()
    seen = []

    def hook(game_id):
        seen.append((game_id, len(ledger_cache._INDEXES)))
        done.set()

    ledger_cache.register_prewarm(hook)
    try:
        # as ledger_cache.game_imported does for an imported save, without touching the activity log
        result = import_worker.ImportResult(game_id=GAME, save_file="x.sav", imported=True)
        import_worker.activity.STORE.record_import = lambda *a, **k: None
        import_worker.after_import(result)
        assert done.wait(10)
        assert seen[0][0] == GAME
    finally:
        ledger_cache._PREWARM_HOOKS.remove(hook)
    # an import that added nothing leaves the caches alone
    _get(f"/history/{GAME}")
    before = len(ledger_cache._ROWS)
    import_worker.after_import(import_worker.ImportResult(game_id=GAME, save_file="x.sav", imported=False))
    assert len(ledger_cache._ROWS) == before


def test_the_prewarm_leaves_the_default_views_ready(game, monkeypatch):
    ledger_index.prewarm(GAME)
    builds = _count_builds(monkeypatch)
    with datamodel.get_db_session(GAME) as session:
        assert ledger_cache.get_index(GAME, ledger_index.cache_key(session)) is not None
    rows = len(ledger_cache._ROWS)
    assert rows > 0
    _get(f"/history/{GAME}")
    assert len(ledger_cache._ROWS) == rows and not builds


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
    url = f"/history/{GAME}?level=detailed"
    etag = _get(url).headers["ETag"]
    old = config.CONFIG.hide_other_players
    config.CONFIG.hide_other_players = not old
    try:
        assert _get(url, headers={"If-None-Match": etag}).status_code == 200
    finally:
        config.CONFIG.hide_other_players = old
    with datamodel.get_db_session(GAME, write=True) as s:
        s.add(datamodel.GameState(game_id=s.query(datamodel.Game).one().game_id, date=72 * 360))
        s.commit()
    try:
        assert _get(url, headers={"If-None-Match": etag}).status_code == 200
    finally:
        with datamodel.get_db_session(GAME, write=True) as s:
            s.query(datamodel.GameState).filter(datamodel.GameState.date == 72 * 360).delete()
            s.commit()
        datamodel.invalidate_game(GAME)


def test_no_etag_without_the_cache(game):
    ledger_cache.set_enabled(False)
    assert "ETag" not in _get(f"/history/{GAME}").headers


# ---- one failing row must not take the page down

def test_a_failing_row_becomes_a_plain_line(game, caplog, monkeypatch):
    with datamodel.get_db_session(GAME) as session:
        victim = session.query(datamodel.HistoricalEvent).filter_by(event_type=ET.leader_recruited).first()
        victim_id, victim_year = victim.historical_event_id, lt.year_of(victim.start_date_days)
    original = datamodel.HistoricalEvent.description_fields

    def broken(self):
        if self.historical_event_id == victim_id:
            raise RuntimeError("no government covers the date")
        return original.fget(self)

    monkeypatch.setattr(datamodel.HistoricalEvent, "description_fields", property(broken))
    url = f"/history/{GAME}?level=everything&year={victim_year}&part=year"
    for enabled in (False, True):
        ledger_cache.set_enabled(enabled)
        ledger_cache.clear_all()
        caplog.clear()
        with caplog.at_level(logging.ERROR):
            response = _get(url)
        assert response.status_code == 200
        text = response.get_data(as_text=True)
        assert "Leader recruited" in text  # the minimal line, with the kind of event
        assert any("Failed to build the ledger row" in r.getMessage() for r in caplog.records)
        # the other rows of the year are all there
        ledger_cache.set_enabled(False)
        monkeypatch.undo()
        expected = _get(url).get_data(as_text=True)
        assert text.count("<li class=\"ledger-item") == expected.count("<li class=\"ledger-item")
        monkeypatch.setattr(datamodel.HistoricalEvent, "description_fields", property(broken))


def test_a_row_failing_to_render_becomes_a_plain_line(game, caplog, monkeypatch):
    original = history_ledger._ledger_row

    def broken(item, year):
        if item.get("event_type") == "leader_recruited":
            raise ValueError("boom")
        return original(item, year)

    monkeypatch.setattr(history_ledger, "_ledger_row", broken)
    with caplog.at_level(logging.ERROR):
        response = _get(f"/history/{GAME}?level=everything")
    assert response.status_code == 200
    assert "Leader recruited" in response.get_data(as_text=True)
    assert any("Failed to render the ledger row" in r.getMessage() for r in caplog.records)
    # a row that failed is not cached: after the fix it renders properly
    monkeypatch.undo()
    fixed = _get(f"/history/{GAME}?level=everything").get_data(as_text=True)
    ledger_cache.set_enabled(False)
    assert fixed == _get(f"/history/{GAME}?level=everything").get_data(as_text=True)
