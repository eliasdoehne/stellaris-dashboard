"""Independent Python (Waitress + Flask + Dash) vs. Rust (Axum + rusqlite) serving-layer benchmark.

Windows-native and Linux-compatible (stdlib HTTP + PowerShell Get-Process / /proc for RSS).
Runs both servers against the real databases in --output-dir, checks HTTP status and parity
counts, records cold / warm p50 / warm p95 latency, response bytes, startup time, and peak RSS,
and writes structured JSON plus a Markdown report.

Usage (from repo root or worktree root):
    .venv/Scripts/python.exe tools/perf/compare_backends.py \
        --output-dir C:/Users/elias/PycharmProjects/stellaris-dashboard/output \
        --rust-bin rust_server/target/release/stellaris-dashboard-server.exe
"""

import argparse
import gzip
import http.client
import json
import os
import pathlib
import platform
import re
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
            # Sum target PID + any child processes (handles venv launcher stub -> real python.exe)
            ps = (
                f"$root = {pid}; "
                "$all = Get-CimInstance Win32_Process | Select-Object ProcessId,ParentProcessId,WorkingSetSize; "
                "$ids = @($root); "
                "do { $added = $false; foreach ($p in $all) { if (($ids -contains $p.ParentProcessId) -and -not ($ids -contains $p.ProcessId)) { $ids += $p.ProcessId; $added = $true } } } while ($added); "
                "$maxWs = ($all | Where-Object { $ids -contains $_.ProcessId } | Measure-Object -Property WorkingSetSize -Maximum).Maximum; "
                "if ($null -eq $maxWs) { 0 } else { $maxWs / 1MB }"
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


def _make_conn(port: int, timeout: float) -> http.client.HTTPConnection:
    import socket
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
        conn = http.client.HTTPConnection("127.0.0.1", port, timeout=timeout)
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
        if owns:
            conn.close()


def wait_ready(port: int, timeout_s: float = 60.0) -> float:
    t0 = time.perf_counter()
    deadline = t0 + timeout_s
    while time.perf_counter() < deadline:
        _, status, _, _, err = http_req(port, "GET", "/", timeout=5.0)
        if err is None and status == 200:
            return (time.perf_counter() - t0) * 1000.0
        time.sleep(0.1)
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
) -> dict:
    cold_ms, status, data, resp_hdrs, err = http_req(
        port, method, path, body=body, headers=headers, timeout=timeout
    )
    warm_ms = []
    if err is None:
        keep = _make_conn(port, timeout)
        try:
            for _ in range(repeats):
                dt, st, _, _, e = http_req(
                    port, method, path, body=body, headers=headers, timeout=timeout, conn=keep
                )
                if e is not None:
                    err = e
                    break
                warm_ms.append(dt)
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
        "wire_bytes": raw_bytes,
        "plain_bytes": len(decoded),
        "rss_mb": round(rss, 1) if rss is not None else None,
        "error": err,
        "_body": decoded,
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
        player_cid = conn.execute("SELECT country_id FROM country WHERE is_player = 1 LIMIT 1").fetchone()
        sys_n = conn.execute("SELECT COUNT(*) FROM system").fetchone()[0]
        cd_n = conn.execute("SELECT COUNT(*) FROM country_data").fetchone()[0]
        bi_n = conn.execute("SELECT COUNT(*) FROM budget_item").fetchone()[0]
        ev_n = conn.execute("SELECT COUNT(*) FROM historical_event").fetchone()[0]
        return {
            "saves": saves,
            "min_date": lo or 0,
            "max_date": hi or 0,
            "player_cid": player_cid[0] if player_cid else 1,
            "systems": sys_n,
            "country_data": cd_n,
            "budget_items": bi_n,
            "events": ev_n,
        }
    finally:
        conn.close()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--output-dir", required=True)
    parser.add_argument("--rust-bin", required=True)
    parser.add_argument("--python-exe", default=sys.executable)
    parser.add_argument("--python-port", type=int, default=28153)
    parser.add_argument("--rust-port", type=int, default=28154)
    parser.add_argument("--repeats", type=int, default=5)
    parser.add_argument("--games", nargs="*", default=[])
    parser.add_argument("--out-md", default="tools/perf/rust_vs_python_baseline.md")
    parser.add_argument("--out-json", default="tools/perf/rust_vs_python_baseline.json")
    parser.add_argument("--config", default=None)
    args = parser.parse_args()

    output_dir = pathlib.Path(args.output_dir).resolve()
    rust_bin = pathlib.Path(args.rust_bin).resolve()
    db_dir = output_dir / "db"
    if not db_dir.is_dir():
        raise SystemExit(f"DB directory not found: {db_dir}")

    # Pick representative databases (largest + medium + small) if not specified
    if args.games:
        games = args.games
    else:
        candidates = []
        for p in sorted(db_dir.glob("*.db"), key=lambda x: -x.stat().st_size):
            facts = db_facts(p)
            if facts["saves"] > 0:
                candidates.append((p.stem, p.stat().st_size, facts))
        # Select top 2 large + 1 medium-large + 1 smaller corpus DB (max 4)
        selected = []
        if len(candidates) <= 4:
            selected = [c[0] for c in candidates]
        else:
            selected = [
                candidates[0][0],
                candidates[1][0],
                candidates[2][0],
                candidates[4][0],
            ]
        games = selected

    print(f"Benchmarking games: {games}")
    base_cfg = pathlib.Path(args.config) if args.config else pathlib.Path("config.yml")
    py_cfg = write_temp_config(output_dir, args.python_port, base_cfg)
    rs_cfg = write_temp_config(output_dir, args.rust_port, base_cfg)

    py_proc = None
    rs_proc = None
    py_pid_path = None
    try:
        # ---------------- Start Python server (Waitress, unmodified master) ----------------
        py_pid_fd, py_pid_path = tempfile.mkstemp(prefix="sd_bench_pypid_", suffix=".txt")
        os.close(py_pid_fd)
        py_env = os.environ.copy()
        py_env["STELLARIS_DASHBOARD_CONFIG"] = str(py_cfg)
        py_boot_code = (
            f"import os, pathlib; pathlib.Path({py_pid_path!r}).write_text(str(os.getpid())); "
            "from stellarisdashboard import config, dashboard_app; "
            "config.CONFIG.production = True; "
            "config.CONFIG.check_version = False; "
            "config.CONFIG.show_everything = True; "
            "config.CONFIG.filter_events_by_type = False; "
            f"config.CONFIG.host = '127.0.0.1'; config.CONFIG.port = {args.python_port}; "
            "dashboard_app.warm_up(); "
            "dashboard_app.graph_ledger.start_dash_app('127.0.0.1', config.CONFIG.port)"
        )
        print("Starting Python Waitress server...")
        work_cwd = str(pathlib.Path.cwd())
        py_proc = subprocess.Popen(
            [args.python_exe, "-c", py_boot_code],
            env=py_env,
            cwd=work_cwd,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE,
            text=True,
        )
        py_ready_ms = wait_ready(args.python_port, timeout_s=120.0)
        try:
            real_py_pid = int(pathlib.Path(py_pid_path).read_text().strip())
        except Exception:
            real_py_pid = py_proc.pid
        py_base_rss = get_process_rss_mb(real_py_pid)
        print(f"Python ready in {py_ready_ms:.0f} ms (PID {real_py_pid}, RSS {py_base_rss} MB)")

        # ---------------- Start Rust server ----------------
        print("Starting Rust Axum server...")
        rs_cmd = [
            str(rust_bin),
            "--config", str(rs_cfg),
            "--output-dir", str(output_dir),
            "--host", "127.0.0.1",
            "--port", str(args.rust_port),
        ]
        rs_proc = subprocess.Popen(
            rs_cmd,
            cwd=work_cwd,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        rs_ready_ms = wait_ready(args.rust_port, timeout_s=60.0)
        rs_base_rss = get_process_rss_mb(rs_proc.pid)
        print(f"Rust ready in {rs_ready_ms:.0f} ms (RSS {rs_base_rss} MB)")

        # Discover Python Dash callback payload for tab-content.children
        dash_output_key = "tab-content.children"
        _, st_deps, deps_bytes, _, err_deps = http_req(
            args.python_port, "GET", "/timeline/_dash-dependencies", timeout=30.0
        )
        if err_deps is None and st_deps == 200:
            try:
                deps = json.loads(deps_bytes)
                for cb in deps:
                    if cb.get("output") == "tab-content.children":
                        dash_output_key = cb["output"]
                        break
            except Exception:
                pass

        # ---------------- Run benchmarks per game ----------------
        results = {
            "meta": {
                "platform": platform.platform(),
                "output_dir": str(output_dir),
                "games": {},
                "python_ready_ms": round(py_ready_ms, 1),
                "rust_ready_ms": round(rs_ready_ms, 1),
                "python_base_rss_mb": round(py_base_rss, 1) if py_base_rss else None,
                "rust_base_rss_mb": round(rs_base_rss, 1) if rs_base_rss else None,
                "repeats": args.repeats,
            },
            "rows": [],
            "parity": [],
        }

        # Global index + chip (including 204 steady-state chip poll on Rust)
        py_idx = measure(args.python_port, real_py_pid, "index /", "GET", "/", repeats=args.repeats)
        rs_idx = measure(args.rust_port, rs_proc.pid, "index /", "GET", "/", repeats=args.repeats)
        py_idx_b = py_idx.pop("_body", b"")
        rs_idx_b = rs_idx.pop("_body", b"")
        results["rows"].append({"game": "(global)", "endpoint": "index /", "python": py_idx, "rust": rs_idx})
        py_cards = len(re.findall(rb'class="game-card"', py_idx_b))
        rs_cards = len(re.findall(rb'class="game-card"', rs_idx_b))
        results["parity"].append({
            "game": "(global)", "check": "index game-card count",
            "ok": py_cards == rs_cards and rs_cards > 0,
            "detail": f"py={py_cards} rs={rs_cards}",
        })

        py_chip = measure(args.python_port, real_py_pid, "activity chip", "GET", "/activity/chip", repeats=args.repeats)
        rs_chip_cold = measure(args.rust_port, rs_proc.pid, "activity chip", "GET", "/activity/chip", repeats=1)
        py_chip.pop("_body", None)
        rs_chip_b = rs_chip_cold.pop("_body", b"")
        m_v = re.search(rb'"v":\s*"([0-9a-f]+)"', rs_chip_b)
        if m_v:
            rs_chip_v = m_v.group(1).decode()
            rs_chip = measure(args.rust_port, rs_proc.pid, "activity chip (steady 204)", "GET", f"/activity/chip?v={rs_chip_v}", repeats=args.repeats)
            rs_chip.pop("_body", None)
            results["parity"].append({
                "game": "(global)", "check": "activity chip 204 steady-state",
                "ok": rs_chip["status"] == 204,
                "detail": f"py_status={py_chip['status']} rs_status={rs_chip['status']}",
            })
        else:
            rs_chip = rs_chip_cold
        results["rows"].append({"game": "(global)", "endpoint": "activity chip (py 200 vs rs 204)", "python": py_chip, "rust": rs_chip})

        for g in games:
            facts = db_facts(db_dir / f"{g}.db")
            results["meta"]["games"][g] = facts
            print(f"Benchmarking {g} ({facts['saves']} saves, {facts['budget_items']} budget items)...")
            mid_d = (facts["min_date"] + facts["max_date"]) // 2

            # Endpoints with identical URLs on both servers
            common = [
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
            ]
            for label, path in common:
                py_r = measure(args.python_port, real_py_pid, label, "GET", path, repeats=args.repeats)
                rs_r = measure(args.rust_port, rs_proc.pid, label, "GET", path, repeats=args.repeats)
                py_b = py_r.pop("_body", b"")
                rs_b = rs_r.pop("_body", b"")
                results["rows"].append({"game": g, "endpoint": label, "python": py_r, "rust": rs_r})
                if label == "overview (10y)" and py_r["error"] is None and rs_r["error"] is None:
                    kpi_re = re.compile(rb'<span class="kpi-value[^"]*">([^<]+)</span>')
                    py_k = [x.decode("utf-8", "replace").strip() for x in kpi_re.findall(py_b)]
                    rs_k = [x.decode("utf-8", "replace").strip() for x in kpi_re.findall(rs_b)]
                    results["parity"].append({
                        "game": g, "check": "overview KPI values",
                        "ok": py_k == rs_k and len(rs_k) > 0,
                        "detail": f"py={py_k} rs={rs_k}" if py_k != rs_k else f"{len(rs_k)} KPIs matched exactly",
                    })
                if label == "codex" and py_r["error"] is None and rs_r["error"] is None:
                    py_n = len(re.findall(rb'class="codex-item(?:\s|")', py_b))
                    rs_n = len(re.findall(rb'class="codex-item(?:\s|")', rs_b))
                    results["parity"].append({
                        "game": g, "check": "codex item count",
                        "ok": py_n == rs_n and rs_n > 0,
                        "detail": f"py={py_n} rs={rs_n}",
                    })
                if label == "ledger notable" and py_r["error"] is None and rs_r["error"] is None:
                    py_y = len(re.findall(rb'class="ledger-year"', py_b))
                    rs_y = len(re.findall(rb'class="ledger-year"', rs_b))
                    py_i = len(re.findall(rb'class="ledger-item\s', py_b))
                    rs_i = len(re.findall(rb'class="ledger-item\s', rs_b))
                    results["parity"].append({
                        "game": g, "check": "ledger notable years/rows",
                        "ok": py_y == rs_y and py_i == rs_i,
                        "detail": f"years py={py_y}/rs={rs_y} rows py={py_i}/rs={rs_i}",
                    })

            # Galaxy data: Python (/geometry + /data) vs Rust (/map.json gzip)
            py_geo = measure(args.python_port, real_py_pid, "galaxy geometry", "GET", f"/galaxy/{g}/geometry", repeats=args.repeats)
            py_dat = measure(args.python_port, real_py_pid, "galaxy data mid", "GET", f"/galaxy/{g}/data?days={mid_d}", repeats=args.repeats)
            rs_map = measure(
                args.rust_port, rs_proc.pid, "galaxy map.json (gzip)", "GET", f"/galaxy/{g}/map.json",
                repeats=args.repeats, headers={"Accept-Encoding": "gzip"},
            )
            py_geo_b = py_geo.pop("_body", b"")
            py_dat.pop("_body", None)
            rs_map_b = rs_map.pop("_body", b"")
            results["rows"].append({
                "game": g, "endpoint": "galaxy payload (py geom vs rs map.json.gz)",
                "python": py_geo, "rust": rs_map,
            })
            results["rows"].append({
                "game": g, "endpoint": "galaxy slider step (py /data vs rs client-side)",
                "python": py_dat,
                "rust": {"status": 200, "cold_ms": 0.0, "p50_ms": 0.0, "p95_ms": 0.0, "wire_bytes": 0, "plain_bytes": 0, "rss_mb": rs_map["rss_mb"], "error": None},
            })

            # Verify full galaxy system, hyperlane, polygon, and ridge parity
            if py_geo["error"] is None and rs_map["error"] is None:
                pg_j = json.loads(py_geo_b)
                rm_j = json.loads(rs_map_b)
                pg_sys = len(pg_j.get("systems", []))
                rm_sys = len(rm_j.get("names", []))
                pg_hl = len(pg_j.get("hyperlanes", []))
                rm_hl = len(rm_j.get("lanes", [])) // 2
                rm_ridges = len(rm_j.get("ridges", [])) // 4
                rm_polys = sum(1 for p in rm_j.get("terr", []) if len(p) >= 3)
                results["parity"].append({
                    "game": g, "check": "galaxy geometry parity",
                    "ok": pg_sys == rm_sys == facts["systems"] and pg_hl == rm_hl and rm_ridges > 0 and rm_polys > 0,
                    "detail": f"sys db={facts['systems']}/py={pg_sys}/rs={rm_sys} hl py={pg_hl}/rs={rm_hl} rs_ridges={rm_ridges} rs_polys={rm_polys}",
                })

            # Graphs / Timeline tabs (Python Dash callback vs Rust /api/timeline/<g>/tab)
            for tab in DEFAULT_TABS:
                py_body = json.dumps({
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
                py_tab = measure(
                    args.python_port, real_py_pid, f"graphs tab={tab}",
                    "POST", "/timeline/_dash-update-component",
                    repeats=2 if tab in ("Budget", "Demographics", "Pops", "Planets") else args.repeats,
                    body=py_body,
                    headers={"Content-Type": "application/json"},
                    timeout=240.0,
                )
                rs_tab = measure(
                    args.rust_port, rs_proc.pid, f"graphs tab={tab}",
                    "GET", f"/api/timeline/{g}/tab?tab={urllib.parse.quote(tab)}",
                    repeats=args.repeats,
                    headers={"Accept-Encoding": "gzip"},
                    timeout=120.0,
                )
                py_tab_b = py_tab.pop("_body", b"")
                rs_tab_b = rs_tab.pop("_body", b"")
                results["rows"].append({
                    "game": g, "endpoint": f"graphs tab={tab}",
                    "python": py_tab, "rust": rs_tab,
                })
                if tab == "Budget" and py_tab["error"] is None and rs_tab["error"] is None:
                    py_cnt = len(re.findall(rb'"grid-graph"', py_tab_b))
                    rs_cnt = len(json.loads(rs_tab_b).get("plots", []))
                    results["parity"].append({
                        "game": g, "check": "graphs Budget plot count",
                        "ok": py_cnt == rs_cnt and rs_cnt > 0,
                        "detail": f"py={py_cnt} rs={rs_cnt}",
                    })

        # Track peak RSS observed
        py_peak = max((r["python"].get("rss_mb") or 0 for r in results["rows"]), default=0)
        rs_peak = max((r["rust"].get("rss_mb") or 0 for r in results["rows"]), default=0)
        results["meta"]["python_peak_rss_mb"] = round(py_peak, 1)
        results["meta"]["rust_peak_rss_mb"] = round(rs_peak, 1)

        # Write JSON
        out_json = pathlib.Path(args.out_json)
        out_json.parent.mkdir(parents=True, exist_ok=True)
        out_json.write_text(json.dumps(results, indent=2), encoding="utf-8")

        # Write Markdown summary
        md_lines = [
            "# Independent Serving-Layer Baseline: Python (`master`) vs. Rust (`rust_server/`)",
            "",
            f"- **Platform:** {results['meta']['platform']}",
            f"- **Output DB dir:** `{output_dir}`",
            f"- **Startup / Ready time:** Python `{py_ready_ms:.0f} ms` vs. Rust `{rs_ready_ms:.0f} ms`",
            f"- **Base RSS:** Python `{py_base_rss:.1f} MB` vs. Rust `{rs_base_rss:.1f} MB`",
            f"- **Peak RSS:** Python `{py_peak:.1f} MB` vs. Rust `{rs_peak:.1f} MB`",
            "",
            "## Benchmarked Databases",
            "",
            "| Game | Saves | Systems | `country_data` | `budget_item` | Events |",
            "|---|---:|---:|---:|---:|---:|",
        ]
        for g, f in results["meta"]["games"].items():
            md_lines.append(
                f"| `{g}` | {f['saves']} | {f['systems']} | {f['country_data']} | {f['budget_items']} | {f['events']} |"
            )

        md_lines.extend([
            "",
            "## Parity Checks",
            "",
            "| Game | Check | Result | Detail |",
            "|---|---|---|---|",
        ])
        for p in results["parity"]:
            md_lines.append(
                f"| `{p['game']}` | {p['check']} | {'PASS' if p['ok'] else 'FAIL'} | {p['detail']} |"
            )

        md_lines.extend([
            "",
            "## Endpoint Latency & Transfer Size",
            "",
            "| Game | Endpoint | Py cold (ms) | Rs cold (ms) | Speedup (cold) | Py p50 (ms) | Rs p50 (ms) | Speedup (p50) | Py wire (KB) | Rs wire (KB) | Py RSS (MB) | Rs RSS (MB) |",
            "|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|",
        ])
        for row in results["rows"]:
            py = row["python"]
            rs = row["rust"]
            def fmt_ms(d, k):
                if d.get("error"):
                    return f"ERR:{d['error']}"
                v = d.get(k)
                return f"{v:.1f}" if v is not None else "-"
            def fmt_spd(a, b):
                if a and b and b > 0:
                    return f"{a/b:.1f}x"
                return "-"
            c_spd = fmt_spd(py.get("cold_ms"), rs.get("cold_ms")) if not py.get("error") and not rs.get("error") else "-"
            p_spd = fmt_spd(py.get("p50_ms"), rs.get("p50_ms")) if not py.get("error") and not rs.get("error") else "-"
            md_lines.append(
                f"| `{row['game']}` | {row['endpoint']} | {fmt_ms(py,'cold_ms')} | {fmt_ms(rs,'cold_ms')} | {c_spd} | "
                f"{fmt_ms(py,'p50_ms')} | {fmt_ms(rs,'p50_ms')} | {p_spd} | "
                f"{(py.get('wire_bytes',0)/1024):.1f} | {(rs.get('wire_bytes',0)/1024):.1f} | "
                f"{py.get('rss_mb') or '-'} | {rs.get('rss_mb') or '-'} |"
            )

        out_md = pathlib.Path(args.out_md)
        out_md.parent.mkdir(parents=True, exist_ok=True)
        out_md.write_text("\n".join(md_lines) + "\n", encoding="utf-8")
        print(f"\nWrote {out_md} and {out_json}")
        print(f"Peak RSS: Python {py_peak:.1f} MB vs Rust {rs_peak:.1f} MB")
        print(f"Ready:    Python {py_ready_ms:.0f} ms vs Rust {rs_ready_ms:.0f} ms")
    finally:
        for proc in (py_proc, rs_proc):
            if proc is not None and proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    proc.kill()
        cleanup = [py_cfg, rs_cfg]
        if py_pid_path:
            cleanup.append(pathlib.Path(py_pid_path))
        for p in cleanup:
            try:
                p.unlink(missing_ok=True)
            except Exception:
                pass


if __name__ == "__main__":
    main()
