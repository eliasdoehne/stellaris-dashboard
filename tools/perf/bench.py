"""Benchmark the native Rust save-to-SQLite importer on a test corpus.

Usage (from the repository root):

    uv run python tools/perf/bench.py <output_dir> [--corpus DIR] [--workers N]
        [--mode bulk|live] [--max-saves N] [--label TEXT] [game-id-prefix ...]

Every save of each selected game is imported in chronological order into a fresh
database below `<output_dir>/db/` (deleted first). The databases can be compared
with `tools/perf/compare_db.py`, and per-save timings are written to `<output_dir>/bench.json`.
"""

import argparse
import json
import os
import pathlib
import shutil
import time
import tomllib

import rust_parser

from stellarisdashboard import game_info

REPO = pathlib.Path(__file__).resolve().parent.parent.parent


def default_corpus() -> pathlib.Path:
    corpus_toml = REPO / "tools" / "corpus" / "corpus.toml"
    version = tomllib.loads(corpus_toml.read_text())["version"]
    return REPO / "corpus" / version / "saves"


def parse_args():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("out", type=pathlib.Path, help="output directory, deleted first")
    ap.add_argument("games", nargs="*", help="game id prefixes (default: all games)")
    ap.add_argument("--corpus", type=pathlib.Path, default=None)
    ap.add_argument("--workers", type=int, default=4, help="bulk extractor workers")
    ap.add_argument("--mode", choices=("bulk", "live"), default="bulk")
    ap.add_argument("--label", default="")
    ap.add_argument("--max-saves", type=int, default=0, help="first N saves per game")
    return ap.parse_args()


def main():
    args = parse_args()
    corpus = args.corpus or default_corpus()
    out = args.out
    shutil.rmtree(out, ignore_errors=True)
    db_dir = out / "db"
    db_dir.mkdir(parents=True)

    dig_stages, hidden_sits = game_info.importer_metadata()

    game_dirs = sorted(p for p in corpus.iterdir() if p.is_dir())
    if args.games:
        game_dirs = [d for d in game_dirs if any(d.name.startswith(g) for g in args.games)]

    report = {"label": args.label, "mode": args.mode, "workers": args.workers, "games": {}}
    total_wall = 0.0
    total_saves = 0

    for gdir in game_dirs:
        saves = sorted(gdir.glob("*.sav"))
        if args.max_saves > 0:
            saves = saves[: args.max_saves]
        if not saves:
            continue
        db_file = db_dir / f"{gdir.name}.db"
        t0 = time.perf_counter()
        if args.mode == "bulk":
            outcomes = rust_parser.import_campaign_to_sqlite(
                str(db_file),
                gdir.name,
                [str(s) for s in saves],
                workers=args.workers,
                dig_site_stages=dig_stages,
                hidden_situations=hidden_sits,
            )
        else:
            outcomes = []
            with rust_parser.CampaignImporter(
                str(db_file),
                gdir.name,
                dig_site_stages=dig_stages,
                hidden_situations=hidden_sits,
            ) as imp:
                for s in saves:
                    outcomes.append(imp.import_save(str(s)))
        wall = time.perf_counter() - t0
        total_wall += wall
        total_saves += len(saves)
        report["games"][gdir.name] = {
            "saves": len(saves),
            "wall_s": round(wall, 4),
            "per_save_s": round(wall / len(saves), 4),
            "outcomes": outcomes,
        }
        print(f"{gdir.name}: {len(saves)} saves in {wall:.3f}s ({wall / len(saves):.3f}s/save)")

    report["total_saves"] = total_saves
    report["total_wall_s"] = round(total_wall, 4)
    (out / "bench.json").write_text(json.dumps(report, indent=2))
    print(f"TOTAL ({args.mode}, workers={args.workers}): {total_saves} saves in {total_wall:.3f}s")


if __name__ == "__main__":
    main()
