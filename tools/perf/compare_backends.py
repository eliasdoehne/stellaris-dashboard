"""Cross-backend real-HTTP serving-layer benchmark (Windows and Linux).

Measures startup time, base/peak RSS, cold latency, warm p50/p95 latency, optional
If-None-Match 304 latency, and transfer bytes over real loopback HTTP with TCP_NODELAY
and persistent keep-alive connections.

Usage:
    uv run python tools/perf/compare_backends.py \
        --label consolidated --mode flask_api --cwd . --output-dir output \
        --out-json tools/perf/consolidated.json

    uv run python tools/perf/compare_backends.py \
        --compare before.json after.json
"""

import argparse
import gzip
import http.client
import json
import os
import pathlib
import platform
import re
import socket
import sqlite3
import statistics
import subprocess
import sys
import tempfile
import time
import urllib.parse

DEFAULT_TABS = [
    "Budget",
    "Economy",
    "Demographics",
    "Pops",
    "Planets",
    "Science",
    "Military",
    "Victory",
    "Markets",
]


def get_process_rss_mb(pid: int) -> float | None:
    try:
        if platform.system() == "Windows":
            ps = (
                f"$p = Get-Process -Id {pid} -ErrorAction SilentlyContinue; "
                "if ($p) { $p.WorkingSet64 / 1MB } else { 0 }"
            )
            out = subprocess.check_output(
                ["powershell", "-NoProfile", "-Command", ps],
                stderr=subprocess.DEVNULL,
                text=True,
                timeout=10,
            ).strip()
            val = float(out.replace(",", "."))
            return val if val > 0 else None
        status_path = pathlib.Path(f"/proc/{pid}/status")
        if status_path.exists():
            for line in status_path.read_text().splitlines():
                if line.startswith("VmRSS:"):
                    return int(line.split()[1]) / 1024.0
    except Exception:
        return None
    return None


def make_conn(port: int, timeout: float) -> http.client.HTTPConnection:
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=timeout)
    conn.connect()
    if conn.sock is not None:
        conn.sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
    return conn


def http_req(
    port: int,
    method: str,
    path: str,
    body: bytes | None = None,
    headers: dict[str, str] | None = None,
    timeout: float = 180.0,
    conn: http.client.HTTPConnection | None = None,
) -> tuple[float, int, bytes, dict[str, str], str | None]:
    hdrs = dict(headers or {})
    owns = conn is None
    if owns:
        conn = make_conn(port, timeout)
    t0 = time.perf_counter()
    try:
        conn.request(method, path, body=body, headers=hdrs)
        resp = conn.getresponse()
        data = resp.read()
        dt_ms = (time.perf_counter() - t0) * 1000.0
        resp_hdrs = {k.lower(): v for k, v in resp.getheaders()}
        err = None if resp.status < 400 else f"HTTP {resp.status}"
        return dt_ms, resp.status, data, resp_hdrs, err
    except Exception as exc:
        dt_ms = (time.perf_counter() - t0) * 1000.0
        return dt_ms, 0, b"", {}, f"{type(exc).__name__}: {exc}"
    finally:
        if owns and conn is not None:
            conn.close()


def wait_ready(port: int, timeout_s: float = 120.0) -> float:
    t0 = time.perf_counter()
    deadline = t0 + timeout_s
    while time.perf_counter() < deadline:
        try:
            _, status, _, _, err = http_req(port, "GET", "/", timeout=5.0)
            if err is None and status == 200:
                return (time.perf_counter() - t0) * 1000.0
        except Exception:
            pass
        time.sleep(0.05)
    raise RuntimeError(f"Server on port {port} did not become ready within {timeout_s}s")


def pct(vals: list[float], p: float) -> float | None:
    if not vals:
        return None
    s = sorted(vals)
    idx = min(len(s) - 1, max(0, int(round(p * (len(s) - 1)))))
    return s[idx]


