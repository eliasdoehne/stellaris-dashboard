mod colors;
mod config;
mod dates;
mod db;
mod events;
mod galaxy_voronoi;
mod game_index;
mod loc;
mod plots;
mod routes;
mod state;
mod templates;
mod visibility;

use axum::routing::{get, post};
use axum::Router;
use clap::Parser;
use config::AppConfig;
use state::AppState;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use tower_http::compression::CompressionLayer;

#[derive(Parser, Debug)]
#[command(name = "stellaris-dashboard-server", about = "Independent Rust serving layer for Stellaris Dashboard")]
struct Cli {
    #[arg(long)]
    config: Option<PathBuf>,
    #[arg(long)]
    output_dir: Option<PathBuf>,
    #[arg(long)]
    assets_override_dir: Option<PathBuf>,
    #[arg(long)]
    assets_fallback_dir: Option<PathBuf>,
    #[arg(long)]
    templates_dir: Option<PathBuf>,
    #[arg(long)]
    stellaris_dir: Option<PathBuf>,
    #[arg(long)]
    host: Option<String>,
    #[arg(long)]
    port: Option<u16>,
}

pub fn build_router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/", get(routes::index::index_page))
        .route("/checkversion/{version}/", get(routes::index::index_page_version))
        .route("/overview", get(routes::overview::overview_page_empty))
        .route("/overview/{game_id}", get(routes::overview::overview_page))
        .route("/codex", get(routes::codex::codex_page_empty))
        .route("/codex/{game_id}", get(routes::codex::codex_page))
        .route("/galaxy", get(routes::galaxy::galaxy_page_empty))
        .route("/galaxy/{game_id}", get(routes::galaxy::galaxy_page))
        .route("/galaxy/{game_id}/map.json", get(routes::galaxy::galaxy_map_json))
        .route("/galaxy/{game_id}/timelapse", post(routes::galaxy::galaxy_timelapse_stub))
        .route("/timeline/", get(routes::graphs::timeline_page))
        .route("/timeline", get(routes::graphs::timeline_page))
        .route("/api/timeline/{game_id}/countries", get(routes::graphs::api_countries))
        .route("/api/timeline/{game_id}/tab", get(routes::graphs::api_tab_data))
        .route("/history", get(routes::ledger::history_page_empty))
        .route("/history/{game_id}", get(routes::ledger::history_page))
        .route("/checkversion/{version}/history", get(routes::ledger::history_page_version_empty))
        .route("/checkversion/{version}/history/{game_id}", get(routes::ledger::history_page_version))
        .route("/history/{game_id}/search", get(routes::search::ledger_search))
        .route("/history/{game_id}/preview/{kind}/{entity_id}", get(routes::preview::entity_preview))
        .route("/activity", get(routes::shell_pages::activity_page_empty))
        .route("/activity/", get(routes::shell_pages::activity_page_empty))
        .route("/activity/{game_id}", get(routes::shell_pages::activity_page))
        .route("/activity/chip", get(routes::shell_pages::activity_chip))
        .route("/import", get(routes::shell_pages::import_page))
        .route("/import/", get(routes::shell_pages::import_page))
        .route("/settings", get(routes::shell_pages::settings_page))
        .route("/settings/", get(routes::shell_pages::settings_page))
        .route("/assets/{*path}", get(routes::assets::serve_asset))
        .layer(CompressionLayer::new())
        .with_state(state)
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    let t0 = Instant::now();
    let mut cfg = AppConfig::load(cli.config.as_deref());
    if let Some(p) = cli.output_dir { cfg.base_output_path = p; }
    if let Some(p) = cli.assets_override_dir { cfg.assets_override_dir = p; }
    if let Some(p) = cli.assets_fallback_dir { cfg.assets_fallback_dir = p; }
    if let Some(p) = cli.templates_dir { cfg.templates_dir = p; }
    if let Some(p) = cli.stellaris_dir { cfg.stellaris_install_path = p; }
    if let Some(h) = cli.host { cfg.host = h; }
    if let Some(port) = cli.port { cfg.port = port; }

    let host = cfg.host.clone();
    let port = cfg.port;
    let state = Arc::new(AppState::new(cfg));
    // Warm the game index once at startup
    let _ = state.game_index.available_games();
    println!(
        "Rust server ready in {:.1} ms (loc keys: {}, games: {}, listening on http://{}:{})",
        t0.elapsed().as_secs_f64() * 1000.0,
        state.loc.loaded_keys_count(),
        state.game_index.available_games().len(),
        host,
        port,
    );

    let app = build_router(state);
    let addr: SocketAddr = format!("{}:{}", host, port)
        .parse()
        .expect("invalid host:port");
    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .expect("failed to bind TCP listener");
    axum::serve(listener, app).await.expect("server error");
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use rusqlite::Connection;
    use tower::ServiceExt;

    fn seed_synthetic_db(dir: &std::path::Path) -> String {
        let db_dir = dir.join("db");
        std::fs::create_dir_all(&db_dir).unwrap();
        let gid = "synth_game".to_string();
        let conn = Connection::open(db_dir.join(format!("{}.db", gid))).unwrap();
        conn.execute_batch(
            "CREATE TABLE game (game_id INTEGER PRIMARY KEY, game_name TEXT, player_country_name TEXT, db_galaxy_template TEXT, db_galaxy_shape TEXT, db_difficulty TEXT, db_last_updated TEXT);
             CREATE TABLE gamestate (gamestate_id INTEGER PRIMARY KEY, game_id INTEGER, date INTEGER);
             CREATE TABLE shared_description (description_id INTEGER PRIMARY KEY, text TEXT);
             CREATE TABLE country (country_id INTEGER PRIMARY KEY, game_id INTEGER, capital_planet_id INTEGER, ruler_id INTEGER, is_player INTEGER, is_other_player INTEGER, country_name TEXT, country_id_in_game INTEGER, first_player_contact_date INTEGER, country_type TEXT, primary_color TEXT, secondary_color TEXT, origin TEXT, pre_ftl_age TEXT, crisis_level INTEGER);
             CREATE TABLE government (gov_id INTEGER PRIMARY KEY, country_id INTEGER, start_date_days INTEGER, end_date_days INTEGER, gov_name TEXT, gov_type TEXT, personality TEXT, authority TEXT, ethics_1 TEXT, ethics_2 TEXT, ethics_3 TEXT, ethics_4 TEXT, ethics_5 TEXT, civic_1 TEXT, civic_2 TEXT, civic_3 TEXT, civic_4 TEXT, civic_5 TEXT, civic_6 TEXT, civic_7 TEXT, civic_8 TEXT);
             CREATE TABLE system (system_id INTEGER PRIMARY KEY, game_id INTEGER, country_id INTEGER, name TEXT, system_id_in_game INTEGER, star_class TEXT, coordinate_x REAL, coordinate_y REAL);
             CREATE TABLE hyperlane (hyperlane_id INTEGER PRIMARY KEY, system_one_id INTEGER, system_two_id INTEGER);
             CREATE TABLE system_ownership (system_ownership_id INTEGER PRIMARY KEY, system_id INTEGER, owner_country_id INTEGER, start_date_days INTEGER, end_date_days INTEGER);
             CREATE TABLE planet (planet_id INTEGER PRIMARY KEY, planet_name TEXT, planet_class TEXT, planet_id_in_game INTEGER, system_id INTEGER, colonized_date INTEGER, districts_hash INTEGER, deposits_hash INTEGER, buildings_hash INTEGER, modifiers_hash INTEGER);
             CREATE TABLE leader (leader_id INTEGER PRIMARY KEY, game_id INTEGER, country_id INTEGER, leader_id_in_game INTEGER, first_name TEXT, second_name TEXT, creator_id INTEGER, planet_id INTEGER, ethic TEXT, job TEXT, species_id INTEGER, leader_class TEXT, gender TEXT, last_level INTEGER, subclass TEXT, leader_traits TEXT, date_hired INTEGER, date_born INTEGER, last_date INTEGER, is_active INTEGER, fleet_id INTEGER);
             CREATE TABLE war (war_id INTEGER PRIMARY KEY, game_id INTEGER, war_id_in_game INTEGER, name TEXT, start_date_days INTEGER, end_date_days INTEGER, attacker_war_exhaustion REAL, defender_war_exhaustion REAL, outcome TEXT);
             CREATE TABLE war_participant (warparticipant_id INTEGER PRIMARY KEY, war_id INTEGER, country_id INTEGER, caller_country_id INTEGER, is_attacker INTEGER, war_goal TEXT, call_type TEXT);
             CREATE TABLE combat (combat_id INTEGER PRIMARY KEY, system_id INTEGER, planet_id INTEGER, war_id INTEGER, date INTEGER, attacker_victory INTEGER, attacker_war_exhaustion REAL, defender_war_exhaustion REAL, combat_type TEXT);
             CREATE TABLE combat_participant (combat_participant_id INTEGER PRIMARY KEY, combat_id INTEGER, war_participant_id INTEGER, is_attacker INTEGER);
             CREATE TABLE fleet (fleet_id INTEGER PRIMARY KEY, fleet_id_in_game INTEGER, is_civilian_fleet INTEGER, name TEXT);
             CREATE TABLE federation (federation_id INTEGER PRIMARY KEY, federation_id_in_game INTEGER, name TEXT, start_date_days INTEGER, end_date_days INTEGER, federation_type TEXT, level INTEGER);
             CREATE TABLE political_faction (faction_id INTEGER PRIMARY KEY, country_id INTEGER, faction_name TEXT, faction_id_in_game INTEGER, faction_type_description_id INTEGER);
             CREATE TABLE species (species_id INTEGER PRIMARY KEY, game_id INTEGER, species_id_in_game INTEGER, home_planet_id INTEGER, species_name TEXT, species_class TEXT, parent_species_id_in_game INTEGER);
             CREATE TABLE storyline (storyline_id INTEGER PRIMARY KEY, storyline_type TEXT, storyline_id_in_game INTEGER, title TEXT, state TEXT, outcome TEXT, start_date_days INTEGER, end_date_days INTEGER, progress REAL, progress_per_month REAL, country_id INTEGER, target_country_id INTEGER, leader_id INTEGER, system_id INTEGER, planet_id INTEGER);
             CREATE TABLE historical_event (historical_event_id INTEGER PRIMARY KEY, event_type TEXT, start_date_days INTEGER, event_is_known_to_player INTEGER, country_id INTEGER, leader_id INTEGER, war_id INTEGER, combat_id INTEGER, system_id INTEGER, planet_id INTEGER, faction_id INTEGER, description_id INTEGER, target_country_id INTEGER, fleet_id INTEGER, federation_id INTEGER, end_date_days INTEGER, storyline_id INTEGER, stage_index INTEGER);
             CREATE TABLE country_data (country_data_id INTEGER PRIMARY KEY, country_id INTEGER, game_state_id INTEGER, date INTEGER, victory_rank INTEGER, victory_score REAL, economy_power REAL, tech_power REAL, military_power REAL, fleet_size REAL, empire_size REAL, empire_cohesion REAL, tech_count INTEGER, exploration_progress INTEGER, owned_planets INTEGER, controlled_systems INTEGER, net_energy REAL, net_minerals REAL, net_alloys REAL, net_consumer_goods REAL, net_food REAL, net_unity REAL, net_influence REAL, net_physics_research REAL, net_society_research REAL, net_engineering_research REAL, net_trade REAL, net_biomass REAL, ship_count_frigate INTEGER, ship_count_corvette INTEGER, ship_count_destroyer INTEGER, ship_count_cruiser INTEGER, ship_count_battleship INTEGER, ship_count_titan INTEGER, ship_count_colossus INTEGER, attitude_towards_player TEXT, has_embassy_with_player INTEGER, has_research_agreement_with_player INTEGER, has_sensor_link_with_player INTEGER, has_rivalry_with_player INTEGER, has_defensive_pact_with_player INTEGER, has_migration_treaty_with_player INTEGER, has_federation_with_player INTEGER, has_non_aggression_pact_with_player INTEGER, has_closed_borders_with_player INTEGER, has_communications_with_player INTEGER, has_commercial_pact_with_player INTEGER, is_player_neighbor INTEGER, has_galactic_market_access INTEGER);
             CREATE TABLE budget_item (budget_item_id INTEGER PRIMARY KEY, country_data_id INTEGER, budget_item_description_id INTEGER, net_energy REAL, net_minerals REAL, net_food REAL, net_alloys REAL, net_consumer_goods REAL, net_trade REAL, net_volatile_motes REAL, net_exotic_gases REAL, net_rare_crystals REAL, net_living_metal REAL, net_zro REAL, net_dark_matter REAL, net_nanites REAL, net_minor_artifacts REAL, net_astral_threads REAL, net_biomass REAL, net_physics_research REAL, net_society_research REAL, net_engineering_research REAL, net_unity REAL, net_influence REAL);
             CREATE TABLE popstats_species (pop_stats_species_id INTEGER PRIMARY KEY, country_data_id INTEGER, species_id INTEGER, pop_count INTEGER, happiness REAL, power REAL, crime REAL);
             CREATE TABLE popstats_ethos (pop_stats_stratum_id INTEGER PRIMARY KEY, country_data_id INTEGER, ethos_description_id INTEGER, pop_count INTEGER, happiness REAL, power REAL, crime REAL);
             CREATE TABLE popstats_stratum (pop_stats_stratum_id INTEGER PRIMARY KEY, country_data_id INTEGER, stratum_description_id INTEGER, pop_count INTEGER, happiness REAL, power REAL, crime REAL);
             CREATE TABLE popstats_job (pop_stats_job_id INTEGER PRIMARY KEY, country_data_id INTEGER, job_description_id INTEGER, pop_count INTEGER, happiness REAL, power REAL, crime REAL);
             CREATE TABLE popstats_faction (pop_stats_faction_id INTEGER PRIMARY KEY, country_data_id INTEGER, faction_id INTEGER, pop_count INTEGER, happiness REAL, power REAL, crime REAL, faction_approval REAL, support REAL);
             CREATE TABLE planetstats (planet_stats_id INTEGER PRIMARY KEY, countrydata_id INTEGER, planet_id INTEGER, pop_count INTEGER, happiness REAL, power REAL, crime REAL, migration REAL, free_amenities REAL, free_housing REAL, stability REAL);
             CREATE TABLE galactic_market_resource (galactic_market_resource_id INTEGER PRIMARY KEY, game_state_id INTEGER, country_data_id INTEGER, resource_index INTEGER, availability INTEGER, fluctuation REAL, resources_bought REAL, resources_sold REAL);
             CREATE TABLE internal_market_resource (internal_market_resource_id INTEGER PRIMARY KEY, country_data_id INTEGER, resource_name_id INTEGER, fluctuation REAL);

             INSERT INTO game VALUES (1, 'synth_game', '{\"key\":\"United Nations of Earth\",\"literal\":\"yes\"}', 'medium', 'elliptical', 'ensign', '2026-12-19 12:00:00');
             INSERT INTO gamestate VALUES (1, 1, 0), (2, 1, 360), (3, 1, 720);
             INSERT INTO shared_description VALUES (1, 'country_base'), (2, 'primary'), (3, 'energy');
             INSERT INTO country VALUES (1, 1, NULL, 1, 1, 0, '{\"key\":\"United Nations of Earth\",\"literal\":\"yes\"}', 0, NULL, 'default', 'blue', 'white', 'origin_default', NULL, NULL);
             INSERT INTO country VALUES (2, 1, NULL, NULL, 0, 0, '{\"key\":\"Tzynn Empire\",\"literal\":\"yes\"}', 5, 10, 'default', 'red', 'black', 'origin_default', NULL, NULL);
             INSERT INTO species VALUES (1, 1, 1, NULL, '{\"key\":\"Human\",\"literal\":\"yes\"}', 'HUM', NULL);
             INSERT INTO leader VALUES (1, 1, 1, 1, '{\"key\":\"Jane\",\"literal\":\"yes\"}', '{\"key\":\"Doe\",\"literal\":\"yes\"}', 1, NULL, NULL, NULL, 1, 'scientist', 'female', 3, NULL, NULL, 0, -3600, 720, 1, NULL);
             INSERT INTO war VALUES (1, 1, 1, '{\"key\":\"Border War\",\"literal\":\"yes\"}', 100, NULL, 0.25, 0.40, 'in_progress');
             INSERT INTO war_participant VALUES (1, 1, 1, NULL, 1, 'humiliate', 'primary'), (2, 1, 2, NULL, 0, 'humiliate', 'primary');
             INSERT INTO planet VALUES (1, '{\"key\":\"Earth\",\"literal\":\"yes\"}', 'pc_continental', 1, 1, 0, 0, 0, 0, 0);
             INSERT INTO country_data VALUES (1, 1, 1, 0, 2, 100, 50, 20, 100, 10, 50, 0, 5, 0, 1, 1, 10, 20, 5, 2, 5, 5, 3, 10, 10, 10, 0, 0, 0, 3, 0, 0, 0, 0, 0, 'is_player', 0,0,0,0,0,0,0,0,0,0,0,0, 1);
             INSERT INTO country_data VALUES (2, 1, 2, 360, 1, 150, 80, 30, 150, 15, 60, 0, 8, 0, 2, 3, 25, 30, 10, 5, 8, 7, 3, 15, 15, 15, 0, 0, 0, 5, 1, 0, 0, 0, 0, 'is_player', 0,0,0,0,0,0,0,0,0,0,0,0, 1);
             INSERT INTO country_data VALUES (3, 1, 3, 720, 1, 220, 120, 45, 250, 20, 75, 0, 12, 0, 3, 5, 40, 45, 18, 8, 10, 9, 3, 22, 22, 22, 0, 0, 0, 8, 2, 1, 0, 0, 0, 'is_player', 0,0,0,0,0,0,0,0,0,0,0,0, 1);
             INSERT INTO country_data VALUES (4, 2, 3, 720, 2, 180, 90, 35, 200, 18, 65, 0, 9, 0, 2, 4, 20, 30, 12, 6, 7, 6, 3, 15, 15, 15, 0, 0, 0, 6, 1, 0, 0, 0, 0, 'neutral', 0,0,0,0,0,0,0,0,0,0,0,0, 1);
             INSERT INTO budget_item VALUES (1, 1, 1, 20, 20, 5, 5, 2, 0, 0,0,0,0,0,0,0,0,0,0, 10,10,10,5,3);
             INSERT INTO budget_item VALUES (2, 2, 1, 35, 30, 8, 10, 5, 0, 0,0,0,0,0,0,0,0,0,0, 15,15,15,7,3);
             INSERT INTO budget_item VALUES (3, 3, 1, -10, 45, 10, 18, 8, 0, 0,0,0,0,0,0,0,0,0,0, 22,22,22,9,3);
             INSERT INTO popstats_species VALUES (1, 1, 1, 100, 0.8, 1.0, 0.0), (2, 2, 1, 150, 0.82, 1.1, 0.0), (3, 3, 1, 220, 0.85, 1.2, 0.0);
             INSERT INTO galactic_market_resource VALUES (1, 3, NULL, 0, 1, 5.0, 10.0, 0.0);
             INSERT INTO historical_event VALUES (1, 'war', 100, 1, 1, NULL, 1, NULL, NULL, NULL, NULL, 2, 2, NULL, NULL, NULL, NULL, NULL);
             INSERT INTO historical_event VALUES (2, 'first_contact', 10, 1, 1, NULL, NULL, NULL, NULL, NULL, NULL, NULL, 2, NULL, NULL, NULL, NULL, NULL);
             INSERT INTO historical_event VALUES (3, 'first_contact', 10, 1, 2, NULL, NULL, NULL, NULL, NULL, NULL, NULL, 1, NULL, NULL, NULL, NULL, NULL);
            ",
        )
        .unwrap();
        // Add 10 systems in a ring with gapped IDs (1000, 1003, ...)
        for i in 0..10i64 {
            let ang = 2.0 * std::f64::consts::PI * (i as f64) / 10.0;
            let r = 100.0 + 20.0 * ((i % 3) as f64);
            let owner: Option<i64> = if i < 5 { Some(1) } else { Some(2) };
            conn.execute(
                "INSERT INTO system VALUES (?1, 1, ?2, ?3, ?4, 'sc_g', ?5, ?6)",
                rusqlite::params![i + 1, owner, format!(r#"{{"key":"Sys{}","literal":"yes"}}"#, i), 1000 + i * 3, r * ang.cos(), r * ang.sin()],
            ).unwrap();
            let next = ((i + 1) % 10) + 1;
            conn.execute("INSERT INTO hyperlane VALUES (?1, ?2, ?3)", rusqlite::params![i + 1, i + 1, next]).unwrap();
            conn.execute("INSERT INTO system_ownership VALUES (?1, ?2, ?3, 0, 720)", rusqlite::params![i + 1, i + 1, owner]).unwrap();
        }
        gid
    }

    #[tokio::test]
    async fn all_routes_render_and_return_expected_status() {
        let tmp = std::env::temp_dir().join(format!("sd_rust_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let gid = seed_synthetic_db(&tmp);
        // Also add an empty 0-save DB to verify omission
        let empty_conn = Connection::open(tmp.join("db").join("empty.db")).unwrap();
        empty_conn.execute_batch(
            "CREATE TABLE game (game_id INTEGER PRIMARY KEY, game_name TEXT, player_country_name TEXT, db_galaxy_template TEXT, db_galaxy_shape TEXT, db_difficulty TEXT, db_last_updated TEXT);
             CREATE TABLE gamestate (gamestate_id INTEGER PRIMARY KEY, game_id INTEGER, date INTEGER);
             INSERT INTO game VALUES (1, 'empty', 'Empty', 'small', 'spiral', 'ensign', '2026-01-01 00:00:00');",
        ).unwrap();
        drop(empty_conn);

        let mut cfg = AppConfig::default();
        cfg.base_output_path = tmp.clone();
        cfg.assets_override_dir = PathBuf::from("assets");
        cfg.assets_fallback_dir = PathBuf::from("../stellarisdashboard/dashboard_app/assets");
        cfg.templates_dir = PathBuf::from("templates");
        cfg.stellaris_install_path = tmp.join("no_stellaris");
        let state = Arc::new(AppState::new(cfg));
        let app = build_router(state);

        let routes = [
            "/",
            &format!("/overview/{}", gid),
            &format!("/overview/{}?span=all", gid),
            &format!("/codex/{}", gid),
            &format!("/galaxy/{}", gid),
            &format!("/galaxy/{}/map.json", gid),
            &format!("/timeline/?game_name={}&tab=Budget", gid),
            &format!("/api/timeline/{}/countries", gid),
            &format!("/api/timeline/{}/tab?tab=Budget", gid),
            &format!("/api/timeline/{}/tab?tab=Economy", gid),
            &format!("/api/timeline/{}/tab?tab=Demographics", gid),
            &format!("/api/timeline/{}/tab?tab=Markets", gid),
            &format!("/history/{}", gid),
            &format!("/history/{}?level=everything&order=oldest", gid),
            &format!("/history/{}?focus=player", gid),
            &format!("/history/{}/search?q=Uni", gid),
            &format!("/history/{}/preview/country/1", gid),
            &format!("/history/{}/preview/war/1", gid),
            "/activity/",
            "/import/",
            "/settings/",
            "/assets/galaxy_map.js",
            "/assets/timeline_charts.js",
            "/assets/theme.css",
        ];

        for uri in routes {
            let resp = app
                .clone()
                .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::OK, "failed on {}", uri);
            let bytes = resp.into_body().collect().await.unwrap().to_bytes();
            assert!(!bytes.is_empty(), "empty body on {}", uri);
            if uri == "/" {
                let s = String::from_utf8_lossy(&bytes);
                assert!(s.contains("United Nations of Earth"));
                assert!(!s.contains("empty"));
            }
            if uri.ends_with("/map.json") {
                let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(v["names"].as_array().unwrap().len(), 10);
                assert!(v["ridges"].as_array().unwrap().len() > 0);
            }
            if uri.ends_with("/tab?tab=Budget") {
                let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
                let plots = v["plots"].as_array().unwrap();
                assert!(plots.iter().any(|p| p["id"] == "energy-budget"));
            }
        }

        // Check ETag -> 304 on map.json
        let map_resp = app
            .clone()
            .oneshot(Request::builder().uri(format!("/galaxy/{}/map.json", gid)).body(Body::empty()).unwrap())
            .await
            .unwrap();
        let etag = map_resp.headers().get("etag").unwrap().to_str().unwrap().to_string();
        let r304 = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/galaxy/{}/map.json", gid))
                    .header("if-none-match", etag)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r304.status(), StatusCode::NOT_MODIFIED);

        // Check 404 on unknown game
        let r404 = app
            .clone()
            .oneshot(Request::builder().uri("/overview/does_not_exist").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(r404.status(), StatusCode::NOT_FOUND);

        // Check chip 204 when version matches
        let chip_resp = app
            .clone()
            .oneshot(Request::builder().uri("/activity/chip").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(chip_resp.status(), StatusCode::OK);
        let chip_html = String::from_utf8_lossy(&chip_resp.into_body().collect().await.unwrap().to_bytes()).to_string();
        let v_marker = r#""v": ""#;
        let start = chip_html.find(v_marker).unwrap() + v_marker.len();
        let end = start + chip_html[start..].find('"').unwrap();
        let v = &chip_html[start..end];
        let chip_204 = app
            .clone()
            .oneshot(Request::builder().uri(format!("/activity/chip?v={}", v)).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(chip_204.status(), StatusCode::NO_CONTENT);

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
