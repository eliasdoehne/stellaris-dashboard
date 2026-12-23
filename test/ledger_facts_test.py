"""What the ledger pages, the hover previews and the Codex say about an entity: numbers, careers and tables."""
import datetime
import html
import re

import pytest

from stellarisdashboard import config, datamodel, serving_cache
from stellarisdashboard.dashboard_app import codex, flask_app, ledger_facts, ledger_index
from game_db import write_session

ET = datamodel.HistoricalEventType
GAME = "factsgame"
YOU, ALLY, STRANGER, OTHER_PLAYER, CRISIS = 1, 2, 3, 4, 5
RESEARCHER, RULER, FOREIGNER, HIDDEN = 1, 2, 3, 4
WAR = 1


@pytest.fixture(scope="module")
def game():
    datamodel.dispose_engines()
    with write_session(GAME) as s:
        s.add(datamodel.Game(game_id=1, game_name=GAME, player_country_name="You", db_galaxy_template="medium",
                             db_galaxy_shape="elliptical", db_difficulty="normal",
                             db_last_updated=datetime.datetime(2300, 1, 1)))
        s.flush()
        s.add(datamodel.GameState(gamestate_id=1, game_id=1, date=50 * 360))
        for i, name in ((YOU, "You"), (ALLY, "Ally"), (STRANGER, "Stranger")):
            s.add(datamodel.Country(country_id=i, game_id=1, country_name=name, country_type="default", is_player=i == YOU,
                                    is_other_player=False, country_id_in_game=i,
                                    first_player_contact_date=None if i == STRANGER else 0))
        s.add(datamodel.Country(country_id=OTHER_PLAYER, game_id=1, country_name="Friend", country_type="default",
                                is_player=False, is_other_player=True, country_id_in_game=OTHER_PLAYER))
        s.add(datamodel.Country(country_id=CRISIS, game_id=1, country_name="Crisis", country_type="swarm", is_player=False,
                                is_other_player=False, country_id_in_game=CRISIS, first_player_contact_date=0))
        s.add(datamodel.Species(species_id=1, game_id=1, species_name="Humans", species_class="HUM"))
        s.add(datamodel.System(system_id=1, game_id=1, name="Sol", system_id_in_game=1, star_class="sc_g", country_id=YOU))
        s.flush()
        s.add(datamodel.Planet(planet_id=1, planet_name="Colony", planet_class="pc_arid", planet_id_in_game=1, system_id=1))
        s.add(datamodel.Fleet(fleet_id=1, fleet_id_in_game=1, is_civilian_fleet=False, name="First Fleet"))
        s.flush()
        for i, country, leader_class, active in (
            (RESEARCHER, YOU, "scientist", False), (RULER, YOU, "official", True),
            (FOREIGNER, ALLY, "commander", True), (HIDDEN, STRANGER, "scientist", True),
        ):
            s.add(datamodel.Leader(
                leader_id=i, game_id=1, country_id=country, creator_id=country, species_id=1, planet_id=1, first_name=f"L{i}",
                second_name="", leader_traits="a", leader_class=leader_class, date_hired=0, date_born=-9000, gender="x",
                ethic="e", subclass="s", job="j", is_active=active, last_date=20 * 360, last_level=7))
        texts = ["councilor_research", "councilor_state", "tech_a", "tech_b", "tech_c", "primary"]
        s.add_all(datamodel.SharedDescription(description_id=i, text=t) for i, t in enumerate(texts, 1))
        s.add_all(datamodel.CountryData(country_id=i, game_state_id=1, date=50 * 360, controlled_systems=10 * i, tech_count=i,
                                        attitude_towards_player=datamodel.Attitude.neutral) for i in (YOU, ALLY, STRANGER))
        s.add(datamodel.War(war_id=WAR, game_id=1, name="The War", start_date_days=10 * 360, end_date_days=12 * 360,
                            outcome=datamodel.WarOutcome.truce))
        s.flush()
        s.add_all(datamodel.WarParticipant(warparticipant_id=i, war_id=WAR, country_id=i, is_attacker=i == YOU)
                  for i in (YOU, ALLY, OTHER_PLAYER))
        s.flush()

        def event(kind, year, country=None, end=None, **columns):
            s.add(datamodel.HistoricalEvent(
                event_type=kind, start_date_days=year * 360, end_date_days=None if end is None else end * 360,
                country_id=country, **{"event_is_known_to_player": True, **columns}))

        # two terms as the head of research, a ship in between, and never leaving the fleet
        event(ET.councilor, 1, YOU, 5, leader_id=RESEARCHER, description_id=1)
        event(ET.fleet_command, 6, YOU, None, leader_id=RESEARCHER, fleet_id=1)
        event(ET.councilor, 8, YOU, 9, leader_id=RESEARCHER, description_id=1)
        event(ET.councilor, 2, YOU, 3, leader_id=RESEARCHER, description_id=1)  # overlaps the first term
        event(ET.councilor, 19, YOU, None, leader_id=RESEARCHER, description_id=1)  # not closed, but they left in 2220
        event(ET.councilor, 1, YOU, 9, leader_id=RULER, description_id=2)
        event(ET.ruled_empire, 9, YOU, None, leader_id=RULER)
        for year, end, description in ((0, 2, 3), (4, 7, 4), (9, None, 5), (28, 30, 4)):
            # in the first term, between, unfinished, after they left
            event(ET.researched_technology, year, YOU, end, description_id=description)
        event(ET.researched_technology, 0, ALLY, 2, description_id=3)
        for known in (True, True, False):
            event(ET.researched_anomaly, 3, YOU, leader_id=RESEARCHER, planet_id=1, system_id=1, description_id=3,
                  event_is_known_to_player=known)
        event(ET.colonization, 4, YOU, 4, leader_id=RULER, planet_id=1, system_id=1)
        event(ET.leader_recruited, 0, ALLY, leader_id=FOREIGNER)
        event(ET.leader_recruited, 0, STRANGER, leader_id=HIDDEN)
        for i in (YOU, ALLY):
            event(ET.war, 10, i, 10, war_id=WAR, description_id=6)
        for n, (you_attack, attacker_victory) in enumerate(((True, True), (True, True), (False, True)), 1):
            s.add(datamodel.Combat(combat_id=n, system_id=1, war_id=WAR, date=11 * 360, attacker_victory=attacker_victory,
                                   combat_type=datamodel.CombatType.ships))
            s.flush()
            s.add_all(datamodel.CombatParticipant(combat_id=n, war_participant_id=i, is_attacker=(i == YOU) == you_attack)
                      for i in (YOU, ALLY))
            event(ET.fleet_combat, 11, war_id=WAR, combat_id=n, system_id=1)
        # a battle of another player that the player does not know of
        s.add(datamodel.Combat(combat_id=4, system_id=1, war_id=WAR, date=11 * 360, attacker_victory=True,
                               combat_type=datamodel.CombatType.ships))
        s.flush()
        s.add_all(datamodel.CombatParticipant(combat_id=4, war_participant_id=i, is_attacker=i == ALLY)
                  for i in (ALLY, OTHER_PLAYER))
        event(ET.fleet_combat, 11, war_id=WAR, combat_id=4, system_id=1, event_is_known_to_player=False)
        # the importer ends the term of a governor on the day before the save, or on the day of the first save
        for start, end in ((40 * 360, 50 * 360 - 1), (20 * 360, 30 * 360 - 1)):
            s.add(datamodel.HistoricalEvent(
                event_type=ET.governed_sector, start_date_days=start, end_date_days=end, country_id=YOU, leader_id=RULER,
                planet_id=1, description_id=6 if start == 40 * 360 else 3, event_is_known_to_player=True))
        s.commit()
    yield GAME
    datamodel.dispose_engines()


