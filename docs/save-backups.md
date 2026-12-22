# Save backups

Stellaris keeps only the last few autosaves of a game. The databases have no migrations (see
`stellarisdashboard/schema.py`), so the history of a game can only be moved to a new version of the
dashboard by importing its saves again. `stellarisdashboard/save_backup.py` keeps copies of them.

## Copying

`run_backup_loop` runs in a thread next to the save watcher and looks at the save folder every 2 seconds,
if `backup_saves` is turned on. Settings apply right away. It does not depend on the import: saves are
copied even if the import is behind, skips them (`skip_saves`) or fails.

- The layout is that of the save folder: `<backup folder>/<game ID>/*.sav`. A folder made with robocopy or
  rsync can be used as well.
- All saves that have no backup are copied, also those from before the start of the dashboard.
- A save is copied once the end of the zip file is there. The copy gets its name when it is complete, and
  is discarded if the save changed meanwhile.
- A save without a date in its name (`ironman.sav`, or named by the player) gets its in-game date appended,
  because these names are used again. A newer save of the same name and date replaces the backup.
- Nothing is copied if less than 1 GB would stay free, or if the backup folder is inside of the save folder.
  The Import Saves page shows such problems.

## Sampling

With `backup_interval`, the first save of each period of the game is kept, and the newest save. The newest
one is replaced by the next save; its name is in the file `.newest` in the folder of the game. This is the only file that
is deleted without asking, so changing the setting never deletes older backups. The Import Saves page can
apply an interval to the existing backups of a game (`thin_out`), after showing what would be deleted.

## Importing the backups

`bulk_import.get_import_plan` combines the save folder and the backups, with one save per date. If there are
different saves of a date, it takes the one that was saved last. A save that is in both places is read from
the backup, because the game may delete its own file before it is imported. For the same reason, the
import worker uses the backup of a save that disappeared while it was waiting. The `skip_saves` setting does not
apply if the backups are sampled, so that they are not thinned out twice.

- **Rebuilding** (`start_rebuild`) gives the database schema version 0. The pages then ignore it, and
  the importer renames it to `<game>.db.outdated<n>` and starts a new one, like for a database of another
  version. If the job is cancelled before it starts, the version is restored.
- **After an update**, the save watcher calls `rebuild_if_outdated` before it imports a new save. If the
  database is of another version, all saves of the game are imported first, once per start of the dashboard.
