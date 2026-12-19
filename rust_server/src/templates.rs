use crate::state::AppState;
use minijinja::{Environment, Value};
use std::path::Path;

pub const GAME_SECTIONS: &[(&str, &str, &str, &str)] = &[
    ("overview", "Overview", "overview", "o"),
    ("graphs", "Graphs", "graphs", "g"),
    ("galaxy", "Galaxy Map", "galaxy", "m"),
    ("ledger", "Event Ledger", "ledger", "l"),
    ("codex", "Codex", "codex", "c"),
    ("activity", "Activity", "activity", "a"),
];

pub fn section_label(section: &str) -> &'static str {
    match section {
        "overview" => "Overview",
        "graphs" => "Graphs",
        "galaxy" => "Galaxy Map",
        "ledger" => "Event Ledger",
        "codex" => "Codex",
        "activity" => "Activity",
        "games" => "Games",
        "import" => "Import Saves",
        "settings" => "Settings",
        _ => "Stellaris Dashboard",
    }
}

pub fn section_url(section: &str, game_id: &str, tab: Option<&str>) -> String {
    let enc_g = urlencoding::encode(game_id);
    match section {
        "graphs" => match tab {
            Some(t) if !t.is_empty() => format!("/timeline/?game_name={}&tab={}", enc_g, urlencoding::encode(t)),
            _ => format!("/timeline/?game_name={}", enc_g),
        },
        "overview" => format!("/overview/{}", enc_g),
        "galaxy" => format!("/galaxy/{}", enc_g),
        "ledger" => format!("/history/{}", enc_g),
        "codex" => format!("/codex/{}", enc_g),
        "activity" => format!("/activity/{}", enc_g),
        _ => "/".into(),
    }
}

pub fn chip_version(href: &str, state: &str, label: &str, title: &str, date: &str) -> String {
    use blake2::{Blake2s256, Digest};
    let mut h = Blake2s256::new();
    for s in [href, state, label, title, date] {
        h.update(s.as_bytes());
        h.update(b"\0");
    }
    let out = h.finalize();
    crate::config::hex_short(&out[..6])
}

pub fn make_run_chip(game_id: Option<&str>, date: Option<&str>) -> Value {
    let gid = game_id.unwrap_or("");
    let dt = date.unwrap_or("");
    let href = if gid.is_empty() {
        "/activity/".to_string()
    } else {
        format!("/activity/{}", urlencoding::encode(gid))
    };
    let state = "off";
    let label = "Read-only";
    let title = "Rust serving layer (read-only)";
    let version = chip_version(&href, state, label, title, dt);
    minijinja::context! {
        game_id => gid,
        date => dt,
        state => state,
        label => label,
        title => title,
        seq => 0,
        fresh => false,
        href => href,
        version => version,
    }
}

pub fn build_env(templates_dir: &Path) -> Environment<'static> {
    let mut env = Environment::new();
    env.set_loader(minijinja::path_loader(templates_dir));
    env.add_function("section_url", |section: String, game_id: String, tab: Option<String>| {
        section_url(&section, &game_id, tab.as_deref())
    });
    env.add_function("section_label", |section: String| section_label(&section));
    env.add_function("graph_tab_label", |tab: String| tab);
    env.add_function("html_lang", || "en");
    env.add_function("static_url", |filename: String| format!("/assets/{}", filename));
    env.add_function("run_chip", |game_id: Option<String>, date: Option<String>| {
        make_run_chip(game_id.as_deref(), date.as_deref())
    });
    env.add_filter("striptags_len", |s: String| strip_html_tags(&s).trim().chars().count());
    env.add_filter("striptags_text", |s: String| strip_html_tags(&s));
    env.add_filter("count_sep", |s: String, sep: String| {
        if s.is_empty() { 0 } else { s.matches(&sep).count() + 1 }
    });
    env
}

pub fn strip_html_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for ch in s.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

pub fn shell_ctx(
    state: &AppState,
    section: &str,
    game_name: Option<&str>,
    country: Option<&str>,
    current_date: Option<&str>,
) -> (Vec<Value>, Vec<Value>, Vec<String>) {
    let sections = GAME_SECTIONS
        .iter()
        .map(|(key, label, icon, shortcut)| {
            minijinja::context! {
                key => *key,
                label => *label,
                icon => *icon,
                shortcut => *shortcut,
            }
        })
        .collect();
    let games = state
        .game_index
        .available_games()
        .into_iter()
        .map(|g| minijinja::Value::from_serialize(&g))
        .collect();
    let tabs = state.config.tab_names();
    let _ = (section, game_name, country, current_date);
    (sections, games, tabs)
}

pub fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}
