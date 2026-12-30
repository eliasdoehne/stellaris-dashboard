"""This file contains the code for the flask server hosting the visualizations and the event ledger."""
import functools
import hashlib
import logging
import itertools as it
from typing import Dict, Optional

import flask
from markupsafe import Markup
from sqlalchemy.orm import object_session

from stellarisdashboard import config, datamodel, visibility
from stellarisdashboard.version import VERSION

logger = logging.getLogger(__name__)


def parse_version(version: str):
    main_version, _, prerelease = version.lstrip("v").partition("-")
    result = []
    for v in main_version.split("."):
        try:
            result.append(int(v))
        except ValueError:
            pass
    if prerelease:
        result.append(prerelease)
    return result


def is_old_version(requested_version: str, actual_version=VERSION) -> bool:
    """Compares the requested version against the VERSION defined above."""
    try:
        actual_parsed = parse_version(actual_version)
        requested_parsed = parse_version(requested_version)
        for a, r in it.zip_longest(actual_parsed, requested_parsed):
            if a is None or a < r:
                return True
            elif r is None or a > r:
                return False
        return False
    except Exception:
        return False


def find_game(prefix: str) -> Dict[str, str]:
    """The most recently imported game whose ID starts with the prefix (see datamodel.get_available_games_dict),
    or the response "Game not found"."""
    for game_id, game in datamodel.get_available_games_dict().items():
        if game_id.startswith(prefix):
            return game
    logger.warning(f"Could not find a game matching {prefix}")
    flask.abort(flask.make_response(flask.render_template("404_page.html", missing_game=prefix), 404))


def is_hidden_entity(entity) -> bool:
    """Whether an entity has no ledger page and no preview: a hidden empire, its leaders, the leaders of others that
    the player knows nothing of, and wars only hidden empires fight."""
    if isinstance(entity, datamodel.Country):
        return entity.is_hidden_country()
    if isinstance(entity, datamodel.Leader):
        # visibility differs: the creator of a leader without a country does not count, unlike in the search
        if entity.country is not None and entity.country.is_hidden_country():
            return True
        owner = entity.country or entity.creator
        if owner is not None and owner.is_player:
            return False
        session = object_session(entity)
        return not (
            datamodel.effective_show_everything(session) or entity.leader_id in datamodel.known_leader_ids(session))
    if isinstance(entity, datamodel.War):
        # visibility differs: participants without a country do not count, unlike in the search
        return visibility.is_hidden_war(p.country.is_hidden_country() for p in entity.participants if p.country is not None)
    return False


def get_most_recent_date(session):
    most_recent_gs = (
        session.query(datamodel.GameState).order_by(datamodel.GameState.date.desc()).first()
    )
    if most_recent_gs is None:
        most_recent_date = 0
    else:
        most_recent_date = most_recent_gs.date
    return most_recent_date


def known_empires(session) -> list:
    """The empires that the player can see, for the Codex and the overview: the player's first, then alphabetical."""
    empires = [
        c for c in session.query(datamodel.Country)
        if visibility.is_listed_type(c.country_type, config.CONFIG.show_all_country_types) and not c.is_hidden_country()
    ]
    return sorted(empires, key=lambda c: (not c.is_player, c.rendered_name.lower()))


def make_etag(*parts) -> str:
    return hashlib.sha1(repr(parts).encode()).hexdigest()[:24]


def not_modified(etag: str) -> Optional[flask.Response]:
    """The response for a browser that has this version already, None for others."""
    return with_etag("", etag, status=304) if etag in flask.request.if_none_match else None


def with_etag(body, etag: str, **kwargs) -> flask.Response:
    """A response that the browser may keep, but has to ask about before each use."""
    response = flask.Response(body, **kwargs)
    response.set_etag(etag)
    response.headers["Cache-Control"] = "no-cache"
    return response


@functools.lru_cache(maxsize=8192)
def preformat_history_url(text, game_id, **kwargs) -> Markup:
    href = flask.url_for("history_page", game_id=game_id, **kwargs)
    # the text is a name from a save file, which can contain anything: format() escapes it
    return Markup('<a class="textlink" href="{}">{}</a>').format(href, text)
