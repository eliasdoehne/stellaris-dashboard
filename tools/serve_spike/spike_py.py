"""Well-optimized pure-Python versions of the two spike paths (stdlib sqlite3, column queries, no ORM).

Spec shared with the Rust spike (src/graph.rs, src/ledger.rs, src/names.rs):

graph_json(conn, renderer, resolution) -> bytes
    One compact columnar JSON with every series of the timeline's plots:
    {"x": [in-game year of each kept gamestate], "plots": {plot_id: {"keys": [...], "labels": [...], "y": [[...], ...]}}}
    - gamestates are downsampled with the app's rule (PlotDataManager, resolution 500 by default)
    - per-country line plots from country_data for countries of type "default" (16 plots + total science)
    - player plots: science by field, fleet composition, 18 budget plots (budget_item), species/job/ethos/
      strata/faction pop stats (4-6 metrics each), 8 planet stats metrics
    - a series starts at its first non-default value; missing values are null
    - not covered: market price plots, visibility rules (behaves as show_everything), per-plot date lists
      (one shared x axis; player plots are null where the player had no data)

ledger_html(conn, renderer, templates, game, types, mode, year) -> str
    The events of a ledger page (newest years until >= 120 events), one year, or all events,
    each with country/target/leader/system/planet/war names and its description rendered, as an
    HTML fragment of <section>s per year. One generic sentence template per event type.
    Not covered: storyline/envoy/first-contact grouping, focus filters, visibility rules,
    category chips/counts, the page layout, gettext.

Names use a simplified port of game_info.NameRenderer (see src/names.rs) with a synthetic mapping.
"""
import json
import re
import sqlite3

DEFAULT_NAME = "Unknown name"
_UNRESOLVED = re.compile(r"\[[0-9]*\]|\$[0-9]*\$|%[0-9]*%|<[0-9]*>")
_BRACKETS = (("<", ">"), ("[", "]"), ("$", "$"), ("%", "%"))


def open_db(path):
    conn = sqlite3.connect(f"file:{path}?mode=ro", uri=True, check_same_thread=False)
    # the app's own pragmas: SQLite defaults for cache and mmap (see datamodel._set_sqlite_pragmas)
    return conn


def _finish(t):
    t = _UNRESOLVED.sub("", t)
    if "," in t:
        t = ", ".join(s.strip() for s in t.split(","))
    if "." in t:
        t = ". ".join(s.strip() for s in t.split("."))
    return t.strip()


class Renderer:
    def __init__(self, mapping_path):
        with open(mapping_path) as f:
            self.mapping = json.load(f)
        self.mapping.setdefault("%ADJECTIVE%", "%adjective% $1$")
        self.mapping.setdefault("%LEADER_1%", "$1$ $2$")
        self.mapping.setdefault("%LEADER_2%", "$1$ $2$")
        self.cache = {}

    def render(self, name_json):
        cached = self.cache.get(name_json)
        if cached is not None:
            return cached
        try:
            v = json.loads(name_json)
        except (ValueError, TypeError):
            v = None
            out = name_json
        else:
            if isinstance(v, dict):
                out = self._render_value(v)
            elif isinstance(v, str):
                out = v
            else:
                out = name_json
        self.cache[name_json] = out
        return out

    def lookup(self, key):
        return _finish(self.mapping.get(key, key))

    def _render_value(self, v):
        if not isinstance(v, dict):
            return json.dumps(v, separators=(",", ":"))
        key = v.get("key")
        if not isinstance(key, str):
            key = DEFAULT_NAME
        if v.get("literal") == "yes":
            return key
        if "value" in v:
            return self._render_value(v["value"])
        template = self.mapping.get(key, key)
        variables = v.get("variables")
        if isinstance(variables, list):
            for var in variables:
                if not isinstance(var, dict):
                    continue
                k = var.get("key")
                if not isinstance(k, str) or "value" not in var:
                    continue
                rendered = self._render_value(var["value"])
                for l, r in _BRACKETS:
                    template = template.replace(f"{l}{k}{r}", rendered, 1)
        return _finish(template)


