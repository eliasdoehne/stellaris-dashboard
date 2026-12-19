use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const MARKET_TAB: &str = "Markets";
pub const VERSION: &str = "8.1.0";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarketResource {
    pub name: String,
    pub base_price: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarketFeeEntry {
    pub date: String,
    pub fee: f64,
}

#[derive(Debug, Clone)]
pub struct AppConfig {
    pub base_output_path: PathBuf,
    pub stellaris_install_path: PathBuf,
    pub stellaris_user_data_path: PathBuf,
    pub save_file_path: PathBuf,
    pub stellaris_language: String,
    pub dashboard_language: String,
    pub show_everything: bool,
    pub show_all_country_types: bool,
    pub hide_other_players: bool,
    pub filter_events_by_type: bool,
    pub mp_username: String,
    pub check_version: bool,
    pub plot_time_resolution: usize,
    pub plot_height: usize,
    pub tab_layout: Vec<(String, Vec<String>)>,
    pub market_resources: Vec<MarketResource>,
    pub market_fee: Vec<MarketFeeEntry>,
    pub host: String,
    pub port: u16,
    pub assets_override_dir: PathBuf,
    pub assets_fallback_dir: PathBuf,
    pub templates_dir: PathBuf,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct RawConfigFile {
    base_output_path: Option<String>,
    stellaris_install_path: Option<String>,
    stellaris_user_data_path: Option<String>,
    save_file_path: Option<String>,
    stellaris_language: Option<String>,
    dashboard_language: Option<String>,
    show_everything: Option<bool>,
    show_all_country_types: Option<bool>,
    hide_other_players: Option<bool>,
    filter_events_by_type: Option<bool>,
    mp_username: Option<String>,
    check_version: Option<bool>,
    plot_time_resolution: Option<usize>,
    plot_height: Option<usize>,
    tab_layout: Option<serde_yaml_ng::Mapping>,
    market_resources: Option<Vec<MarketResource>>,
    market_fee: Option<Vec<MarketFeeEntry>>,
    host: Option<String>,
    port: Option<u16>,
}

pub fn default_tab_layout() -> Vec<(String, Vec<String>)> {
    vec![
        (
            "Budget".into(),
            vec![
                "energy_budget",
                "mineral_budget",
                "food_budget",
                "consumer_goods_budget",
                "alloys_budget",
                "trade_budget",
                "influence_budget",
                "unity_budget",
                "volatile_motes_budget",
                "exotic_gases_budget",
                "rare_crystals_budget",
                "living_metal_budget",
                "zro_budget",
                "dark_matter_budget",
                "nanites_budget",
                "minor_artifacts_budget",
                "astral_threads_budget",
                "biomass_budget",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
        ),
        (
            "Economy".into(),
            vec![
                "net_energy_income_graph",
                "net_mineral_income_graph",
                "net_food_income_graph",
                "net_consumer_goods_income_graph",
                "net_alloys_income_graph",
                "net_trade_income_graph",
                "net_biomass_income_graph",
                "empire_size_graph",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
        ),
        (
            "Demographics".into(),
            vec![
                "species_distribution_graph",
                "job_distribution_graph",
                "ethos_distribution_graph",
                "strata_distribution_graph",
                "faction_distribution_graph",
                "planet_pop_distribution_graph",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
        ),
        (
            "Pops".into(),
            vec![
                "species_happiness_graph",
                "species_crime_graph",
                "species_power_graph",
                "job_happiness_graph",
                "job_crime_graph",
                "job_power_graph",
                "ethos_happiness_graph",
                "ethos_crime_graph",
                "ethos_power_graph",
                "faction_approval_graph",
                "faction_happiness_graph",
                "faction_support_graph",
                "faction_crime_graph",
                "faction_power_graph",
                "strata_happiness_graph",
                "strata_crime_graph",
                "strata_power_graph",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
        ),
        (
            "Planets".into(),
            vec![
                "planet_count_graph",
                "planet_stability_graph",
                "planet_happiness_graph",
                "planet_amenities_graph",
                "planet_housing_graph",
                "planet_crime_graph",
                "planet_power_graph",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
        ),
        (
            "Science".into(),
            vec![
                "technology_progress_graph",
                "research_output_graph",
                "research_output_by_category_graph",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
        ),
        (
            "Military".into(),
            vec![
                "fleet_size_graph",
                "military_power_graph",
                "fleet_composition_graph",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
        ),
        (
            "Victory".into(),
            vec![
                "victory_rank_graph",
                "victory_score_graph",
                "victory_economy_score_graph",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
        ),
        (MARKET_TAB.into(), vec![]),
    ]
}

pub fn default_market_resources() -> Vec<MarketResource> {
    let entries: &[(&str, Option<f64>)] = &[
        ("energy", Some(1.0)),
        ("minerals", Some(1.0)),
        ("food", Some(1.0)),
        ("physics_research", None),
        ("society_research", None),
        ("engineering_research", None),
        ("influence", None),
        ("unity", None),
        ("trade", None),
        ("consumer_goods", Some(2.0)),
        ("alloys", Some(4.0)),
        ("volatile_motes", Some(10.0)),
        ("exotic_gases", Some(10.0)),
        ("rare_crystals", Some(10.0)),
        ("sr_living_metal", Some(20.0)),
        ("sr_zro", Some(20.0)),
        ("sr_dark_matter", Some(20.0)),
        ("nanites", None),
        ("minor_artifacts", None),
        ("astral_threads", None),
        ("biomass", None),
        ("menace", None),
        ("advanced_logic", None),
        ("feral_insight", None),
    ];
    entries
        .iter()
        .map(|(n, p)| MarketResource {
            name: (*n).into(),
            base_price: *p,
        })
        .collect()
}

pub fn default_market_fee() -> Vec<MarketFeeEntry> {
    vec![MarketFeeEntry {
        date: "2200.01.01".into(),
        fee: 0.3,
    }]
}

fn default_user_data_path() -> PathBuf {
    if cfg!(windows) {
        if let Some(home) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
            let onedrive = home.join("OneDrive/Documents/Paradox Interactive/Stellaris");
            if onedrive.exists() {
                return onedrive;
            }
            return home.join("Documents/Paradox Interactive/Stellaris");
        }
    } else if cfg!(target_os = "linux") {
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            return home.join(".local/share/Paradox Interactive/Stellaris");
        }
    } else if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        return home.join("Documents/Paradox Interactive/Stellaris");
    }
    PathBuf::from(".")
}

fn default_install_path() -> PathBuf {
    let mut candidates = vec![PathBuf::from(
        "C:/Program Files (x86)/Steam/steamapps/common/Stellaris",
    )];
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        candidates.push(home.join(".steam/steamapps/common/Stellaris"));
        candidates.push(home.join(".steam/root/steamapps/common/Stellaris"));
    }
    for c in candidates {
        if c.exists() {
            return c;
        }
    }
    PathBuf::from(".")
}

impl Default for AppConfig {
    fn default() -> Self {
        let user_data = default_user_data_path();
        let save_file_path = user_data.join("save games");
        let base_output_path = std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join("output");
        Self {
            base_output_path,
            stellaris_install_path: default_install_path(),
            stellaris_user_data_path: user_data,
            save_file_path,
            stellaris_language: "l_english".into(),
            dashboard_language: "auto".into(),
            show_everything: false,
            show_all_country_types: false,
            hide_other_players: true,
            filter_events_by_type: true,
            mp_username: String::new(),
            check_version: true,
            plot_time_resolution: 500,
            plot_height: 640,
            tab_layout: default_tab_layout(),
            market_resources: default_market_resources(),
            market_fee: default_market_fee(),
            host: "127.0.0.1".into(),
            port: 28053,
            assets_override_dir: PathBuf::from("rust_server/assets"),
            assets_fallback_dir: PathBuf::from("stellarisdashboard/dashboard_app/assets"),
            templates_dir: PathBuf::from("rust_server/templates"),
        }
    }
}

impl AppConfig {
    pub fn load(config_path: Option<&Path>) -> Self {
        let mut cfg = Self::default();
        let path_to_read = config_path
            .map(PathBuf::from)
            .or_else(|| {
                let p = PathBuf::from("config.yml");
                p.exists().then_some(p)
            });

        if let Some(p) = path_to_read {
            match std::fs::read_to_string(&p) {
                Ok(text) => match serde_yaml_ng::from_str::<RawConfigFile>(&text) {
                    Ok(raw) => {
                        if let Some(v) = raw.base_output_path {
                            cfg.base_output_path = PathBuf::from(v);
                        }
                        if let Some(v) = raw.stellaris_install_path {
                            cfg.stellaris_install_path = PathBuf::from(v);
                        }
                        if let Some(v) = raw.stellaris_user_data_path {
                            cfg.stellaris_user_data_path = PathBuf::from(v);
                        }
                        if let Some(v) = raw.save_file_path {
                            cfg.save_file_path = PathBuf::from(v);
                        }
                        if let Some(v) = raw.stellaris_language {
                            cfg.stellaris_language = v;
                        }
                        if let Some(v) = raw.dashboard_language {
                            cfg.dashboard_language = v;
                        }
                        if let Some(v) = raw.show_everything {
                            cfg.show_everything = v;
                        }
                        if let Some(v) = raw.show_all_country_types {
                            cfg.show_all_country_types = v;
                        }
                        if let Some(v) = raw.hide_other_players {
                            cfg.hide_other_players = v;
                        }
                        if let Some(v) = raw.filter_events_by_type {
                            cfg.filter_events_by_type = v;
                        }
                        if let Some(v) = raw.mp_username {
                            cfg.mp_username = v;
                        }
                        if let Some(v) = raw.check_version {
                            cfg.check_version = v;
                        }
                        if let Some(v) = raw.plot_time_resolution {
                            cfg.plot_time_resolution = v;
                        }
                        if let Some(v) = raw.plot_height {
                            cfg.plot_height = v;
                        }
                        if let Some(map) = raw.tab_layout {
                            let mut tabs = Vec::new();
                            for (k, v) in map {
                                if let Some(name) = k.as_str() {
                                    let ids = v
                                        .as_sequence()
                                        .map(|seq| {
                                            seq.iter()
                                                .filter_map(|i| i.as_str().map(String::from))
                                                .collect()
                                        })
                                        .unwrap_or_default();
                                    tabs.push((name.to_string(), ids));
                                }
                            }
                            if !tabs.is_empty() {
                                cfg.tab_layout = tabs;
                            }
                        }
                        if let Some(v) = raw.market_resources {
                            cfg.market_resources = v;
                        }
                        if let Some(v) = raw.market_fee {
                            cfg.market_fee = v;
                        }
                        if let Some(v) = raw.host {
                            cfg.host = v;
                        }
                        if let Some(v) = raw.port {
                            cfg.port = v;
                        }
                    }
                    Err(e) => eprintln!("Warning: could not parse config {}: {}", p.display(), e),
                },
                Err(e) => eprintln!("Warning: could not read config {}: {}", p.display(), e),
            }
        }
        cfg
    }

    pub fn db_path(&self) -> PathBuf {
        self.base_output_path.join("db")
    }

    pub fn db_file(&self, game_id: &str) -> PathBuf {
        self.db_path().join(format!("{}.db", game_id))
    }

    pub fn save_file_path_is_valid(&self) -> bool {
        self.save_file_path.is_dir()
    }

    pub fn stellaris_install_path_is_valid(&self) -> bool {
        self.stellaris_install_path.join("localisation").is_dir()
            || self.stellaris_install_path.join("flags").is_dir()
    }

    pub fn stellaris_user_data_path_is_valid(&self) -> bool {
        self.stellaris_user_data_path.join("dlc_load.json").is_file()
    }

    pub fn tab_names(&self) -> Vec<String> {
        self.tab_layout.iter().map(|(k, _)| k.clone()).collect()
    }

    pub fn tab_plot_ids(&self, tab: &str) -> Option<&[String]> {
        self.tab_layout
            .iter()
            .find(|(k, _)| k == tab)
            .map(|(_, v)| v.as_slice())
    }

    pub fn game_data_dirs(&self) -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        if self.stellaris_install_path.exists() {
            dirs.push(self.stellaris_install_path.clone());
        }
        // Check enabled mods in dlc_load.json
        let dlc_load = self.stellaris_user_data_path.join("dlc_load.json");
        if let Ok(text) = std::fs::read_to_string(&dlc_load) {
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) {
                if let Some(mods) = val.get("enabled_mods").and_then(|m| m.as_array()) {
                    for mod_entry in mods {
                        if let Some(rel) = mod_entry.as_str() {
                            let mod_file = self.stellaris_user_data_path.join(rel);
                            if let Some(mod_dir) = parse_mod_descriptor_path(&mod_file, &self.stellaris_user_data_path) {
                                if mod_dir.is_dir() {
                                    dirs.push(mod_dir);
                                }
                            }
                        }
                    }
                }
            }
        }
        dirs
    }

    pub fn localization_files(&self) -> Vec<PathBuf> {
        let mut files = Vec::new();
        let lang = &self.stellaris_language;
        let lang_dir_name = lang.strip_prefix("l_").unwrap_or(lang);
        for data_dir in self.game_data_dirs() {
            let loc_root = data_dir.join("localisation");
            if !loc_root.is_dir() {
                continue;
            }
            let candidates = [
                loc_root.join(lang_dir_name),
                loc_root.join(lang),
                loc_root.join("english"),
            ];
            let mut found_in_dir = Vec::new();
            for cand in &candidates {
                if cand.is_dir() {
                    collect_yml_files(cand, lang, &mut found_in_dir);
                    if !found_in_dir.is_empty() {
                        break;
                    }
                }
            }
            // Fallback: check top-level localisation/*.yml for mods
            if found_in_dir.is_empty() {
                collect_yml_files(&loc_root, lang, &mut found_in_dir);
            }
            // Sort so `replace/` files load last and override base strings
            found_in_dir.sort_by(|a, b| {
                let a_rep = a.to_string_lossy().contains("replace");
                let b_rep = b.to_string_lossy().contains("replace");
                a_rep.cmp(&b_rep).then_with(|| a.cmp(b))
            });
            files.extend(found_in_dir);
        }
        files
    }

    pub fn visibility_hash(&self) -> String {
        use blake2::{Blake2s256, Digest};
        let mut hasher = Blake2s256::new();
        hasher.update(if self.show_everything { b"1" } else { b"0" });
        hasher.update(b"\0");
        hasher.update(if self.hide_other_players { b"1" } else { b"0" });
        hasher.update(b"\0");
        hasher.update(if self.show_all_country_types { b"1" } else { b"0" });
        hasher.update(b"\0");
        hasher.update(self.mp_username.as_bytes());
        hasher.update(b"\0");
        hasher.update(self.stellaris_language.as_bytes());
        hasher.update(b"\0");
        hasher.update(self.base_output_path.to_string_lossy().as_bytes());
        hasher.update(b"\0");
        hasher.update(self.stellaris_install_path.to_string_lossy().as_bytes());
        let digest = hasher.finalize();
        hex_short(&digest[..5])
    }

    pub fn graph_config_hash(&self) -> String {
        use blake2::{Blake2s256, Digest};
        let mut hasher = Blake2s256::new();
        hasher.update(self.visibility_hash().as_bytes());
        hasher.update(b"\0");
        hasher.update(self.plot_time_resolution.to_le_bytes());
        hasher.update(b"\0");
        if let Ok(j) = serde_json::to_vec(&self.market_resources) {
            hasher.update(&j);
        }
        hasher.update(b"\0");
        if let Ok(j) = serde_json::to_vec(&self.market_fee) {
            hasher.update(&j);
        }
        let digest = hasher.finalize();
        hex_short(&digest[..5])
    }

    pub fn settings_summary(&self) -> BTreeMap<&'static str, String> {
        let mut m = BTreeMap::new();
        m.insert("base_output_path", self.base_output_path.display().to_string());
        m.insert("stellaris_install_path", self.stellaris_install_path.display().to_string());
        m.insert("stellaris_user_data_path", self.stellaris_user_data_path.display().to_string());
        m.insert("save_file_path", self.save_file_path.display().to_string());
        m.insert("stellaris_language", self.stellaris_language.clone());
        m.insert("show_everything", self.show_everything.to_string());
        m.insert("show_all_country_types", self.show_all_country_types.to_string());
        m.insert("hide_other_players", self.hide_other_players.to_string());
        m.insert("filter_events_by_type", self.filter_events_by_type.to_string());
        m.insert("plot_time_resolution", self.plot_time_resolution.to_string());
        m.insert("plot_height", self.plot_height.to_string());
        m
    }
}

pub fn hex_short(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut s, "{:02x}", b);
    }
    s
}

fn parse_mod_descriptor_path(mod_file: &Path, user_data: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(mod_file).ok()?;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("path=") {
            let unquoted = rest.trim().trim_matches('"');
            let p = PathBuf::from(unquoted);
            if p.is_absolute() {
                return Some(p);
            }
            return Some(user_data.join(p));
        }
    }
    None
}

fn collect_yml_files(dir: &Path, lang: &str, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut subdirs = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            subdirs.push(path);
        } else if path.extension().and_then(|e| e.to_str()) == Some("yml") {
            if file_matches_language(&path, lang) {
                out.push(path);
            }
        }
    }
    for sub in subdirs {
        collect_yml_files(&sub, lang, out);
    }
}

fn file_matches_language(path: &Path, lang: &str) -> bool {
    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    use std::io::{BufRead, BufReader};
    let mut reader = BufReader::new(file);
    let mut first_line = String::new();
    if reader.read_line(&mut first_line).is_err() {
        return false;
    }
    let clean = first_line.trim_start_matches('\u{feff}').trim();
    clean.strip_suffix(':').map(|k| k.trim()) == Some(lang)
}
