use crate::colors::CountryColors;
use crate::config::{AppConfig, MARKET_TAB};
use crate::dates::date_to_days;
use crate::loc::Localizer;
use crate::visibility::{effective_show_everything, is_hidden_country, IntelFlags};
use rusqlite::Connection;
use rustc_hash::FxHashMap;
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PlotStyle {
    Line,
    Stacked,
    Budget,
}

#[derive(Debug, Clone, Serialize)]
pub struct SeriesPayload {
    pub key: String,
    pub name: String,
    pub color: [u8; 3],
    pub stack: Option<&'static str>, // "pos" | "neg" | None
    pub values: Vec<Option<f64>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PlotPayload {
    pub id: String,
    pub title: String,
    pub style: PlotStyle,
    pub y_reversed: bool,
    pub x_label: &'static str,
    pub y_label: &'static str,
    pub dates: Vec<f64>, // years since 2200 (days / 360.0)
    pub series: Vec<SeriesPayload>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TabPayload {
    pub tab: String,
    pub title: String,
    pub game_id: String,
    pub perspective: Option<i64>,
    pub normalize: bool,
    pub player_label: Option<String>,
    pub plots: Vec<PlotPayload>,
}

pub fn plot_config_id_to_html_id(cfg_key: &str) -> Option<(&'static str, &'static str, PlotStyle, bool)> {
    // (html plot_id, title, style, y_reversed)
    let entry = match cfg_key {
        "planet_count_graph" => ("planet-count", "Owned Planets", PlotStyle::Line, false),
        "system_count_graph" => ("system-count", "Controlled Systems", PlotStyle::Line, false),
        "net_energy_income_graph" => ("net-energy-income", "Net Energy Income", PlotStyle::Line, false),
        "net_mineral_income_graph" => ("net-mineral-income", "Net Mineral Income", PlotStyle::Line, false),
        "net_alloys_income_graph" => ("net-alloys-income", "Net Alloys Income", PlotStyle::Line, false),
        "net_consumer_goods_income_graph" => ("net-consumer-goods-income", "Net Consumer Goods Income", PlotStyle::Line, false),
        "net_trade_income_graph" => ("net-trade-income", "Net Trade Income", PlotStyle::Line, false),
        "net_food_income_graph" => ("net-food-income", "Net Food Income", PlotStyle::Line, false),
        "net_biomass_income_graph" => ("net-biomass-income", "Net Biomass Income", PlotStyle::Line, false),
        "empire_size_graph" => ("empire-size", "Empire Size", PlotStyle::Line, false),
        "technology_progress_graph" => ("tech-count", "Researched Technologies", PlotStyle::Line, false),
        "research_output_graph" => ("empire-research-output-comparison", "Total Research Output", PlotStyle::Line, false),
        "research_output_by_category_graph" => ("empire-research-output", "Research Output", PlotStyle::Stacked, false),
        "fleet_size_graph" => ("fleet-size", "Fleet Size", PlotStyle::Line, false),
        "military_power_graph" => ("military-power", "Military Strength", PlotStyle::Line, false),
        "fleet_composition_graph" => ("empire-fleet-composition", "Fleet Composition", PlotStyle::Stacked, false),
        "victory_rank_graph" => ("victory-rank", "Victory Rank", PlotStyle::Line, true),
        "victory_score_graph" => ("victory-score", "Victory Score", PlotStyle::Line, false),
        "victory_economy_score_graph" => ("victory-economy-score", "Economy Score", PlotStyle::Line, false),
        "total_energy_income_graph" => ("total-energy-income", "Total Energy Income", PlotStyle::Line, false),
        "total_mineral_income_graph" => ("total-mineral-income", "Total Mineral Income", PlotStyle::Line, false),
        "total_alloys_income_graph" => ("total-alloys-income", "Total Alloys Income", PlotStyle::Line, false),
        "total_consumer_goods_income_graph" => ("total-consumer-goods-income", "Total Consumer Goods Income", PlotStyle::Line, false),
        "total_food_income_graph" => ("total-food-income", "Total Food Income", PlotStyle::Line, false),
        "total_energy_expense_graph" => ("total-energy-expense", "Total Energy Expenses", PlotStyle::Line, false),
        "total_mineral_expense_graph" => ("total-mineral-expense", "Total Mineral Expenses", PlotStyle::Line, false),
        "total_alloys_expense_graph" => ("total-alloys-expense", "Total Alloys Expenses", PlotStyle::Line, false),
        "total_consumer_goods_expense_graph" => ("total-consumer-goods-expense", "Total Consumer Goods Expenses", PlotStyle::Line, false),
        "total_food_expense_graph" => ("total-food-expense", "Total Food Expenses", PlotStyle::Line, false),
        "energy_budget" => ("energy-budget", "Energy Budget", PlotStyle::Budget, false),
        "mineral_budget" => ("mineral-budget", "Mineral Budget", PlotStyle::Budget, false),
        "food_budget" => ("food-budget", "Food Budget", PlotStyle::Budget, false),
        "consumer_goods_budget" => ("consumer-goods-budget", "Consumer Goods Budget", PlotStyle::Budget, false),
        "alloys_budget" => ("alloys-budget", "Alloys Budget", PlotStyle::Budget, false),
        "trade_budget" => ("trade-budget", "Trade Budget", PlotStyle::Budget, false),
        "influence_budget" => ("influence-budget", "Influence Budget", PlotStyle::Budget, false),
        "unity_budget" => ("unity-budget", "Unity Budget", PlotStyle::Budget, false),
        "volatile_motes_budget" => ("volatile-motes-budget", "Volatile Motes Budget", PlotStyle::Budget, false),
        "exotic_gases_budget" => ("exotic-gases-budget", "Exotic Gases Budget", PlotStyle::Budget, false),
        "rare_crystals_budget" => ("rare-crystals-budget", "Rare Crystals Budget", PlotStyle::Budget, false),
        "living_metal_budget" => ("living-metal-budget", "Living Metal Budget", PlotStyle::Budget, false),
        "zro_budget" => ("zro-budget", "Zro Budget", PlotStyle::Budget, false),
        "dark_matter_budget" => ("dark-matter-budget", "Dark Matter Budget", PlotStyle::Budget, false),
        "nanites_budget" => ("nanites-budget", "Nanites Budget", PlotStyle::Budget, false),
        "minor_artifacts_budget" => ("minor-artifacts-budget", "Minor Artifacts Budget", PlotStyle::Budget, false),
        "astral_threads_budget" => ("astral-threads-budget", "Astral Threads Budget", PlotStyle::Budget, false),
        "biomass_budget" => ("biomass-budget", "Biomass Budget", PlotStyle::Budget, false),
        "species_distribution_graph" => ("empire-species-distribution", "Species Demographics", PlotStyle::Stacked, false),
        "species_happiness_graph" => ("empire-species-happiness", "Happiness by Species", PlotStyle::Line, false),
        "species_crime_graph" => ("empire-species-crime", "Crime by Species", PlotStyle::Line, false),
        "species_power_graph" => ("empire-species-power", "Power by Species", PlotStyle::Line, false),
        "ethos_distribution_graph" => ("empire-ethos-distribution", "Ethos Demographics", PlotStyle::Stacked, false),
        "ethos_happiness_graph" => ("empire-ethos-happiness", "Happiness by Ethos", PlotStyle::Line, false),
        "ethos_crime_graph" => ("empire-ethos-crime", "Crime by Ethos", PlotStyle::Line, false),
        "ethos_power_graph" => ("empire-ethos-power", "Power by Ethos", PlotStyle::Line, false),
        "strata_distribution_graph" => ("empire-strata-distribution", "Strata Demographics", PlotStyle::Stacked, false),
        "strata_happiness_graph" => ("empire-strata-happiness", "Happiness by Stratum", PlotStyle::Line, false),
        "strata_crime_graph" => ("empire-strata-crime", "Crime by Stratum", PlotStyle::Line, false),
        "strata_power_graph" => ("empire-strata-power", "Power by Stratum", PlotStyle::Line, false),
        "job_distribution_graph" => ("empire-job-distribution", "Job Demographics", PlotStyle::Stacked, false),
        "job_happiness_graph" => ("empire-job-happiness", "Happiness by Job", PlotStyle::Line, false),
        "job_crime_graph" => ("empire-job-crime", "Crime by Job", PlotStyle::Line, false),
        "job_power_graph" => ("empire-job-power", "Power by Job", PlotStyle::Line, false),
        "faction_distribution_graph" => ("empire-faction-distribution", "Faction Demographics", PlotStyle::Stacked, false),
        "faction_approval_graph" => ("empire-faction-approval", "Faction Approval", PlotStyle::Line, false),
        "faction_happiness_graph" => ("empire-faction-happiness", "Happiness by Faction", PlotStyle::Line, false),
        "faction_support_graph" => ("empire-faction-support", "Faction Support", PlotStyle::Line, false),
        "faction_crime_graph" => ("empire-faction-crime", "Crime by Faction", PlotStyle::Line, false),
        "faction_power_graph" => ("empire-faction-power", "Power by Faction", PlotStyle::Line, false),
        "planet_pop_distribution_graph" => ("empire-planet-pop-distribution", "Planet Demographics", PlotStyle::Stacked, false),
        "planet_stability_graph" => ("empire-planet-stability", "Stability by Planet", PlotStyle::Line, false),
        "planet_happiness_graph" => ("empire-planet-happiness", "Happiness by Planet", PlotStyle::Line, false),
        "planet_amenities_graph" => ("empire-planet-amenities", "Free Amenities by Planet", PlotStyle::Line, false),
        "planet_housing_graph" => ("empire-planet-housing", "Free Housing by Planet", PlotStyle::Line, false),
        "planet_crime_graph" => ("empire-planet-crime", "Crime by Planet", PlotStyle::Line, false),
        "planet_power_graph" => ("empire-planet-power", "Power by Planet", PlotStyle::Line, false),
        _ => return None,
    };
    Some(entry)
}

pub fn plot_id_to_tab(cfg: &AppConfig) -> FxHashMap<&'static str, String> {
    let mut map = FxHashMap::default();
    for (tab, cfg_keys) in &cfg.tab_layout {
        for ck in cfg_keys {
            if let Some((pid, _, _, _)) = plot_config_id_to_html_id(ck) {
                map.entry(pid).or_insert_with(|| tab.clone());
            }
        }
    }
    map
}

pub fn dict_key_to_legend_label(key: &str) -> String {
    let words: Vec<&str> = key.split('_').collect();
    if words.is_empty() {
        return String::new();
    }
    let mut out = Vec::with_capacity(words.len());
    for (i, w) in words.iter().enumerate() {
        if i == 0 {
            let mut chars = w.chars();
            if let Some(f) = chars.next() {
                if f.is_lowercase() {
                    out.push(f.to_uppercase().collect::<String>() + chars.as_str());
                    continue;
                }
            }
        }
        out.push((*w).to_string());
    }
    out.join(" ")
}

/// Sample ordered `(gamestate_id, date)` rows matching `PlotDataManager.update_with_new_gamestate`.
pub fn sample_gamestates(conn: &Connection, resolution: usize) -> Result<Vec<(i64, i64)>, String> {
    let mut stmt = conn
        .prepare_cached("SELECT gamestate_id, date FROM gamestate ORDER BY date ASC, gamestate_id ASC")
        .map_err(|e| e.to_string())?;
    let all: Vec<(i64, i64)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .map_err(|e| e.to_string())?
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    let n = all.len();
    if resolution == 0 || n < resolution {
        return Ok(all);
    }
    let stride = (n / resolution) + 1;
    let mut sampled = Vec::with_capacity(resolution + 2);
    let mut last_date = i64::MIN;
    for (i, (gs_id, d)) in all.into_iter().enumerate() {
        if d <= last_date {
            continue;
        }
        let loaded = sampled.len();
        if i % stride == 0 || (n - i + loaded) <= resolution {
            sampled.push((gs_id, d));
        }
        last_date = d;
    }
    Ok(sampled)
}

struct CountryMeta {
    country_id: i64,
    in_game_id: i64,
    name: String,
    is_player: bool,
    is_hidden: bool,
    country_type: String,
}

fn load_countries(
    conn: &Connection,
    show_all: bool,
    cfg: &AppConfig,
    loc: &Localizer,
) -> Result<Vec<CountryMeta>, String> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT country_id, country_id_in_game, country_name, country_type, \
                    is_player, is_other_player, first_player_contact_date \
             FROM country",
        )
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, Option<i64>>(1)?.unwrap_or(0),
                r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                r.get::<_, Option<bool>>(4)?.unwrap_or(false),
                r.get::<_, Option<bool>>(5)?.unwrap_or(false),
                r.get::<_, Option<i64>>(6)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    for row in rows {
        let (cid, ig, cname, ctype, is_player, is_other, contact) =
            row.map_err(|e| e.to_string())?;
        let hidden = is_hidden_country(is_player, is_other, contact, show_all, cfg);
        let name = format!("{} ({})", loc.render_name_or_prettify(&cname), ig);
        out.push(CountryMeta {
            country_id: cid,
            in_game_id: ig,
            name,
            is_player,
            is_hidden: hidden,
            country_type: ctype,
        });
    }
    Ok(out)
}

