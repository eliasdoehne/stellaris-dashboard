//! Ledger spike: the events of a page of years (or one year, or all), with every entity name
//! resolved and rendered into an HTML fragment. Same spec and byte-identical output as
//! spike_py.ledger_html.
use rusqlite::Connection;
use rustc_hash::FxHashMap;

use crate::jw;
use crate::names::Renderer;

pub const PAGE_EVENTS: i64 = 120;

pub enum Mode {
    Page,
    Year(i64),
    All,
}

pub struct Templates {
    pub by_type: FxHashMap<String, (String, String)>, // event_type -> (category, template)
    pub fallback: String,
}

impl Templates {
    pub fn from_json_file(path: &str) -> Self {
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(path).expect("templates")).unwrap();
        let mut by_type = FxHashMap::default();
        for (k, t) in v["types"].as_object().unwrap() {
            by_type.insert(
                k.clone(),
                (t[0].as_str().unwrap().to_string(), t[1].as_str().unwrap().to_string()),
            );
        }
        Templates { by_type, fallback: v["fallback"].as_str().unwrap().to_string() }
    }
}

fn in_list(types: &[String]) -> String {
    let mut s = String::new();
    for (i, t) in types.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        s.push('\'');
        s.push_str(&t.replace('\'', "''"));
        s.push('\'');
    }
    s
}

fn date(out: &mut String, days: i64) {
    let y = days.div_euclid(360) + 2200;
    let m = days.rem_euclid(360) / 30 + 1;
    let d = days.rem_euclid(30) + 1;
    out.push_str(&format!("{y}.{m:02}.{d:02}"));
}


