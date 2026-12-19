"""Scale a corpus DB up to a realistic number of gamestates (one per in-game month).

    uv run python tools/perf/scale_db.py SRC_DB DST_DB [--monthly | --factor N] [--seed 0]

Copies SRC_DB to DST_DB, then inserts synthetic gamestates. Each synthetic gamestate clones the
gamestate / country_data rows (and every row hanging off them) of the nearest EARLIER real
gamestate. FLOAT value columns are linearly interpolated towards the next real gamestate where the
same row (same country / same key) exists there, plus +-1% deterministic jitter. INTEGER, BOOLEAN,
enum and key columns are copied untouched (except `date`, which becomes the synthetic date).
Tables not hanging off gamestate/country_data (events, systems, planets, ...) are not scaled.
"""
import argparse
import os
import sqlite3
import time

# Per-gamestate tables: name -> (country_data FK column, tuple of key columns identifying a row
# within a country_data, used to find the same row in the next real gamestate).
CD_TABLES = {
    "budget_item": ("country_data_id", ("budget_item_description_id",)),
    "internal_market_resource": ("country_data_id", ("resource_name_id",)),
    "planetstats": ("countrydata_id", ("planet_id",)),
    "popstats_ethos": ("country_data_id", ("ethos_description_id",)),
    "popstats_faction": ("country_data_id", ("faction_id",)),
    "popstats_job": ("country_data_id", ("job_description_id",)),
    "popstats_species": ("country_data_id", ("species_id",)),
    "popstats_stratum": ("country_data_id", ("stratum_description_id",)),
}
# galactic_market_resource hangs off gamestate (and optionally country_data); key: resource_index.
GS_TABLES = {"galactic_market_resource": ("game_state_id", "country_data_id", ("resource_index",))}
SCALED = ["gamestate", "country_data", *GS_TABLES, *CD_TABLES, "historical_event"]


def columns(con, table):
    return [(r[1], (r[2] or "").upper(), r[5]) for r in con.execute(f'PRAGMA table_info("{table}")')]


def fk_cols(con, table):
    return {r[3] for r in con.execute(f'PRAGMA foreign_key_list("{table}")')}


def discover(con):
    """Tables referencing gamestate/country_data, recursively; must all be configured."""
    tables = [r[0] for r in con.execute("SELECT name FROM sqlite_master WHERE type='table'")]
    refs = {t: {r[2] for r in con.execute(f'PRAGMA foreign_key_list("{t}")')} for t in tables}
    found, frontier = set(), {"gamestate", "country_data"}
    while frontier:
        new = {t for t in tables if refs[t] & frontier and t not in found and t not in ("gamestate", "country_data")}
        found |= new
        frontier = new
    unknown = found - set(CD_TABLES) - set(GS_TABLES)
    if unknown:
        raise SystemExit(f"Unconfigured tables reference gamestate/country_data: {sorted(unknown)}")
    return found


def hash_expr(rowid_expr, k, seed):
    # deterministic pseudo random in [0,1) from row id, synthetic date (:s), column index, seed
    return f"((({rowid_expr}) * 2654435761 + :s * 40503 + {k * 7919 + seed * 977 + 13}) % 1000003 / 1000003.0)"


def value_expr(col, k, rowid_expr, seed, has_next):
    a = f"a.{col}"
    base = f"({a} + (b.{col} - {a}) * :t)" if has_next else a
    if has_next:
        base = f"CASE WHEN b.{col} IS NULL THEN {a} ELSE {base} END"
    return f"{base} * :g * (1.0 + 0.02 * ({hash_expr(rowid_expr, k, seed)} - 0.5))"


def select_list(con, table, skip, replace, seed, has_next):
    """Return (insert_cols, select_exprs) for cloning table rows aliased a (next row aliased b)."""
    fks = fk_cols(con, table)
    cols, exprs = [], []
    for k, (name, typ, pk) in enumerate(columns(con, table)):
        if pk or name in skip:
            continue
        cols.append(name)
        if name in replace:
            exprs.append(replace[name])
        elif name == "date":
            exprs.append(":s")
        elif typ.startswith("FLOAT") and name not in fks:
            exprs.append(value_expr(name, k, "a.rowid", seed, has_next))
        else:
            exprs.append(f"a.{name}")
    return cols, exprs


