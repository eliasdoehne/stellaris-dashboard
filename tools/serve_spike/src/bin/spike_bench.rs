//! Standalone timing of the spike paths (no Python in the process).
//! usage: spike_bench <db> <mapping.json> <templates.json> <types.json> <game> <reps>
//! prints one JSON line per measurement; "cold" = fresh connection + empty name cache.
use serve_spike::{graph, ledger, names::Renderer, open};
use std::time::Instant;

fn rss_kb(field: &str) -> u64 {
    let s = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    s.lines().find(|l| l.starts_with(field)).and_then(|l| l.split_whitespace().nth(1)).and_then(|v| v.parse().ok()).unwrap_or(0)
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (db, mapping, templates, types_path, game) = (&a[1], &a[2], &a[3], &a[4], &a[5]);
    let reps: usize = a.get(6).map(|s| s.parse().unwrap()).unwrap_or(5);
    let types: serde_json::Value = serde_json::from_slice(&std::fs::read(types_path).unwrap()).unwrap();
    let get = |k: &str| -> Vec<String> { types[k].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect() };
    let (notable, everything) = (get("notable"), get("everything"));
    let mid_year: i64 = types["mid_year"].as_i64().unwrap();
    println!("{{\"label\":\"rust idle\",\"rss_kb\":{},\"hwm_kb\":{}}}", rss_kb("VmRSS:"), rss_kb("VmHWM:"));
    let tpl = ledger::Templates::from_json_file(templates);
    let report = |label: &str, times: &mut Vec<f64>, bytes: usize| {
        times.sort_by(|a, b| a.partial_cmp(b).unwrap());
        println!(
            "{{\"label\":\"{label}\",\"median_ms\":{:.2},\"min_ms\":{:.2},\"bytes\":{bytes},\"rss_kb\":{},\"hwm_kb\":{}}}",
            times[times.len() / 2], times[0], rss_kb("VmRSS:"), rss_kb("VmHWM:")
        );
    };
    let sqls: Vec<(String, Vec<i64>)> = serde_json::from_slice::<Vec<(String, Vec<i64>)>>(
        &std::fs::read(std::path::Path::new(types_path).with_file_name("graph_sql.json")).unwrap(),
    )
    .unwrap();
    let sql_only = |c: &rusqlite::Connection| -> String {
        let mut cells = 0usize;
        for (sql, p) in &sqls {
            let t = Instant::now();
            let mut st = c.prepare_cached(sql).unwrap();
            let ncol = st.column_count();
            let mut rows = st.query(rusqlite::params_from_iter(p.iter())).unwrap();
            while let Some(row) = rows.next().unwrap() {
                for i in 0..ncol {
                    if let Ok(rusqlite::types::ValueRef::Text(t)) = row.get_ref(i) {
                        cells += t.len();
                    }
                    cells += 1;
                }
            }
            if std::env::var("SQL_TIMES").is_ok() {
                eprintln!("{:8.2} ms {}", t.elapsed().as_secs_f64() * 1000.0, &sql[..sql.len().min(90)]);
            }
        }
        cells.to_string()
    };
    type Job<'a> = Box<dyn Fn(&rusqlite::Connection, &mut Renderer) -> String + 'a>;
    let jobs: Vec<(&str, Job)> = vec![
        ("graph sql only", Box::new(|c, _r| sql_only(c))),
        ("graph all plots", Box::new(|c, r| graph::graph_json(c, r, 500).unwrap())),
        ("graph all plots full-res", Box::new(|c, r| graph::graph_json(c, r, 0).unwrap())),
        ("ledger page notable", Box::new(|c, r| ledger::ledger_html(c, r, &tpl, game, &notable, ledger::Mode::Page).unwrap())),
        ("ledger page everything", Box::new(|c, r| ledger::ledger_html(c, r, &tpl, game, &everything, ledger::Mode::Page).unwrap())),
        ("ledger year everything", Box::new(|c, r| ledger::ledger_html(c, r, &tpl, game, &everything, ledger::Mode::Year(mid_year)).unwrap())),
        ("ledger all everything", Box::new(|c, r| ledger::ledger_html(c, r, &tpl, game, &everything, ledger::Mode::All).unwrap())),
    ];
    for (label, job) in &jobs {
        // cold: new connection, new renderer (empty name cache) each rep
        let mut cold = vec![];
        let mut bytes = 0;
        for _ in 0..reps {
            let t = Instant::now();
            let c = open(db).unwrap();
            let mut r = Renderer::from_json_file(mapping);
            bytes = job(&c, &mut r).len();
            cold.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        report(&format!("rust cold {label}"), &mut cold, bytes);
        let c = open(db).unwrap();
        let mut r = Renderer::from_json_file(mapping);
        job(&c, &mut r);
        let mut warm = vec![];
        for _ in 0..reps {
            let t = Instant::now();
            bytes = job(&c, &mut r).len();
            warm.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        report(&format!("rust warm {label}"), &mut warm, bytes);
    }
    if a.len() > 7 {
        // dump outputs for parity checks
        let c = open(db).unwrap();
        let mut r = Renderer::from_json_file(mapping);
        std::fs::write(format!("{}/rust_graph.json", a[7]), graph::graph_json(&c, &mut r, 500).unwrap()).unwrap();
        std::fs::write(format!("{}/rust_ledger_page.html", a[7]), ledger::ledger_html(&c, &mut r, &tpl, game, &notable, ledger::Mode::Page).unwrap()).unwrap();
        std::fs::write(format!("{}/rust_ledger_year.html", a[7]), ledger::ledger_html(&c, &mut r, &tpl, game, &everything, ledger::Mode::Year(mid_year)).unwrap()).unwrap();
    }
}