def measure(
    port: int,
    pid: int,
    name: str,
    method: str,
    path: str,
    repeats: int = 5,
    body: bytes | None = None,
    headers: dict[str, str] | None = None,
    timeout: float = 180.0,
    check_304: bool = False,
) -> dict:
    cold_ms, status, data, resp_hdrs, err = http_req(
        port, method, path, body=body, headers=headers, timeout=timeout
    )
    warm_ms = []
    ms_304 = None
    if err is None:
        keep = make_conn(port, timeout)
        try:
            for _ in range(repeats):
                dt, _st, _, _, e = http_req(
                    port, method, path, body=body, headers=headers, timeout=timeout, conn=keep
                )
                if e is not None:
                    err = e
                    break
                warm_ms.append(dt)
            if check_304 and resp_hdrs.get("etag"):
                h304 = dict(headers or {})
                h304["If-None-Match"] = resp_hdrs["etag"]
                vals = []
                for _ in range(repeats):
                    dt, st, _, _, e = http_req(
                        port, method, path, body=body, headers=h304, timeout=timeout, conn=keep
                    )
                    if e is None and st == 304:
                        vals.append(dt)
                if vals:
                    ms_304 = round(statistics.median(vals), 2)
        finally:
            keep.close()
    rss = get_process_rss_mb(pid)
    raw_bytes = len(data)
    if resp_hdrs.get("content-encoding") == "gzip":
        try:
            decoded = gzip.decompress(data)
        except Exception:
            decoded = data
    else:
        decoded = data
    return {
        "name": name,
        "method": method,
        "path": path,
        "status": status,
        "cold_ms": round(cold_ms, 2),
        "p50_ms": round(statistics.median(warm_ms), 2) if warm_ms else None,
        "p95_ms": round(pct(warm_ms, 0.95), 2) if warm_ms else None,
        "etag_304_ms": ms_304,
        "wire_bytes": raw_bytes,
        "plain_bytes": len(decoded),
        "rss_mb": round(rss, 1) if rss is not None else None,
        "error": err,
    }


def write_temp_config(output_dir: pathlib.Path, port: int, base_cfg: pathlib.Path | None) -> pathlib.Path:
    lines = [
        f"base_output_path: {output_dir.as_posix()}",
        f"port: {port}",
        "host: 127.0.0.1",
        "production: true",
        "check_version: false",
        "open_browser: false",
        "show_everything: true",
        "filter_events_by_type: false",
    ]
    if base_cfg and base_cfg.exists():
        raw = base_cfg.read_text(encoding="utf-8", errors="ignore")
        for key in ("stellaris_install_path", "stellaris_user_data_path", "save_file_path", "stellaris_language"):
            m = re.search(rf"^{key}:\s*(.+)$", raw, re.MULTILINE)
            if m:
                lines.append(f"{key}: {m.group(1).strip()}")
    fd, tmp_name = tempfile.mkstemp(prefix="sd_bench_cfg_", suffix=".yml")
    os.close(fd)
    p = pathlib.Path(tmp_name)
    p.write_text("\n".join(lines) + "\n", encoding="utf-8")
    return p


def db_facts(db_file: pathlib.Path) -> dict:
    conn = sqlite3.connect(f"file:{db_file}?mode=ro", uri=True)
    try:
        saves, lo, hi = conn.execute("SELECT COUNT(*), MIN(date), MAX(date) FROM gamestate").fetchone()
        player_cid = conn.execute("SELECT country_id, country_id_in_game FROM country WHERE is_player = 1 LIMIT 1").fetchone()
        alt_ig = conn.execute("SELECT country_id_in_game FROM country WHERE country_type = 'default' AND is_player = 0 LIMIT 1").fetchone()
        return {
            "saves": saves,
            "min_date": lo or 0,
            "max_date": hi or 0,
            "player_cid": player_cid[0] if player_cid else 1,
            "player_ig": player_cid[1] if player_cid else 0,
            "alt_ig": alt_ig[0] if alt_ig else None,
            "systems": conn.execute("SELECT COUNT(*) FROM system").fetchone()[0],
            "country_data": conn.execute("SELECT COUNT(*) FROM country_data").fetchone()[0],
            "budget_items": conn.execute("SELECT COUNT(*) FROM budget_item").fetchone()[0],
            "events": conn.execute("SELECT COUNT(*) FROM historical_event").fetchone()[0],
        }
    finally:
        conn.close()