fn resolve_perspective_cd_ids(
    conn: &Connection,
    sampled: &[(i64, i64)],
    perspective_country_id: i64,
) -> Result<Vec<(i64, i64)>, String> {
    // Returns (country_data_id, date) ordered by date ASC
    let mut stmt = conn
        .prepare_cached(
            "SELECT game_state_id, country_data_id, date FROM country_data \
             WHERE country_id = ?1 ORDER BY date ASC",
        )
        .map_err(|e| e.to_string())?;
    let mut by_gs: FxHashMap<i64, (i64, i64)> = FxHashMap::default();
    let rows = stmt
        .query_map([perspective_country_id], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?))
        })
        .map_err(|e| e.to_string())?;
    for row in rows.flatten() {
        by_gs.insert(row.0, (row.1, row.2));
    }
    let mut out = Vec::with_capacity(sampled.len());
    for &(gs_id, _) in sampled {
        if let Some(&pair) = by_gs.get(&gs_id) {
            out.push(pair);
        }
    }
    Ok(out)
}

pub fn build_tab_payload(
    conn: &Connection,
    game_id: &str,
    tab: &str,
    perspective: Option<i64>,
    normalize: bool,
    cfg: &AppConfig,
    loc: &Localizer,
    colors: &CountryColors,
) -> Result<TabPayload, String> {
    let show_all = effective_show_everything(conn, cfg);
    let countries = load_countries(conn, show_all, cfg, loc)?;
    let country_by_id: FxHashMap<i64, &CountryMeta> =
        countries.iter().map(|c| (c.country_id, c)).collect();
    let player_meta = countries.iter().find(|c| c.is_player);
    let player_label = player_meta.map(|c| dict_key_to_legend_label(&c.name));

    let perspective_meta = match perspective {
        Some(ig) => countries.iter().find(|c| c.in_game_id == ig && !c.is_hidden),
        None => player_meta.filter(|c| !c.is_hidden),
    };

    let sampled = sample_gamestates(conn, cfg.plot_time_resolution)?;
    let persp_cds = if let Some(pm) = perspective_meta {
        resolve_perspective_cd_ids(conn, &sampled, pm.country_id)?
    } else {
        Vec::new()
    };

    let mut plots = Vec::new();
    if tab == MARKET_TAB {
        build_market_plots(conn, &sampled, &persp_cds, cfg, loc, colors, &mut plots)?;
    } else {
        let cfg_keys = cfg.tab_plot_ids(tab).unwrap_or(&[]);
        // Group which SQL scans we actually need for this tab
        let mut need_country_lines = Vec::new();
        let mut need_budget_cols = Vec::new();
        let mut need_budget_sums = Vec::new();
        let mut need_pop_tables: FxHashMap<&'static str, Vec<&str>> = FxHashMap::default();
        let mut need_research_stack = false;
        let mut need_fleet_comp = false;

        for ck in cfg_keys {
            match ck.as_str() {
                "planet_count_graph"
                | "system_count_graph"
                | "net_energy_income_graph"
                | "net_mineral_income_graph"
                | "net_alloys_income_graph"
                | "net_consumer_goods_income_graph"
                | "net_trade_income_graph"
                | "net_food_income_graph"
                | "net_biomass_income_graph"
                | "empire_size_graph"
                | "technology_progress_graph"
                | "research_output_graph"
                | "fleet_size_graph"
                | "military_power_graph"
                | "victory_rank_graph"
                | "victory_score_graph"
                | "victory_economy_score_graph" => need_country_lines.push(ck.as_str()),
                "total_energy_income_graph"
                | "total_mineral_income_graph"
                | "total_alloys_income_graph"
                | "total_consumer_goods_income_graph"
                | "total_food_income_graph"
                | "total_energy_expense_graph"
                | "total_mineral_expense_graph"
                | "total_alloys_expense_graph"
                | "total_consumer_goods_expense_graph"
                | "total_food_expense_graph" => need_budget_sums.push(ck.as_str()),
                "energy_budget" | "mineral_budget" | "food_budget" | "consumer_goods_budget"
                | "alloys_budget" | "trade_budget" | "influence_budget" | "unity_budget"
                | "volatile_motes_budget" | "exotic_gases_budget" | "rare_crystals_budget"
                | "living_metal_budget" | "zro_budget" | "dark_matter_budget"
                | "nanites_budget" | "minor_artifacts_budget" | "astral_threads_budget"
                | "biomass_budget" => need_budget_cols.push(ck.as_str()),
                "research_output_by_category_graph" => need_research_stack = true,
                "fleet_composition_graph" => need_fleet_comp = true,
                k if k.starts_with("species_") => need_pop_tables.entry("species").or_default().push(k),
                k if k.starts_with("ethos_") => need_pop_tables.entry("ethos").or_default().push(k),
                k if k.starts_with("strata_") => need_pop_tables.entry("strata").or_default().push(k),
                k if k.starts_with("job_") => need_pop_tables.entry("job").or_default().push(k),
                k if k.starts_with("faction_") => need_pop_tables.entry("faction").or_default().push(k),
                k if k.starts_with("planet_") => need_pop_tables.entry("planet").or_default().push(k),
                _ => {}
            }
        }

        let mut built_by_key: FxHashMap<String, PlotPayload> = FxHashMap::default();
        if !need_country_lines.is_empty() {
            let built = build_country_line_plots(
                conn,
                &sampled,
                &need_country_lines,
                &country_by_id,
                show_all,
                cfg,
                colors,
            )?;
            for p in built {
                built_by_key.insert(p.id.clone(), p);
            }
        }
        if !need_budget_cols.is_empty() && !persp_cds.is_empty() {
            let built = build_budget_plots(conn, &persp_cds, &need_budget_cols, colors)?;
            for p in built {
                built_by_key.insert(p.id.clone(), p);
            }
        }
        if !need_budget_sums.is_empty() {
            let built = build_budget_sum_plots(
                conn,
                &sampled,
                &need_budget_sums,
                &country_by_id,
                show_all,
                cfg,
                colors,
            )?;
            for p in built {
                built_by_key.insert(p.id.clone(), p);
            }
        }
        if need_research_stack && !persp_cds.is_empty() {
            let p = build_research_stack(conn, &persp_cds, colors)?;
            built_by_key.insert(p.id.clone(), p);
        }
        if need_fleet_comp && !persp_cds.is_empty() {
            let p = build_fleet_comp(conn, &persp_cds, colors)?;
            built_by_key.insert(p.id.clone(), p);
        }
        for (tbl, keys) in need_pop_tables {
            if persp_cds.is_empty() {
                continue;
            }
            let built = build_pop_table_plots(conn, &persp_cds, tbl, &keys, loc, colors)?;
            for p in built {
                built_by_key.insert(p.id.clone(), p);
            }
        }

        // Preserve configured tab order
        for ck in cfg_keys {
            if let Some((pid, _, _, _)) = plot_config_id_to_html_id(ck) {
                if let Some(p) = built_by_key.remove(pid) {
                    if !p.series.is_empty() {
                        plots.push(p);
                    }
                }
            }
        }
    }

    Ok(TabPayload {
        tab: tab.to_string(),
        title: tab.to_string(),
        game_id: game_id.to_string(),
        perspective,
        normalize,
        player_label,
        plots,
    })
}