# ---------------------------------------------------------------- graphs

class Series:
    __slots__ = ("id", "default", "keys", "labels", "index", "ys")

    def __init__(self, plot_id, default):
        self.id = plot_id
        self.default = default
        self.keys = []
        self.labels = []
        self.index = {}
        self.ys = []

    def set(self, key, label, idx, n, v):
        slot = self.index.get(key)
        if slot is None:
            if v == self.default:
                return
            slot = self.index[key] = len(self.ys)
            self.keys.append(key)
            self.labels.append(label)
            self.ys.append([self.default] * n)
        self.ys[slot][idx] = v

    def to_json(self):
        return {"keys": self.keys, "labels": self.labels, "y": self.ys}


def select_gamestates(n, resolution):
    keep = [False] * n
    nth = 1 if resolution == 0 or n < resolution else n // resolution + 1
    loaded = 0
    for i in range(n):
        if resolution == 0 or n < resolution or i % nth == 0 or (n - i + loaded) <= resolution:
            keep[i] = True
            loaded += 1
    return keep


CD_COLS = [
    "owned_planets", "controlled_systems", "net_energy", "net_minerals", "net_alloys",
    "net_consumer_goods", "net_trade", "net_food", "net_biomass", "empire_size", "tech_count",
    "net_physics_research", "net_society_research", "net_engineering_research", "fleet_size",
    "military_power", "victory_score", "economy_power", "victory_rank", "ship_count_frigate",
    "ship_count_corvette", "ship_count_destroyer", "ship_count_cruiser", "ship_count_battleship",
    "ship_count_titan", "ship_count_colossus",
]
PER_COUNTRY = [
    ("planet-count", 0), ("system-count", 1), ("net-energy-income", 2), ("net-mineral-income", 3),
    ("net-alloys-income", 4), ("net-consumer-goods-income", 5), ("net-trade-income", 6),
    ("net-food-income", 7), ("net-biomass-income", 8), ("empire-size", 9), ("tech-count", 10),
    ("fleet-size", 14), ("military-power", 15), ("victory-score", 16), ("economy-score", 17),
    ("victory-rank", 18),
]
BUDGET_RES = [
    "energy", "minerals", "food", "consumer_goods", "alloys", "trade", "influence", "unity",
    "volatile_motes", "exotic_gases", "rare_crystals", "living_metal", "zro", "dark_matter",
    "nanites", "minor_artifacts", "astral_threads", "biomass",
]
BUDGET_IDS = [
    "energy-budget", "mineral-budget", "food-budget", "consumer-goods-budget", "alloys-budget",
    "trade-budget", "influence-budget", "unity-budget", "volatile-motes-budget", "exotic-gases-budget",
    "rare-crystals-budget", "living-metal-budget", "zro-budget", "dark-matter-budget", "nanites-budget",
    "minor-artifacts-budget", "astral-threads-budget", "biomass-budget",
]
SHIPS = [("frigates", 1.0), ("corvettes", 1.0), ("destroyers", 2.0), ("cruisers", 4.0),
         ("battleships", 8.0), ("titans", 16.0), ("colossi", 32.0)]
POPSTATS = [
    ("species", "popstats_species", "species_id"),
    ("job", "popstats_job", "job_description_id"),
    ("ethos", "popstats_ethos", "ethos_description_id"),
    ("strata", "popstats_stratum", "stratum_description_id"),
    ("faction", "popstats_faction", "faction_id"),
]
PLANET_IDS = ["planet-pop-distribution", "planet-happiness", "planet-power", "planet-crime",
              "planet-migration", "planet-amenities", "planet-housing", "planet-stability"]

# only the rows of countries the plots show (default countries and the player), filtered in SQL
_CD_SQL = (f"SELECT country_data_id, game_state_id, country_id, {', '.join(CD_COLS)} FROM country_data "
           "WHERE country_id IN (SELECT country_id FROM country WHERE country_type = 'default' OR is_player)")