pub fn ledger_html(
    conn: &Connection,
    r: &mut Renderer,
    tpl: &Templates,
    game: &str,
    types: &[String],
    mode: Mode,
) -> rusqlite::Result<String> {
    let inl = in_list(types);
    // years to show
    let (lo, hi) = match mode {
        Mode::All => (i64::MIN / 4, i64::MAX / 4),
        Mode::Year(y) => ((y - 2200) * 360, (y - 2199) * 360),
        Mode::Page => {
            let mut st = conn.prepare_cached(&format!(
                "SELECT start_date_days / 360 AS y, count(*) FROM historical_event WHERE event_type IN ({inl}) \
                 GROUP BY y ORDER BY y DESC"
            ))?;
            let mut rows = st.query([])?;
            let mut total = 0;
            let mut first = None;
            let mut last = 0;
            while let Some(row) = rows.next()? {
                let y: i64 = row.get(0)?;
                if first.is_none() {
                    first = Some(y);
                }
                last = y;
                total += row.get::<_, i64>(1)?;
                if total >= PAGE_EVENTS {
                    break;
                }
            }
            match first {
                Some(f) => (last * 360, (f + 1) * 360),
                None => (0, 0),
            }
        }
    };
    let sql = format!(
        "SELECT he.historical_event_id, he.event_type, he.start_date_days, he.end_date_days, \
         he.country_id, c.country_name, he.target_country_id, tc.country_name, \
         he.leader_id, l.first_name, l.second_name, he.system_id, s.name, he.planet_id, p.planet_name, \
         he.war_id, w.name, sd.text \
         FROM historical_event he \
         LEFT JOIN country c ON c.country_id = he.country_id \
         LEFT JOIN country tc ON tc.country_id = he.target_country_id \
         LEFT JOIN leader l ON l.leader_id = he.leader_id \
         LEFT JOIN system s ON s.system_id = he.system_id \
         LEFT JOIN planet p ON p.planet_id = he.planet_id \
         LEFT JOIN war w ON w.war_id = he.war_id \
         LEFT JOIN shared_description sd ON sd.description_id = he.description_id \
         WHERE he.start_date_days >= ?1 AND he.start_date_days < ?2 AND he.event_type IN ({inl}) \
         ORDER BY he.start_date_days DESC, he.event_type, he.historical_event_id"
    );
    let mut st = conn.prepare_cached(&sql)?;
    let mut rows = st.query([lo, hi])?;
    let mut out = String::with_capacity(1 << 16);
    let mut cur_year = i64::MIN;
    let mut names: Vec<(&'static str, Option<i64>, String)> = Vec::with_capacity(7);
    while let Some(row) = rows.next()? {
        let id: i64 = row.get(0)?;
        let et: String = row.get(1)?;
        let start: i64 = row.get(2)?;
        let end: Option<i64> = row.get(3)?;
        let year = start.div_euclid(360) + 2200;
        if year != cur_year {
            if cur_year != i64::MIN {
                out.push_str("</ul></section>\n");
            }
            cur_year = year;
            out.push_str("<section class=\"year\" id=\"y");
            jw::int(&mut out, year);
            out.push_str("\"><h3>");
            jw::int(&mut out, year);
            out.push_str("</h3><ul>\n");
        }
        // resolve names
        names.clear();
        let leader = {
            let f: Option<String> = row.get(9)?;
            let s: Option<String> = row.get(10)?;
            f.map(|f| {
                let mut n = r.render(&f);
                if let Some(s) = s {
                    if !s.is_empty() && s != "\"\"" {
                        n.push(' ');
                        n.push_str(&r.render(&s));
                    }
                }
                n
            })
        };
        for (kind, idc, namec) in [("country", 4, 5), ("target", 6, 7), ("system", 11, 12), ("planet", 13, 14), ("war", 15, 16)] {
            let eid: Option<i64> = row.get(idc)?;
            let nm: Option<String> = row.get(namec)?;
            if let (Some(eid), Some(nm)) = (eid, nm) {
                names.push((kind, Some(eid), r.render(&nm)));
            }
        }
        if let (Some(l), Some(lid)) = (leader, row.get::<_, Option<i64>>(8)?) {
            names.push(("leader", Some(lid), l));
        }
        let desc: Option<String> = row.get(17)?;
        let desc = desc.map(|d| if d.starts_with('{') { r.render(&d) } else { r.lookup(&d) });

        let (cat, template) = match tpl.by_type.get(&et) {
            Some((c, t)) => (c.as_str(), t.as_str()),
            None => ("other", tpl.fallback.as_str()),
        };
        out.push_str("<li class=\"ev cat-");
        out.push_str(cat);
        out.push_str("\" id=\"e");
        jw::int(&mut out, id);
        out.push_str("\"><span class=\"d\">");
        date(&mut out, start);
        if let Some(e) = end {
            out.push_str(" – ");
            date(&mut out, e);
        }
        out.push_str("</span> <span class=\"s\">");
        // expand {placeholders}
        let mut rest = template;
        while let Some(open) = rest.find('{') {
            out.push_str(&rest[..open]);
            let close = rest[open..].find('}').map(|c| open + c).unwrap_or(rest.len() - 1);
            let ph = &rest[open + 1..close];
            if ph == "desc" {
                if let Some(d) = &desc {
                    out.push_str("<b>");
                    jw::html(&mut out, d);
                    out.push_str("</b>");
                }
            } else if ph == "type" {
                jw::html(&mut out, &et);
            } else if let Some((kind, eid, nm)) = names.iter().find(|n| n.0 == ph) {
                let qk = if *kind == "target" { "country" } else { kind };
                out.push_str("<a class=\"ent ent-");
                out.push_str(kind);
                out.push_str("\" href=\"/history/");
                out.push_str(game);
                out.push('?');
                out.push_str(qk);
                out.push('=');
                jw::int(&mut out, eid.unwrap_or(-1));
                out.push_str("\">");
                jw::html(&mut out, nm);
                out.push_str("</a>");
            }
            rest = &rest[close + 1..];
        }
        out.push_str(rest);
        out.push_str("</span></li>\n");
    }
    if cur_year != i64::MIN {
        out.push_str("</ul></section>\n");
    }
    Ok(out)
}
