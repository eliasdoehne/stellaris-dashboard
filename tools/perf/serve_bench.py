"""Backend benchmark: latency and size of every read endpoint of the dashboard, in-process.

Usage (from the repository root):

    uv run python tools/perf/serve_bench.py [--output-dir output] [--game PREFIX] [--only SUBSTR]
        [--repeats 5] [--label NAME] [--out result.json] [--isolated-cold]
    uv run python tools/perf/serve_bench.py --compare before.json after.json [--only SUBSTR]

For every game database in <output-dir>/db/ a fresh worker subprocess is started (so all in-process
caches are cold), a temporary config.yml pointing base_output_path at <output-dir> is generated (no
save monitoring, no real user directories), and the Flask test client requests every endpoint of
ENDPOINTS below, the graphs API of every tab (cold, warm, 304 revalidation, perspective of the
player; see measure_graphs_api) and, when the app still has them, the Dash callbacks (DASH_*, skipped
silently when /timeline/_dash-dependencies answers 404, so the script can measure old commits too;
--compare matches a Dash "tab-content" row of an old run with the graphs API row of the same tab), first once (COLD) and then --repeats times
(WARM; p50 and p95).

COLD means: the first request of that endpoint in the fresh process, after dashboard_app.warm_up()
(global game text + database migration, which the real server runs at startup; its duration is
reported separately). Endpoints run in the listed order, so a later endpoint's cold time can
profit from caches an earlier one filled (e.g. the plot data of the game, the search index). With
--isolated-cold every endpoint is cold-measured in its own fresh process (slow: one process start
per endpoint) and the sequence is only used for the warm numbers.

The route list is declarative: edit ENDPOINTS / DASH_* / the page lists below when the app changes.
Each entry is a dict:
    group  : page group the totals are computed for
    name   : label shown in the table (also the key used by --compare, with the game)
    path   : URL template; {game} and the variables of `foreach` are substituted
    method : GET (default) or POST
    foreach: optional name of a dynamic variable set (see dynamic_vars) to expand the entry over
    json   : optional request body for POST
Entries whose variables cannot be resolved for a game are skipped.

Output: a JSON file (--out) and a markdown table: endpoint | game | cold ms | warm p50 ms |
warm p95 ms | bytes, plus totals per group. Errors (status >= 400 or an exception) are listed at the
end and put in the "error" field of the JSON; they are not hidden.
"""

import argparse
import datetime
import json
import os
import pathlib
import re
try:
    import resource
except ImportError:
    resource = None  # Windows
import signal
import statistics
import subprocess
import sys
import tempfile
import time
import urllib.parse

REPO = pathlib.Path(__file__).resolve().parent.parent.parent

# --------------------------------------------------------------------------- declarative route lists

# Variables available in templates: {game}, and per `foreach`:
#   tab      : every graph tab (config tab layout + Markets)         -> {tab}
#   span     : overview spans                                        -> {span}
#   level    : ledger detail levels                                  -> {level}
#   preview  : (kind, id) of entity hover previews                   -> {kind} {id}
#   days     : first / middle / last gamestate date                  -> {days}
#   query    : ledger search queries (prefix of names, substrings)   -> {q}
#   focus    : ledger focus pages (country/war/system/planet/leader)  -> {kind} {id}
#   ledger_year: latest ledger year (for paging fragments)           -> {year} {before}
ENDPOINTS = [
    # reference: a trivially small response (static file), to read the others as degradation vs a blank page
    dict(group="blank", name="blank (tiny static file)", path="/assets/theme.css"),
    dict(group="index", name="index", path="/"),
    dict(group="overview", name="overview", path="/overview/{game}"),
    dict(group="overview", name="overview span={span}", path="/overview/{game}?span={span}", foreach="span"),
    dict(group="graphs", name="timeline shell tab={tab}", path="/timeline/?game_name={game}&tab={tab}", foreach="tab"),
    dict(group="galaxy", name="galaxy page", path="/galaxy/{game}"),
    # before the canvas rebuild: geometry + one data request per slider move; after: one map.json
    # (endpoints that answer 404 are reported as errors in the run that lacks them)
    dict(group="galaxy", name="galaxy geometry", path="/galaxy/{game}/geometry"),
    dict(group="galaxy", name="galaxy data days={days}", path="/galaxy/{game}/data?days={days}", foreach="days"),
    dict(group="galaxy", name="galaxy map.json", path="/galaxy/{game}/map.json"),
    dict(group="ledger", name="ledger page", path="/history/{game}"),
    dict(group="ledger", name="ledger level={level}", path="/history/{game}?level={level}", foreach="level"),
    dict(group="ledger", name="ledger oldest first", path="/history/{game}?order=oldest"),
    dict(group="ledger", name="ledger focus=player", path="/history/{game}?focus=player"),
    dict(group="ledger", name="ledger focus {kind}", path="/history/{game}?{kind}={id}", foreach="focus"),
    dict(group="ledger", name="ledger fragment page (htmx)",
         path="/history/{game}?part=page&before={before}", foreach="ledger_year"),
    dict(group="ledger", name="ledger fragment year (htmx)",
         path="/history/{game}?part=year&year={year}&level=everything&base=notable", foreach="ledger_year"),
    dict(group="ledger", name="entity preview {kind}", path="/history/{game}/preview/{kind}/{id}", foreach="preview"),
    # search: the q-queries come before ?warm=1, so the first query measures the index build
    dict(group="search", name="search q={q}", path="/history/{game}/search?q={q}", foreach="query"),
    dict(group="search", name="search warm", path="/history/{game}/search?warm=1"),
    dict(group="codex", name="codex", path="/codex/{game}"),
    dict(group="activity", name="activity (global)", path="/activity"),
    dict(group="activity", name="activity game", path="/activity/{game}"),
    dict(group="activity", name="activity status", path="/activity/status?game={game}"),
    dict(group="activity", name="activity imports", path="/activity/imports?game={game}"),
    dict(group="activity", name="activity log", path="/activity/log?game={game}"),
    dict(group="activity", name="activity chip", path="/activity/chip?game={game}"),
]

