"""Baseline profile of the current Python serving layer (graphs + ledger), cold and warm.

usage: STELLARIS_DASHBOARD_CONFIG=<dir>/config.yml python bench_current.py <what> [--profile]
Reports wall time, time inside sqlite3 cursor calls, and a cProfile tottime split by package.
"""
import cProfile
import collections
import json
import os
import pstats
import sqlite3
import sys
import time

import sqlalchemy

SQL_T = [0.0]
SQL_N = [0]


class TimedCursor(sqlite3.Cursor):
    def execute(self, *a, **k):
        t = time.perf_counter()
        try:
            return super().execute(*a, **k)
        finally:
            SQL_T[0] += time.perf_counter() - t
            SQL_N[0] += 1

    def executemany(self, *a, **k):
        t = time.perf_counter()
        try:
            return super().executemany(*a, **k)
        finally:
            SQL_T[0] += time.perf_counter() - t

    def fetchall(self):
        t = time.perf_counter()
        try:
            return super().fetchall()
        finally:
            SQL_T[0] += time.perf_counter() - t

    def fetchmany(self, *a):
        t = time.perf_counter()
        try:
            return super().fetchmany(*a)
        finally:
            SQL_T[0] += time.perf_counter() - t

    def fetchone(self):
        t = time.perf_counter()
        try:
            return super().fetchone()
        finally:
            SQL_T[0] += time.perf_counter() - t


class TimedConnection(sqlite3.Connection):
    def cursor(self, factory=TimedCursor):
        return super().cursor(factory)


_orig_ce = sqlalchemy.create_engine


def _ce(*a, **k):
    k.setdefault("connect_args", {})["factory"] = TimedConnection
    return _orig_ce(*a, **k)


sqlalchemy.create_engine = _ce

from stellarisdashboard import config, datamodel  # noqa
from stellarisdashboard.dashboard_app import flask_app, graph_ledger, visualization_data  # noqa
import stellarisdashboard.dashboard_app  # noqa

CATS = [
    ("sqlite3", lambda f: "sqlite3" in f or "_sqlite" in f),
    ("sqlalchemy", lambda f: "/sqlalchemy/" in f),
    ("plotly", lambda f: "/plotly/" in f or "_plotly_utils" in f),
    ("dash", lambda f: "/dash/" in f),
    ("json", lambda f: "/json/" in f or "json" in f.lower()),
    ("jinja/flask/werkzeug", lambda f: any(x in f for x in ("/jinja2/", "/flask/", "/werkzeug/", "/markupsafe/", "<template>", "templates/"))),
    ("i18n/babel/gettext", lambda f: "gettext" in f or "/babel/" in f or "/i18n/" in f),
    ("app:visualization_data", lambda f: "visualization_data" in f),
    ("app:graph_ledger", lambda f: "graph_ledger" in f),
    ("app:datamodel", lambda f: "datamodel" in f),
    ("app:ledger(history/event_registry/...)", lambda f: "dashboard_app" in f or "game_info" in f),
    ("app:other", lambda f: "stellarisdashboard" in f),
]


def categorize(prof):
    st = pstats.Stats(prof)
    out = collections.Counter()
    for (fn, line, name), (cc, nc, tt, ct, callers) in st.stats.items():
        key = fn + ":" + name
        for cat, pred in CATS:
            if pred(key):
                out[cat] += tt
                break
        else:
            out["other:" + (fn.split("/site-packages/")[-1].split("/")[0] if "site-packages" in fn else ("builtin" if fn == "~" else fn.split("/")[-2] if "/" in fn else fn))] += tt
    return out