@pytest.fixture(autouse=True)
def fresh_caches():
    serving_cache.clear_all()
    yield
    serving_cache.clear_all()


def _get(url):
    response = flask_app.test_client().get(url)
    assert response.status_code == 200
    return response.get_data(as_text=True)


@pytest.fixture
def index(game):
    with datamodel.get_db_session(game) as session:
        yield ledger_index.get_index(session, game, serving_cache.game_state(session, game))


def test_a_leader_gets_the_technologies_of_their_terms_as_head_of_research(index):
    assert dict(ledger_facts.tallies(index, "leader", RESEARCHER)) == {
        "Technologies as head of research": 1,  # not those of the time between the terms, and of other empires
        "Anomalies researched": 2,  # without the one that the player does not know of
    }
    assert "tech" not in str(ledger_facts.tallies(index, "leader", RULER)).lower()
    page = _get(f"/history/{GAME}?leader={RESEARCHER}")
    assert page.count('<li class="ledger-item cat-science') == 1


def test_battles_belong_to_the_empires_that_fought_them(index):
    assert dict(ledger_facts.tallies(index, "country", YOU)) == {
        "Wars entered": 1, "Colonies founded": 1, "Battles won": 2, "Battles lost": 1}
    assert dict(ledger_facts.tallies(index, "country", ALLY)) == {"Wars entered": 1, "Battles won": 1, "Battles lost": 2}
    assert dict(ledger_facts.tallies(index, "war", WAR, frozenset({YOU}))) == {
        "Battles": 3, "Won by the attackers": 2, "Won by the defenders": 1}
    assert dict(ledger_facts.tallies(index, "system", 1)) == {"Battles": 3}
    for country in (YOU, ALLY):
        assert _get(f"/history/{GAME}?country={country}").count("in a space battle") == 3


