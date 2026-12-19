"""Flask routes for the standalone galaxy map page.

The galaxy map used to be a tab inside the Dash timeline app, rendered with Plotly.
It now lives on its own page at ``/galaxy/<game_id>`` and is drawn client-side on a
canvas (see ``templates/galaxy_map.html`` + ``assets/galaxy_map.js``). This module
only serves the page shell, the map payload as one cached JSON document, and the
timelapse export trigger; the payload is built in ``galaxy_payload.py`` and the client
resolves ownership for the selected date itself.
"""
import logging

from flask import Response, render_template, request, jsonify, redirect, url_for
from markupsafe import escape
from PIL import features

from stellarisdashboard import config, datamodel
from stellarisdashboard.dashboard_app import (
    flask_app,
    utils,
    galaxy_payload,
    timelapse_exporter,
)
from stellarisdashboard.i18n import gettext as _, N_

logger = logging.getLogger(__name__)

TIMELAPSE_DEFAULT_START = "2200.01.01"
TIMELAPSE_DEFAULT_STEP = 120
TIMELAPSE_DEFAULT_FRAME_TIME = 100
TIMELAPSE_DEFAULT_DPI = 100


@flask_app.route("/galaxy")
@flask_app.route("/galaxy/<game_id>")
def galaxy_page(game_id=""):
    """The galaxy map page shell. The actual map is fetched as JSON and rendered
    client-side by assets/galaxy_map.js."""
    matches = datamodel.get_known_games(game_id)
    if not matches:
        logger.warning(f"Could not find a game matching {game_id}")
        return render_template("404_page.html", game_not_found=True, missing_game=game_id)
    game_id = matches[0]
    games_dict = datamodel.get_available_games_dict()
    country = games_dict[game_id]["country_name"]

    with datamodel.get_db_session(game_id) as session:
        max_date = utils.get_most_recent_date(session)

    return render_template(
        "galaxy_map.html",
        game_name=game_id,
        country=country,
        current_date=datamodel.days_to_date(max_date),
        max_date=max_date,
        # Pillow 13 dropped the "webp_anim" feature flag: animated WebP is
        # always available when WebP support is compiled in.
        webp_supported=features.check("webp"),
        timelapse_defaults={
            "start": TIMELAPSE_DEFAULT_START,
            "end": datamodel.days_to_date(max_date),
            "step": TIMELAPSE_DEFAULT_STEP,
            "frame_time": TIMELAPSE_DEFAULT_FRAME_TIME,
            "dpi": TIMELAPSE_DEFAULT_DPI,
        },
    )


@flask_app.route("/galaxy/<game_id>/map.json")
def galaxy_map_json(game_id):
    """The whole map as one compact, cached payload (see galaxy_payload.py). Date-dependent
    ownership and borders are resolved by the client, so the slider needs no further requests."""
    matches = datamodel.get_known_games(game_id)
    if not matches:
        return jsonify({"error": "unknown game"}), 404
    game_id = matches[0]

    entry = galaxy_payload.get_cached_map(game_id)
    headers = {
        "ETag": entry.etag,
        "Cache-Control": "private, no-cache",
        "Vary": "Accept-Encoding",
    }
    if entry.etag in {tag.strip() for tag in request.headers.get("If-None-Match", "").split(",")}:
        return Response(status=304, headers=headers)
    if "gzip" in request.headers.get("Accept-Encoding", "").lower():
        headers["Content-Encoding"] = "gzip"
        body = entry.gzipped
    else:
        body = entry.body
    return Response(body, mimetype="application/json", headers=headers)


def _timelapse_toast(message, game_id, kind):
    """Reply to a timelapse trigger: an out-of-band toast for htmx requests,
    a redirect back to the galaxy page otherwise."""
    if request.headers.get("HX-Request"):
        return (
            '<div id="toast-slot" hx-swap-oob="innerHTML">'
            f'<div class="toast toast--{kind}" role="status">{escape(message)}</div>'
            "</div>"
        )
    return redirect(url_for("galaxy_page", game_id=game_id))


