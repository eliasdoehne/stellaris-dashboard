"""The import page: bulk-import the existing save files of a game in the background."""

import logging

from flask import render_template, request, redirect

from stellarisdashboard import bulk_import, config, import_worker, save_backup
from stellarisdashboard.dashboard_app import flask_app, settings
from stellarisdashboard.dashboard_app.activity_page import format_bytes, format_when
from stellarisdashboard.i18n import gettext as _
from stellarisdashboard.parsing import save_copies

logger = logging.getLogger(__name__)


def _started_response(error: str):
    response = flask_app.make_response(_status_fragment(error))
    if not error:
        # makes the failed saves list start polling, so it follows the job
        response.headers["HX-Trigger"] = "reprocess-started"
    return response


def _failed_saves_fragment():
    return render_template(
        "import_failed_saves.html",
        copies=save_copies.list_kept_copies(),
        job=bulk_import.get_current_job(),
    )


def _status_fragment(error: str = ""):
    return render_template(
        "import_status.html", job=bulk_import.get_current_job(), error=error
    )


def _backup_fragment():
    backups = [b for game_backups in save_backup.list_backups().values() for b in game_backups]
    return render_template(
        "import_backup.html",
        enabled=config.CONFIG.backup_saves,
        folder=save_backup.backup_path(),
        interval=settings.backup_interval_labels()[config.CONFIG.backup_interval],
        num_backups=len(backups),
        total_size=format_bytes(sum(b.size for b in backups)),
        status=save_backup.STATUS,
        last_time=format_when(save_backup.STATUS.last_time),
    )


@flask_app.route("/import/")
@flask_app.route("/import")
def import_page():
    return render_template(
        "import_page.html",
        save_path=config.CONFIG.save_file_path,
        games=bulk_import.list_save_games(),
        job=bulk_import.get_current_job(),
        error="",
        failed_saves=_failed_saves_fragment(),
        backup=_backup_fragment(),
        format_bytes=format_bytes,
    )


@flask_app.route("/import/plan/<game_id>")
def import_plan(game_id):
    try:
        plan = bulk_import.get_import_plan(game_id)
    except bulk_import.ImportRefused as e:
        return render_template("import_plan.html", plan=None, error=str(e))
    return render_template(
        "import_plan.html",
        plan=plan,
        error="",
        skip_saves=config.CONFIG.skip_saves,
        thin_out=_thin_out_fragment(game_id),
    )


def _thin_out_fragment(game_id: str, interval: str = "", error: str = "", deleted: str = ""):
    """The part of the import plan about deleting backups; empty if the game has none."""
    if interval not in config.BACKUP_INTERVAL_MONTHS or interval == "all":
        # nothing chosen yet
        interval = ""
    plan = save_backup.plan_thin_out(game_id, interval)
    return render_template(
        "import_thin_out.html",
        plan=plan,
        total_size=format_bytes(sum(b.size for b in save_backup.list_game_backups(game_id))),
        size=format_bytes(plan.size),
        intervals={k: v for k, v in settings.backup_interval_labels().items() if k != "all"},
        selected=interval or (config.CONFIG.backup_interval if config.CONFIG.backup_interval != "all" else "year"),
        error=error,
        deleted=deleted,
    )


@flask_app.route("/import/start", methods=["POST"])
def start_import():
    error = ""
    try:
        bulk_import.start_import(request.form.get("game_id", ""))
    except bulk_import.ImportRefused as e:
        error = str(e)
    if request.headers.get("HX-Request"):
        return _started_response(error)
    return redirect("/import/")


@flask_app.route("/import/rebuild", methods=["POST"])
def start_rebuild():
    error = ""
    try:
        bulk_import.start_rebuild(request.form.get("game_id", ""))
    except bulk_import.ImportRefused as e:
        error = str(e)
    if request.headers.get("HX-Request"):
        return _started_response(error)
    return redirect("/import/")


@flask_app.route("/import/backup")
def import_backup():
    return _backup_fragment()


@flask_app.route("/import/backup/turn-on", methods=["POST"])
def turn_on_backup():
    config.CONFIG.apply_dict({"backup_saves": True})
    config.CONFIG.write_to_file()
    if request.headers.get("HX-Request"):
        return _backup_fragment()
    return redirect("/import/")


@flask_app.route("/import/thin-out/<game_id>", methods=["GET", "POST"])
def thin_out_backups(game_id):
    interval = request.values.get("interval", "")
    if request.method == "GET":
        return _thin_out_fragment(game_id, interval)
    worker = import_worker.current_import_worker()
    if worker is not None and worker.num_waiting:
        return _thin_out_fragment(
            game_id, interval, error=_("Saves are being imported. Try again when this is finished.")
        )
    num_confirmed = request.form.get("num", -1, type=int)
    try:
        plan = save_backup.thin_out(game_id, interval, num_confirmed)
    except OSError as e:
        return _thin_out_fragment(game_id, interval, error=str(e))
    if len(plan.to_delete) != num_confirmed:
        return _thin_out_fragment(game_id, interval, error=_("The backups changed meanwhile. Check the number again."))
    return _thin_out_fragment(game_id, deleted=format_bytes(plan.size))


@flask_app.route("/import/cancel", methods=["POST"])
def cancel_import():
    bulk_import.cancel_import()
    if request.headers.get("HX-Request"):
        return _status_fragment()
    return redirect("/import/")


@flask_app.route("/import/status")
def import_status():
    return _status_fragment()


@flask_app.route("/import/failed")
def import_failed_saves():
    return _failed_saves_fragment()


@flask_app.route("/import/reprocess", methods=["POST"])
def start_reprocess():
    error = ""
    try:
        bulk_import.start_reprocess(request.form.get("game_id") or None)
    except bulk_import.ImportRefused as e:
        error = str(e)
    if request.headers.get("HX-Request"):
        return _started_response(error)
    return redirect("/import/")
