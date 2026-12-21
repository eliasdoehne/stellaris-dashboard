"""Names from save files are not trusted, and other websites cannot change anything."""
import datetime
import json

import pytest

from stellarisdashboard import config, datamodel
from stellarisdashboard.dashboard_app import flask_app
from game_db import write_session

GAME = "hostile_names"
NAME = "<img src=x onerror=alert(1)>"


def _name(suffix=""):
    return json.dumps({"key": NAME + suffix, "literal": "yes"})


@pytest.fixture
def client(tmp_path, monkeypatch):
    monkeypatch.setattr(config.CONFIG, "base_output_path", tmp_path)
    monkeypatch.setattr(config.CONFIG, "show_everything", True)
    datamodel.dispose_engines()
    with write_session(GAME) as session:
        game = datamodel.Game(
            game_name=GAME, player_country_name=_name(), db_galaxy_template="medium", db_galaxy_shape="spiral",
            db_difficulty="ensign", db_last_updated=datetime.datetime(2026, 1, 1),
        )
        date = datamodel.date_to_days("2210.01.01")
        session.add_all([game, datamodel.GameState(game=game, date=date)])
        system = datamodel.System(game=game, system_id_in_game=1, name=_name(), star_class="sc_g", coordinate_x=0, coordinate_y=0)
        planet = datamodel.Planet(system=system, planet_id_in_game=1, planet_name=_name(), planet_class="pc_continental")
        countries = [
            datamodel.Country(
                game=game, country_id_in_game=i, country_name=_name(), country_type="default", is_player=i == 0,
                first_player_contact_date=0,
            )
            for i in range(2)
        ]
        species = datamodel.Species(species_id_in_game=1, species_name=_name(), species_class="HUM")
        leader = datamodel.Leader(
            game=game, country=countries[0], creator=countries[0], planet=planet, species=species, leader_id_in_game=1,
            leader_class="scientist", first_name=_name(), second_name="", gender="male", subclass=NAME, ethic=NAME, leader_traits="",
            date_hired=0, date_born=0, last_date=date, is_active=True,
        )
        war = datamodel.War(game=game, war_id_in_game=1, name=_name(), start_date_days=0, outcome=datamodel.WarOutcome.in_progress)
        session.add_all([system, planet, *countries, species, leader, war])
        session.flush()
        countries[0].ruler = leader  # after both have an ID
        for country, attacker in zip(countries, (True, False)):
            session.add(datamodel.WarParticipant(war=war, country=country, is_attacker=attacker, war_goal=NAME, call_type=NAME))
        session.add(
            datamodel.HistoricalEvent(
                event_type=datamodel.HistoricalEventType.first_contact, country=countries[0], target_country=countries[1],
                start_date_days=0, event_is_known_to_player=True,
            )
        )
        session.commit()
    yield flask_app.test_client()
    datamodel.dispose_engines()


@pytest.mark.parametrize("kind", ["", "country", "leader", "war", "system", "planet"])
def test_names_are_escaped(client, kind):
    urls = [f"/history/{GAME}?{kind}=1&level=everything", f"/history/{GAME}/preview/{kind}/1"] if kind else [
        f"/codex/{GAME}", f"/history/{GAME}?level=everything", f"/overview/{GAME}", f"/history/{GAME}/search?q=img",
    ]
    for url in urls:
        response = client.get(url)
        page = response.get_data(as_text=True)
        assert response.status_code == 200, url
        assert "<img src=x" not in page, url
        assert "&lt;img src=x" in page, url
        assert "&amp;lt;" not in page and "&lt;a class" not in page, url  # nothing is escaped twice


POST = "/settings/dismiss-startup-notice/"


@pytest.mark.parametrize(
    "headers, allowed",
    [
        ({}, True),  # not a browser
        ({"Sec-Fetch-Site": "same-origin", "Origin": "http://localhost"}, True),
        ({"Sec-Fetch-Site": "cross-site", "Origin": "https://example.com"}, False),
        ({"Sec-Fetch-Site": "same-site", "Origin": "http://localhost:3000"}, False),
        ({"Origin": "http://localhost"}, True),
        ({"Origin": "http://localhost:3000"}, False),
        ({"Origin": "https://example.com"}, False),
        ({"Origin": "null"}, False),
    ],
)
def test_other_websites_cannot_post(headers, allowed):
    assert (flask_app.test_client().post(POST, headers=headers).status_code != 403) == allowed


def test_every_changing_route_is_covered():
    client = flask_app.test_client()
    rules = [rule for rule in flask_app.url_map.iter_rules() if "POST" in rule.methods]
    assert len(rules) >= 7
    for rule in rules:
        url = rule.rule.replace("<game_id>", "game")
        assert client.post(url, headers={"Origin": "https://example.com"}).status_code == 403, url