_BUDGET_SQL = (
    f"SELECT bi.country_data_id, bi.budget_item_description_id, {', '.join('bi.net_' + r for r in BUDGET_RES)} "
    "FROM budget_item bi JOIN country_data cd ON cd.country_data_id = bi.country_data_id WHERE cd.country_id = ?"
)


def graph_json(conn, r, resolution=500, dumps=json.dumps):
    gs = conn.execute("SELECT gamestate_id, date FROM gamestate ORDER BY date").fetchall()
    keep = select_gamestates(len(gs), resolution)
    gs_idx = {}
    xs = []
    for k, (gid, date) in zip(keep, gs):
        if k:
            gs_idx[gid] = len(xs)
            xs.append(round(date / 360.0 + 2200.0, 6))
    n = len(xs)

    countries = {}
    player = -1
    for cid, id_in_game, name, ctype, is_player in conn.execute(
        "SELECT country_id, country_id_in_game, country_name, country_type, is_player FROM country"
    ):
        if is_player:
            player = cid
        countries[cid] = [-1 if id_in_game is None else id_in_game, name or "", ctype == "default", None]

    per_country = [(Series(pid, None), col) for pid, col in PER_COUNTRY]
    total_science = Series("total-science", None)
    science_by_field = Series("science-by-field", 0.0)
    fleet_comp = Series("fleet-composition", 0.0)
    player_cd = {}
    for row in conn.execute(_CD_SQL):
        idx = gs_idx.get(row[1])
        if idx is None:
            continue
        cid = row[2]
        c = countries.get(cid)
        if c is None:
            continue
        is_player = cid == player
        if not c[2] and not is_player:
            continue
        vals = row[3:]
        if is_player:
            player_cd[row[0]] = idx
            for name, v in zip(("Physics", "Society", "Engineering"), vals[11:14]):
                science_by_field.set(name, name, idx, n, v)
            for (name, mul), v in zip(SHIPS, vals[19:26]):
                fleet_comp.set(name, name, idx, n, None if v is None else v * mul)
        if not c[2]:
            continue
        label = c[3]
        if label is None:
            label = c[3] = f"{r.render(c[1])} ({c[0]})"
        key = str(c[0])
        for s, col in per_country:
            v = vals[col]
            if v is not None:
                s.set(key, label, idx, n, v)
        p, so, e = vals[11:14]
        sci = None if p is None or so is None or e is None else p + so + e
        total_science.set(key, label, idx, n, sci)

    descr = dict(conn.execute("SELECT description_id, text FROM shared_description"))

    budget = [Series(pid, 0.0) for pid in BUDGET_IDS]
    for row in conn.execute(_BUDGET_SQL, (player,)):
        idx = player_cd.get(row[0])
        if idx is None:
            continue
        name = descr.get(row[1]) or ""
        for s, v in zip(budget, row[2:]):
            if v:  # None and 0.0 are skipped
                s.set(name, name, idx, n, v)

    species = {sid: (nm or "", -1 if ig is None else ig) for sid, nm, ig in
               conn.execute("SELECT species_id, species_name, species_id_in_game FROM species")}
    factions = {fid: nm or "" for fid, nm in conn.execute("SELECT faction_id, faction_name FROM political_faction")}
    popstats = []
    for prefix, table, keycol in POPSTATS:
        ss = [Series(f"{prefix}-{m}", 0.0 if i == 0 else None)
              for i, m in enumerate(("distribution", "happiness", "power", "crime"))]
        extra = ""
        if prefix == "faction":
            extra = ", ps.faction_approval, ps.support"
            ss += [Series("faction-approval", None), Series("faction-support", 0.0)]
        sql = (f"SELECT ps.country_data_id, ps.{keycol}, ps.pop_count, ps.happiness, ps.power, ps.crime{extra} "
               f"FROM {table} ps JOIN country_data cd ON cd.country_data_id = ps.country_data_id WHERE cd.country_id = ?")
        for row in conn.execute(sql, (player,)):
            idx = player_cd.get(row[0])
            if idx is None:
                continue
            kid = -1 if row[1] is None else row[1]
            if prefix == "species":
                nm, sid = species.get(kid, ("", 0))
                key = f"{r.render(nm)} ({sid})"
            elif prefix == "faction":
                key = r.render(factions.get(kid, ""))
            else:
                key = descr.get(kid) or ""
            for s, v in zip(ss, row[2:]):
                s.set(key, key, idx, n, v)
        popstats += ss

    planet = [Series(pid, 0.0 if i == 0 else None) for i, pid in enumerate(PLANET_IDS)]
    for row in conn.execute(
        "SELECT ps.countrydata_id, p.planet_name, p.planet_id_in_game, ps.pop_count, ps.happiness, ps.power, "
        "ps.crime, ps.migration, ps.free_amenities, ps.free_housing, ps.stability FROM planetstats ps "
        "JOIN country_data cd ON cd.country_data_id = ps.countrydata_id JOIN planet p ON p.planet_id = ps.planet_id "
        "WHERE cd.country_id = ?", (player,)
    ):
        idx = player_cd.get(row[0])
        if idx is None:
            continue
        key = f"{r.render(row[1] or '')} ({-1 if row[2] is None else row[2]})"
        for s, v in zip(planet, row[3:]):
            s.set(key, key, idx, n, v)

    plots = {}
    for s in [s for s, _ in per_country] + [total_science, science_by_field, fleet_comp] + budget + popstats + planet:
        plots[s.id] = s.to_json()
    out = dumps({"x": xs, "plots": plots})
    return out if isinstance(out, bytes) else out.encode()