def print_compare(before_path: pathlib.Path, after_path: pathlib.Path) -> None:
    a = json.loads(before_path.read_text(encoding="utf-8"))
    b = json.loads(after_path.read_text(encoding="utf-8"))
    print(f"# Comparison: {a['label']} vs {b['label']}")
    print(f"- Ready: {a['ready_ms']} ms -> {b['ready_ms']} ms")
    print(f"- Base RSS: {a['base_rss_mb']} MB -> {b['base_rss_mb']} MB")
    print(f"- Peak RSS: {a['peak_rss_mb']} MB -> {b['peak_rss_mb']} MB\n")
    print(f"| Game | Endpoint | {a['label']} cold/p50 | {b['label']} cold/p50 | Cold speedup |")
    print("|---|---|---:|---:|---:|")
    b_map = {(r["game"], r["name"]): r for r in b["rows"]}
    for r1 in a["rows"]:
        r2 = b_map.get((r1["game"], r1["name"]))
        if not r2:
            continue
        spd = f"{r1['cold_ms'] / r2['cold_ms']:.2f}x" if r2.get("cold_ms") and r2["cold_ms"] > 0 else "-"
        print(
            f"| `{r1['game']}` | {r1['name']} | {r1['cold_ms']} / {r1['p50_ms']} | "
            f"{r2['cold_ms']} / {r2['p50_ms']} | {spd} |"
        )


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--compare", nargs=2, metavar=("BEFORE", "AFTER"))
    parser.add_argument("--label")
    parser.add_argument("--mode", choices=["master", "flask_api", "rust_standalone"], default="flask_api")
    parser.add_argument("--cwd", default=".")
    parser.add_argument("--output-dir")
    parser.add_argument("--python-exe", default=sys.executable)
    parser.add_argument("--rust-bin")
    parser.add_argument("--port", type=int, default=28200)
    parser.add_argument("--repeats", type=int, default=5)
    parser.add_argument("--games", nargs="*", default=[])
    parser.add_argument("--out-json")
    parser.add_argument("--config")
    args = parser.parse_args()

    if args.compare:
        print_compare(pathlib.Path(args.compare[0]), pathlib.Path(args.compare[1]))
        return
    if not args.label or not args.output_dir or not args.out_json:
        parser.error("--label, --output-dir, and --out-json are required when not using --compare")

    output_dir = pathlib.Path(args.output_dir).resolve()
    work_cwd = str(pathlib.Path(args.cwd).resolve())
    db_dir = output_dir / "db"
    if args.games:
        games = args.games
    else:
        populated = [
            p.stem
            for p in sorted(db_dir.glob("*.db"), key=lambda x: -x.stat().st_size)
            if db_facts(p)["saves"] > 0
        ]
        games = populated[:4]

    base_cfg = pathlib.Path(args.config) if args.config else pathlib.Path(work_cwd) / "config.yml"
    tmp_cfg = write_temp_config(output_dir, args.port, base_cfg)

    proc = None
    pid_path = None
    stderr_file = None
    try:
        stderr_file = tempfile.TemporaryFile()
        if args.mode in ("master", "flask_api"):
            fd, pid_path = tempfile.mkstemp(prefix="sd_bench_pid_", suffix=".txt")
            os.close(fd)
            env = os.environ.copy()
            env["STELLARIS_DASHBOARD_CONFIG"] = str(tmp_cfg)
            boot_target = (
                "dashboard_app.graph_ledger.start_dash_app('127.0.0.1', config.CONFIG.port)"
                if args.mode == "master"
                else "dashboard_app.run_server('127.0.0.1', config.CONFIG.port)"
            )
            boot_code = (
                f"import os, pathlib; pathlib.Path({pid_path!r}).write_text(str(os.getpid())); "
                "from stellarisdashboard import config, dashboard_app; "
                "config.CONFIG.production = True; "
                "config.CONFIG.check_version = False; "
                "config.CONFIG.show_everything = True; "
                "config.CONFIG.filter_events_by_type = False; "
                f"config.CONFIG.host = '127.0.0.1'; config.CONFIG.port = {args.port}; "
                "dashboard_app.warm_up(); "
                f"{boot_target}"
            )
            proc = subprocess.Popen(
                [args.python_exe, "-c", boot_code],
                env=env,
                cwd=work_cwd,
                stdout=subprocess.DEVNULL,
                stderr=stderr_file,
                text=True,
            )
        else:
            if not args.rust_bin:
                parser.error("--rust-bin is required for --mode rust_standalone")
            proc = subprocess.Popen(
                [
                    str(pathlib.Path(args.rust_bin).resolve()),
                    "--config", str(tmp_cfg),
                    "--output-dir", str(output_dir),
                    "--host", "127.0.0.1",
                    "--port", str(args.port),
                ],
                cwd=work_cwd,
                stdout=subprocess.DEVNULL,
                stderr=stderr_file,
                text=True,
            )

        ready_ms = wait_ready(args.port, timeout_s=120.0)
        real_pid = proc.pid
        if pid_path:
            try:
                real_pid = int(pathlib.Path(pid_path).read_text().strip())
            except Exception:
                pass
        base_rss = get_process_rss_mb(real_pid)
        print(f"[{args.label}] ready in {ready_ms:.0f} ms (PID {real_pid}, base RSS {base_rss} MB)", flush=True)

        dash_output_key = "tab-content.children"
        if args.mode == "master":
            _, st_deps, deps_bytes, _, err_deps = http_req(args.port, "GET", "/timeline/_dash-dependencies", timeout=30.0)
            if err_deps is None and st_deps == 200:
                try:
                    for cb in json.loads(deps_bytes):
                        if cb.get("output") == "tab-content.children":
                            dash_output_key = cb["output"]
                            break
                except Exception:
                    pass

        out = {
            "label": args.label,
            "mode": args.mode,
            "ready_ms": round(ready_ms, 1),
            "base_rss_mb": round(base_rss, 1) if base_rss else None,
            "peak_rss_mb": round(base_rss, 1) if base_rss else None,
            "platform": platform.platform(),
            "games": {},
            "rows": [],
            "errors": [],
        }

        def record(game: str, row: dict) -> None:
            out["rows"].append({"game": game, **row})
            if row["rss_mb"] and (out["peak_rss_mb"] is None or row["rss_mb"] > out["peak_rss_mb"]):
                out["peak_rss_mb"] = row["rss_mb"]
            if row["error"]:
                out["errors"].append({"game": game, "name": row["name"], "path": row["path"], "error": row["error"]})

        record("(global)", measure(args.port, real_pid, "index /", "GET", "/", repeats=args.repeats))
        _, _, chip_body, _, _ = http_req(args.port, "GET", "/activity/chip", timeout=10.0)
        m_v = re.search(rb"v=([0-9a-f]+)", chip_body) or re.search(rb'"v":\s*"([0-9a-f]+)"', chip_body)
        if m_v:
            record("(global)", measure(args.port, real_pid, "activity chip 204", "GET", f"/activity/chip?v={m_v.group(1).decode()}", repeats=args.repeats))
        else:
            record("(global)", measure(args.port, real_pid, "activity chip", "GET", "/activity/chip", repeats=args.repeats))

        for g in games:
            facts = db_facts(db_dir / f"{g}.db")
            out["games"][g] = facts
            print(f"[{args.label}] benchmarking {g} ({facts['saves']} saves)...", flush=True)
            mid_d = (facts["min_date"] + facts["max_date"]) // 2

            for name, path in [
                ("overview (10y)", f"/overview/{g}"),
                ("overview (all)", f"/overview/{g}?span=all"),
                ("codex", f"/codex/{g}"),
                ("ledger notable", f"/history/{g}"),
                ("ledger headlines", f"/history/{g}?level=headlines"),
                ("ledger everything", f"/history/{g}?level=everything"),
                ("ledger oldest", f"/history/{g}?order=oldest"),
                ("ledger focus=player", f"/history/{g}?focus=player"),
                ("ledger search 'Emp'", f"/history/{g}/search?q=Emp"),
                ("preview country", f"/history/{g}/preview/country/{facts['player_cid']}"),
                ("galaxy shell", f"/galaxy/{g}"),
                ("timeline shell", f"/timeline/?game_name={g}&tab=Budget"),
            ]:
                record(g, measure(args.port, real_pid, name, "GET", path, repeats=args.repeats))

            if args.mode == "master":
                record(g, measure(args.port, real_pid, "galaxy payload", "GET", f"/galaxy/{g}/geometry", repeats=args.repeats))
                record(g, measure(args.port, real_pid, "galaxy slider mid", "GET", f"/galaxy/{g}/data?days={mid_d}", repeats=args.repeats))
            else:
                record(g, measure(args.port, real_pid, "galaxy payload", "GET", f"/galaxy/{g}/map.json", repeats=args.repeats, check_304=True))

            for tab in DEFAULT_TABS:
                if args.mode == "master":
                    body = json.dumps({
                        "output": dash_output_key,
                        "outputs": {"id": "tab-content", "property": "children"},
                        "inputs": [
                            {"id": "url", "property": "search", "value": f"?game_name={g}&tab={tab}"},
                            {"id": "dash-plot-checklist", "property": "value", "value": []},
                            {"id": "country-perspective-dropdown", "property": "value", "value": None},
                        ],
                        "changedPropIds": ["url.search"],
                        "state": [],
                    }).encode("utf-8")
                    record(g, measure(
                        args.port, real_pid, f"graphs tab={tab}",
                        "POST", "/timeline/_dash-update-component",
                        repeats=2 if tab in ("Budget", "Demographics", "Pops", "Planets") else args.repeats,
                        body=body, headers={"Content-Type": "application/json"}, timeout=240.0,
                    ))
                elif args.mode == "flask_api":
                    record(g, measure(
                        args.port, real_pid, f"graphs tab={tab}",
                        "GET", f"/api/graphs/{g}/{urllib.parse.quote(tab)}",
                        repeats=args.repeats, check_304=True, timeout=120.0,
                    ))
                else:
                    record(g, measure(
                        args.port, real_pid, f"graphs tab={tab}",
                        "GET", f"/api/timeline/{g}/tab?tab={urllib.parse.quote(tab)}",
                        repeats=args.repeats, headers={"Accept-Encoding": "gzip"}, check_304=True, timeout=120.0,
                    ))

            if facts["alt_ig"] is not None:
                if args.mode == "flask_api":
                    record(g, measure(args.port, real_pid, "graphs Budget persp=alt", "GET", f"/api/graphs/{g}/Budget?perspective={facts['alt_ig']}", repeats=args.repeats, check_304=True))
                elif args.mode == "rust_standalone":
                    record(g, measure(args.port, real_pid, "graphs Budget persp=alt", "GET", f"/api/timeline/{g}/tab?tab=Budget&perspective={facts['alt_ig']}", repeats=args.repeats, headers={"Accept-Encoding": "gzip"}, check_304=True))

        out_path = pathlib.Path(args.out_json)
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_text(json.dumps(out, indent=2), encoding="utf-8")
        print(f"[{args.label}] DONE: peak RSS={out['peak_rss_mb']} MB, errors={len(out['errors'])}, wrote {out_path}", flush=True)
    finally:
        if proc is not None and proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
        if stderr_file is not None:
            try:
                stderr_file.close()
            except Exception:
                pass
        for p in ([tmp_cfg] + ([pathlib.Path(pid_path)] if pid_path else [])):
            try:
                p.unlink(missing_ok=True)
            except Exception:
                pass


if __name__ == "__main__":
    main()
