"""The hover previews: which data of an empire the charts show, and when a browser has to load a card again."""
import datetime
import itertools

import pytest
import sqlalchemy

from stellarisdashboard import datamodel, serving_cache, visibility
from stellarisdashboard.dashboard_app import entity_preview, flask_app
from game_db import write_session

GAME = "previewgame"
CD = datamodel.CountryData


@pytest.fixture(scope="module")
def countries():
    """The player and an empire whose relation to the player takes every combination that matters."""
    datamodel.dispose_engines()
    relations = list(itertools.product(datamodel.Attitude, (None, False, True), (False, True), (False, True)))
    with write_session(GAME) as s:
        game = datamodel.Game(
            game_name=GAME, player_country_name="Alpha", db_galaxy_template="medium", db_galaxy_shape="elliptical",
            db_difficulty="normal", db_last_updated=datetime.datetime(2300, 1, 1))
        s.add(game)
        s.flush()
        ids = []
        for n, name in enumerate(("Alpha", "Beta")):
            country = datamodel.Country(game_id=game.game_id, country_name=name, country_type="default",
                                        is_player=n == 0, is_other_player=False, country_id_in_game=n,
                                        first_player_contact_date=0)
            s.add(country)
            s.flush()
            ids.append(country.country_id)
        for day, (attitude, sensor_link, pact, federation) in enumerate(relations):
            state = datamodel.GameState(game_id=game.game_id, date=day * 30)
            s.add(state)
            s.flush()
            for country_id in ids:
                s.add(CD(
                    country_id=country_id, game_state_id=state.gamestate_id, date=state.date,
                    victory_score=day, military_power=None if day % 7 == 0 else day * 10,
                    attitude_towards_player=attitude, has_sensor_link_with_player=sensor_link,
                    has_defensive_pact_with_player=pact, has_federation_with_player=federation,
                ))
        s.commit()
    yield ids
    datamodel.dispose_engines()


@pytest.fixture(autouse=True)
def fresh_caches():
    serving_cache.clear_all()
    yield
    serving_cache.clear_all()


@pytest.mark.parametrize("who", [0, 1])
def test_the_charts_follow_the_visibility_rules(countries, monkeypatch, who):
    shown = []
    monkeypatch.setattr(entity_preview, "_spark_path", lambda points: shown.append([tuple(p) for p in points]) or "")
    with datamodel.get_db_session(GAME) as session:
        country = session.get(datamodel.Country, countries[who])
        entity_preview._sparks(session, country)
        rows = session.query(CD).filter_by(country_id=countries[who]).order_by(CD.date).all()
        expected = [
            [
                (cd.date, getattr(cd, column)) for cd in rows
                if getattr(cd, column) is not None and (who == 0 or category in visibility.revealed_categories(
                    cd.attitude_towards_player.name, *(getattr(cd, c) for c in visibility.RELATION_COLUMNS[1:])))
            ]
            for column, _label, category in entity_preview.SPARKS
        ]
    assert shown == expected
    assert (len(expected[0]) == len(rows)) == (who == 0)  # the player sees all of their own data


def test_the_charts_do_not_load_the_history_as_objects(countries):
    with datamodel.get_db_session(GAME) as session:
        country = session.get(datamodel.Country, countries[1])
        loaded = []
        sqlalchemy.event.listen(session, "loaded_as_persistent", lambda _session, entity: loaded.append(entity))
        assert len(entity_preview._sparks(session, country)) == 2
        assert not [entity for entity in loaded if isinstance(entity, CD)]


def test_the_browser_asks_before_it_reuses_a_card(countries):
    client = flask_app.test_client()
    url = f"/history/{GAME}/preview/country/{countries[1]}"
    first = client.get(url)
    assert first.status_code == 200 and first.mimetype == "text/html"
    assert first.headers["Cache-Control"] == "no-cache"
    condition = {"If-None-Match": first.headers["ETag"]}
    again = client.get(url, headers=condition)
    assert again.status_code == 304 and again.get_data() == b""
    assert client.get(f"/history/{GAME}/preview/country/{countries[0]}", headers=condition).status_code == 200


def test_an_import_changes_the_etag(countries):
    client = flask_app.test_client()
    url = f"/history/{GAME}/preview/country/{countries[1]}"
    condition = {"If-None-Match": client.get(url).headers["ETag"]}
    serving_cache.game_imported(GAME)
    changed = client.get(url, headers=condition)
    assert changed.status_code == 200
    assert client.get(url, headers={"If-None-Match": changed.headers["ETag"]}).status_code == 304