# ---------------------------------------------------------------- ledger

PAGE_EVENTS = 120
_LEDGER_SQL = (
    "SELECT he.historical_event_id, he.event_type, he.start_date_days, he.end_date_days, "
    "he.country_id, c.country_name, he.target_country_id, tc.country_name, "
    "he.leader_id, l.first_name, l.second_name, he.system_id, s.name, he.planet_id, p.planet_name, "
    "he.war_id, w.name, sd.text "
    "FROM historical_event he "
    "LEFT JOIN country c ON c.country_id = he.country_id "
    "LEFT JOIN country tc ON tc.country_id = he.target_country_id "
    "LEFT JOIN leader l ON l.leader_id = he.leader_id "
    "LEFT JOIN system s ON s.system_id = he.system_id "
    "LEFT JOIN planet p ON p.planet_id = he.planet_id "
    "LEFT JOIN war w ON w.war_id = he.war_id "
    "LEFT JOIN shared_description sd ON sd.description_id = he.description_id "
    "WHERE he.start_date_days >= ? AND he.start_date_days < ? AND he.event_type IN ({inl}) "
    "ORDER BY he.start_date_days DESC, he.event_type, he.historical_event_id"
)
_TEMPLATE_PART = re.compile(r"\{([a-z]+)\}")


def esc(s):
    return (s.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")
            .replace('"', "&#34;").replace("'", "&#39;"))


class Templates:
    def __init__(self, path):
        with open(path) as f:
            v = json.load(f)
        # pre-split: even list items are literal text, odd ones placeholders
        self.by_type = {k: (cat, _TEMPLATE_PART.split(t)) for k, (cat, t) in v["types"].items()}
        self.fallback = ("other", _TEMPLATE_PART.split(v["fallback"]))


def _date(days):
    return f"{days // 360 + 2200}.{days % 360 // 30 + 1:02}.{days % 30 + 1:02}"