fn build_country_line_plots(
    conn: &Connection,
    sampled: &[(i64, i64)],
    cfg_keys: &[&str],
    country_by_id: &FxHashMap<i64, &CountryMeta>,
    show_all: bool,
    cfg: &AppConfig,
    colors: &CountryColors,
) -> Result<Vec<PlotPayload>, String> {
    if sampled.is_empty() {
        return Ok(Vec::new());
    }
    // Prepare per-plot tracking structures: plot_idx -> (dates, country_ig -> values)
    let gs_to_idx: FxHashMap<i64, usize> = sampled
        .iter()
        .enumerate()
        .map(|(i, &(gid, _))| (gid, i))
        .collect();
    let n_dates = sampled.len();

    let mut per_plot: Vec<FxHashMap<i64, Vec<Option<f64>>>> =
        vec![FxHashMap::default(); cfg_keys.len()];
    let mut name_by_ig: FxHashMap<i64, String> = FxHashMap::default();
    let mut date_used: Vec<Vec<bool>> = vec![vec![false; n_dates]; cfg_keys.len()];

    for chunk in sampled.chunks(500) {
        let ph = vec!["?"; chunk.len()].join(",");
        let sql = format!(
            "SELECT game_state_id, country_id, attitude_towards_player, \
                    has_sensor_link_with_player, has_research_agreement_with_player, \
                    has_migration_treaty_with_player, has_defensive_pact_with_player, has_federation_with_player, \
                    owned_planets, controlled_systems, net_energy, net_minerals, net_alloys, \
                    net_consumer_goods, net_trade, net_food, net_biomass, empire_size, \
                    tech_count, (net_physics_research + net_society_research + net_engineering_research), \
                    fleet_size, military_power, victory_rank, victory_score, economy_power \
             FROM country_data WHERE game_state_id IN ({})",
            ph
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let gs_params = chunk.iter().map(|&(g, _)| g);
        let rows = stmt
            .query_map(rusqlite::params_from_iter(gs_params), |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, Option<String>>(2)?.unwrap_or_else(|| "unknown".into()),
                    r.get::<_, Option<bool>>(3)?.unwrap_or(false),
                    r.get::<_, Option<bool>>(4)?.unwrap_or(false),
                    r.get::<_, Option<bool>>(5)?.unwrap_or(false),
                    r.get::<_, Option<bool>>(6)?.unwrap_or(false),
                    r.get::<_, Option<bool>>(7)?.unwrap_or(false),
                    [
                        r.get::<_, Option<f64>>(8)?,  // 0 owned_planets
                        r.get::<_, Option<f64>>(9)?,  // 1 controlled_systems
                        r.get::<_, Option<f64>>(10)?, // 2 net_energy
                        r.get::<_, Option<f64>>(11)?, // 3 net_minerals
                        r.get::<_, Option<f64>>(12)?, // 4 net_alloys
                        r.get::<_, Option<f64>>(13)?, // 5 net_consumer_goods
                        r.get::<_, Option<f64>>(14)?, // 6 net_trade
                        r.get::<_, Option<f64>>(15)?, // 7 net_food
                        r.get::<_, Option<f64>>(16)?, // 8 net_biomass
                        r.get::<_, Option<f64>>(17)?, // 9 empire_size
                        r.get::<_, Option<f64>>(18)?, // 10 tech_count
                        r.get::<_, Option<f64>>(19)?, // 11 total_research
                        r.get::<_, Option<f64>>(20)?, // 12 fleet_size
                        r.get::<_, Option<f64>>(21)?, // 13 military_power
                        r.get::<_, Option<f64>>(22)?, // 14 victory_rank
                        r.get::<_, Option<f64>>(23)?, // 15 victory_score
                        r.get::<_, Option<f64>>(24)?, // 16 economy_power
                    ],
                ))
            })
            .map_err(|e| e.to_string())?;

        for row in rows {
            let (gs_id, cid, att, sensor, res_agr, mig, def, fed, vals) =
                row.map_err(|e| e.to_string())?;
            let Some(&di) = gs_to_idx.get(&gs_id) else {
                continue;
            };
            let Some(cm) = country_by_id.get(&cid) else {
                continue;
            };
            if !cfg.show_all_country_types && cm.country_type != "default" {
                continue;
            }
            let override_vis = !cm.is_hidden && show_all;
            let flags = IntelFlags {
                is_player: cm.is_player,
                attitude: &att,
                has_sensor_link: sensor,
                has_research_agreement: res_agr,
                has_migration_treaty: mig,
                has_defensive_pact: def,
                has_federation: fed,
            };
            for (pi, ck) in cfg_keys.iter().enumerate() {
                let (val_opt, allowed) = match *ck {
                    "planet_count_graph" => (vals[0], override_vis || flags.show_geography()),
                    "system_count_graph" => (vals[1], override_vis || flags.show_geography()),
                    "net_energy_income_graph" => (vals[2], override_vis || flags.show_economic()),
                    "net_mineral_income_graph" => (vals[3], override_vis || flags.show_economic()),
                    "net_alloys_income_graph" => (vals[4], override_vis || flags.show_economic()),
                    "net_consumer_goods_income_graph" => (vals[5], override_vis || flags.show_economic()),
                    "net_trade_income_graph" => (vals[6], override_vis || flags.show_economic()),
                    "net_food_income_graph" => (vals[7], override_vis || flags.show_economic()),
                    "net_biomass_income_graph" => (vals[8], override_vis || flags.show_economic()),
                    "empire_size_graph" => (vals[9], override_vis || flags.show_economic()),
                    "technology_progress_graph" => (vals[10], override_vis || flags.show_tech()),
                    "research_output_graph" => (vals[11], override_vis || flags.show_tech()),
                    "fleet_size_graph" => (vals[12], override_vis || flags.show_military()),
                    "military_power_graph" => (vals[13], override_vis || flags.show_military()),
                    "victory_rank_graph" => (vals[14], override_vis || flags.show_geography()),
                    "victory_score_graph" => (vals[15], override_vis || flags.show_geography()),
                    "victory_economy_score_graph" => (vals[16], override_vis || flags.show_geography()),
                    _ => (None, false),
                };
                if allowed {
                    if let Some(v) = val_opt {
                        name_by_ig.entry(cm.in_game_id).or_insert_with(|| cm.name.clone());
                        date_used[pi][di] = true;
                        let vec = per_plot[pi]
                            .entry(cm.in_game_id)
                            .or_insert_with(|| vec![None; n_dates]);
                        vec[di] = Some(v);
                    }
                }
            }
        }
    }

    let mut out = Vec::with_capacity(cfg_keys.len());
    for (pi, ck) in cfg_keys.iter().enumerate() {
        let Some((pid, title, style, y_rev)) = plot_config_id_to_html_id(ck) else {
            continue;
        };
        let keep_idx: Vec<usize> = (0..n_dates).filter(|&i| date_used[pi][i]).collect();
        let dates: Vec<f64> = keep_idx.iter().map(|&i| (sampled[i].1 as f64) / 360.0).collect();
        let mut keys: Vec<i64> = per_plot[pi].keys().copied().collect();
        keys.sort_unstable();
        let mut series = Vec::with_capacity(keys.len());
        for ig in keys {
            let raw_vals = &per_plot[pi][&ig];
            let values: Vec<Option<f64>> = keep_idx.iter().map(|&i| raw_vals[i]).collect();
            if values.iter().all(Option::is_none) {
                continue;
            }
            let cname = name_by_ig.get(&ig).map(String::as_str).unwrap_or("");
            series.push(SeriesPayload {
                key: ig.to_string(),
                name: dict_key_to_legend_label(cname),
                color: colors.get_country(ig),
                stack: None,
                values,
            });
        }
        out.push(PlotPayload {
            id: pid.into(),
            title: title.into(),
            style,
            y_reversed: y_rev,
            x_label: "Year",
            y_label: "",
            dates,
            series,
        });
    }
    Ok(out)
}

