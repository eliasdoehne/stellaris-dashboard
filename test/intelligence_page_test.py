"""What the pages show of the player's intel and espionage, from the import to the HTML."""
import html
import re

import pytest

from stellarisdashboard import config, datamodel, serving_cache
from stellarisdashboard.dashboard_app import flask_app
from espionage_test import (
    ASSET, CHAPTERS, NETWORK, OPERATION, PLAYER, RIVAL, STRANGER, THIRD, _gamestate, _network, _operation)
from game_db import write_session
from importer_helpers import import_gamestates

GAME = "intelgame"


def _populated_gamestate(date, intel, *, observer=False, **fields):
    """With governments and rulers, and a second operation, of the rival against the player."""
    networks = {
        NETWORK: _network(15 if date < "2300.03.01" else 30, stored_assets=[ASSET]),
        11: _network(50, owner=RIVAL, target=PLAYER, leader=None),
    }
    operations = {OPERATION: _operation(), OPERATION + 1: _operation(network=11)}
    government = {"type": "gov_test", "authority": "auth_test", "civics": ["civic_test"], "origin": "origin_test"}
    country = {"government": government, "ethos": {"ethic": "ethic_test"}, "military_power": 100, "economy_power": 50}
    gamestate = _gamestate(
        date, intel=intel, networks=networks, operations=operations,
        assets={ASSET: {"type": "asset_hacker", "name": {"full_names": {"key": "Jane Doe"}}}},
        relations=[(RIVAL, THIRD, "defensive_pact"), (THIRD, RIVAL, "defensive_pact")],
        **{f"c{i}": country for i in (PLAYER, RIVAL, THIRD)}, **fields)
    gamestate["country"][RIVAL]["owned_leaders"] = [51]
    gamestate["leaders"][51] = {
        "name": {"full_names": {"key": "Hidden Person"}}, "class": "scientist", "country": RIVAL, "age": 40}
    gamestate["species_db"] = {1: {"name": {"key": "Species"}, "class": "MAM", "traits": {}}}
    for leader in gamestate["leaders"].values():
        leader["species"] = 1
    if observer:
        del gamestate["player"]
    return gamestate


@pytest.fixture
def get(tmp_path, monkeypatch):
    """Imports a game with this intel on the rival, and returns a function that loads a page as text."""
    monkeypatch.setattr(config.CONFIG, "base_output_path", tmp_path / "out")
    datamodel.dispose_engines()
    serving_cache.clear_all()

    def start(*intel, observer=False):
        path = config.CONFIG.db_path / f"{GAME}.db"
        path.parent.mkdir(parents=True, exist_ok=True)
        import_gamestates(path, [
            _populated_gamestate("2300.02.01", [(RIVAL, 10), (THIRD, 10)], observer=observer),
            _populated_gamestate("2300.03.01", [(RIVAL, *intel), (THIRD, 10)], observer=observer),
        ], game_id=GAME, operation_chapters=CHAPTERS)

        def load(url):
            response = flask_app.test_client().get(url)
            assert response.status_code == 200
            text = html.unescape(re.sub(r"<(script|style).*?</\1>|<[^>]+>", " ", response.get_data(as_text=True), flags=re.S))
            return re.sub(r"\s+", " ", text)

        return load

    yield start
    datamodel.dispose_engines()
    serving_cache.clear_all()


def _dossier(page):
    assert "Your intelligence" in page
    return page.partition("Your intelligence")[2]


def test_the_dossier(get):
    load = get(45, ("military", 3, "2300.09.01"))
    dossier = _dossier(load(f"/history/{GAME}?country={RIVAL}"))
    assert "Government Medium Diplomacy Low Economy Low Technology Low Military High Report until 2300.09.01" in dossier
    assert re.search(r"Spymaster \S*Spy", dossier)
    assert "Assets Jane Doe (Hacker)" in dossier
    assert "Current operation Long" in dossier and "Operations 0 of 1 succeeded" in dossier
    assert re.search(r"Intel \S+ 45 .*Infiltration \S+ 3 ", dossier)
    # nothing about the own empire
    assert "Your intelligence" not in load(f"/history/{GAME}?country={PLAYER}")
    assert "Current operation" not in _dossier(load(f"/history/{GAME}?country={THIRD}"))


def test_the_codex_table(get):
    page = get(45, ("military", 3, "2300.09.01"))(f"/codex/{GAME}?kind=intel")
    assert re.search(r"C2 \(2\) 45 Medium Low Low Low High\* 3 \S*Spy 1 1 ?Long", page)
    assert re.search(r"C3 \(3\) 10 Low None None None None", page)
    assert "C1 (1)" not in page.partition("Spymaster")[2] and "C4" not in page


