"""Shape A / optimized-Python spike over HTTP: a Flask app (werkzeug dev server, like the app's
default) serving the same endpoints as spike_server, computed by spike_py (?impl=py) or by the
Rust extension via PyO3 (?impl=rs). Compact graph JSON is cached per DB mtime unless ?nocache.

usage: python serve_flask_spike.py <db dir> <fixtures dir> <plotly.min.js> <port> [pylib dir]
"""
import json
import os
import sys
import threading

import flask

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
if len(sys.argv) > 5:
    sys.path.insert(0, sys.argv[5])
import spike_py  # noqa

DB_DIR, FX, PLOTLY, PORT = sys.argv[1], sys.argv[2], sys.argv[3], int(sys.argv[4])
TYPES = json.load(open(f"{FX}/types.json"))
PAGE = open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "src", "graphs_page.html")).read()
app = flask.Flask(__name__)
_lock = threading.Lock()
_state = {}
_cache = {}


def _db(game):
    if "/" in game or ".." in game:
        flask.abort(404)
    return f"{DB_DIR}/{game}.db"


def _impl(game, which):
    key = (game, which)
    if key not in _state:
        if which == "rs":
            import serve_spike
            _state[key] = serve_spike.Spike(_db(game), f"{FX}/mapping.json", f"{FX}/templates.json")
        else:
            _state[key] = (spike_py.open_db(_db(game)), spike_py.Renderer(f"{FX}/mapping.json"),
                           spike_py.Templates(f"{FX}/templates.json"))
    return _state[key]


def _mtime(game):
    p = _db(game)
    return max(os.path.getmtime(p), os.path.getmtime(p + "-wal") if os.path.exists(p + "-wal") else 0)


@app.route("/api/graph/<game>")
def graph_api(game):
    which = flask.request.args.get("impl", "py")
    res = int(flask.request.args.get("res", 500))
    mtime = _mtime(game)
    etag = f"{mtime}-{res}-{which}"
    if flask.request.if_none_match.contains(etag):
        return flask.Response(status=304, headers={"ETag": f'"{etag}"'})
    with _lock:
        hit = _cache.get((game, res, which))
        if hit is None or hit[0] != mtime or "nocache" in flask.request.args:
            impl = _impl(game, which)
            body = impl.graph_json(res) if which == "rs" else spike_py.graph_json(impl[0], impl[1], res)
            hit = _cache[(game, res, which)] = (mtime, body)
    return flask.Response(hit[1], mimetype="application/json", headers={"ETag": f'"{etag}"'})


@app.route("/api/ledger/<game>")
def ledger_api(game):
    a = flask.request.args
    which = a.get("impl", "py")
    types = TYPES["everything"] if a.get("level") == "everything" else TYPES["notable"]
    mode = a.get("mode", "page")
    year = int(a["year"]) if "year" in a else None
    with _lock:
        impl = _impl(game, which)
        if which == "rs":
            return impl.ledger_html(game, types, mode, year)
        return spike_py.ledger_html(impl[0], impl[1], impl[2], game, types, mode, year)


@app.route("/spike/graphs/<game>")
def graphs_page(game):
    impl = flask.request.args.get("impl", "py")
    return PAGE.replace("fetch(`/api/graph/${game}`)", f"fetch(`/api/graph/${{game}}?impl={impl}`)")


@app.route("/static/plotly.min.js")
def plotly():
    return flask.send_file(PLOTLY, max_age=86400)


if __name__ == "__main__":
    app.run(host="127.0.0.1", port=PORT, threaded=True)
