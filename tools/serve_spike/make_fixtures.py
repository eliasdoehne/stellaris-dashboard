"""Write the fixture files both spikes share: a synthetic localisation mapping (every name key in the
DB maps to a prettified text, plus the format templates real games use), one sentence template per
event type (category + English sentence pattern derived from event_registry's tiers/categories) and
the event-type lists of the ledger levels.

usage: python make_fixtures.py <db> <outdir>   (run with the app's venv, PYTHONPATH=<repo>)
"""
import json
import sqlite3
import sys
from pathlib import Path


def collect_keys(v, out):
    if isinstance(v, dict):
        k = v.get("key")
        if isinstance(k, str):
            out.add(k)
        for x in v.values():
            collect_keys(x, out)
    elif isinstance(v, list):
        for x in v:
            collect_keys(x, out)


def main():
    db, outdir = sys.argv[1], Path(sys.argv[2])
    outdir.mkdir(parents=True, exist_ok=True)
    c = sqlite3.connect(db)
    keys = set()
    for table, col in [("country", "country_name"), ("leader", "first_name"), ("leader", "second_name"),
                       ("system", "name"), ("planet", "planet_name"), ("war", "name"),
                       ("species", "species_name"), ("political_faction", "faction_name"),
                       ("shared_description", "text")]:
        for (s,) in c.execute(f"SELECT {col} FROM {table}"):
            if not s:
                continue
            if s.startswith("{"):
                try:
                    collect_keys(json.loads(s), keys)
                except ValueError:
                    pass
            else:
                keys.add(s)
    mapping = {}
    for k in keys:
        if k.startswith("%"):
            continue
        pretty = k
        for p in ("SPEC_", "NAME_", "PRESCRIPTED_", "EMPIRE_DESIGN_"):
            pretty = pretty.removeprefix(p)
        mapping[k] = pretty.replace("_", " ").strip().title()
    mapping.update({
        "PLANET_NAME_FORMAT": "<PARENT> <NUMERAL>",
        "STAR_NAME_1_OF_1": "<NAME>",
        "war_vs_adjectives": "$1$-$2$ $3$",
        "TWO_NAMES_FORMAT": "$1$ $2$",
        "%ADJECTIVE%": "%adjective% $1$",
        "%LEADER_1%": "$1$ $2$",
        "%LEADER_2%": "$1$ $2$",
    })
    (outdir / "mapping.json").write_text(json.dumps(mapping))

    from stellarisdashboard.dashboard_app import event_registry
    from stellarisdashboard.dashboard_app.event_registry import Tier

    types = {}
    notable = []
    everything = []
    db_types = {t for (t,) in c.execute("SELECT DISTINCT event_type FROM historical_event")}
    for name, d in event_registry.REGISTRY.items():
        cat = d.category.name.lower() if d.category else "other"
        # a generic but realistic sentence: every entity slot the event may carry
        types[name] = [cat, "The {country} – " + name.replace("_", " ") + ": {desc} {leader} {target} {system} {planet} {war}"]
        everything.append(name)
        if d.tier >= Tier.MAJOR:
            notable.append(name)
    everything += sorted(db_types - set(everything))
    years = [y for (y,) in c.execute("SELECT DISTINCT start_date_days / 360 + 2200 FROM historical_event ORDER BY 1")]
    (outdir / "templates.json").write_text(json.dumps({"types": types, "fallback": "{country}: {type} {desc}"}))
    (outdir / "types.json").write_text(json.dumps({"notable": notable, "everything": everything,
                                                    "mid_year": years[len(years) // 2]}))
    sys.path.insert(0, str(Path(__file__).parent))
    import spike_py
    (outdir / "graph_sql.json").write_text(json.dumps(spike_py.graph_sqls(c)))
    print(len(mapping), "keys;", len(notable), "notable /", len(everything), "types; mid year", years[len(years) // 2])


if __name__ == "__main__":
    main()
