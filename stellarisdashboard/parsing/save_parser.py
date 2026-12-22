import logging
import os
import pathlib
import time
import zipfile
from typing import Dict, List, NamedTuple, Optional, Set, Tuple

from stellarisdashboard import config

logger = logging.getLogger(__name__)

# A save that is unreadable and unchanged for this long is not being written any more, but corrupt.
UNREADABLE_SECONDS = 10
# A folder modified this recently may change again without a new modification time. The coarsest
# timestamps are those of FAT, 2 seconds.
FOLDER_MTIME_GRANULARITY_SECONDS = 3
# Seconds between scans of all folders, for file systems that do not update the time of a folder.
FULL_SCAN_INTERVAL = 30

_Version = Tuple[int, int]  # modification time in ns, size


class _Folder(NamedTuple):
    mtime_ns: Optional[int]  # None if the folder must be listed again
    subfolders: List[pathlib.Path]


class SavePathMonitor:
    """
    Finds the save files in the save path that are new since the last call, which are all of them
    the first time.

    After the first time, a save that the game is still writing is held back until it is complete.
    """

    def __init__(self, save_parent_dir, game_name_prefix: str = ""):
        # names of the processed saves by folder
        self.processed_saves: Dict[pathlib.Path, Set[str]] = {}
        self.num_encountered_saves: int = 0
        self.save_parent_dir = pathlib.Path(save_parent_dir)
        self.game_name_prefix = game_name_prefix
        # Saves to look at on every call: ironman.sav files, which the game overwrites, and saves
        # that are incomplete or were reported as corrupt. The others are in processed_saves.
        self._open_saves: Set[pathlib.Path] = set()
        # versions of the open saves last reported
        self._reported_versions: Dict[pathlib.Path, _Version] = {}
        # versions of incomplete saves, and since when (time.monotonic) they are unchanged
        self._incomplete_saves: Dict[pathlib.Path, Tuple[_Version, float]] = {}
        self._folders: Dict[pathlib.Path, _Folder] = {}
        self._last_full_scan: Optional[float] = None  # time.monotonic

    def get_new_savefiles(self) -> List[pathlib.Path]:
        """Get a list of all new save files, filtered by the skip_saves setting."""
        return self.apply_save_filters(self._valid_save_files())

    def apply_save_filters(self, save_files: List[pathlib.Path]) -> List[pathlib.Path]:
        """Apply the skip_saves setting to the given save files."""
        return self._apply_skip_savefiles_filter(save_files)

    def _apply_skip_savefiles_filter(
        self, new_files: List[pathlib.Path]
    ) -> List[pathlib.Path]:
        if not new_files or config.CONFIG.skip_saves == 0:
            return new_files
        new_files_str = ", ".join(f.stem for f in new_files[:10])
        logger.info(f"Found {len(new_files)} new files: {new_files_str}...")
        filtered_files = []
        for f in new_files:
            self.num_encountered_saves += 1
            if self.num_encountered_saves % (1 + config.CONFIG.skip_saves) == 0:
                filtered_files.append(f)
        logger.info(
            f"Reduced to {len(filtered_files)} files due to skip_saves={config.CONFIG.skip_saves}..."
        )
        return filtered_files

    def mark_all_existing_saves_processed(self) -> None:
        """
        Ensure that existing files are not re-parsed, except a save that is just being written: it
        is reported when it is complete. Only saves modified in the last seconds are opened.
        """
        now = time.time()
        for save_file in self._find_candidates():
            version = self._get_version(save_file)
            if version is None:
                continue
            is_recent = now - version[0] / 1e9 < UNREADABLE_SECONDS
            if not is_recent or zipfile.is_zipfile(save_file):
                self._mark_reported(save_file, version)

    def _valid_save_files(self) -> List[pathlib.Path]:
        """
        The save files that are new since the last call, sorted. Each file returned counts as seen
        from now on, whether or not the skip_saves filter keeps it.

        Every save has a name of its own and is new until it is in processed_saves, whatever its
        timestamp. Only open saves are told apart by their version (modification time and size).
        """
        is_first_scan = self._last_full_scan is None
        new_files = []
        for save_file in self._find_candidates():
            version = self._get_version(save_file)
            if version is None or self._reported_versions.get(save_file) == version:
                continue
            # the end of a zip file is written last, so it is only found in a complete save
            if is_first_scan or zipfile.is_zipfile(save_file):
                self._mark_reported(save_file, version)
            elif self._stays_unreadable(save_file, version):
                self._mark_reported(save_file, version, is_corrupt=True)
            else:
                continue
            new_files.append(save_file)
        return sorted(new_files)

    def _find_candidates(self) -> List[pathlib.Path]:
        """The open saves, including those not seen before."""
        self._open_saves.update(self._list_changed_folders())
        return list(self._open_saves)

    def _get_version(self, save_file: pathlib.Path) -> Optional[_Version]:
        try:
            stat = save_file.stat()
        except FileNotFoundError:
            # if it comes back, its folder has changed
            self._open_saves.discard(save_file)
            self._incomplete_saves.pop(save_file, None)
            return None
        except OSError:
            return None  # locked; look again next time
        return stat.st_mtime_ns, stat.st_size

    def _mark_reported(self, save_file: pathlib.Path, version: _Version, is_corrupt: bool = False) -> None:
        self._incomplete_saves.pop(save_file, None)
        if is_corrupt or save_file.stem == "ironman":
            self._reported_versions[save_file] = version
        else:
            self._reported_versions.pop(save_file, None)
            self._open_saves.discard(save_file)
            self.processed_saves.setdefault(save_file.parent, set()).add(save_file.name)

    def _stays_unreadable(self, save_file: pathlib.Path, version: _Version) -> bool:
        now = time.monotonic()
        last_version, unchanged_since = self._incomplete_saves.get(save_file, (None, now))
        if last_version != version:
            self._incomplete_saves[save_file] = (version, now)
            return False
        return now - unchanged_since >= UNREADABLE_SECONDS

    def _list_changed_folders(self) -> List[pathlib.Path]:
        """
        The unprocessed saves in all folders that may have changed since they were last listed.
        Creating, renaming or deleting a file changes the modification time of its folder, but
        overwriting it does not.
        """
        if self._last_full_scan is None or time.monotonic() - self._last_full_scan >= FULL_SCAN_INTERVAL:
            self._last_full_scan = time.monotonic()
            self._folders.clear()
        # A folder modified after this could get another file without a new modification time.
        trusted_before_ns = time.time_ns() - FOLDER_MTIME_GRANULARITY_SECONDS * 10**9
        saves = []
        folders = {}  # leaves out folders that are gone
        remaining = [self.save_parent_dir]
        while remaining:
            path = remaining.pop()
            try:
                mtime_ns = path.stat().st_mtime_ns
                folder = self._folders.get(path)
                if folder is None or folder.mtime_ns != mtime_ns:
                    subfolders, folder_saves = self._list_folder(path)
                    saves += folder_saves
                    folder = _Folder(mtime_ns if mtime_ns < trusted_before_ns else None, subfolders)
            except OSError:
                continue  # gone, locked or not there yet; look again next time
            folders[path] = folder
            remaining += folder.subfolders
        self._folders = folders
        return saves

    def _list_folder(self, path: pathlib.Path) -> Tuple[List[pathlib.Path], List[pathlib.Path]]:
        """
        The subfolders and the unprocessed saves in the folder. Like glob("**"), this does not follow
        links to folders.
        """
        subfolders, saves = [], []
        processed = self.processed_saves.get(path, ())
        is_wanted = path.stem.startswith(self.game_name_prefix)
        with os.scandir(path) as entries:
            for entry in entries:
                if entry.is_dir(follow_symlinks=False):
                    subfolders.append(path / entry.name)
                elif is_wanted and entry.name not in processed and os.path.normcase(entry.name).endswith(".sav"):
                    saves.append(path / entry.name)
        return subfolders, saves