# Graphs API (the Jinja graphs page): GET /api/graphs/<game>/<tab>[?perspective=<country id>], per tab
# of the layout (+ market tab): cold, warm (the server-side fragment cache), the 304 revalidation
# of the browser (If-None-Match with the ETag of the response) and the view of the player country.
GRAPHS_API_URL = "/api/graphs/{game}/{tab}"
GRAPHS_API_GROUP = "graphs"

# Dash (graphs page of the code before the Jinja page; skipped when the app has no such endpoints). The callbacks are discovered from GET /timeline/_dash-dependencies and the
# initial values from GET /timeline/_dash-layout; the payload is built like dash-renderer does.
DASH_BASE = "/timeline"
DASH_LAYOUT_URL = DASH_BASE + "/_dash-layout"
DASH_DEPS_URL = DASH_BASE + "/_dash-dependencies"
DASH_UPDATE_URL = DASH_BASE + "/_dash-update-component"
DASH_PAGE_URL = DASH_BASE + "/?game_name={game}&tab={tab}"
# dash callbacks replayed per tab (all callbacks without a pattern-matching id / clientside code)
DASH_GROUP = "graphs"
# extra variants of the tab-content callback: (name, tab index into the tab list, overrides)
# overrides map "component-id.property" -> value; "<player>" is replaced by the player's country id
DASH_VARIANTS = [
    ("perspective=player", 0, {"country-perspective-dropdown.value": "<player>"}),
    ("normalized", 0, {"dash-plot-checklist.value": ["normalize_stacked_plots"]}),
]

# static files / script bundles of the pages (one row per file, measured once, game "(shared)")
ASSET_PAGES = ["/", "/overview/{game}", "/timeline/?game_name={game}", "/galaxy/{game}", "/history/{game}", "/codex/{game}"]
ASSET_PREFIXES = ("/static/", "/timeline/_dash-component-suites/", "/timeline/assets/", "/assets/")

SEARCH_EXTRA_QUERIES = ["a", "zz"]  # in addition to a prefix of the player's country name

WARMUP_NAME = "(warm_up: game text + db migration)"


# --------------------------------------------------------------------------- helpers


def proc_mem_mb():
    """(VmRSS, VmHWM) of this process in MiB, from /proc/self/status."""
    out = {}
    try:
        for line in open("/proc/self/status"):
            if line.startswith(("VmRSS:", "VmHWM:")):
                out[line.split(":")[0]] = int(line.split()[1]) / 1024
    except OSError:
        pass
    return out.get("VmRSS"), out.get("VmHWM")


def pct(values, q):
    values = sorted(values)
    if not values:
        return None
    if len(values) == 1:
        return values[0]
    pos = (len(values) - 1) * q
    lo = int(pos)
    hi = min(lo + 1, len(values) - 1)
    return values[lo] + (values[hi] - values[lo]) * (pos - lo)


