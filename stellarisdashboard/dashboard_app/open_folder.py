"""Opens a folder in the file manager. A page cannot do that: browsers do not follow links to files."""

import ipaddress
import os
import pathlib
import shutil
import subprocess
import sys
from typing import List, Optional

import flask


def _command() -> Optional[List[str]]:
    """The program that opens a folder, None if there is none (as on a server without a desktop)."""
    if sys.platform == "darwin":
        return ["open"]
    if (os.environ.get("DISPLAY") or os.environ.get("WAYLAND_DISPLAY")) and (program := shutil.which("xdg-open")):
        return [program]
    return None


def is_possible() -> bool:
    """Whether the browser of the current request runs on this computer, which has a file manager."""
    try:
        is_local = ipaddress.ip_address(flask.request.remote_addr or "").is_loopback
    except ValueError:
        is_local = False
    if not is_local or "X-Forwarded-For" in flask.request.headers:
        return False
    return sys.platform == "win32" or _command() is not None


def open_folder(folder: pathlib.Path) -> None:
    """:raises OSError: if the file manager cannot be started."""
    if sys.platform == "win32":
        os.startfile(folder.absolute())
        return
    env = dict(os.environ)
    if getattr(sys, "frozen", False):  # PyInstaller's libraries are not for other programs
        original = env.pop("LD_LIBRARY_PATH_ORIG", None)
        env.pop("LD_LIBRARY_PATH", None)
        if original is not None:
            env["LD_LIBRARY_PATH"] = original
    quiet = subprocess.DEVNULL
    subprocess.Popen(
        [*_command(), str(folder.absolute())], env=env, stdin=quiet, stdout=quiet, stderr=quiet, start_new_session=True
    )
