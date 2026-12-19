"""This file contains the code for the flask server hosting the visualizations and the event ledger."""

import logging
import threading
import time

import flask

from stellarisdashboard import activity, config, datamodel, game_info, i18n

logger = logging.getLogger(__name__)

# Initialize Flask, requests to /timeline/... are handled by the dash framework, all others via the flask routes defined below.
flask_app = flask.Flask(__name__, static_folder="assets")
flask_app.logger.setLevel(logging.DEBUG)
i18n.install_jinja(flask_app.jinja_env)

from stellarisdashboard.dashboard_app import (
    history_ledger,
    game_index,
    graph_ledger,
    galaxy_map,
    codex,
    settings,
    import_page,
    activity_page,
    shell,
    ledger_search,
    ledger_index,
    overview,
    entity_preview,
    static_assets,
)


def warm_up():
    """Load game text and migrate existing databases, so the first request is fast.

    Requests arriving earlier still work: they use the same lazy, lock-guarded
    initialisers and simply wait for the loading that is already in progress.
    """
    t_start = time.perf_counter()
    try:
        game_info.get_global_renderer()
        activity.STORE.record_startup_step(activity.STEP_GAME_TEXT, time.perf_counter() - t_start)
    except Exception:
        activity.STORE.record_startup_step(activity.STEP_GAME_TEXT, time.perf_counter() - t_start, ok=False)
        logger.exception("Failed to warm up game text, it will be loaded on first use")
    t_start = time.perf_counter()
    try:
        datamodel.warm_up_databases()
        activity.STORE.record_startup_step(activity.STEP_DATABASES, time.perf_counter() - t_start)
    except Exception:
        activity.STORE.record_startup_step(activity.STEP_DATABASES, time.perf_counter() - t_start, ok=False)
        logger.exception(
            "Failed to warm up databases, they will be opened on first use"
        )


def start_server():
    threading.Thread(target=warm_up, name="warm-up", daemon=True).start()
    graph_ledger.start_dash_app(host=config.CONFIG.host, port=config.CONFIG.port)


if __name__ == "__main__":
    start_server()