fn budget_col_name(cfg_key: &str) -> Option<&'static str> {
    Some(match cfg_key {
        "energy_budget" => "net_energy",
        "mineral_budget" => "net_minerals",
        "food_budget" => "net_food",
        "consumer_goods_budget" => "net_consumer_goods",
        "alloys_budget" => "net_alloys",
        "trade_budget" => "net_trade",
        "influence_budget" => "net_influence",
        "unity_budget" => "net_unity",
        "volatile_motes_budget" => "net_volatile_motes",
        "exotic_gases_budget" => "net_exotic_gases",
        "rare_crystals_budget" => "net_rare_crystals",
        "living_metal_budget" => "net_living_metal",
        "zro_budget" => "net_zro",
        "dark_matter_budget" => "net_dark_matter",
        "nanites_budget" => "net_nanites",
        "minor_artifacts_budget" => "net_minor_artifacts",
        "astral_threads_budget" => "net_astral_threads",
        "biomass_budget" => "net_biomass",
        _ => return None,
    })
}

fn build_budget_plots(
    conn: &Connection,
    persp_cds: &[(i64, i64)],
    cfg_keys: &[&str],
    colors: &CountryColors,
) -> Result<Vec<PlotPayload>, String> {
    let mut cols = Vec::new();
    let mut valid_keys = Vec::new();
    for ck in cfg_keys {
        if let Some(col) = budget_col_name(ck) {
            cols.push(col);
            valid_keys.push(*ck);
        }
    }
    if valid_keys.is_empty() {
        return Ok(Vec::new());
    }

    let cd_to_idx: FxHashMap<i64, usize> = persp_cds
        .iter()
        .enumerate()
        .map(|(i, &(cd_id, _))| (cd_id, i))
        .collect();
    let n = persp_cds.len();
    let mut has_budget_at: Vec<bool> = vec![false; n];
    // plot_idx -> item_name -> vec[n]
    let mut data: Vec<FxHashMap<String, Vec<f64>>> = vec![FxHashMap::default(); valid_keys.len()];
    let select_exprs = cols.join(", ");

    for chunk in persp_cds.chunks(500) {
        let ph = vec!["?"; chunk.len()].join(",");
        let sql = format!(
            "SELECT bi.country_data_id, sd.text, {} \
             FROM budget_item bi \
             JOIN shared_description sd ON sd.description_id = bi.budget_item_description_id \
             WHERE bi.country_data_id IN ({})",
            select_exprs, ph
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let params = chunk.iter().map(|&(id, _)| id);
        let rows = stmt
            .query_map(rusqlite::params_from_iter(params), |r| {
                let cd_id: i64 = r.get(0)?;
                let name: String = r.get::<_, Option<String>>(1)?.unwrap_or_default();
                let mut vals = Vec::with_capacity(cols.len());
                for ci in 0..cols.len() {
                    vals.push(r.get::<_, Option<f64>>(2 + ci)?.unwrap_or(0.0));
                }
                Ok((cd_id, name, vals))
            })
            .map_err(|e| e.to_string())?;

        for row in rows {
            let (cd_id, name, vals) = row.map_err(|e| e.to_string())?;
            let Some(&di) = cd_to_idx.get(&cd_id) else {
                continue;
            };
            has_budget_at[di] = true;
            for (pi, &v) in vals.iter().enumerate() {
                if v != 0.0 {
                    let vec = data[pi].entry(name.clone()).or_insert_with(|| vec![0.0; n]);
                    vec[di] += v;
                }
            }
        }
    }

    let keep_idx: Vec<usize> = (0..n).filter(|&i| has_budget_at[i]).collect();
    let dates: Vec<f64> = keep_idx.iter().map(|&i| (persp_cds[i].1 as f64) / 360.0).collect();
    let m = dates.len();

    let mut out = Vec::with_capacity(valid_keys.len());
    for (pi, ck) in valid_keys.iter().enumerate() {
        let Some((pid, title, _, _)) = plot_config_id_to_html_id(ck) else {
            continue;
        };
        let mut net = vec![0.0f64; m];
        let mut series = Vec::new();
        let mut keys: Vec<String> = data[pi].keys().cloned().collect();
        keys.sort();
        for key in keys {
            let raw = &data[pi][&key];
            let vals: Vec<f64> = keep_idx.iter().map(|&i| raw[i]).collect();
            if vals.iter().all(|&v| v == 0.0) {
                continue;
            }
            for (j, &v) in vals.iter().enumerate() {
                net[j] += v;
            }
            let min_v = vals.iter().copied().fold(f64::INFINITY, f64::min);
            let max_v = vals.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let rgb = colors.get_key(&key);
            let label = dict_key_to_legend_label(&key);
            if min_v < 0.0 && max_v > 0.0 {
                let pos: Vec<Option<f64>> = vals.iter().map(|&v| Some(if v > 0.0 { v } else { 0.0 })).collect();
                let neg: Vec<Option<f64>> = vals.iter().map(|&v| Some(if v < 0.0 { v } else { 0.0 })).collect();
                series.push(SeriesPayload { key: key.clone(), name: label.clone(), color: rgb, stack: Some("pos"), values: pos });
                series.push(SeriesPayload { key, name: label, color: rgb, stack: Some("neg"), values: neg });
            } else {
                let stack = if min_v < 0.0 { "neg" } else { "pos" };
                series.push(SeriesPayload {
                    key,
                    name: label,
                    color: rgb,
                    stack: Some(stack),
                    values: vals.into_iter().map(Some).collect(),
                });
            }
        }
        if !series.is_empty() {
            series.push(SeriesPayload {
                key: "__net__".into(),
                name: "Net result".into(),
                color: [255, 255, 255],
                stack: None,
                values: net.into_iter().map(Some).collect(),
            });
        }
        out.push(PlotPayload {
            id: pid.into(),
            title: title.into(),
            style: PlotStyle::Budget,
            y_reversed: false,
            x_label: "Year",
            y_label: "",
            dates: dates.clone(),
            series,
        });
    }
    Ok(out)
}

fn build_budget_sum_plots(
    conn: &Connection,
    sampled: &[(i64, i64)],
    cfg_keys: &[&str],
    country_by_id: &FxHashMap<i64, &CountryMeta>,
    show_all: bool,
    cfg: &AppConfig,
    colors: &CountryColors,
) -> Result<Vec<PlotPayload>, String> {
    let gs_to_idx: FxHashMap<i64, usize> = sampled
        .iter()
        .enumerate()
        .map(|(i, &(gid, _))| (gid, i))
        .collect();
    let n_dates = sampled.len();
    let mut per_plot: Vec<FxHashMap<i64, Vec<Option<f64>>>> =
        vec![FxHashMap::default(); cfg_keys.len()];
    let mut name_by_ig: FxHashMap<i64, String> = FxHashMap::default();
    let mut date_used: Vec<Vec<bool>> = vec![vec![false; n_dates]; cfg_keys.len()];

    for chunk in sampled.chunks(200) {
        let ph = vec!["?"; chunk.len()].join(",");
        let sql = format!(
            "SELECT cd.game_state_id, cd.country_id, cd.attitude_towards_player, cd.has_sensor_link_with_player, \
                    SUM(MAX(0.0, bi.net_energy)), SUM(MIN(0.0, bi.net_energy)), \
                    SUM(MAX(0.0, bi.net_minerals)), SUM(MIN(0.0, bi.net_minerals)), \
                    SUM(MAX(0.0, bi.net_alloys)), SUM(MIN(0.0, bi.net_alloys)), \
                    SUM(MAX(0.0, bi.net_consumer_goods)), SUM(MIN(0.0, bi.net_consumer_goods)), \
                    SUM(MAX(0.0, bi.net_food)), SUM(MIN(0.0, bi.net_food)) \
             FROM country_data cd \
             JOIN budget_item bi ON bi.country_data_id = cd.country_data_id \
             WHERE cd.game_state_id IN ({}) \
             GROUP BY cd.country_data_id",
            ph
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let params = chunk.iter().map(|&(g, _)| g);
        let rows = stmt
            .query_map(rusqlite::params_from_iter(params), |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, Option<String>>(2)?.unwrap_or_else(|| "unknown".into()),
                    r.get::<_, Option<bool>>(3)?.unwrap_or(false),
                    [
                        r.get::<_, Option<f64>>(4)?.unwrap_or(0.0),
                        r.get::<_, Option<f64>>(5)?.unwrap_or(0.0),
                        r.get::<_, Option<f64>>(6)?.unwrap_or(0.0),
                        r.get::<_, Option<f64>>(7)?.unwrap_or(0.0),
                        r.get::<_, Option<f64>>(8)?.unwrap_or(0.0),
                        r.get::<_, Option<f64>>(9)?.unwrap_or(0.0),
                        r.get::<_, Option<f64>>(10)?.unwrap_or(0.0),
                        r.get::<_, Option<f64>>(11)?.unwrap_or(0.0),
                        r.get::<_, Option<f64>>(12)?.unwrap_or(0.0),
                        r.get::<_, Option<f64>>(13)?.unwrap_or(0.0),
                    ],
                ))
            })
            .map_err(|e| e.to_string())?;
        for row in rows {
            let (gs_id, cid, att, sensor, sums) = row.map_err(|e| e.to_string())?;
            let Some(&di) = gs_to_idx.get(&gs_id) else {
                continue;
            };
            let Some(cm) = country_by_id.get(&cid) else {
                continue;
            };
            if !cfg.show_all_country_types && cm.country_type != "default" {
                continue;
            }
            let flags = IntelFlags {
                is_player: cm.is_player,
                attitude: &att,
                has_sensor_link: sensor,
                has_research_agreement: false,
                has_migration_treaty: false,
                has_defensive_pact: false,
                has_federation: false,
            };
            if !((!cm.is_hidden && show_all) || flags.show_economic()) {
                continue;
            }
            name_by_ig.entry(cm.in_game_id).or_insert_with(|| cm.name.clone());
            for (pi, ck) in cfg_keys.iter().enumerate() {
                let idx = match *ck {
                    "total_energy_income_graph" => 0,
                    "total_energy_expense_graph" => 1,
                    "total_mineral_income_graph" => 2,
                    "total_mineral_expense_graph" => 3,
                    "total_alloys_income_graph" => 4,
                    "total_alloys_expense_graph" => 5,
                    "total_consumer_goods_income_graph" => 6,
                    "total_consumer_goods_expense_graph" => 7,
                    "total_food_income_graph" => 8,
                    "total_food_expense_graph" => 9,
                    _ => continue,
                };
                date_used[pi][di] = true;
                per_plot[pi]
                    .entry(cm.in_game_id)
                    .or_insert_with(|| vec![None; n_dates])[di] = Some(sums[idx]);
            }
        }
    }

    let mut out = Vec::with_capacity(cfg_keys.len());
    for (pi, ck) in cfg_keys.iter().enumerate() {
        let Some((pid, title, style, y_rev)) = plot_config_id_to_html_id(ck) else {
            continue;
        };
        let keep_idx: Vec<usize> = (0..n_dates).filter(|&i| date_used[pi][i]).collect();
        let dates: Vec<f64> = keep_idx.iter().map(|&i| (sampled[i].1 as f64) / 360.0).collect();
        let mut keys: Vec<i64> = per_plot[pi].keys().copied().collect();
        keys.sort_unstable();
        let series = keys
            .into_iter()
            .map(|ig| SeriesPayload {
                key: ig.to_string(),
                name: dict_key_to_legend_label(name_by_ig.get(&ig).map(String::as_str).unwrap_or("")),
                color: colors.get_country(ig),
                stack: None,
                values: keep_idx.iter().map(|&i| per_plot[pi][&ig][i]).collect(),
            })
            .collect();
        out.push(PlotPayload {
            id: pid.into(),
            title: title.into(),
            style,
            y_reversed: y_rev,
            x_label: "Year",
            y_label: "",
            dates,
            series,
        });
    }
    Ok(out)
}