def write_config(workdir: pathlib.Path, output_dir: pathlib.Path) -> pathlib.Path:
    (workdir / "saves").mkdir(parents=True, exist_ok=True)
    cfg = workdir / "config.yml"
    cfg.write_text(
        "\n".join(
            [
                f"save_file_path: {json.dumps(str(workdir / 'saves'))}",
                f"base_output_path: {json.dumps(str(output_dir))}",
                "production: true",
                "host: 127.0.0.1",
                "port: 28999",
                "open_browser: false",
                "check_version: false",
                "log_level: WARNING",
                "log_to_file: false",
                "",
            ]
        )
    )
    return cfg


def list_games(output_dir: pathlib.Path, prefix: str):
    return sorted(p.stem for p in (output_dir / "db").glob(f"{prefix}*.db"))


# --------------------------------------------------------------------------- worker (one game, fresh process)


class RequestTimeout(BaseException):  # not an Exception: the app must not swallow it
    pass


def _on_alarm(signum, frame):
    raise RequestTimeout()


class Runner:
    def __init__(self, client, repeats, timeout=120.0, emit=None):
        self.client = client
        self.repeats = repeats
        self.timeout = timeout
        self.emit = emit
        self.results = []
        self.last_etag = None  # ETag header of the latest response

    def _request(self, method, path, body, headers=None):
        t0 = time.perf_counter()
        signal.setitimer(signal.ITIMER_REAL, self.timeout)
        try:
            if method == "POST":
                resp = self.client.post(path, json=body, headers=headers)
            else:
                resp = self.client.get(path, headers=headers)
            data = resp.get_data()
            status = resp.status_code
            self.last_etag = resp.headers.get("ETag")
        except RequestTimeout:
            return (time.perf_counter() - t0) * 1000, 0, 0, f"TIMEOUT after {self.timeout:.0f} s", b""
        except MemoryError:
            return (time.perf_counter() - t0) * 1000, 0, 0, "MEMORY CAP HIT (MemoryError)", b""
        except Exception as e:  # the test client re-raises only with PROPAGATE_EXCEPTIONS
            return (time.perf_counter() - t0) * 1000, 0, 0, f"{type(e).__name__}: {e}", b""
        finally:
            signal.setitimer(signal.ITIMER_REAL, 0)
        dt = (time.perf_counter() - t0) * 1000
        err = None
        if status >= 400:
            err = f"HTTP {status}: {data[:200].decode('utf-8', 'replace')!r}"
        return dt, status, len(data), err, data

    def measure(self, group, name, game, method, path, body=None, check=None, warm=True, headers=None):
        if self.emit:
            self.emit("S", name)
        cold, status, size, err, data = self._request(method, path, body, headers)
        if err is None and check is not None:
            err = check(data)
        warms = []
        if warm and err is None:
            for _ in range(self.repeats):
                dt, st, sz, e, d = self._request(method, path, body, headers)
                if e is not None:
                    err = e
                    break
                warms.append(dt)
        rec = dict(
            group=group, name=name, game=game, method=method, path=path, status=status, bytes=size,
            cold_ms=cold, warm_ms=warms,
            p50_ms=statistics.median(warms) if warms else None,
            p95_ms=pct(warms, 0.95),
            error=err,
        )
        rec["rss_mb"], rec["hwm_mb"] = proc_mem_mb()  # server-side process memory after this endpoint
        self.results.append(rec)
        if self.emit:
            self.emit("R", rec)
        return data if err is None else None


