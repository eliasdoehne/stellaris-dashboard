"""The galaxy map page (/galaxy/) and its data.

``assets/galaxy_map.js`` draws the map at any date from a single JSON document (see ``galaxy_payload``).
It also records the timelapse videos.
"""
import flask
from flask import render_template

from stellarisdashboard import datamodel, serving_cache
from stellarisdashboard.dashboard_app import flask_app, galaxy_payload, system_payload, utils


@flask_app.route("/galaxy")
@flask_app.route("/galaxy/<game_id>")
def galaxy_page(game_id=""):
    """The galaxy map page shell. The actual map is fetched as JSON and rendered
    client-side by assets/galaxy_map.js."""
    game = utils.find_game(game_id)
    game_id = game["game_id"]

    with datamodel.get_db_session(game_id) as session:
        max_date = utils.get_most_recent_date(session)

    return render_template(
        "galaxy_map.html",
        game_name=game_id,
        country=game["country_name"],
        current_date=datamodel.days_to_date(max_date),
        max_date=max_date,
    )


@flask_app.route("/galaxy/<game_id>/map.json")
def galaxy_map_json(game_id):
    """The map at all dates, see galaxy_payload."""
    game_id = utils.find_game(game_id)["game_id"]
    with datamodel.get_db_session(game_id) as session:
        state = serving_cache.game_state(session, game_id)
    etag = utils.make_etag(game_id, "map", state)
    return utils.not_modified(etag) or utils.with_etag(
        galaxy_payload.get_map(game_id, state), etag, mimetype="application/json"
    )


@flask_app.route("/galaxy/<game_id>/system/<int:system_id>.json")
def galaxy_system_json(game_id, system_id):
    """What is in a system, see system_payload."""
    game_id = utils.find_game(game_id)["game_id"]
    with datamodel.get_db_session(game_id) as session:
        state = serving_cache.game_state(session, game_id)
    etag = utils.make_etag(game_id, "system", system_id, state)
    not_modified = utils.not_modified(etag)
    if not_modified:
        return not_modified
    document = system_payload.get_system(game_id, state, system_id)
    if document == b"null":
        flask.abort(404)
    return utils.with_etag(document, etag, mimetype="application/json")
