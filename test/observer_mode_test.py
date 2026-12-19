import pytest

from stellarisdashboard import config, datamodel
from stellarisdashboard.dashboard_app import (
    entity_preview,
    flask_app,
    history_ledger,
    ledger_search,
    ledger_timeline,
    overview,
    visualization_data,
)


@pytest.fixture(autouse=True)
def isolated_env(tmp_path, monkeypatch):
    monkeypatch.setattr(config.CONFIG, "base_output_path", tmp_path / "out")
    monkeypatch.setattr(config.CONFIG, "show_everything", False)
    monkeypatch.setattr(config.CONFIG, "hide_other_players", True)
    monkeypatch.setattr(config.CONFIG, "show_all_country_types", False)
    datamodel.dispose_engines()
    yield
    datamodel.dispose_engines()


def _seed_game(
    game_id: str,
    player_country_name: str,
    countries: list,
    with_event: bool = True,
):
    with datamodel.get_db_session(game_id, write=True) as session:
        game = datamodel.Game(
            game_name=game_id,
            player_country_name=player_country_name,
            db_galaxy_template="medium",
            db_galaxy_shape="elliptical",
            db_difficulty="ensign",
        )
        session.add(game)
        session.flush()
        gs = datamodel.GameState(date=360)
        session.add(gs)
        session.flush()
        for spec in countries:
            c = datamodel.Country(
                game_id=game.game_id,
                country_name=spec["name"],
                country_id_in_game=spec["id_in_game"],
                country_type=spec.get("type", "default"),
                is_player=spec.get("is_player", False),
                is_other_player=spec.get("is_other_player", False),
                first_player_contact_date=spec.get("contact_date"),
            )
            session.add(c)
            session.flush()
            cd = datamodel.CountryData(
                country_id=c.country_id,
                game_state_id=gs.gamestate_id,
                date=360,
                owned_planets=3,
                controlled_systems=5,
                net_energy=42.0,
                military_power=200.0,
                economy_power=100.0,
                victory_score=150.0,
                attitude_towards_player=datamodel.Attitude.unknown,
            )
            session.add(cd)
            session.flush()
            session.add(
                datamodel.BudgetItem(
                    country_data_id=cd.country_data_id,
                    net_energy=42.0,
                )
            )
            if with_event:
                session.add(
                    datamodel.HistoricalEvent(
                        event_type=datamodel.HistoricalEventType.country_destroyed,
                        start_date_days=360,
                        country_id=c.country_id,
                        event_is_known_to_player=spec.get("is_player", False),
                    )
                )
        session.commit()


