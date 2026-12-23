"""
This file defines the command line interface for the Stellaris dashboard, and contains the functions
for the top-level functionality of each dashboard feature.

The CLI functions which are annotated with click decorators are only thin wrappers that call the
corresponding function defined immediately below. This allows reusing the code in __main__.py.
"""

import concurrent.futures
import logging
import multiprocessing as mp
import threading

import click

from stellarisdashboard import activity, activity_history, bulk_import, config, import_worker, save_backup
from stellarisdashboard.parsing import save_copies, save_parser

logger = logging.getLogger(__name__)

# These messages are shown by the CLI
save_path_help_string = (
    "The path where the Stellaris save files are stored. "
    "This should be the path to the folder containing the save folders for each game."
)
game_name_help_string = (
    "An identifier of the game that you want to visualize. It matches prefixes, such that "
    '"--game-name uni" matches the game id "unitednationsofearth_-15512622", '
    'but not "lokkenmechanists_1256936305"'
)
# seconds between checks for new save files
POLLING_INTERVAL = 0.5

threads_help_string = "The number of CPU cores used to read saves."


@click.group()
def cli():
    """Use COMMAND --help for more info on each command."""
    activity_history.start()


@cli.command()
@click.option("--save-path", type=click.Path(exists=True, file_okay=False))
def monitor_saves(save_path):
    """
    Watch for new or modified files and import them into DB.
    """
    f_monitor_saves(save_path=save_path)


def f_monitor_saves(save_path=None, stop_event: threading.Event = None):
    """
    Monitor the save path for new files, and have the import worker process import them. Also back them
    up, if that is turned on.

    :param save_path: Override for the path defined in the config.CONFIG object.
    :param stop_event: Signals that the program is shutting down.
    :return:
    """
    if save_path is None:
        save_path = config.CONFIG.save_file_path
    if stop_event is None:
        stop_event = threading.Event()
    save_reader = save_parser.SavePathMonitor(save_path)
    save_reader.mark_all_existing_saves_processed()
    activity.STORE.watcher_started(save_path)
    worker = import_worker.get_import_worker()
    stop_backups = threading.Event()
    threading.Thread(
        target=save_backup.run_backup_loop, args=(save_path, stop_backups), name="save-backup", daemon=True
    ).start()
    waiting = False
    try:
        while not stop_event.is_set():
            new_saves = save_reader.get_new_savefiles()
            activity.STORE.watcher_scanned(len(new_saves), save_reader.save_parent_dir.is_dir())
            for save_file in new_saves:
                if bulk_import.rebuild_if_outdated(save_file):
                    continue
                worker.submit(save_file, save_file.parent.name, activity.SOURCE_WATCHER).add_done_callback(_log_result)
                waiting = False
                if worker.num_waiting > 1:
                    logger.info(f"{worker.num_waiting} saves waiting to be imported")
            if not waiting and not worker.num_waiting:
                waiting = True
                logger.info(f"Waiting for new saves in {config.CONFIG.save_file_path}")
            stop_event.wait(POLLING_INTERVAL)
    finally:
        stop_backups.set()
        activity.STORE.watcher_stopped()
        import_worker.shutdown_import_worker(timeout=5)


def _log_result(future: "concurrent.futures.Future[import_worker.ImportResult]") -> None:
    try:
        result = future.result()
    except import_worker.ImportWorkerError as e:
        logger.warning(str(e))
        return
    save = f"{result.save_file.name} of {result.game_id} ({result.game_date})"
    extra = activity.game_extra(result.game_id)
    if result.imported:
        logger.info(f"Imported {save}", extra=extra)
        logger.debug(
            f"Timings of {result.save_file.name}: parse {result.parse_seconds:.1f} s, import {result.import_seconds:.1f} s",
            extra=extra,
        )
    elif result.error is None:
        logger.info(f"Did not import {save}, it is already imported", extra=extra)
    # the worker logs the errors


@cli.command()
@click.option("--threads", type=click.INT, help=threads_help_string)
@click.option(
    "--save-path",
    type=click.Path(exists=True, file_okay=False),
    help=save_path_help_string,
)
@click.option("--game-name", type=click.STRING, help=game_name_help_string, default="")
def parse_saves(threads, save_path, game_name):
    """
    Batch parser to import all saved game files to DB.
    """
    f_parse_saves(threads, save_path, game_name_prefix=game_name)


def f_parse_saves(threads=None, save_path=None, game_name_prefix="") -> None:
    """
    Import all saves of the games matching game_name_prefix, except those already imported.

    :param threads: Overrides the threads setting.
    """
    monitor = save_parser.SavePathMonitor(save_path or config.CONFIG.save_file_path, game_name_prefix)
    _import_and_wait(monitor.get_new_savefiles(), activity.SOURCE_IMPORT, threads)


@cli.command()
@click.option("--threads", type=click.INT, help=threads_help_string)
@click.option("--game-name", type=click.STRING, help=game_name_help_string, default="")
def reprocess_failed_saves(threads, game_name):
    """
    Import the kept copies of failed saves again, e.g. after updating the dashboard.
    """
    f_reprocess_failed_saves(threads, game_name_prefix=game_name)


def f_reprocess_failed_saves(threads=None, game_name_prefix="") -> None:
    """
    Import the kept copies of failed saves again. Gamestates of the same date are replaced,
    copies that import cleanly are deleted, and the records of the others are updated.
    """
    copies = [c.path for c in save_copies.list_kept_copies() if c.game_id.startswith(game_name_prefix)]
    if not copies:
        logger.info(f"No failed saves to reprocess in {save_copies.failed_saves_path()}")
    _import_and_wait(copies, activity.SOURCE_REPROCESS, threads, replace_existing=True)


def _import_and_wait(save_files, source, threads=None, replace_existing=False) -> None:
    if threads is not None:
        # since this is usually used when the game is not running, let the user override the setting
        config.CONFIG.threads = threads
    worker = import_worker.get_import_worker()
    futures = [worker.submit(f, f.parent.name, source, replace_existing) for f in save_files]
    for future in futures:
        future.add_done_callback(_log_result)
    concurrent.futures.wait(futures)
    import_worker.shutdown_import_worker()


if __name__ == "__main__":
    mp.freeze_support()
    cli()
