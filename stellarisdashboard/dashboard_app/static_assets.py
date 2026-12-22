"""Static assets: content-hashed immutable URLs and the shared script/stylesheet bundles.

The shell template (layout.html) loads the same scripts and stylesheets on every page. They are
concatenated once at startup into ``app.js`` and ``app.css`` (in memory, in the template's order) and
every asset is served under ``/assets/v/<content hash>/<name>`` with a year-long immutable
``Cache-Control``, so a page load costs one request per bundle instead of one revalidation per file.
The templates call ``asset_url(name)``. The unversioned ``/assets/<name>`` paths keep working
(with ETag revalidation) for bookmarks and old pages. Nothing here compresses: the server and the
browser share a machine, so compression would only cost CPU.
"""

import hashlib
import mimetypes
import pathlib
import threading
from typing import Dict, List

import flask

from stellarisdashboard.dashboard_app import flask_app

IMMUTABLE = "public, max-age=31536000, immutable"
HASH_LENGTH = 12

# The bundles replace the <link>/<script> tags layout.html used to carry, in the same order.
# Concatenating is safe for these scripts: they are deferred, none reads document.currentScript,
# and htmx is first so the other scripts find it (as before). Page specific files
# (graphs.js, webm.js, galaxy_map.js/css, vendor/*) are not bundled.
BUNDLES: Dict[str, List[str]] = {
    "app.css": ["theme.css", "style.css", "ledger.css", "overview.css", "preview.css", "activity.css"],
    "app.js": [
        "htmx.min.js",
        "logic.js",
        "live.js",
        "shell.js",
        "search.js",
        "ledger.js",
        "overview.js",
        "preview.js",
        "settings.js",
        "activity.js",
    ],
}

_lock = threading.Lock()
_bundles: Dict[str, bytes] = {}
_hashes: Dict[str, str] = {}


def _content_hash(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()[:HASH_LENGTH]


def _asset_dir() -> pathlib.Path:
    return pathlib.Path(flask_app.static_folder)


def _concatenate(names: List[str]) -> bytes:
    parts = []
    for name in names:
        data = (_asset_dir() / name).read_bytes()
        # a file that does not end in a newline must not run into the next one
        parts.append(data if data.endswith(b"\n") else data + b"\n")
    return b"".join(parts)


def build() -> None:
    """(Re)compute the bundles and the content hash of every asset file."""
    root = _asset_dir()
    bundles = {name: _concatenate(parts) for name, parts in BUNDLES.items()}
    hashes = {name: _content_hash(data) for name, data in bundles.items()}
    for path in root.rglob("*"):
        if path.is_file():
            name = path.relative_to(root).as_posix()
            if name not in hashes:
                hashes[name] = _content_hash(path.read_bytes())
    with _lock:
        _bundles.clear()
        _bundles.update(bundles)
        _hashes.clear()
        _hashes.update(hashes)


def _ensure_built() -> None:
    if not _hashes:
        build()


def asset_url(name: str) -> str:
    """The immutable URL of an asset (or bundle); an unknown name falls back to the unversioned URL."""
    _ensure_built()
    digest = _hashes.get(name)
    if digest is None:
        return flask.url_for("static", filename=name)
    return flask.url_for("versioned_asset", digest=digest, filename=name)


def _bundle_response(name: str, immutable: bool) -> flask.Response:
    data = _bundles[name]
    response = flask.Response(data, mimetype=mimetypes.guess_type(name)[0] or "application/octet-stream")
    response.set_etag(_hashes[name])
    response.headers["Cache-Control"] = IMMUTABLE if immutable else "no-cache"
    return response.make_conditional(flask.request)


def _file_response(filename: str, immutable: bool) -> flask.Response:
    response = flask.send_from_directory(flask_app.static_folder, filename, max_age=None)
    response.headers["Cache-Control"] = IMMUTABLE if immutable else "no-cache"
    return response


@flask_app.route("/assets/v/<digest>/<path:filename>")
def versioned_asset(digest: str, filename: str):
    _ensure_built()
    if _hashes.get(filename) != digest:
        flask.abort(404)
    if filename in _bundles:
        return _bundle_response(filename, immutable=True)
    return _file_response(filename, immutable=True)


def _unversioned_bundle(name: str):
    _ensure_built()
    return _bundle_response(name, immutable=False)


for _bundle_name in BUNDLES:
    flask_app.add_url_rule(
        f"/assets/{_bundle_name}",
        endpoint=f"unversioned_{_bundle_name.replace('.', '_')}",
        view_func=(lambda name=_bundle_name: _unversioned_bundle(name)),
    )

flask_app.jinja_env.globals["asset_url"] = asset_url

# hash everything once at startup rather than on the first request
build()
