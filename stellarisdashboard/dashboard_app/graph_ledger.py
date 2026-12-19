"""The graphs page (/timeline/) and the JSON API behind it.

The page is a plain template with a grid for the charts; assets/graphs.js loads the data of the
tab from the API (see graph_data) and draws it with uPlot.
"""

import logging
from typing import Dict, List, Optional
from urllib import parse

import flask

from stellarisdashboard import config, datamodel
from stellarisdashboard.dashboard_app import flask_app, graph_data, shell
from stellarisdashboard.i18n import gettext as _, pgettext

logger = logging.getLogger(__name__)

# Height of the charts in the grid; the enlarged chart takes its height from the plot_height setting.
COMPACT_PLOT_HEIGHT = 450


def _parse_perspective(value: Optional[str]) -> Optional[int]:
    """The in-game ID of the country of the perspective parameter, None for the galaxy default."""
    try:
        return int(value) if value not in (None, "") else None
    except ValueError:
        return None


def _page_texts() -> Dict[str, str]:
    """The texts of the page that the script needs, in the dashboard language."""
    return {
        # Translators: hover text of a point in a graph. Placeholders: the in-game date, the value and the name of the plotted item
        "hover": _("%(date)s: %(value)s - %(label)s", date="{date}", value="{value}", label="{label}"),
        # Translators: legend label of the line showing the sum of all budget items
        "net_result": _("Net result"),
        "year": _("Year"),
        "enlarge": _("Click to enlarge"),
        "close": _("Close"),
        # Translators: shown in the country perspective dropdown when no country is selected, the graphs then show the default view of the whole galaxy
        "galaxy_default": _("Galaxy default"),
        "normalize": _("Normalize stacked plots"),
        # Translators: button of an enlarged graph that saves it as an image
        "download": _("Download PNG"),
        # Translators: placeholder of the box that filters the legend of an enlarged graph
        "filter_legend": _("Filter the legend"),
        # Translators: shown instead of the graphs of a tab that has no data
        "no_data": _("There is no data for these graphs yet."),
        # Translators: shown when the data of the graphs could not be loaded
        "load_failed": _("The graphs could not be loaded."),
    }


def _tabs_meta() -> Dict[str, List[dict]]:
    """The plots of every tab with their titles, in the order of the tab layout."""
    tabs = {}
    for tab in graph_data.tab_names():
        tabs[tab] = [{"id": spec.plot_id, "title": spec.display_title()} for spec in graph_data.tab_specs(tab)]
    return tabs


def _perspective_meta(game_id: str) -> List[dict]:
    return [{"value": value, "label": label} for value, label in graph_data.perspective_options(game_id)]


@flask_app.route("/timeline/")
def timeline_page():
    game_prefix = flask.request.args.get("game_name", "")
    matches = datamodel.get_known_games(game_prefix)
    games = datamodel.get_available_games_dict()
    game_id = next((m for m in matches if m in games), None)
    if game_id is None:
        logger.warning(f"Could not find a game matching {game_prefix}")
        return flask.render_template("timeline_page.html", section="graphs", game_not_found=True, missing_game=game_prefix), 404
    game = games[game_id]
    tab = graph_data.resolve_tab(flask.request.args.get("tab"))
    perspective = _parse_perspective(flask.request.args.get("perspective"))
    meta = dict(
        game=game_id,
        tab=tab,
        tabs=_tabs_meta(),
        tab_labels={name: shell.graph_tab_label(name) for name in graph_data.tab_names()},
        perspective=perspective,
        perspectives=_perspective_meta(game_id),
        plot_height=config.CONFIG.plot_height,
        compact_height=COMPACT_PLOT_HEIGHT,
        i18n=_page_texts(),
        api=f"/api/graphs/{parse.quote(game_id, safe='')}/",
    )
    return flask.render_template(
        "timeline_page.html",
        section="graphs",
        game_name=game_id,
        country=game["country_name"],
        current_date=game["game_date"],
        graph_tab=tab,
        graph_meta=meta,
    )


def _json_error(message: str, status: int):
    response = flask.jsonify(error=message)
    response.status_code = status
    return response


@flask_app.route("/api/graphs/<game_id>/<tab>")
def graphs_api(game_id: str, tab: str):
    """All plots of a tab of a game as JSON (see graph_data for the format), for the country of
    the ?perspective= (its in-game ID) or, without, from the view of the player."""
    if game_id not in datamodel.get_known_games(game_id):
        return _json_error("Unknown game", 404)
    if tab not in graph_data.tab_names():
        return _json_error("Unknown tab", 404)
    perspective = _parse_perspective(flask.request.args.get("perspective"))
    known_etag = None
    for tag in flask.request.if_none_match:  # the version the browser has, as sent back by it
        known_etag = tag
    result = graph_data.get_tab(game_id, tab, perspective, known_etag)
    if result.body is None:
        response = flask.Response(status=304)
    else:
        response = flask.Response(result.body, mimetype="application/json")
    # The data of a live game changes with every import, so the browser asks again for each use,
    # and gets a 304 as long as nothing changed. No compression: the server is on the same machine.
    response.set_etag(result.etag)
    response.headers["Cache-Control"] = "no-cache"
    return response
