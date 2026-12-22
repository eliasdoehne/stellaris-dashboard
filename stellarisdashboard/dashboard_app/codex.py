"""Flask route for the Codex — a browsable index of a game's in-game entities.

The event ledger is organized around *events*; reaching a specific empire or war
means scrolling its feed or following a cross-link. The Codex is the complementary
view: an organized, at-a-glance list of the entities themselves, each linking to
its filtered ledger page. It is reachable from the sidebar.

This is an initial, deliberately small version (empires + wars) so the concept can
be evaluated for usefulness before expanding to other entity kinds.
"""
import logging

from flask import render_template
from sqlalchemy.orm import selectinload

from stellarisdashboard import datamodel
from stellarisdashboard.dashboard_app import flask_app, utils

logger = logging.getLogger(__name__)


@flask_app.route("/codex")
@flask_app.route("/codex/<game_id>")
def codex_page(game_id=""):
    game = utils.find_game(game_id)
    game_id, country = game["game_id"], game["country_name"]
    with datamodel.get_db_session(game_id) as session:
        current_date = datamodel.days_to_date(utils.get_most_recent_date(session))
        empires = _gather_empires(session, game_id)
        wars = _gather_wars(session, game_id)

    return render_template(
        "codex_page.html",
        game_name=game_id,
        country=country,
        current_date=current_date,
        empires=empires,
        wars=wars,
    )


def _gather_empires(session, game_id):
    return [
        dict(
            link=utils.preformat_history_url(
                c.rendered_name, country=c.country_id, game_id=game_id
            ),
            country_type=c.rendered_type,
            is_player=bool(c.is_player),
        )
        for c in utils.known_empires(session)
    ]


def _gather_wars(session, game_id):
    """The wars that have a ledger page, earliest first."""
    wars = (
        session.query(datamodel.War)
        .options(selectinload(datamodel.War.participants).joinedload(datamodel.WarParticipant.country))
        .order_by(datamodel.War.start_date_days.asc())
        .all()
    )
    return [
        dict(
            link=utils.preformat_history_url(
                w.rendered_name, war=w.war_id, game_id=game_id
            ),
            start_date=datamodel.days_to_date(w.start_date_days),
            end_date=(
                datamodel.days_to_date(w.end_date_days)
                if w.end_date_days is not None
                else None
            ),
        )
        for w in wars
        if not utils.is_hidden_entity(w)
    ]