class _TimelapseFormError(Exception):
    """A user-facing validation error in the timelapse export form."""


def _positive_int(raw, default, not_a_number_message, too_small_message):
    """Parse a positive integer form field. The messages are marked with N_ and
    translated here, so each is a complete sentence."""
    if raw is None or raw == "":
        return default
    try:
        value = int(raw)
    except (TypeError, ValueError):
        raise _TimelapseFormError(_(not_a_number_message))
    if value < 1:
        raise _TimelapseFormError(_(too_small_message))
    return value


@flask_app.route("/galaxy/<game_id>/timelapse", methods=["POST"])
def galaxy_timelapse(game_id):
    """Validate the timelapse form and hand the export to the background queue.

    The export itself is long-running; it runs on a single worker thread (see
    ``timelapse_exporter.export_queue``) so the request returns immediately and
    only one export runs at a time."""
    matches = datamodel.get_known_games(game_id)
    if not matches:
        return jsonify({"error": "unknown game"}), 404
    game_id = matches[0]

    form = request.form
    start_date = form.get("start") or TIMELAPSE_DEFAULT_START
    end_date = form.get("end")
    if not end_date:
        with datamodel.get_db_session(game_id) as session:
            end_date = datamodel.days_to_date(utils.get_most_recent_date(session))

    export_gif = "export_gif" in form
    export_webp = "export_webp" in form
    export_frames = "export_frames" in form
    square_aspect_ratio = "square_aspect_ratio" in form

    try:
        step_days = _positive_int(
            form.get("step"),
            TIMELAPSE_DEFAULT_STEP,
            N_("Step size must be a whole number."),
            N_("Step size must be at least 1."),
        )
        frame_time_ms = _positive_int(
            form.get("frame_time"),
            TIMELAPSE_DEFAULT_FRAME_TIME,
            N_("Frame time must be a whole number."),
            N_("Frame time must be at least 1."),
        )
        dpi = _positive_int(
            form.get("dpi"),
            TIMELAPSE_DEFAULT_DPI,
            N_("DPI must be a whole number."),
            N_("DPI must be at least 1."),
        )
        try:
            tl_start_days = datamodel.date_to_days(start_date)
            tl_end_days = datamodel.date_to_days(end_date)
        except ValueError:
            # Translators: YYYY.MM.DD is the date format the dashboard expects (year.month.day)
            raise _TimelapseFormError(_("Invalid date(s). Use YYYY.MM.DD format."))
        if tl_start_days >= tl_end_days:
            raise _TimelapseFormError(_("Start date must be before end date."))
    except _TimelapseFormError as e:
        logger.error(f"Rejected timelapse export for {game_id}: {e}")
        return _timelapse_toast(str(e), game_id, "error")

    if not (export_gif or export_webp or export_frames):
        return _timelapse_toast(
            _("Select at least one export format (gif, webp, or frames)."),
            game_id,
            "error",
        )

    width, height = (16, 16) if square_aspect_ratio else (16, 9)
    ahead = timelapse_exporter.export_queue.submit(
        timelapse_exporter.TimelapseRequest(
            game_id=game_id,
            width=width,
            height=height,
            dpi=dpi,
            start_date=tl_start_days,
            end_date=tl_end_days,
            step_days=step_days,
            tl_duration=frame_time_ms,
            export_gif=export_gif,
            export_webp=export_webp,
            export_frames=export_frames,
        )
    )
    logger.info(f"Queued timelapse export for {game_id} ({ahead} ahead in queue)")

    if ahead:
        # Translators: %(num)s is the number of exports ahead of this one in the queue
        message = _(
            "Timelapse export queued (%(num)s already in progress). It will run in the background; check your output folder when done.",
            num=ahead,
        )
    else:
        message = _(
            "Timelapse export started in the background. Check your output folder when it finishes."
        )
    return _timelapse_toast(message, game_id, "success")