def ledger_html(conn, r, tpl, game, types, mode="page", year=None):
    inl = ",".join("'" + t.replace("'", "''") + "'" for t in types)
    if mode == "all":
        lo, hi = -(2 ** 63) // 4, (2 ** 63 - 1) // 4
    elif mode == "year":
        lo, hi = (year - 2200) * 360, (year - 2199) * 360
    else:
        total = 0
        first = None
        last = 0
        for y, count in conn.execute(
            f"SELECT start_date_days / 360 AS y, count(*) FROM historical_event WHERE event_type IN ({inl}) "
            "GROUP BY y ORDER BY y DESC"
        ):
            if first is None:
                first = y
            last = y
            total += count
            if total >= PAGE_EVENTS:
                break
        lo, hi = (last * 360, (first + 1) * 360) if first is not None else (0, 0)

    out = []
    w = out.append
    cur_year = None
    render = r.render
    for (eid, et, start, end, cid, cname, tid, tname, lid, lfirst, lsecond, sid, sname, pid, pname,
         wid, wname, desc) in conn.execute(_LEDGER_SQL.format(inl=inl), (lo, hi)):
        y = start // 360 + 2200
        if y != cur_year:
            if cur_year is not None:
                w("</ul></section>\n")
            cur_year = y
            w(f'<section class="year" id="y{y}"><h3>{y}</h3><ul>\n')
        names = {}
        if cid is not None and cname is not None:
            names["country"] = ("country", cid, render(cname))
        if tid is not None and tname is not None:
            names["target"] = ("country", tid, render(tname))
        if sid is not None and sname is not None:
            names["system"] = ("system", sid, render(sname))
        if pid is not None and pname is not None:
            names["planet"] = ("planet", pid, render(pname))
        if wid is not None and wname is not None:
            names["war"] = ("war", wid, render(wname))
        if lfirst is not None and lid is not None:
            ln = render(lfirst)
            if lsecond and lsecond != '""':
                ln += " " + render(lsecond)
            names["leader"] = ("leader", lid, ln)
        if desc is not None:
            desc = render(desc) if desc.startswith("{") else r.lookup(desc)
        cat, parts = tpl.by_type.get(et) or tpl.fallback
        date = _date(start)
        if end is not None:
            date += " – " + _date(end)
        w(f'<li class="ev cat-{cat}" id="e{eid}"><span class="d">{date}</span> <span class="s">')
        for i, part in enumerate(parts):
            if not i % 2:
                w(part)
            elif part == "desc":
                if desc is not None:
                    w("<b>" + esc(desc) + "</b>")
            elif part == "type":
                w(esc(et))
            else:
                ent = names.get(part)
                if ent is not None:
                    w(f'<a class="ent ent-{part}" href="/history/{game}?{ent[0]}={ent[1]}">{esc(ent[2])}</a>')
        w("</span></li>\n")
    if cur_year is not None:
        w("</ul></section>\n")
    return "".join(out)


def graph_sqls(conn):
    """The graph path's SQL statements with their parameters, to time SQLite alone."""
    player = conn.execute("SELECT country_id FROM country WHERE is_player").fetchone()
    player = player[0] if player else -1
    sqls = [
        ("SELECT gamestate_id, date FROM gamestate ORDER BY date", ()),
        ("SELECT country_id, country_id_in_game, country_name, country_type, is_player FROM country", ()),
        (_CD_SQL, ()),
        ("SELECT description_id, text FROM shared_description", ()),
        (_BUDGET_SQL, (player,)),
        ("SELECT species_id, species_name, species_id_in_game FROM species", ()),
        ("SELECT faction_id, faction_name FROM political_faction", ()),
    ]
    for prefix, table, keycol in POPSTATS:
        extra = ", ps.faction_approval, ps.support" if prefix == "faction" else ""
        sqls.append((f"SELECT ps.country_data_id, ps.{keycol}, ps.pop_count, ps.happiness, ps.power, ps.crime{extra} "
                     f"FROM {table} ps JOIN country_data cd ON cd.country_data_id = ps.country_data_id WHERE cd.country_id = ?",
                     (player,)))
    sqls.append((
        "SELECT ps.countrydata_id, p.planet_name, p.planet_id_in_game, ps.pop_count, ps.happiness, ps.power, "
        "ps.crime, ps.migration, ps.free_amenities, ps.free_housing, ps.stability FROM planetstats ps "
        "JOIN country_data cd ON cd.country_data_id = ps.countrydata_id JOIN planet p ON p.planet_id = ps.planet_id "
        "WHERE cd.country_id = ?", (player,)))
    return sqls


def sql_only(conn, sqls):
    rows = 0
    for sql, params in sqls:
        rows += len(conn.execute(sql, params).fetchall())
    return rows