fn build_research_stack(
    conn: &Connection,
    persp_cds: &[(i64, i64)],
    colors: &CountryColors,
) -> Result<PlotPayload, String> {
    let mut dates = Vec::with_capacity(persp_cds.len());
    let mut phys = Vec::with_capacity(persp_cds.len());
    let mut soc = Vec::with_capacity(persp_cds.len());
    let mut eng = Vec::with_capacity(persp_cds.len());
    let cd_to_date: FxHashMap<i64, i64> = persp_cds.iter().copied().collect();
    let mut fetched = Vec::with_capacity(persp_cds.len());
    for chunk in persp_cds.chunks(500) {
        let ph = vec!["?"; chunk.len()].join(",");
        let sql = format!(
            "SELECT country_data_id, net_physics_research, net_society_research, net_engineering_research \
             FROM country_data WHERE country_data_id IN ({})",
            ph
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(chunk.iter().map(|&(id, _)| id)), |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, f64>(1)?, r.get::<_, f64>(2)?, r.get::<_, f64>(3)?))
            })
            .map_err(|e| e.to_string())?;
        for row in rows.flatten() {
            fetched.push((cd_to_date[&row.0], row.1, row.2, row.3));
        }
    }
    fetched.sort_by_key(|r| r.0);
    for (d, p, s, e) in fetched {
        dates.push((d as f64) / 360.0);
        phys.push(Some(p));
        soc.push(Some(s));
        eng.push(Some(e));
    }
    Ok(PlotPayload {
        id: "empire-research-output".into(),
        title: "Research Output".into(),
        style: PlotStyle::Stacked,
        y_reversed: false,
        x_label: "Year",
        y_label: "",
        dates,
        series: vec![
            SeriesPayload { key: "Physics".into(), name: "Physics".into(), color: colors.get_key("physics"), stack: Some("pos"), values: phys },
            SeriesPayload { key: "Society".into(), name: "Society".into(), color: colors.get_key("society"), stack: Some("pos"), values: soc },
            SeriesPayload { key: "Engineering".into(), name: "Engineering".into(), color: colors.get_key("engineering"), stack: Some("pos"), values: eng },
        ],
    })
}