def test_a_career_lists_the_positions_in_order(index):
    with datamodel.get_db_session(GAME) as session:
        careers = ledger_facts.careers(session, index, [RESEARCHER, RULER, FOREIGNER])
    # the fleet command ended with the leader
    assert [p.years for p in careers[RESEARCHER]] == ["2201–2205, 2208–2209, 2219–2220", "2206–2220"]
    assert careers[RESEARCHER][1].label == "Commander of First Fleet"
    assert [(p.label, p.years) for p in careers[RULER]][1] == ("Ruler", "since 2209")
    # governors: a former and the present one
    assert [p.years for p in careers[RULER]][2:] == ["2220–2229", "since 2240"]
    assert FOREIGNER not in careers


@pytest.mark.parametrize("hide_other_players, battles", [(True, 3), (False, 4)])
def test_battles_of_hidden_players_stay_hidden_with_show_everything(game, monkeypatch, hide_other_players, battles):
    monkeypatch.setattr(config.CONFIG, "show_everything", True)
    monkeypatch.setattr(config.CONFIG, "hide_other_players", hide_other_players)
    with datamodel.get_db_session(GAME) as session:
        index = ledger_index.get_index(session, GAME, serving_cache.game_state(session, GAME))
    assert dict(ledger_facts.tallies(index, "war", WAR))["Battles"] == battles


def test_only_empires_that_the_codex_lists_link_to_it(game):
    assert f"/codex/{GAME}?kind=war&amp;country={ALLY}" in _get(f"/history/{GAME}?country={ALLY}")
    assert f"country={CRISIS}" not in "".join(re.findall(r'href="/codex/[^"]*', _get(f"/history/{GAME}?country={CRISIS}")))


def _names(kind, **args):
    page = _get(f"/codex/{GAME}?kind={kind}" + "".join(f"&{k}={v}" for k, v in args.items()))
    return [html.unescape(n).partition(" (")[0] for n in re.findall(r'<tr(?: class="is-own")?>\s*<td><a[^>]*>([^<]+)</a>', page)]


@pytest.mark.parametrize("kind, names", [
    ("country", ["You", "Ally"]), ("leader", ["L2", "L1"]), ("war", ["The War"]), ("planet", ["Colony"])])
def test_the_codex_lists_what_the_player_knows(game, kind, names):
    assert _names(kind) == names


def test_the_codex_filters_by_empire(game):
    assert _names("leader", country=ALLY) == ["L3"]
    assert _names("leader", country="all") == ["L2", "L1", "L3"]
    assert _names("planet", country=ALLY) == []
    # a hidden or unknown empire is no filter, and is not named
    assert _names("leader", country=STRANGER) == _names("leader", country=99) == _names("leader", country="all")
    assert "Stranger" not in _get(f"/codex/{GAME}?kind=leader&country={STRANGER}")


def test_the_codex_sorts_with_unknown_values_last(game):
    assert _names("country", sort="systems") == ["You", "Ally"]
    assert _names("country", sort="-systems") == ["Ally", "You"]
    # the relation to Ally does not reveal its technologies, so it stays last
    assert _names("country", sort="techs") == _names("country", sort="-techs") == ["You", "Ally"]
    assert _names("country", sort="nonsense") == ["You", "Ally"]


def test_the_level_of_foreign_leaders_stays_hidden(game, monkeypatch):
    def levels():
        with datamodel.get_db_session(GAME) as session, flask_app.test_request_context():
            _columns, rows = codex._leaders(session, GAME, serving_cache.game_state(session, GAME))
        return {re.sub("<.*?>", "", row.cells["name"].html): row.cells["level"].html for row in rows}

    assert levels() == {"L1": "7", "L2": "7", "L3": ""}
    assert ">Level<" not in _get(f"/history/{GAME}?leader={FOREIGNER}")
    monkeypatch.setattr(config.CONFIG, "show_everything", True)
    assert levels() == {"L1": "7", "L2": "7", "L3": "7", "L4": "7"}


def test_the_preview_and_the_page_show_the_same_numbers(game):
    pattern = r'<li class="tally"><b>(\d+)</b> ([^<]+)</li>'
    page = re.findall(pattern, _get(f"/history/{GAME}?war={WAR}"))
    assert page and sorted(page) == sorted(re.findall(pattern, _get(f"/history/{GAME}/preview/war/{WAR}")))


def test_the_codex_answers_conditional_requests(game):
    client = flask_app.test_client()
    first = client.get(f"/codex/{GAME}")
    condition = {"If-None-Match": first.headers["ETag"]}
    assert client.get(f"/codex/{GAME}", headers=condition).status_code == 304
    assert client.get(f"/codex/{GAME}?kind=war", headers=condition).status_code == 200