def measure(label, fn, profile=False):
    SQL_T[0] = 0.0
    SQL_N[0] = 0
    prof = cProfile.Profile() if profile else None
    t = time.perf_counter()
    if prof:
        prof.enable()
    r = fn()
    if prof:
        prof.disable()
    wall = time.perf_counter() - t
    res = dict(label=label, wall_ms=round(wall * 1000, 1), sql_ms=round(SQL_T[0] * 1000, 1), sql_calls=SQL_N[0])
    for line in open("/proc/self/status"):
        if line.startswith("VmRSS:"):
            res["rss_kb"] = int(line.split()[1])
        if line.startswith("VmHWM:"):
            res["hwm_kb"] = int(line.split()[1])
    if isinstance(r, (bytes, str)):
        res["bytes"] = len(r)
    if prof:
        cats = categorize(prof)
        tot = sum(cats.values())
        res["profile_pct"] = {k: round(100 * v / tot, 1) for k, v in cats.most_common(14)}
    print(json.dumps(res), flush=True)
    return r


def dash_payload(game, tab, perspective=None):
    return {
        "output": "tab-content.children",
        "outputs": {"id": "tab-content", "property": "children"},
        "inputs": [
            {"id": "url", "property": "search", "value": f"?game_name={game}&tab={tab}"},
            {"id": "dash-plot-checklist", "property": "value", "value": []},
            {"id": "country-perspective-dropdown", "property": "value", "value": perspective},
        ],
        "changedPropIds": ["url.search"],
    }


def main():
    what = sys.argv[1]
    profile = "--profile" in sys.argv
    game = os.environ.get("GAME") or datamodel.get_known_games()[0]
    client = flask_app.test_client()
    # warm-up: game text + DB migrations (as the app's own warm_up does at startup)
    stellarisdashboard.dashboard_app.warm_up()
    measure("idle after warm_up", lambda: None)
    if what == "graphs":
        tabs = list(config.CONFIG.tab_layout)
        # the Dash app needs its layout/deps served once
        client.get("/timeline/_dash-layout")
        client.get("/timeline/_dash-dependencies")

        def tab_req(tab):
            r = client.post("/timeline/_dash-update-component", json=dash_payload(game, tab))
            assert r.status_code == 200, r.status_code
            return r.data

        # cold: plot-data cache empty, first tab
        measure(f"graphs cold load+tab {tabs[0]}", lambda: tab_req(tabs[0]), profile)
        # split the cold load into the data manager load and the per-tab build
        visualization_data._CURRENT_EXECUTION_PLOT_DATA.clear()

        def load_only():
            with visualization_data.plot_data(game, None):
                pass

        measure("graphs cold PlotDataManager load only", load_only, profile)
        total = 0
        for tab in tabs:
            r = measure(f"graphs warm tab {tab}", lambda: tab_req(tab), profile)
            total += len(r)
        print(json.dumps(dict(label="graphs all tabs total bytes", bytes=total)))
        # all-tabs payload JSON parse cost (proxy for client JSON.parse is separate)
    elif what == "ledger":
        def get(url):
            r = client.get(url)
            assert r.status_code == 200, (url, r.status_code)
            return r.data

        urls = [
            f"/history/{game}",
            f"/history/{game}?level=everything",
            f"/history/{game}?level=headlines",
        ]
        for u in urls:
            measure(f"ledger cold {u}", lambda: get(u), profile)
            measure(f"ledger warm {u}", lambda: get(u), profile)
            measure(f"ledger warm2 {u}", lambda: get(u), profile)
        # a single year at the everything level, from the middle of the game
        y = 2200 + int(datamodel_last_year(game) - 2200) // 2
        u = f"/history/{game}?level=everything&part=year&year={y}"
        measure(f"ledger warm {u}", lambda: get(u), profile)
        measure(f"ledger warm2 {u}", lambda: get(u), profile)
    elif what == "pages":
        for u in [f"/", f"/overview/{game}" , f"/galaxy/{game}", f"/codex/{game}"]:
            try:
                measure(f"page {u}", lambda: client.get(u).data, profile)
                measure(f"page warm {u}", lambda: client.get(u).data, profile)
            except Exception as e:
                print(u, e)


def datamodel_last_year(game):
    from stellarisdashboard.dashboard_app import utils
    with datamodel.get_db_session(game) as s:
        return utils.get_most_recent_date(s) // 360 + 2200


if __name__ == "__main__":
    main()