fn build_fleet_comp(
    conn: &Connection,
    persp_cds: &[(i64, i64)],
    colors: &CountryColors,
) -> Result<PlotPayload, String> {
    let cd_to_date: FxHashMap<i64, i64> = persp_cds.iter().copied().collect();
    let mut fetched = Vec::with_capacity(persp_cds.len());
    for chunk in persp_cds.chunks(500) {
        let ph = vec!["?"; chunk.len()].join(",");
        let sql = format!(
            "SELECT country_data_id, ship_count_frigate, ship_count_corvette, ship_count_destroyer, \
                    ship_count_cruiser, ship_count_battleship, ship_count_titan, ship_count_colossus \
             FROM country_data WHERE country_data_id IN ({})",
            ph
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(chunk.iter().map(|&(id, _)| id)), |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    [
                        r.get::<_, Option<f64>>(1)?.unwrap_or(0.0),
                        r.get::<_, Option<f64>>(2)?.unwrap_or(0.0),
                        r.get::<_, Option<f64>>(3)?.unwrap_or(0.0) * 2.0,
                        r.get::<_, Option<f64>>(4)?.unwrap_or(0.0) * 4.0,
                        r.get::<_, Option<f64>>(5)?.unwrap_or(0.0) * 8.0,
                        r.get::<_, Option<f64>>(6)?.unwrap_or(0.0) * 16.0,
                        r.get::<_, Option<f64>>(7)?.unwrap_or(0.0) * 32.0,
                    ],
                ))
            })
            .map_err(|e| e.to_string())?;
        for row in rows.flatten() {
            fetched.push((cd_to_date[&row.0], row.1));
        }
    }
    fetched.sort_by_key(|r| r.0);
    let dates: Vec<f64> = fetched.iter().map(|(d, _)| (*d as f64) / 360.0).collect();
    let specs = [
        ("frigates", "Frigates"),
        ("corvettes", "Corvettes"),
        ("destroyers", "Destroyers"),
        ("cruisers", "Cruisers"),
        ("battleships", "Battleships"),
        ("titans", "Titans"),
        ("colossi", "Colossi"),
    ];
    let mut series = Vec::new();
    for (idx, (k, name)) in specs.iter().enumerate() {
        let vals: Vec<Option<f64>> = fetched.iter().map(|(_, a)| Some(a[idx])).collect();
        if vals.iter().any(|v| v.unwrap_or(0.0) > 0.0) {
            series.push(SeriesPayload {
                key: (*k).into(),
                name: (*name).into(),
                color: colors.get_key(k),
                stack: Some("pos"),
                values: vals,
            });
        }
    }
    Ok(PlotPayload {
        id: "empire-fleet-composition".into(),
        title: "Fleet Composition".into(),
        style: PlotStyle::Stacked,
        y_reversed: false,
        x_label: "Year",
        y_label: "",
        dates,
        series,
    })
}