def test_pure_observer_game_reveals_data_without_mutating_global_setting():
    _seed_game(
        "obs_game",
        "Observer Mode",
        [
            {"name": "Alpha Empire", "id_in_game": 0},
            {"name": "Beta Empire", "id_in_game": 1},
        ],
    )
    assert config.CONFIG.show_everything is False

    with datamodel.get_db_session("obs_game") as session:
        assert datamodel.is_observer_game(session) is True
        assert datamodel.effective_show_everything(session) is True

        c = session.query(datamodel.Country).filter_by(country_id_in_game=0).one()
        assert c.is_hidden_country() is False

        cd = session.query(datamodel.CountryData).filter_by(country_id=c.country_id).one()
        assert visualization_data._override_visibility(cd) is True

        budget_sum = visualization_data.BudgetSumDataContainer(lambda bi: bi.net_energy or 0.0, None)
        assert budget_sum._get_value_from_countrydata(cd) == pytest.approx(42.0)

        gmap = visualization_data.GalaxyMapData("obs_game")
        display = gmap._country_display_tuple(c)
        assert display[0] == c.country_id and display[1] == 0

        # overview._visible_keys exposes all KPIs
        row = session.query(
            *[kpi.column.label(kpi.key) for kpi in overview.KPIS],
            *overview._VISIBILITY_COLUMNS,
        ).filter(datamodel.CountryData.country_id == c.country_id).one()
        assert overview._visible_keys(row, c) == {kpi.key for kpi in overview.KPIS}

        # history_ledger includes events even though event_is_known_to_player=False
        events = session.query(datamodel.HistoricalEvent).all()
        builder = history_ledger.EventTemplateDictBuilder(session, "obs_game")
        with flask_app.test_request_context():
            items = builder.build_items(events)
        assert len(items) == 2

        # ledger_timeline counts include those events too
        q = ledger_timeline.LedgerQuery(session, "obs_game", ledger_timeline.LedgerParams())
        assert sum(q.rows().counts.values()) == 2

        # ledger_search index key reflects effective show_everything=True
        key = ledger_search._index_key(session)
        assert key[2] is True

        # entity_preview sparks override visibility
        sparks = entity_preview._sparks(session, c)
        assert isinstance(sparks, list)

    # Global config must remain untouched
    assert config.CONFIG.show_everything is False

    # PlotDataManager uses effective_show_everything consistently without double-rebuilding
    mgr = visualization_data.PlotDataManager("obs_game", [], None)
    mgr.initialize()
    assert mgr.show_everything is True
    init_calls = 0
    orig_init = mgr.initialize

    def counting_init():
        nonlocal init_calls
        init_calls += 1
        return orig_init()

    mgr.initialize = counting_init
    mgr.update_with_new_gamestate()
    assert init_calls == 0
    assert mgr.show_everything is True


def test_normal_multiplayer_player_not_found_and_empty_games_stay_hidden():
    _seed_game(
        "normal_game",
        "UNE",
        [
            {"name": "UNE", "id_in_game": 0, "is_player": True},
            {"name": "Unmet Alien", "id_in_game": 1, "is_player": False},
        ],
    )
    _seed_game(
        "mp_game",
        "Observer Mode",
        [
            {"name": "Other Human", "id_in_game": 0, "is_other_player": True},
            {"name": "AI Empire", "id_in_game": 1},
        ],
    )
    _seed_game(
        "not_found_game",
        "Player Not Found",
        [{"name": "AI Empire", "id_in_game": 0}],
    )
    with datamodel.get_db_session("empty_game", write=True) as session:
        session.add(
            datamodel.Game(
                game_name="empty_game",
                player_country_name="Observer Mode",
                db_galaxy_template="medium",
                db_galaxy_shape="elliptical",
                db_difficulty="ensign",
            )
        )
        session.commit()

    with datamodel.get_db_session("normal_game") as session:
        assert datamodel.is_observer_game(session) is False
        unmet = session.query(datamodel.Country).filter_by(country_id_in_game=1).one()
        assert unmet.is_hidden_country() is True
        assert ledger_search._index_key(session)[2] is False

    with datamodel.get_db_session("mp_game") as session:
        assert datamodel.is_observer_game(session) is False

    with datamodel.get_db_session("not_found_game") as session:
        assert datamodel.is_observer_game(session) is False

    with datamodel.get_db_session("empty_game") as session:
        assert datamodel.is_observer_game(session) is False


def test_observer_cache_cleared_between_scoped_sessions_on_same_thread():
    _seed_game("flip_game", "Observer Mode", [{"name": "AI Empire", "id_in_game": 0}])
    with datamodel.get_db_session("flip_game") as session:
        assert datamodel.is_observer_game(session) is True
        assert datamodel._IS_OBSERVER_GAME in session.info

    # Flip the DB row to a player country and reopen on the same thread (reusing scoped_session)
    with datamodel.get_db_session("flip_game", write=True) as session:
        assert datamodel._IS_OBSERVER_GAME not in session.info
        c = session.query(datamodel.Country).filter_by(country_id_in_game=0).one()
        c.is_player = True
        session.commit()

    with datamodel.get_db_session("flip_game") as session:
        assert datamodel.is_observer_game(session) is False
