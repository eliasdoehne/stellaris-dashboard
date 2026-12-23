# The import worker process

The dashboard runs on the player's PC next to the game. Importing a save keeps a CPU core busy for a
few hundred milliseconds, and a crash of the native importer ends its process. So saves are imported in
a separate worker process: `stellarisdashboard/import_worker.py`.

```
dashboard process                                worker process
  save watcher (cli.f_monitor_saves)
  import page (bulk_import.ImportJob)  --paths-->  rust_parser.CampaignImporter: parse, import
  ImportWorker: queue per game
  Activity page (activity.STORE)      <-results-   an ImportResult per save
  logging (stdout, log.txt)           <--logs---   QueueHandler
```

The save watcher, the import page (bulk import and reprocessing) and the CLI commands `parse-saves` and
`reprocess-failed-saves` all use the same path: `ImportWorker.submit(save_file, game_id, source)`
returns a future of an `ImportResult`.

## Finding new saves

The save watcher polls the save folder twice a second while the game runs, with
`save_parser.SavePathMonitor`:

- It only lists folders whose modification time changed, or is so recent that another file may not
  change it. All folders are listed every 30 seconds, for file systems that do not update these times.
  `ironman.sav` is overwritten in place, so its time and size are checked on every poll.
- A new save is imported once the end of the zip file is there, which the game writes last. A save that
  stays unreadable and unchanged for 10 seconds is submitted anyway, so that a corrupt save is reported
  as failed. It gets another chance if it changes.
- Saves that exist when the dashboard starts are left to the import page, except one that is just being
  written.

The saves are copied to the backup folder independently of this, see [save-backups.md](save-backups.md).

`parse-saves` takes all saves of a single scan, without these checks.

## Order and chunks

- There is **one worker process**, so a database never has two writers.
- Saves of a game are imported in the order in which they were submitted. The worker gets up to
  `CHUNK_SIZE` (8) waiting saves of a game at a time. The importer reads them with `threads` threads and
  writes them in one transaction. A save that arrives alone is a chunk of one, and uses one thread.
- New saves of the watcher go before the waiting saves of another game, so they wait for one chunk at
  most (about a second) while a bulk import runs. New saves of the game being imported are queued after
  the others.
- Each save has a savepoint: if one fails, nothing of it is stored and the others are kept. Its file is
  copied to `failed_saves` with the error (`save_copies.keep_failed_save`).
- Saves whose date is already in the database are recognized by their small `meta` file and skipped
  without reading the rest, unless they are imported again to replace the stored data.
- The importer of the last game stays open. It keeps the state of the campaign in memory, so the next
  save does not need to read it from the database. Settings are sent with each chunk; the importer is
  opened again if the database file or the game information it uses changes.

Eight saves per chunk are a compromise, measured with `tools/perf/bench.py` on saves from the
[test corpus](test-corpus.md): chunks are about three times as fast as single saves, larger ones hardly
faster but slower to cancel.

## When something goes wrong

- If the worker dies (a crash, the out-of-memory killer), a new one is started and imports the saves
  of the chunk one by one, so only the save that is to blame is reported as failed.
- The worker exits when the dashboard process is gone, also if it was killed. `shutdown()` lets the
  running chunk finish for up to a timeout and then terminates the worker. Saves that were not imported
  fail with `ImportWorkerError`; nothing is recorded for them, and they are found again later.
- A worker terminated while it sends a log record leaves the write lock of the log queue taken for
  good. Both sides therefore call `cancel_join_thread()` on the queue, so that neither waits at its exit
  for records that can no longer be sent.

## After an import

`import_worker.after_import(result, source)` runs in the dashboard process for every save. It drops
cached data of the game and records the result for the Activity page. What happens in a session is kept
in memory (`activity.STORE`, `activity.LOG`); `ImportWorker.snapshot()` tells the page what is queued. The
worker's log handler adds the game to each record, so that the page can show the messages of a game.

`activity_history.py` also writes the imports and the messages about a game to one database for all games,
`activity.db` in the output folder, from which the page of a game reads the earlier sessions. Only the
dashboard process writes to it, in a thread. The databases of the games are not used for this: the importer
keeps the state of the campaign in memory, and would have to read it again after anyone else wrote to them.

## Start methods and PyInstaller

The platform's default start method is used (forkserver on Linux, spawn on Windows and macOS); the
tests also run the worker with spawn. `__main__.py` calls `multiprocessing.freeze_support()` before its
heavy imports. The worker must not import the web server (flask, waitress), SQLAlchemy, `cli` or
`bulk_import`; a test checks that.