fn build_pop_table_plots(
    conn: &Connection,
    persp_cds: &[(i64, i64)],
    table: &'static str,
    cfg_keys: &[&str],
    loc: &Localizer,
    colors: &CountryColors,
) -> Result<Vec<PlotPayload>, String> {
    let cd_to_idx: FxHashMap<i64, usize> = persp_cds
        .iter()
        .enumerate()
        .map(|(i, &(id, _))| (id, i))
        .collect();
    let n = persp_cds.len();
    let mut has_row = vec![false; n];
    // key -> label
    let mut labels: FxHashMap<String, String> = FxHashMap::default();
    // plot_idx -> series_key -> Vec<Option<f64>>
    let mut data: Vec<FxHashMap<String, Vec<Option<f64>>>> =
        vec![FxHashMap::default(); cfg_keys.len()];

    for chunk in persp_cds.chunks(500) {
        let ph = vec!["?"; chunk.len()].join(",");
        let sql = match table {
            "species" => format!(
                "SELECT ps.country_data_id, sp.species_name, sp.species_id_in_game, \
                        ps.pop_count, ps.happiness, ps.crime, ps.power \
                 FROM popstats_species ps JOIN species sp ON sp.species_id = ps.species_id \
                 WHERE ps.country_data_id IN ({})",
                ph
            ),
            "ethos" => format!(
                "SELECT ps.country_data_id, sd.text, 0, \
                        ps.pop_count, ps.happiness, ps.crime, ps.power \
                 FROM popstats_ethos ps JOIN shared_description sd ON sd.description_id = ps.ethos_description_id \
                 WHERE ps.country_data_id IN ({})",
                ph
            ),
            "strata" => format!(
                "SELECT ps.country_data_id, sd.text, 0, \
                        ps.pop_count, ps.happiness, ps.crime, ps.power \
                 FROM popstats_stratum ps JOIN shared_description sd ON sd.description_id = ps.stratum_description_id \
                 WHERE ps.country_data_id IN ({})",
                ph
            ),
            "job" => format!(
                "SELECT ps.country_data_id, sd.text, 0, \
                        ps.pop_count, ps.happiness, ps.crime, ps.power \
                 FROM popstats_job ps JOIN shared_description sd ON sd.description_id = ps.job_description_id \
                 WHERE ps.country_data_id IN ({})",
                ph
            ),
            "faction" => format!(
                "SELECT ps.country_data_id, f.faction_name, 0, \
                        ps.pop_count, ps.happiness, ps.crime, ps.power, ps.faction_approval, ps.support \
                 FROM popstats_faction ps JOIN political_faction f ON f.faction_id = ps.faction_id \
                 WHERE ps.country_data_id IN ({})",
                ph
            ),
            "planet" => format!(
                "SELECT ps.countrydata_id, p.planet_name, p.planet_id_in_game, \
                        ps.pop_count, ps.happiness, ps.crime, ps.power, ps.stability, ps.free_amenities, ps.free_housing \
                 FROM planetstats ps JOIN planet p ON p.planet_id = ps.planet_id \
                 WHERE ps.countrydata_id IN ({})",
                ph
            ),
            _ => return Ok(Vec::new()),
        };

        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let params = chunk.iter().map(|&(id, _)| id);
        let rows = stmt
            .query_map(rusqlite::params_from_iter(params), |r| {
                let cd_id: i64 = r.get(0)?;
                let raw_name: String = r.get::<_, Option<String>>(1)?.unwrap_or_default();
                let ig: i64 = r.get::<_, Option<i64>>(2)?.unwrap_or(0);
                let pop = r.get::<_, Option<f64>>(3)?;
                let hap = r.get::<_, Option<f64>>(4)?;
                let cri = r.get::<_, Option<f64>>(5)?;
                let pow = r.get::<_, Option<f64>>(6)?;
                let e1 = if table == "faction" || table == "planet" { r.get::<_, Option<f64>>(7)? } else { None };
                let e2 = if table == "faction" || table == "planet" { r.get::<_, Option<f64>>(8)? } else { None };
                let e3 = if table == "planet" { r.get::<_, Option<f64>>(9)? } else { None };
                Ok((cd_id, raw_name, ig, pop, hap, cri, pow, e1, e2, e3))
            })
            .map_err(|e| e.to_string())?;

        for row in rows {
            let (cd_id, raw_name, ig, pop, hap, cri, pow, e1, e2, e3) =
                row.map_err(|e| e.to_string())?;
            let Some(&di) = cd_to_idx.get(&cd_id) else {
                continue;
            };
            has_row[di] = true;
            let (key, label) = match table {
                "species" => {
                    let k = format!("{} ({})", loc.render_name(&raw_name), ig);
                    (k.clone(), k)
                }
                "planet" => {
                    let k = format!("{} ({})", loc.render_name(&raw_name), ig);
                    (k.clone(), k)
                }
                "faction" => {
                    let k = loc.render_name_or_prettify(&raw_name);
                    (k.clone(), k)
                }
                "ethos" => (raw_name.clone(), loc.lookup_id_name(&raw_name, "ethic", "")),
                "strata" => (raw_name.clone(), loc.lookup_id_name(&raw_name, "", "pop_cat_")),
                "job" => (raw_name.clone(), loc.lookup_id_name(&raw_name, "", "job_")),
                _ => (raw_name.clone(), raw_name.clone()),
            };
            labels.entry(key.clone()).or_insert(label);
            for (pi, ck) in cfg_keys.iter().enumerate() {
                let v = if ck.ends_with("_distribution_graph") {
                    pop
                } else if ck.ends_with("_happiness_graph") {
                    hap
                } else if ck.ends_with("_crime_graph") {
                    cri
                } else if ck.ends_with("_power_graph") {
                    pow
                } else if *ck == "faction_approval_graph" || *ck == "planet_stability_graph" {
                    e1
                } else if *ck == "faction_support_graph" || *ck == "planet_amenities_graph" {
                    e2
                } else if *ck == "planet_housing_graph" {
                    e3
                } else {
                    None
                };
                if let Some(val) = v {
                    let default_val = if ck.ends_with("_distribution_graph")
                        || *ck == "faction_support_graph"
                    {
                        Some(0.0)
                    } else {
                        None
                    };
                    let vec = data[pi]
                        .entry(key.clone())
                        .or_insert_with(|| vec![default_val; n]);
                    vec[di] = Some(val);
                }
            }
        }
    }

    let keep_idx: Vec<usize> = (0..n).filter(|&i| has_row[i]).collect();
    let dates: Vec<f64> = keep_idx.iter().map(|&i| (persp_cds[i].1 as f64) / 360.0).collect();

    let mut out = Vec::with_capacity(cfg_keys.len());
    for (pi, ck) in cfg_keys.iter().enumerate() {
        let Some((pid, title, style, y_rev)) = plot_config_id_to_html_id(ck) else {
            continue;
        };
        let mut keys: Vec<String> = data[pi].keys().cloned().collect();
        keys.sort();
        let stack = if style == PlotStyle::Stacked { Some("pos") } else { None };
        let mut series = Vec::new();
        for key in keys {
            let values: Vec<Option<f64>> = keep_idx.iter().map(|&i| data[pi][&key][i]).collect();
            if values.iter().all(|v| v.is_none() || (style == PlotStyle::Stacked && v == &Some(0.0))) {
                continue;
            }
            let lbl = labels.get(&key).map(String::as_str).unwrap_or(&key);
            let name = dict_key_to_legend_label(lbl);
            series.push(SeriesPayload {
                color: colors.get_key(&key),
                key,
                name,
                stack,
                values,
            });
        }
        out.push(PlotPayload {
            id: pid.into(),
            title: title.into(),
            style,
            y_reversed: y_rev,
            x_label: "Year",
            y_label: "",
            dates: dates.clone(),
            series,
        });
    }
    Ok(out)
}