def dynamic_vars(game):
    """Resolve the variable sets of the entries for one game, using the app's own database layer."""
    import sqlalchemy
    from stellarisdashboard import config, datamodel
    from stellarisdashboard.dashboard_app import ledger_timeline, overview, utils

    out = {}
    tabs = list(config.CONFIG.tab_layout)
    if config.MARKET_TAB not in tabs:
        tabs.append(config.MARKET_TAB)
    out["tab"] = [dict(tab=t) for t in tabs]
    out["span"] = [dict(span=k) for k, _y, _l in overview.SPANS]
    out["level"] = [dict(level=k) for k, _l, _t in ledger_timeline.LEVELS]
    player = None
    with datamodel.get_db_session(game) as session:
        dates = session.query(sqlalchemy.func.min(datamodel.GameState.date), sqlalchemy.func.max(datamodel.GameState.date)).one()
        lo, hi = dates
        mid = (lo + hi) // 2 if lo is not None else 0
        out["days"] = [dict(days=int(d)) for d in dict.fromkeys([lo or 0, mid, hi or 0])]
        year = ledger_timeline.year_of(hi or 0)
        out["ledger_year"] = [dict(year=year, before=max(year - 5, 2200))]
        names = []
        out_focus, out_preview = [], []
        for kind, (model, _label) in ledger_timeline.FOCUS_KINDS.items():
            pk = sqlalchemy.inspect(model).primary_key[0]
            q = session.query(pk)
            if kind == "country":
                row = session.query(datamodel.Country).filter(datamodel.Country.is_player == True).first()  # noqa: E712
                if row is not None:
                    player = row.country_id_in_game
                    names.append(row.rendered_name)
                    ids = [getattr(row, pk.key)]
                else:
                    ids = [r[0] for r in q.limit(1)]
            else:
                total = q.count()
                ids = [r[0] for r in q.offset(total // 2).limit(1)] if total else []
            for i in ids:
                out_focus.append(dict(kind=kind, id=i))
                out_preview.append(dict(kind=kind, id=i))
        out["focus"], out["preview"] = out_focus, out_preview
        qs = [n[:3] for n in names[:1]] + SEARCH_EXTRA_QUERIES
        out["query"] = [dict(q=q) for q in dict.fromkeys(qs) if q]
    out["_player"] = player
    return out


def expand(entry, game, dyn):
    import urllib.parse

    key = entry.get("foreach")
    sets = dyn.get(key, []) if key else [{}]
    for s in sets:
        vals = dict(game=game, **{k: (urllib.parse.quote(str(v)) if k in ("q", "tab") else v) for k, v in s.items()})
        raw = dict(game=game, **s)
        yield entry["group"], entry["name"].format(**raw), entry["path"].format(**vals)


def dash_payloads(client, game, tabs, player):
    """Build the dash-renderer requests for each tab: list of (name, payload)."""
    layout = client.get(DASH_LAYOUT_URL).get_json()
    deps = client.get(DASH_DEPS_URL).get_json()
    props = {}

    def walk(node):
        if isinstance(node, dict):
            p = node.get("props") or {}
            if isinstance(p, dict) and isinstance(p.get("id"), str):
                props[p["id"]] = p
            for v in p.values() if isinstance(p, dict) else []:
                walk(v)
            walk(node.get("children")) if "children" in node else None
        elif isinstance(node, list):
            for n in node:
                walk(n)

    walk(layout)

    def value_of(ref, search, overrides):
        cid, prop = ref["id"], ref["property"]
        if isinstance(cid, dict):
            return None
        key = f"{cid}.{prop}"
        if key in overrides:
            v = overrides[key]
            return player if v == "<player>" else v
        if key == "url.search":
            return search
        return props.get(cid, {}).get(prop)

    def build(cb, search, overrides):
        out_spec = cb["output"]
        m = re.fullmatch(r"\.\.(.*)\.\.", out_spec)
        outs = m.group(1).split("...") if m else [out_spec]
        outputs = [dict(id=o.rsplit(".", 1)[0], property=o.rsplit(".", 1)[1]) for o in outs]
        payload = dict(
            output=out_spec,
            outputs=outputs if m else outputs[0],
            inputs=[dict(ref, value=value_of(ref, search, overrides)) for ref in cb["inputs"]],
            changedPropIds=["url.search"],
        )
        if cb.get("state"):
            payload["state"] = [dict(ref, value=value_of(ref, search, overrides)) for ref in cb["state"]]
        return payload

    def usable(cb):
        if cb.get("clientside_function"):
            return False
        refs = cb["inputs"] + cb.get("state", [])
        return not any(isinstance(r["id"], dict) for r in refs) and not isinstance(cb["output"], dict)

    callbacks = [cb for cb in deps if usable(cb)]
    result = []
    for tab in tabs:
        search = f"?game_name={game}&tab={tab}"
        for cb in callbacks:
            name = f"dash {cb['output'].split('.')[0]} tab={tab}"
            result.append((name, build(cb, search, {}), cb))
    if tabs:
        search = f"?game_name={game}&tab={tabs[0]}"
        for vname, tab_i, overrides in DASH_VARIANTS:
            if overrides and any(v == "<player>" for v in overrides.values()) and player is None:
                continue
            search = f"?game_name={game}&tab={tabs[min(tab_i, len(tabs) - 1)]}"
            for cb in callbacks:
                if cb["output"].startswith("tab-content"):
                    result.append((f"dash tab-content tab={tabs[min(tab_i, len(tabs) - 1)]} {vname}", build(cb, search, overrides), cb))
    return result, len(deps) - len(callbacks)


def check_dash(data):
    try:
        j = json.loads(data)
    except Exception:
        return "response is not JSON"
    if "response" not in j:
        return f"no 'response' in dash reply: {str(j)[:200]}"
    resp = j["response"]
    # an empty / no_update result on tab-content means the game was not found
    for k, v in resp.items():
        if k.startswith("tab-content") and (v.get("children") in ([], None)):
            return "tab-content callback returned no children"
    return None


def measure_graphs_api(runner, client, game, tabs, player, wants):
    """The rows of the graphs API, per tab: cold/warm, 304 revalidation, view of the player country."""
    import urllib.parse

    for tab in tabs:
        path = GRAPHS_API_URL.format(game=game, tab=urllib.parse.quote(tab))
        name = f"graphs api tab={tab}"
        etag = None
        if wants(name):
            runner.measure(GRAPHS_API_GROUP, name, game, "GET", path, check=check_graphs_api)
            etag = runner.last_etag
        name304 = f"graphs api 304 tab={tab}"
        if wants(name304):
            if etag is None:  # the full row was not selected: fetch the tag (also warms the cache)
                runner._request("GET", path, None)
                etag = runner.last_etag
            if etag:
                runner.measure(GRAPHS_API_GROUP, name304, game, "GET", path, check=check_304,
                               headers={"If-None-Match": etag})
        if player is not None:
            namep = f"graphs api tab={tab} perspective=player"
            if wants(namep):
                runner.measure(GRAPHS_API_GROUP, namep, game, "GET", f"{path}?perspective={player}",
                               check=check_graphs_api)


def check_graphs_api(data):
    try:
        j = json.loads(data)
    except Exception:
        return "response is not JSON"
    return None if j else "empty graphs payload"


def check_304(data):
    return None if not data else "304 response has a body"


def worker_main(args):
    cfg = write_config(pathlib.Path(args.workdir), pathlib.Path(args.output_dir))
    os.environ["STELLARIS_DASHBOARD_CONFIG"] = str(cfg)
    import logging

    from stellarisdashboard import config  # noqa: F401  (initializes CONFIG)
    from stellarisdashboard.dashboard_app import flask_app  # registers the flask routes and the dash app
    import stellarisdashboard.dashboard_app as da

    logging.disable(logging.WARNING)
    flask_app.logger.setLevel(logging.ERROR)
    game = args.game
    client = flask_app.test_client()
    signal.signal(signal.SIGALRM, _on_alarm)

    def emit(kind, payload):
        print(kind + " " + json.dumps(payload), flush=True)

    runner = Runner(client, args.repeats, args.timeout, emit)
    skip = set(json.loads(args.skip)) if args.skip else set()

    t0 = time.perf_counter()
    da.warm_up()
    warmup_ms = (time.perf_counter() - t0) * 1000
    emit("W", dict(warmup_ms=warmup_ms, rss_mb=proc_mem_mb()[0], hwm_mb=proc_mem_mb()[1]))

    only = args.only or ""
    dyn = dynamic_vars(game)
    wanted = set(args.select.split("|")) if args.select else None

    def wants(name):
        if name in skip:
            return False
        if args.blank_only and not name.startswith("blank"):
            return False
        return (only in name or only in game) and (wanted is None or name in wanted)

    plan = []  # (group, name, method, path, body, check)
    for entry in ENDPOINTS:
        for group, name, path in expand(entry, game, dyn):
            plan.append((group, name, entry.get("method", "GET"), path, entry.get("json"), None))

    tabs = [d["tab"] for d in dyn["tab"]]
    dash_plan = []
    scaffolding = []
    # the Dash callbacks only exist in the old code: silently skipped when the endpoint answers 404
    if client.get(DASH_DEPS_URL).status_code != 404:
        try:
            built, skipped = dash_payloads(client, game, tabs, dyn["_player"])
            for name, payload, cb in built:
                dash_plan.append((DASH_GROUP, name, "POST", DASH_UPDATE_URL, payload, check_dash))
        except Exception as e:
            runner.results.append(dict(group=DASH_GROUP, name="dash discovery", game=game, method="GET", path=DASH_DEPS_URL,
                                       status=0, bytes=0, cold_ms=0, warm_ms=[], p50_ms=None, p95_ms=None, error=repr(e)))
        # the dash scaffolding itself, once (per tab: the shell page is in ENDPOINTS)
        scaffolding = [(DASH_GROUP, "dash _dash-layout", "GET", DASH_LAYOUT_URL, None, None),
                       (DASH_GROUP, "dash _dash-dependencies", "GET", DASH_DEPS_URL, None, None)]

    # shell pages first (so their assets are discovered), then dash scaffolding + callbacks
    for group, name, method, path, body, check in plan[: len(plan)] + scaffolding + dash_plan:
        if not wants(name):
            continue
        runner.measure(group, name, game, method, path, body, check)

    if client.get(GRAPHS_API_URL.format(game=game, tab=urllib.parse.quote(tabs[0]))).status_code != 404:
        measure_graphs_api(runner, client, game, tabs, dyn["_player"], wants)

    if not args.no_assets and not args.select:
        seen = set()
        for page in ASSET_PAGES:
            resp = client.get(page.format(game=game))
            html = resp.get_data(as_text=True)
            for url in re.findall(r'(?:src|href)="([^"]+)"', html):
                url = url.split("#")[0]
                if url.startswith(ASSET_PREFIXES) and url not in seen:
                    seen.add(url)
                    name = "asset " + url.split("?")[0]
                    if wants(name):
                        runner.measure("assets", name, "(shared)", "GET", url)

    emit("D", dict(rss_mb=proc_mem_mb()[0], hwm_mb=proc_mem_mb()[1]))


# --------------------------------------------------------------------------- driver


def limit_memory(mb):
    def _set():
        if mb and resource is not None:
            limit = mb * 1024 * 1024
            resource.setrlimit(resource.RLIMIT_AS, (limit, limit))
    return _set


def run_worker(args, game, workdir, select=None):
    """Run the worker for one game; survives crashes: a crash/kill is recorded as an error result of
    the endpoint that was running, and the worker is restarted for the remaining endpoints."""
    results, warmup, skip, mem = [], None, [], {}
    for attempt in range(40):
        cmd = [sys.executable, str(pathlib.Path(__file__).resolve()), "--worker", "--game", game,
               "--output-dir", str(args.output_dir), "--workdir", str(workdir), "--repeats", str(args.repeats),
               "--timeout", str(args.timeout)]
        if args.only:
            cmd += ["--only", args.only]
        if args.no_assets:
            cmd += ["--no-assets"]
        if args.blank:
            cmd += ["--blank-only"]
        if select:
            cmd += ["--select", select]
        if skip:
            cmd += ["--skip", json.dumps(skip)]
        env = dict(os.environ, PYTHONHASHSEED="0")
        proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=env, cwd=REPO,
                                preexec_fn=limit_memory(args.mem_limit_mb))
        current, done = None, False
        for line in proc.stdout:
            kind, _, payload = line.rstrip("\n").partition(" ")
            if kind == "W":
                w = json.loads(payload)
                if warmup is None:
                    warmup = w["warmup_ms"]
                    mem["idle_mb"] = w["rss_mb"]  # after startup + warm_up(), before the first request
            elif kind == "S":
                current = json.loads(payload)
            elif kind == "R":
                rec = json.loads(payload)
                results.append(rec)
                skip.append(rec["name"])
                current = None
            elif kind == "D":
                done = True
                d = json.loads(payload)
                mem["end_mb"] = d["rss_mb"]  # retained after all pages of the game (caches held)
        stderr = proc.stderr.read()
        rc = proc.wait()
        mem["peak_mb"] = max([mem.get("peak_mb") or 0] + [r.get("hwm_mb") or 0 for r in results])
        if done:
            return dict(game=game, warmup_ms=warmup or 0, results=results, mem=mem)
        reason = f"worker died (exit {rc}; killed by signal {-rc})" if rc < 0 else f"worker failed (exit {rc})"
        tail = stderr.strip().splitlines()[-1:] or [""]
        if current is None:
            if not results and warmup is None:
                sys.exit(f"worker for {game} could not start:\n{stderr[-3000:]}")
            current = "(worker startup)"
        print(f"# {game}: {reason} during '{current}': {tail[0][:200]}", file=sys.stderr)
        results.append(dict(group="crash", name=current, game=game, method="?", path="?", status=0, bytes=0,
                            cold_ms=None, warm_ms=[], p50_ms=None, p95_ms=None,
                            error=f"{reason}: {tail[0][:200]} (memory cap {args.mem_limit_mb} MB)"))
        skip.append(current)
    return dict(game=game, warmup_ms=warmup or 0, results=results, mem=mem)


def fmt(v, nd=1):
    return "-" if v is None else f"{v:.{nd}f}"


def table(results):
    rows = ["| endpoint | game | cold ms | warm p50 ms | warm p95 ms | bytes | RSS MiB after |", "|---|---|---:|---:|---:|---:|---:|"]
    for r in results:
        err = " **ERR**" if r.get("error") else ""
        rows.append(f"| {r['name']}{err} | {short(r['game'])} | {fmt(r['cold_ms'])} | {fmt(r['p50_ms'])} | {fmt(r['p95_ms'])} | {r['bytes']} | {fmt(r.get('rss_mb'))} |")
    return "\n".join(rows)


def short(game):
    return game if len(game) <= 22 else game[:22]


def group_totals(results):
    agg = {}
    for r in results:
        a = agg.setdefault((r["group"], r["game"]), dict(cold=0.0, p50=0.0, bytes=0, n=0, rss=0.0))
        a["rss"] = max(a["rss"], r.get("rss_mb") or 0)
        a["cold"] += r["cold_ms"] or 0
        a["p50"] += r["p50_ms"] or 0
        a["bytes"] += r["bytes"] or 0
        a["n"] += 1
    rows = ["| group | game | requests | sum cold ms | sum warm p50 ms | sum bytes | RSS MiB after group |", "|---|---|---:|---:|---:|---:|---:|"]
    for (g, game), a in sorted(agg.items()):
        rows.append(f"| {g} | {short(game)} | {a['n']} | {a['cold']:.1f} | {a['p50']:.1f} | {a['bytes']} | {a['rss']:.0f} |")
    return "\n".join(rows)


def comparable_name(name):
    """The row name the comparison matches on: the Dash tab-content callback of the old code and the
    graphs API request of the new code deliver the same thing (all plots of a tab)."""
    m = re.fullmatch(r"dash tab-content tab=(.*?)( perspective=player)?", name)
    if m:
        return f"graphs api tab={m.group(1)}{m.group(2) or ''}"
    return name


def compare(path_a, path_b, only):
    a = json.loads(pathlib.Path(path_a).read_text())
    b = json.loads(pathlib.Path(path_b).read_text())
    index = {(comparable_name(r["name"]), r["game"]): r for r in a["results"]}
    rows = [f"Comparing A={a.get('label')} ({path_a}) with B={b.get('label')} ({path_b}); speedup = A / B (>1: B is faster)", "",
            "| endpoint | game | cold A | cold B | cold x | warm p50 A | warm p50 B | warm x | bytes A | bytes B | bytes x |",
            "|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|"]

    def ratio(x, y):
        return "-" if not x or not y else f"{x / y:.2f}"

    sums = dict(ca=0, cb=0, pa=0, pb=0)
    missing = []
    for rb in b["results"]:
        ra = index.get((comparable_name(rb["name"]), rb["game"]))
        if only and only not in rb["name"]:
            continue
        if ra is None:
            missing.append(rb["name"])
            continue
        rows.append(
            f"| {rb['name']} | {short(rb['game'])} | {fmt(ra['cold_ms'])} | {fmt(rb['cold_ms'])} | {ratio(ra['cold_ms'], rb['cold_ms'])} "
            f"| {fmt(ra['p50_ms'])} | {fmt(rb['p50_ms'])} | {ratio(ra['p50_ms'], rb['p50_ms'])} "
            f"| {ra['bytes']} | {rb['bytes']} | {ratio(ra['bytes'], rb['bytes'])} |"
        )
        sums["ca"] += ra["cold_ms"] or 0
        sums["cb"] += rb["cold_ms"] or 0
        sums["pa"] += ra["p50_ms"] or 0
        sums["pb"] += rb["p50_ms"] or 0
    rows.append("")
    ma, mb = a.get("mem", {}), b.get("mem", {})
    rows.append("| memory (MiB RSS) | game | idle A | idle B | peak A | peak B | retained A | retained B |")
    rows.append("|---|---|---:|---:|---:|---:|---:|---:|")
    for g in mb:
        x, y = ma.get(g, {}), mb[g]
        rows.append(f"| server process | {short(g)} | {fmt(x.get('idle_mb'))} | {fmt(y.get('idle_mb'))} | {fmt(x.get('peak_mb'))} | {fmt(y.get('peak_mb'))} | {fmt(x.get('end_mb'))} | {fmt(y.get('end_mb'))} |")
    rows.append("")
    rows.append(f"TOTAL cold: {sums['ca']:.0f} -> {sums['cb']:.0f} ms (x{ratio(sums['ca'], sums['cb'])}); "
                f"warm p50: {sums['pa']:.0f} -> {sums['pb']:.0f} ms (x{ratio(sums['pa'], sums['pb'])})")
    if missing:
        rows.append(f"Only in B (no counterpart in A): {', '.join(missing[:20])}{' ...' if len(missing) > 20 else ''}")
    print("\n".join(rows))


def main():
    p = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    p.add_argument("--output-dir", type=pathlib.Path, default=REPO / "output", help="directory containing db/")
    p.add_argument("--game", default="", help="only games whose id starts with this")
    p.add_argument("--only", default="", help="only endpoints whose name contains this")
    p.add_argument("--repeats", type=int, default=5)
    p.add_argument("--label", default="")
    p.add_argument("--out", type=pathlib.Path)
    p.add_argument("--no-assets", action="store_true", help="skip the static/dash bundle rows")
    p.add_argument("--isolated-cold", action="store_true", help="cold-measure each endpoint in its own fresh process")
    p.add_argument("--compare", nargs=2, metavar=("A.json", "B.json"))
    p.add_argument("--timeout", type=float, default=120.0, help="per-request timeout in seconds (default 120)")
    p.add_argument("--mem-limit-mb", type=int, default=4096,
                   help="address-space cap (RLIMIT_AS) of each worker process; 0 disables (default 4096)")
    p.add_argument("--blank", action="store_true", help="only measure the blank reference row")
    p.add_argument("--worker", action="store_true", help=argparse.SUPPRESS)
    p.add_argument("--blank-only", action="store_true", help=argparse.SUPPRESS)
    p.add_argument("--skip", help=argparse.SUPPRESS)
    p.add_argument("--workdir", help=argparse.SUPPRESS)
    p.add_argument("--select", help=argparse.SUPPRESS)
    args = p.parse_args()

    if args.compare:
        return compare(*args.compare, args.only)
    args.output_dir = args.output_dir.resolve()
    if args.worker:
        return worker_main(args)

    games = list_games(args.output_dir, args.game)
    if not games:
        sys.exit(f"no databases in {args.output_dir / 'db'}")
    results, warmups, mems = [], {}, {}
    with tempfile.TemporaryDirectory(prefix="serve_bench_") as tmp:
        for game in games:
            print(f"# measuring {game} ...", file=sys.stderr)
            data = run_worker(args, game, pathlib.Path(tmp) / game)
            warmups[game] = data["warmup_ms"]
            mems[game] = data["mem"]
            if args.isolated_cold:
                for r in data["results"]:
                    if r["game"] == "(shared)" or r["status"] == 0:
                        continue
                    sub = run_worker(args, game, pathlib.Path(tmp) / game, select=r["name"])
                    for s in sub["results"]:
                        if s["name"] == r["name"]:
                            r["cold_ms"] = s["cold_ms"]
            results.extend(data["results"])

    # the assets are measured once per game worker under "(shared)": keep the first copy
    seen, unique = set(), []
    for r in results:
        k = (r["name"], r["game"])
        if r["game"] == "(shared)" and k in seen:
            continue
        seen.add(k)
        unique.append(r)
    results = unique
    out = dict(label=args.label, timestamp=datetime.datetime.now().isoformat(timespec="seconds"),
               output_dir=str(args.output_dir), repeats=args.repeats, isolated_cold=args.isolated_cold,
               warmup_ms=warmups, mem=mems, results=results)
    if args.out:
        args.out.parent.mkdir(parents=True, exist_ok=True)
        args.out.write_text(json.dumps(out, indent=1))
    print(f"## serve_bench {args.label} (repeats={args.repeats}, output-dir={args.output_dir})\n")
    print(f"warm_up() (not in the table): " + ", ".join(f"{short(g)} {v:.0f} ms" for g, v in warmups.items()) + "\n")
    print("Server process memory (MiB RSS; one fresh process per game, python + SQLAlchemy + plotting libs):\n")
    print("| game | idle (after startup+warm_up) | peak (VmHWM) | retained after all pages |\n|---|---:|---:|---:|")
    for g, m in mems.items():
        print(f"| {short(g)} | {fmt(m.get('idle_mb'))} | {fmt(m.get('peak_mb'))} | {fmt(m.get('end_mb'))} |")
    print()
    print(table(results))
    print("\n### Totals per group\n")
    print(group_totals(results))
    errs = [r for r in results if r.get("error")]
    print(f"\n### Errors ({len(errs)})\n")
    for r in errs:
        print(f"- {r['name']} [{short(r['game'])}] {r['method']} {r['path']}: {r['error']}")
    if not errs:
        print("none")


if __name__ == "__main__":
    main()
