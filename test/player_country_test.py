from stellarisdashboard import datamodel
from test.importer_helpers import import_gamestate_dict, open_session


def _player_country_id(tmp_path, gamestate):
    db = tmp_path / "player.db"
    import_gamestate_dict(db, gamestate)
    with open_session(db) as session:
        player = session.query(datamodel.Country).filter_by(is_player=True).first()
        return player.country_id_in_game if player is not None else None


def test_player_country_present(tmp_path):
    assert _player_country_id(
        tmp_path,
        {"player": [{"name": "p", "country": 0}], "country": {0: {"type": "default", "name": {"key": "A"}}}},
    ) == 0


def test_player_country_missing_is_no_player(tmp_path):
    assert (
        _player_country_id(
            tmp_path,
            {"player": [{"name": "unknown", "country": 0}], "country": {1: {"type": "default", "name": {"key": "B"}}}},
        )
        is None
    )


def test_player_country_not_a_dict_is_no_player(tmp_path):
    assert (
        _player_country_id(
            tmp_path,
            {"player": [{"name": "p", "country": 0}], "country": {0: "none"}},
        )
        is None
    )


def test_multiplayer_country_missing_is_no_player(tmp_path):
    db = tmp_path / "mp.db"
    gamestate = {
        "player": [{"name": "a", "country": 0}, {"name": "b", "country": 1}],
        "country": {1: {"type": "default", "name": {"key": "B"}}},
    }
    import_gamestate_dict(db, gamestate, mp_username="a")
    with open_session(db) as session:
        assert session.query(datamodel.Country).filter_by(is_player=True).first() is None
        c1 = session.query(datamodel.Country).filter_by(country_id_in_game=1).one()
        assert c1.is_other_player is True
