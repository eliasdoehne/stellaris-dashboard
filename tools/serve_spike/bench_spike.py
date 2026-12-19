"""Optimized Python vs Rust (PyO3, shape A) on the spike paths, back to back in one process.

usage: python bench_spike.py <db> <fixtures dir> <game> <reps> <outdir> [impl...]
impls: py (json), pyo (orjson), rs (PyO3). Each impl can be run in its own process to get its own peak RSS.
"""
import gc
import json
import os
import resource
import statistics
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "..", "pylib"))
sys.path.insert(0, os.path.join(HERE, "..", "pyext"))
sys.path.insert(0, "/home/user/stellaris-dashboard/.claude/worktrees/agent-a762766d825618fcd/tools/serve_spike")

import spike_py  # noqa

db, fx, game, reps, outdir = sys.argv[1], sys.argv[2], sys.argv[3], int(sys.argv[4]), sys.argv[5]
impls = sys.argv[6:] or ["py", "pyo", "rs"]
mapping, templates = f"{fx}/mapping.json", f"{fx}/templates.json"
types = json.load(open(f"{fx}/types.json"))
notable, everything, mid_year = types["notable"], types["everything"], types["mid_year"]


def rss():
    for line in open("/proc/self/status"):
        if line.startswith("VmRSS:"):
            return int(line.split()[1])


def hwm():
    for line in open("/proc/self/status"):
        if line.startswith("VmHWM:"):
            return int(line.split()[1])


print(json.dumps(dict(label="python idle (spike modules)", rss_kb=rss(), hwm_kb=hwm())), flush=True)


class PyImpl:
    def __init__(self, dumps):
        self.dumps = dumps
        self.fresh()

    def fresh(self):
        if getattr(self, "conn", None) is not None:
            self.conn.close()
        self.conn = spike_py.open_db(db)
        self.r = spike_py.Renderer(mapping)
        self.tpl = spike_py.Templates(templates)

    def graph(self, res):
        return spike_py.graph_json(self.conn, self.r, res, dumps=self.dumps)

    def ledger(self, types, mode, year=None):
        return spike_py.ledger_html(self.conn, self.r, self.tpl, game, types, mode, year)


class RsImpl:
    def __init__(self):
        import serve_spike
        self.mod = serve_spike
        self.fresh()

    def fresh(self):
        self.s = self.mod.Spike(db, mapping, templates)

    def graph(self, res):
        return self.s.graph_json(res)

    def ledger(self, types, mode, year=None):
        return self.s.ledger_html(game, types, mode, year)


def make(name):
    if name == "py":
        return PyImpl(json.dumps)
    if name == "pyn":  # no serialization: SQL + pivot only
        return PyImpl(lambda o: b"")
    if name == "pyo":
        import orjson
        return PyImpl(orjson.dumps)
    return RsImpl()


SQLS = [(q, tuple(p)) for q, p in json.load(open(f"{fx}/graph_sql.json"))]
JOBS = [
    ("graph sql only", lambda i: str(spike_py.sql_only(i.conn, SQLS)) if hasattr(i, "conn") else ""),
    ("graph all plots", lambda i: i.graph(500)),
    ("graph all plots full-res", lambda i: i.graph(0)),
    ("ledger page notable", lambda i: i.ledger(notable, "page")),
    ("ledger page everything", lambda i: i.ledger(everything, "page")),
    ("ledger year everything", lambda i: i.ledger(everything, "year", mid_year)),
    ("ledger all everything", lambda i: i.ledger(everything, "all")),
]

results = {}
for name in impls:
    impl = make(name)
    for label, job in JOBS:
        cold, warm = [], []
        for _ in range(reps):
            t = time.perf_counter()
            impl.fresh()
            out = job(impl)
            cold.append((time.perf_counter() - t) * 1000)
        job(impl)
        for _ in range(reps):
            t = time.perf_counter()
            out = job(impl)
            warm.append((time.perf_counter() - t) * 1000)
        size = len(out)
        for kind, ts in (("cold", cold), ("warm", warm)):
            print(json.dumps(dict(label=f"{name} {kind} {label}", median_ms=round(statistics.median(ts), 2),
                                  min_ms=round(min(ts), 2), bytes=size, rss_kb=rss(), hwm_kb=hwm())), flush=True)
        results[(name, label)] = out
        out = None
        gc.collect()

# parity
os.makedirs(outdir, exist_ok=True)
names = [n for n in impls]
if len(names) > 1:
    for label, _ in JOBS:
        if label == "graph sql only" or "pyn" in names:
            continue
        base = results[(names[0], label)]
        for other in names[1:]:
            o = results[(other, label)]
            if label.startswith("graph"):
                a, b = json.loads(base), json.loads(o)
                ok = a.keys() == b.keys() and len(a["x"]) == len(b["x"])
                diffs = 0
                for pid in a["plots"]:
                    pa, pb = a["plots"][pid], b["plots"].get(pid)
                    if pb is None or pa["keys"] != pb["keys"] or pa["labels"] != pb["labels"]:
                        diffs += 1
                        continue
                    for ya, yb in zip(pa["y"], pb["y"]):
                        if any((u is None) != (v is None) or (u is not None and abs(u - v) > 1e-9 * max(1, abs(u)))
                               for u, v in zip(ya, yb)):
                            diffs += 1
                            break
                print(json.dumps(dict(parity=label, a=names[0], b=other, plots=len(a["plots"]), plot_diffs=diffs, ok=ok and diffs == 0)))
            else:
                print(json.dumps(dict(parity=label, a=names[0], b=other, identical=base == o, len_a=len(base), len_b=len(o))))
                if base != o:
                    open(f"{outdir}/{names[0]}_{label}.html", "w").write(base)
                    open(f"{outdir}/{other}_{label}.html", "w").write(o)