fn build_market_plots(
    conn: &Connection,
    sampled: &[(i64, i64)],
    persp_cds: &[(i64, i64)],
    cfg: &AppConfig,
    loc: &Localizer,
    colors: &CountryColors,
    out: &mut Vec<PlotPayload>,
) -> Result<(), String> {
    if persp_cds.is_empty() {
        return Ok(());
    }
    let cd_by_date: FxHashMap<i64, i64> = persp_cds.iter().map(|&(cd, d)| (d, cd)).collect();
    let mut fees: Vec<(i64, f64)> = cfg
        .market_fee
        .iter()
        .map(|e| (date_to_days(&e.date), e.fee))
        .collect();
    fees.sort_by_key(|(d, _)| *d);
    let fee_at = |d: i64| -> f64 {
        let mut f = 0.3;
        for &(fd, fv) in &fees {
            if fd > d {
                break;
            }
            f = fv;
        }
        f
    };

    // Load has_galactic_market_access for persp_cds
    let mut has_gm: FxHashMap<i64, bool> = FxHashMap::default();
    for chunk in persp_cds.chunks(500) {
        let ph = vec!["?"; chunk.len()].join(",");
        let sql = format!(
            "SELECT country_data_id, has_galactic_market_access FROM country_data WHERE country_data_id IN ({})",
            ph
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(chunk.iter().map(|&(id, _)| id)), |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, Option<bool>>(1)?.unwrap_or(false)))
            })
            .map_err(|e| e.to_string())?;
        for row in rows.flatten() {
            has_gm.insert(row.0, row.1);
        }
    }

    // Load galactic market resources by (game_state_id, resource_index)
    let mut gm_fluct: FxHashMap<(i64, i64), f64> = FxHashMap::default();
    for chunk in sampled.chunks(500) {
        let ph = vec!["?"; chunk.len()].join(",");
        let sql = format!(
            "SELECT game_state_id, resource_index, availability, fluctuation \
             FROM galactic_market_resource \
             WHERE country_data_id IS NULL AND game_state_id IN ({})",
            ph
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(chunk.iter().map(|&(g, _)| g)), |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Option<i64>>(1)?.unwrap_or(-1),
                    r.get::<_, Option<i64>>(2)?.unwrap_or(0),
                    r.get::<_, Option<f64>>(3)?.unwrap_or(0.0),
                ))
            })
            .map_err(|e| e.to_string())?;
        for row in rows.flatten() {
            if row.2 != 0 {
                gm_fluct.insert((row.0, row.1), row.3);
            }
        }
    }

    // Load internal market resources by (country_data_id, resource_name)
    let mut im_fluct: FxHashMap<(i64, String), f64> = FxHashMap::default();
    for chunk in persp_cds.chunks(500) {
        let ph = vec!["?"; chunk.len()].join(",");
        let sql = format!(
            "SELECT im.country_data_id, sd.text, im.fluctuation \
             FROM internal_market_resource im \
             JOIN shared_description sd ON sd.description_id = im.resource_name_id \
             WHERE im.country_data_id IN ({})",
            ph
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(chunk.iter().map(|&(id, _)| id)), |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                    r.get::<_, Option<f64>>(2)?.unwrap_or(0.0),
                ))
            })
            .map_err(|e| e.to_string())?;
        for row in rows.flatten() {
            im_fluct.insert((row.0, row.1), row.2);
        }
    }

    let always_tradeable = ["energy", "minerals", "food", "consumer_goods", "alloys"];
    for (ridx, rc) in cfg.market_resources.iter().enumerate() {
        let Some(base_price) = rc.base_price else {
            continue;
        };
        let mut dates = Vec::new();
        let mut base_vals = Vec::new();
        let mut buy_vals = Vec::new();
        let mut sell_vals = Vec::new();
        let mut gm_mark = Vec::new();
        let mut im_mark = Vec::new();

        for &(gs_id, d) in sampled {
            let Some(&cd_id) = cd_by_date.get(&d) else {
                continue;
            };
            let is_gm = *has_gm.get(&cd_id).unwrap_or(&false);
            let fluct_opt = if is_gm {
                gm_fluct.get(&(gs_id, ridx as i64)).copied()
            } else if let Some(&f) = im_fluct.get(&(cd_id, rc.name.clone())) {
                Some(f)
            } else if always_tradeable.contains(&rc.name.as_str()) {
                Some(0.0)
            } else {
                None
            };
            let Some(fluct) = fluct_opt else {
                continue;
            };
            let fee = fee_at(d);
            let bp = base_price * (1.0 + fluct / 100.0);
            dates.push((d as f64) / 360.0);
            base_vals.push(Some(bp));
            buy_vals.push(Some(bp * (1.0 + fee)));
            sell_vals.push(Some(bp * (1.0 - fee)));
            gm_mark.push(if is_gm { Some(-0.001) } else { None });
            im_mark.push(if is_gm { None } else { Some(-0.001) });
        }
        if dates.is_empty() {
            continue;
        }
        let res_name = loc.lookup_id_name(&rc.name, "sr", "");
        let mut series = vec![
            SeriesPayload {
                key: format!("{}_base_price", rc.name),
                name: format!("{} base price", res_name),
                color: colors.get_key(&format!("{}_base_price", rc.name)),
                stack: None,
                values: base_vals,
            },
            SeriesPayload {
                key: format!("{}_buy_price", rc.name),
                name: format!("{} buy price", res_name),
                color: colors.get_key(&format!("{}_buy_price", rc.name)),
                stack: None,
                values: buy_vals,
            },
            SeriesPayload {
                key: format!("{}_sell_price", rc.name),
                name: format!("{} sell price", res_name),
                color: colors.get_key(&format!("{}_sell_price", rc.name)),
                stack: None,
                values: sell_vals,
            },
        ];
        if gm_mark.iter().any(Option::is_some) {
            series.push(SeriesPayload {
                key: "traded_on_galactic_market".into(),
                name: "Traded on galactic market".into(),
                color: colors.get_key("traded_on_galactic_market"),
                stack: None,
                values: gm_mark,
            });
        }
        if im_mark.iter().any(Option::is_some) {
            series.push(SeriesPayload {
                key: "traded_on_internal_market".into(),
                name: "Traded on internal market".into(),
                color: colors.get_key("traded_on_internal_market"),
                stack: None,
                values: im_mark,
            });
        }
        out.push(PlotPayload {
            id: format!("trade-price-{}", rc.name),
            title: format!("{} market price", res_name),
            style: PlotStyle::Line,
            y_reversed: false,
            x_label: "Year",
            y_label: "",
            dates,
            series,
        });
    }
    Ok(())
}