def test_a_report_that_reveals_no_more_than_the_intel(get):
    load = get(60, ("military", 2, "2300.09.01"), ("economy", 3, "2300.09.01"))
    assert re.search(r"C2 \(2\) 60 Medium Medium High\* Medium Medium 3 ", load(f"/codex/{GAME}?kind=intel"))
    dossier = _dossier(load(f"/history/{GAME}?country={RIVAL}"))
    assert "Economy High Report until 2300.09.01" in dossier and dossier.count("Report until") == 1


def test_an_observer_game_has_no_intelligence(get):
    load = get(45, observer=True)
    page = load(f"/overview/{GAME}")
    assert "C4 (4)" in page and "Unknown empire" not in page
    assert "Intelligence" not in load(f"/codex/{GAME}").partition("Colonies")[2]
    assert "Your intelligence" not in load(f"/history/{GAME}?country={RIVAL}")


@pytest.mark.parametrize("intel, origin, pact", [(10, False, False), (40, True, False), (50, True, True)])
def test_the_facts_about_an_empire_need_intel(get, monkeypatch, intel, origin, pact):
    load = get(intel)
    page = load(f"/history/{GAME}?country={RIVAL}")
    assert "Civics" in page
    assert ("Origin" in page) is origin
    assert ("Defensive Pacts" in page) is pact
    monkeypatch.setattr(config.CONFIG, "show_everything", True)
    serving_cache.clear_all()
    page = load(f"/history/{GAME}?country={RIVAL}")
    assert "Origin" in page and "Defensive Pacts" in page


def test_the_overview_says_which_intel_is_missing(get):
    page = get(30)(f"/overview/{GAME}?country={RIVAL}").replace("\u2922 ", "")
    assert "Military strength 100" in page and "Economic power 50" in page
    assert "Pops – Needs intel: Economy, High" in page and "Empire size – Needs intel: Government, High" in page
    assert "Energy – Not known to you" in page  # no intel reveals it
    # the player could see it, but the save has none
    assert "Victory rank – Not known to you" in page


def test_only_spoilers_show_the_espionage_of_others(get, monkeypatch):
    load = get(100)
    theirs = re.compile(r'Operation "Long" of the C2 \(2\) against the C1 \(1\)')
    url = f"/history/{GAME}?cat=espionage"
    page = load(url)
    assert 'Operation "Long" of the C1 (1) against the C2 (2)' in page and not theirs.search(page)
    monkeypatch.setattr(config.CONFIG, "show_everything", True)
    serving_cache.clear_all()
    assert theirs.search(load(url))


def test_unknown_leaders_have_no_page(get, monkeypatch):
    load = get(100)
    with datamodel.get_db_session(GAME) as session:
        ids = {x.leader_id_in_game: x.leader_id for x in session.query(datamodel.Leader)}
    urls = [url.format(ids[51]) for url in (f"/history/{GAME}?leader={{}}", f"/history/{GAME}/preview/leader/{{}}")]
    client = flask_app.test_client()
    assert [client.get(url).status_code for url in urls] == [404, 404]
    assert "Spy" in load(f"/history/{GAME}?leader={ids[50]}")
    monkeypatch.setattr(config.CONFIG, "show_everything", True)
    serving_cache.clear_all()
    assert all("Hidden Person" in load(url) for url in urls)


def test_an_empire_has_no_name_before_the_contact(get, monkeypatch):
    load = get(100)
    with write_session(GAME) as session:
        war = datamodel.War(war_id=1, game_id=1, start_date_days=36000, name='{"key": "C4 Border War"}', outcome=datamodel.WarOutcome.in_progress, participants=[
            datamodel.WarParticipant(country_id=country, is_attacker=country == RIVAL, call_type="primary")
            for country in (RIVAL, STRANGER)])
        session.add(war)
        session.flush()
        session.add(datamodel.HistoricalEvent(
            event_type=datamodel.HistoricalEventType.war, country_id=RIVAL, war_id=1, start_date_days=36000, event_is_known_to_player=True,
            db_description=datamodel.SharedDescription(text="primary")))
        session.commit()
    serving_cache.clear_all()
    urls = [f"/history/{GAME}?war=1", f"/history/{GAME}/preview/war/1", f"/codex/{GAME}?kind=war", f"/history/{GAME}?country={RIVAL}"]
    search = f"/history/{GAME}/search?q=Border"
    assert "C4 Border War" not in load(search)
    for page in map(load, urls):
        assert "Unknown empire" in page and "C4" not in page
    monkeypatch.setattr(config.CONFIG, "show_everything", True)
    serving_cache.clear_all()
    for page in map(load, urls):
        assert "Unknown empire" not in page and "C4 Border War" in page
    assert "C4 Border War" in load(search)


def test_the_search_finds_no_unknown_leaders(get, monkeypatch):
    load = get(100)
    url = f"/history/{GAME}/search?q=Hidden+Person"
    assert "Hidden Person" not in load(url).replace("“Hidden Person”", "")
    monkeypatch.setattr(config.CONFIG, "show_everything", True)
    serving_cache.clear_all()
    assert "Hidden Person" in load(url).replace("“Hidden Person”", "")