def build_dates(real, mode, factor):
    taken = set(real)
    out = []  # (S, R, N)
    if mode == "monthly":
        first, last = real[0], real[-1]
        s = (first // 30 + 1) * 30
        i = 0
        while s < last:
            if s not in taken:
                while real[i + 1] <= s:
                    i += 1
                out.append((s, real[i], real[i + 1]))
            s += 30
    else:
        for r, n in zip(real, real[1:]):
            for k in range(1, factor):
                s = r + round(k * (n - r) / factor)
                if s not in taken and r < s < n:
                    taken.add(s)
                    out.append((s, r, n))
    return out


def extend_dates(real, years, plan):
    """Monthly dates beyond the last real gamestate up to first+years*360, cycling through the last
    real decade as clone source (no interpolation target; values grow slowly)."""
    last = real[-1]
    end = real[0] + years * 360
    pool = [d for d in real if d >= last - 3600] or [last]
    out, m = [], 0
    s = (last // 30 + 1) * 30
    while s <= end:
        out.append((s, pool[m % len(pool)], None, 1.0 + 0.0003 * (m + 1)))
        s += 30
        m += 1
    return out


def scale_events(con, real_first, real_last, end):
    cols = [c[0] for c in columns(con, "historical_event") if not c[2]]
    span = real_last - real_first
    sel = ",".join(f"a.{c}" if c not in ("start_date_days", "end_date_days") else
                   f"a.{c} + :off" for c in cols)
    q = (f"INSERT INTO historical_event ({','.join(cols)}) SELECT {sel} FROM historical_event a "
         f"WHERE a.start_date_days >= :lo AND a.start_date_days + :off <= :end")
    # copy only the original events (ids up to the pre-copy max)
    maxid = con.execute("SELECT max(historical_event_id) FROM historical_event").fetchone()[0]
    q += f" AND a.historical_event_id <= {maxid}"
    k = 1
    while real_first + k * span <= end:
        con.execute(q, {"off": k * span, "lo": real_first, "end": end})
        k += 1


def counts(con):
    return {t: con.execute(f'SELECT count(*) FROM "{t}"').fetchone()[0] for t in SCALED}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("src")
    ap.add_argument("dst")
    g = ap.add_mutually_exclusive_group()
    g.add_argument("--monthly", action="store_true", help="one gamestate per in-game month (default)")
    g.add_argument("--factor", type=int, help="N-1 synthetic gamestates between consecutive real ones")
    ap.add_argument("--seed", type=int, default=0)
    ap.add_argument("--years", type=int, help="extend to this many in-game years after the first gamestate")
    ap.add_argument("--scale-events", action="store_true", help="duplicate historical_event rows into the extended period")
    args = ap.parse_args()
    t0 = time.time()

    os.makedirs(os.path.dirname(os.path.abspath(args.dst)), exist_ok=True)
    for suffix in ("", "-wal", "-shm", "-journal"):
        if os.path.exists(args.dst + suffix):
            os.remove(args.dst + suffix)
    src = sqlite3.connect(f"file:{args.src}?mode=ro", uri=True)
    con = sqlite3.connect(args.dst, isolation_level=None)
    src.backup(con)
    src.close()
    con.execute("PRAGMA journal_mode=MEMORY")
    con.execute("PRAGMA synchronous=OFF")
    con.execute("PRAGMA foreign_keys=OFF")
    discover(con)
    before = counts(con)

    real = [r[0] for r in con.execute("SELECT date FROM gamestate ORDER BY date")]
    gs_of = {d: i for i, d in con.execute("SELECT gamestate_id, date FROM gamestate")}
    plan = [(s_, r_, n_, 1.0) for s_, r_, n_ in build_dates(real, "factor" if args.factor else "monthly", args.factor)]
    if args.years:
        plan += extend_dates(real, args.years, plan)

    con.execute("BEGIN")
    con.execute("CREATE TEMP TABLE cdmap (src INTEGER PRIMARY KEY, new INTEGER, nxt INTEGER)")

    # Precompute statements (columns are fixed).
    gcols, gex = select_list(con, "gamestate", set(), {}, args.seed, False)
    sql_gs = f"INSERT INTO gamestate ({','.join(gcols)}) SELECT {','.join(gex)} FROM gamestate a WHERE a.gamestate_id=:r"
    ccols, cex = select_list(con, "country_data", set(), {"game_state_id": ":newgs"}, args.seed, True)
    sql_cd = (f"INSERT INTO country_data ({','.join(ccols)}) SELECT {','.join(cex)} FROM country_data a "
              f"LEFT JOIN country_data b ON b.game_state_id=:nxt AND b.country_id=a.country_id "
              f"WHERE a.game_state_id=:rgs")
    sql_map = ("INSERT INTO cdmap SELECT a.country_data_id, n.country_data_id, b.country_data_id FROM country_data a "
               "JOIN country_data n ON n.game_state_id=:newgs AND n.country_id=a.country_id "
               "LEFT JOIN country_data b ON b.game_state_id=:nxt AND b.country_id=a.country_id "
               "WHERE a.game_state_id=:rgs")
    child_sql = []
    for t, (cdcol, keys) in CD_TABLES.items():
        cols, ex = select_list(con, t, set(), {cdcol: "m.new"}, args.seed, True)
        on = " AND ".join([f"b.{cdcol}=m.nxt"] + [f"b.{k}=a.{k}" for k in keys])
        child_sql.append(f"INSERT INTO {t} ({','.join(cols)}) SELECT {','.join(ex)} FROM cdmap m "
                         f"CROSS JOIN {t} a ON a.{cdcol}=m.src LEFT JOIN {t} b ON {on}")
    for t, (gscol, cdcol, keys) in GS_TABLES.items():
        cols, ex = select_list(con, t, set(), {gscol: ":newgs",
                               cdcol: f"(SELECT new FROM cdmap WHERE src=a.{cdcol})"}, args.seed, True)
        on = " AND ".join([f"b.{gscol}=:nxt", f"b.{cdcol} IS (SELECT nxt FROM cdmap WHERE src=a.{cdcol})"]
                          + [f"b.{k}=a.{k}" for k in keys])
        child_sql.append(f"INSERT INTO {t} ({','.join(cols)}) SELECT {','.join(ex)} FROM {t} a "
                         f"LEFT JOIN {t} b ON {on} WHERE a.{gscol}=:rgs")

    for s, r, n, g in plan:
        # n is None beyond the last real gamestate: no next row to interpolate to (nxt=-1 joins nothing)
        p = {"s": s, "t": 0.0 if n is None else (s - r) / (n - r), "g": g, "r": gs_of[r], "rgs": gs_of[r],
             "nxt": -1 if n is None else gs_of[n]}
        newgs = con.execute(sql_gs, {"s": s, "r": gs_of[r]}).lastrowid
        p["newgs"] = newgs
        con.execute("DELETE FROM cdmap")
        con.execute(sql_cd, p)
        con.execute(sql_map, p)
        for q in child_sql:
            con.execute(q, p)
    if args.scale_events and args.years:
        scale_events(con, real[0], real[-1], real[0] + args.years * 360)
    con.execute("COMMIT")

    fk = con.execute("PRAGMA foreign_key_check").fetchall()
    con.execute("ANALYZE")
    con.execute("VACUUM")
    con.execute("PRAGMA journal_mode=WAL")
    after = counts(con)
    con.close()
    print(f"{args.src} -> {args.dst}  (synthetic gamestates: {len(plan)}, foreign_key_check violations: {len(fk)})")
    print(f"{'table':28}{'before':>10}{'after':>12}")
    for t in SCALED:
        print(f"{t:28}{before[t]:>10}{after[t]:>12}")
    print(f"size: {os.path.getsize(args.src)/1e6:.1f} MB -> {os.path.getsize(args.dst)/1e6:.1f} MB; elapsed {time.time()-t0:.1f}s")


if __name__ == "__main__":
    main()
