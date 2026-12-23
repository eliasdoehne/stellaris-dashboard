"""Benchmark of the pages and APIs of the dashboard: latency and size of the responses, in-process.

    uv run python tools/perf/serve_bench.py [--output-dir output] [--game PREFIX] [--only SUBSTRING]
        [--repeats 5] [--out result.json]
    uv run python tools/perf/serve_bench.py --compare before.json after.json

Every game of <output-dir>/db is measured in a process of its own, after the warm-up that the server does
at startup. An endpoint is requested once (cold) and then --repeats times (warm, the median is shown).
The endpoints run in the order of endpoints(), so a later one may profit from what an earlier one cached.
"""
import argparse
import json
import os
import pathlib
import statistics
import subprocess
import sys
import tempfile
import time
import urllib.parse

REPO = pathlib.Path(__file__).resolve().parent.parent.parent


def endpoints(game: str) -> dict:
    """label -> URL of everything that is measured."""
    from stellarisdashboard import datamodel
    from stellarisdashboard.dashboard_app import codex, graph_data, ledger_timeline

    with datamodel.get_db_session(game) as session:
        entities = {}
        for kind, (model, _label) in ledger_timeline.FOCUS_KINDS.items():
            ids = [row[0] for row in session.query(model.__table__.primary_key.columns.values()[0])]
            if ids:
                entities[kind] = ids[len(ids) // 2]
        player = session.query(datamodel.Country.country_id_in_game).filter_by(is_player=True).first()

    urls = {"index": "/", "overview": f"/overview/{game}", "galaxy page": f"/galaxy/{game}",
            "galaxy map.json": f"/galaxy/{game}/map.json"}
    for tab in graph_data.tab_names():
        url = f"/api/graphs/{game}/{urllib.parse.quote(tab)}"
        urls[f"graphs {tab}"] = url
        if player:
            urls[f"graphs {tab}, perspective"] = f"{url}?perspective={player[0]}"
    for level, _label in ledger_timeline.LEVELS:
        urls[f"ledger {level}"] = f"/history/{game}?level={level}"
    for kind, entity_id in entities.items():
        urls[f"ledger of a {kind}"] = f"/history/{game}?{kind}={entity_id}"
        urls[f"preview of a {kind}"] = f"/history/{game}/preview/{kind}/{entity_id}"
    urls["search"] = f"/history/{game}/search?q=a"
    for kind, _label in codex.KINDS:
        urls[f"codex {kind}"] = f"/codex/{game}?kind={kind}"
    urls["activity"] = f"/activity/{game}"
    return urls


def measure_game(game: str, only: str, repeats: int) -> list:
    """Runs in the process of the game."""
    import logging

    from stellarisdashboard import config

    config.initialize()
    from stellarisdashboard.dashboard_app import flask_app, warm_up

    logging.disable(logging.WARNING)
    warm_up()
    client = flask_app.test_client()
    results = []
    for label, url in endpoints(game).items():
        if only not in label:
            continue
        times = []
        for _ in range(1 + repeats):
            start = time.perf_counter()
            response = client.get(url)
            size = len(response.get_data())
            times.append((time.perf_counter() - start) * 1000)
        results.append(dict(game=game, name=label, status=response.status_code, bytes=size, cold_ms=times[0],
                            warm_ms=statistics.median(times[1:]) if repeats else None))
    return results


def run(args) -> list:
    results = []
    for db_file in sorted((args.output_dir / "db").glob(f"{args.game}*.db")):
        with tempfile.TemporaryDirectory(prefix="serve_bench_") as tmp:
            # no save monitoring and no changes to the user's settings
            config_file = pathlib.Path(tmp) / "config.yml"
            config_file.write_text(json.dumps(dict(base_output_path=str(args.output_dir.resolve()),
                                                   save_file_path=tmp, log_to_file=False, log_level="WARNING")))
            command = [sys.executable, __file__, "--measure", db_file.stem, "--only", args.only,
                       "--repeats", str(args.repeats)]
            env = dict(os.environ, STELLARIS_DASHBOARD_CONFIG=str(config_file), PYTHONPATH=str(REPO))
            output = subprocess.run(command, env=env, cwd=REPO, stdout=subprocess.PIPE, text=True, check=True).stdout
        results += json.loads(output.splitlines()[-1])
    return results


def show(results: list) -> None:
    print("| game | endpoint | cold ms | warm ms | bytes |\n|---|---|---:|---:|---:|")
    for r in results:
        failed = "" if r["status"] == 200 else f" (HTTP {r['status']})"
        warm = "-" if r["warm_ms"] is None else f"{r['warm_ms']:.1f}"
        print(f"| {r['game'][:20]} | {r['name']}{failed} | {r['cold_ms']:.1f} | {warm} | {r['bytes']} |")


def compare(before: list, after: list) -> None:
    old = {(r["game"], r["name"]): r for r in before}
    print("| game | endpoint | cold ms | warm ms | bytes |\n|---|---|---:|---:|---:|")
    for r in after:
        b = old.get((r["game"], r["name"]))
        if b is not None:
            print(f"| {r['game'][:20]} | {r['name']} | {b['cold_ms']:.1f} → {r['cold_ms']:.1f} "
                  f"| {b['warm_ms'] or 0:.1f} → {r['warm_ms'] or 0:.1f} | {b['bytes']} → {r['bytes']} |")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--output-dir", type=pathlib.Path, default=REPO / "output", help="the folder with db/")
    parser.add_argument("--game", default="", help="only games whose ID starts with this")
    parser.add_argument("--only", default="", help="only endpoints whose label contains this")
    parser.add_argument("--repeats", type=int, default=5)
    parser.add_argument("--out", type=pathlib.Path, help="write the results to this JSON file")
    parser.add_argument("--compare", nargs=2, type=pathlib.Path, metavar=("BEFORE", "AFTER"))
    parser.add_argument("--measure", help=argparse.SUPPRESS)
    args = parser.parse_args()
    sys.stdout.reconfigure(encoding="utf-8")
    if args.measure:
        print(json.dumps(measure_game(args.measure, args.only, args.repeats)))
    elif args.compare:
        compare(*(json.loads(path.read_text()) for path in args.compare))
    else:
        results = run(args)
        show(results)
        if args.out:
            args.out.write_text(json.dumps(results, indent=1))


if __name__ == "__main__":
    main()
