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
