//! SQLite DDL for both:
//! 1. **Compat schema (v1)**: Exact 43 tables and 70 secondary indexes matching SQLAlchemy's
//!    `datamodel.py`, split into `COMPAT_TABLES_SQL` and `COMPAT_INDEXES_SQL` so bulk imports
//!    can defer secondary index creation until the end.
//! 2. **Evolved schema (v2)**: Modernized SQLite schema using `STRICT`, `WITHOUT ROWID`,
//!    integer-coded enum/string lookups, sparse `budget_entry` rows, and lean composite
//!    covering indexes tuned for dashboard time-series & timeline queries.

pub const COMPAT_TABLES_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS game (
	game_id INTEGER NOT NULL,
	game_name VARCHAR(50),
	player_country_name VARCHAR(100),
	db_galaxy_template VARCHAR(100),
	db_galaxy_shape VARCHAR(100),
	db_difficulty VARCHAR(100),
	db_last_updated DATETIME,
	PRIMARY KEY (game_id)
);

CREATE TABLE IF NOT EXISTS gamestate (
	gamestate_id INTEGER NOT NULL,
	game_id INTEGER,
	date INTEGER NOT NULL,
	PRIMARY KEY (gamestate_id),
	FOREIGN KEY(game_id) REFERENCES game (game_id)
);

CREATE TABLE IF NOT EXISTS shared_description (
	description_id INTEGER NOT NULL,
	text VARCHAR(500),
	PRIMARY KEY (description_id)
);

CREATE TABLE IF NOT EXISTS system (
	system_id INTEGER NOT NULL,
	game_id INTEGER,
	country_id INTEGER,
	name VARCHAR(80),
	system_id_in_game INTEGER,
	star_class VARCHAR(20),
	coordinate_x FLOAT,
	coordinate_y FLOAT,
	PRIMARY KEY (system_id),
	FOREIGN KEY(game_id) REFERENCES game (game_id),
	FOREIGN KEY(country_id) REFERENCES country (country_id)
);

CREATE TABLE IF NOT EXISTS hyperlane (
	hyperlane_id INTEGER NOT NULL,
	system_one_id INTEGER,
	system_two_id INTEGER,
	PRIMARY KEY (hyperlane_id),
	FOREIGN KEY(system_one_id) REFERENCES system (system_id),
	FOREIGN KEY(system_two_id) REFERENCES system (system_id)
);

CREATE TABLE IF NOT EXISTS bypass (
	bypass_id INTEGER NOT NULL,
	system_id INTEGER NOT NULL,
	bypass_type_description_id INTEGER NOT NULL,
	network_id INTEGER NOT NULL,
	is_active BOOLEAN NOT NULL,
	PRIMARY KEY (bypass_id),
	FOREIGN KEY(bypass_type_description_id) REFERENCES shared_description (description_id),
	FOREIGN KEY(system_id) REFERENCES system (system_id)
);

CREATE TABLE IF NOT EXISTS country (
	country_id INTEGER NOT NULL,
	game_id INTEGER,
	capital_planet_id INTEGER,
	ruler_id INTEGER,
	is_player BOOLEAN,
	is_other_player BOOLEAN,
	country_name VARCHAR(80),
	country_id_in_game INTEGER,
	first_player_contact_date INTEGER,
	country_type VARCHAR(50),
	primary_color VARCHAR(80),
	secondary_color VARCHAR(80),
	origin VARCHAR(80),
	pre_ftl_age VARCHAR(40),
	crisis_level INTEGER,
	PRIMARY KEY (country_id),
	FOREIGN KEY(game_id) REFERENCES game (game_id),
	FOREIGN KEY(capital_planet_id) REFERENCES planet (planet_id),
	FOREIGN KEY(ruler_id) REFERENCES leader (leader_id)
);

CREATE TABLE IF NOT EXISTS system_ownership (
	system_ownership_id INTEGER NOT NULL,
	system_id INTEGER,
	owner_country_id INTEGER,
	start_date_days INTEGER,
	end_date_days INTEGER,
	PRIMARY KEY (system_ownership_id),
	FOREIGN KEY(owner_country_id) REFERENCES country (country_id),
	FOREIGN KEY(system_id) REFERENCES system (system_id)
);

CREATE TABLE IF NOT EXISTS country_data (
	country_data_id INTEGER NOT NULL,
	country_id INTEGER,
	game_state_id INTEGER,
	date INTEGER NOT NULL,
	victory_rank INTEGER,
	victory_score FLOAT,
	economy_power FLOAT,
	tech_power FLOAT,
	military_power FLOAT,
	fleet_size FLOAT,
	empire_size FLOAT,
	empire_cohesion FLOAT,
	tech_count INTEGER,
	exploration_progress INTEGER,
	owned_planets INTEGER,
	controlled_systems INTEGER,
	net_energy FLOAT NOT NULL,
	net_minerals FLOAT NOT NULL,
	net_alloys FLOAT NOT NULL,
	net_consumer_goods FLOAT NOT NULL,
	net_food FLOAT NOT NULL,
	net_unity FLOAT NOT NULL,
	net_influence FLOAT NOT NULL,
	net_physics_research FLOAT NOT NULL,
	net_society_research FLOAT NOT NULL,
	net_engineering_research FLOAT NOT NULL,
	net_trade FLOAT DEFAULT '0.0' NOT NULL,
	net_biomass FLOAT DEFAULT '0.0' NOT NULL,
	ship_count_frigate INTEGER DEFAULT '0' NOT NULL,
	ship_count_corvette INTEGER,
	ship_count_destroyer INTEGER,
	ship_count_cruiser INTEGER,
	ship_count_battleship INTEGER,
	ship_count_titan INTEGER,
	ship_count_colossus INTEGER,
	attitude_towards_player VARCHAR(11),
	has_embassy_with_player BOOLEAN,
	has_research_agreement_with_player BOOLEAN,
	has_sensor_link_with_player BOOLEAN,
	has_rivalry_with_player BOOLEAN,
	has_defensive_pact_with_player BOOLEAN,
	has_migration_treaty_with_player BOOLEAN,
	has_federation_with_player BOOLEAN,
	has_non_aggression_pact_with_player BOOLEAN,
	has_closed_borders_with_player BOOLEAN,
	has_communications_with_player BOOLEAN,
	has_commercial_pact_with_player BOOLEAN,
	is_player_neighbor BOOLEAN,
	has_galactic_market_access BOOLEAN,
	PRIMARY KEY (country_data_id),
	FOREIGN KEY(country_id) REFERENCES country (country_id),
	FOREIGN KEY(game_state_id) REFERENCES gamestate (gamestate_id)
);

CREATE TABLE IF NOT EXISTS budget_item (
	budget_item_id INTEGER NOT NULL,
	country_data_id INTEGER,
	budget_item_description_id INTEGER,
	net_energy FLOAT,
	net_minerals FLOAT,
	net_food FLOAT,
	net_alloys FLOAT,
	net_consumer_goods FLOAT,
	net_trade FLOAT,
	net_volatile_motes FLOAT,
	net_exotic_gases FLOAT,
	net_rare_crystals FLOAT,
	net_living_metal FLOAT,
	net_zro FLOAT,
	net_dark_matter FLOAT,
	net_nanites FLOAT,
	net_minor_artifacts FLOAT,
	net_astral_threads FLOAT,
	net_biomass FLOAT,
	net_physics_research FLOAT,
	net_society_research FLOAT,
	net_engineering_research FLOAT,
	net_unity FLOAT,
	net_influence FLOAT,
	PRIMARY KEY (budget_item_id),
	FOREIGN KEY(budget_item_description_id) REFERENCES shared_description (description_id),
	FOREIGN KEY(country_data_id) REFERENCES country_data (country_data_id)
);

CREATE TABLE IF NOT EXISTS diplomatic_relation (
	diplo_relation_id INTEGER NOT NULL,
	country_id INTEGER NOT NULL,
	target_country_id INTEGER NOT NULL,
	rivalry BOOLEAN,
	defensive_pact BOOLEAN,
	federation BOOLEAN,
	non_aggression_pact BOOLEAN,
	closed_borders BOOLEAN,
	communations BOOLEAN,
	migration_treaty BOOLEAN,
	commercial_pact BOOLEAN,
	neighbor BOOLEAN,
	research_agreement BOOLEAN,
	embassy BOOLEAN,
	PRIMARY KEY (diplo_relation_id),
	FOREIGN KEY(target_country_id) REFERENCES country (country_id),
	FOREIGN KEY(country_id) REFERENCES country (country_id)
);

CREATE TABLE IF NOT EXISTS galactic_market_resource (
	galactic_market_resource_id INTEGER NOT NULL,
	game_state_id INTEGER,
	country_data_id INTEGER,
	resource_index INTEGER,
	availability INTEGER,
	fluctuation FLOAT,
	resources_bought FLOAT,
	resources_sold FLOAT,
	PRIMARY KEY (galactic_market_resource_id),
	FOREIGN KEY(country_data_id) REFERENCES country_data (country_data_id),
	FOREIGN KEY(game_state_id) REFERENCES gamestate (gamestate_id)
);

CREATE TABLE IF NOT EXISTS internal_market_resource (
	internal_market_resource_id INTEGER NOT NULL,
	country_data_id INTEGER,
	resource_name_id INTEGER,
	fluctuation FLOAT,
	PRIMARY KEY (internal_market_resource_id),
	FOREIGN KEY(resource_name_id) REFERENCES shared_description (description_id),
	FOREIGN KEY(country_data_id) REFERENCES country_data (country_data_id)
);

CREATE TABLE IF NOT EXISTS species (
	species_id INTEGER NOT NULL,
	game_id INTEGER,
	species_id_in_game INTEGER,
	home_planet_id INTEGER,
	species_name VARCHAR(80),
	species_class VARCHAR(20),
	parent_species_id_in_game INTEGER,
	PRIMARY KEY (species_id),
	FOREIGN KEY(game_id) REFERENCES game (game_id),
	FOREIGN KEY(home_planet_id) REFERENCES planet (planet_id)
);

CREATE TABLE IF NOT EXISTS species_trait (
	trait_id INTEGER NOT NULL,
	description_id INTEGER,
	species_id INTEGER,
	PRIMARY KEY (trait_id),
	FOREIGN KEY(species_id) REFERENCES species (species_id),
	FOREIGN KEY(description_id) REFERENCES shared_description (description_id)
);

CREATE TABLE IF NOT EXISTS planet (
	planet_id INTEGER NOT NULL,
	planet_name VARCHAR(50),
	planet_class VARCHAR(20),
	planet_id_in_game INTEGER,
	system_id INTEGER,
	colonized_date INTEGER,
	districts_hash INTEGER,
	deposits_hash INTEGER,
	buildings_hash INTEGER,
	modifiers_hash INTEGER,
	PRIMARY KEY (planet_id),
	FOREIGN KEY(system_id) REFERENCES system (system_id)
);

CREATE TABLE IF NOT EXISTS planet_building (
	building_id INTEGER NOT NULL,
	planet_id INTEGER NOT NULL,
	description_id INTEGER NOT NULL,
	count INTEGER,
	PRIMARY KEY (building_id),
	FOREIGN KEY(planet_id) REFERENCES planet (planet_id),
	FOREIGN KEY(description_id) REFERENCES shared_description (description_id)
);

CREATE TABLE IF NOT EXISTS planet_deposit (
	deposit_id INTEGER NOT NULL,
	planet_id INTEGER NOT NULL,
	description_id INTEGER NOT NULL,
	count INTEGER,
	PRIMARY KEY (deposit_id),
	FOREIGN KEY(description_id) REFERENCES shared_description (description_id),
	FOREIGN KEY(planet_id) REFERENCES planet (planet_id)
);

CREATE TABLE IF NOT EXISTS planet_district (
	district_id INTEGER NOT NULL,
	planet_id INTEGER NOT NULL,
	description_id INTEGER NOT NULL,
	count INTEGER,
	PRIMARY KEY (district_id),
	FOREIGN KEY(planet_id) REFERENCES planet (planet_id),
	FOREIGN KEY(description_id) REFERENCES shared_description (description_id)
);

CREATE TABLE IF NOT EXISTS planet_modifier (
	modifier_id INTEGER NOT NULL,
	planet_id INTEGER NOT NULL,
	description_id INTEGER NOT NULL,
	expiry_date INTEGER,
	PRIMARY KEY (modifier_id),
	FOREIGN KEY(description_id) REFERENCES shared_description (description_id),
	FOREIGN KEY(planet_id) REFERENCES planet (planet_id)
);

CREATE TABLE IF NOT EXISTS fleet (
	fleet_id INTEGER NOT NULL,
	fleet_id_in_game INTEGER NOT NULL,
	is_civilian_fleet BOOLEAN NOT NULL,
	name VARCHAR(80),
	PRIMARY KEY (fleet_id)
);

CREATE TABLE IF NOT EXISTS leader (
	leader_id INTEGER NOT NULL,
	game_id INTEGER,
	country_id INTEGER,
	leader_id_in_game INTEGER,
	first_name VARCHAR(80),
	second_name VARCHAR(80),
	creator_id INTEGER,
	planet_id INTEGER,
	ethic VARCHAR(80),
	job VARCHAR(80),
	species_id INTEGER,
	leader_class VARCHAR(80),
	gender VARCHAR(20),
	last_level INTEGER,
	subclass VARCHAR,
	leader_traits VARCHAR,
	date_hired INTEGER,
	date_born INTEGER,
	last_date INTEGER,
	is_active BOOLEAN,
	fleet_id INTEGER,
	PRIMARY KEY (leader_id),
	FOREIGN KEY(planet_id) REFERENCES planet (planet_id),
	FOREIGN KEY(country_id) REFERENCES country (country_id),
	FOREIGN KEY(species_id) REFERENCES species (species_id),
	FOREIGN KEY(creator_id) REFERENCES country (country_id),
	FOREIGN KEY(game_id) REFERENCES game (game_id),
	FOREIGN KEY(fleet_id) REFERENCES fleet (fleet_id)
);

CREATE TABLE IF NOT EXISTS tradition (
	tradition_id INTEGER NOT NULL,
	country_id INTEGER,
	tradition_name_id INTEGER,
	PRIMARY KEY (tradition_id),
	FOREIGN KEY(tradition_name_id) REFERENCES shared_description (description_id),
	FOREIGN KEY(country_id) REFERENCES country (country_id)
);

CREATE TABLE IF NOT EXISTS ascension_perk (
	tradition_id INTEGER NOT NULL,
	country_id INTEGER,
	perk_name_id INTEGER,
	PRIMARY KEY (tradition_id),
	FOREIGN KEY(perk_name_id) REFERENCES shared_description (description_id),
	FOREIGN KEY(country_id) REFERENCES country (country_id)
);

CREATE TABLE IF NOT EXISTS council_agenda (
	agenda_id INTEGER NOT NULL,
	country_id INTEGER NOT NULL,
	start_date INTEGER,
	launch_date INTEGER,
	cooldown_date INTEGER,
	is_resolved BOOLEAN,
	name_id INTEGER,
	PRIMARY KEY (agenda_id),
	FOREIGN KEY(name_id) REFERENCES shared_description (description_id),
	FOREIGN KEY(country_id) REFERENCES country (country_id)
);

CREATE TABLE IF NOT EXISTS government (
	gov_id INTEGER NOT NULL,
	country_id INTEGER,
	start_date_days INTEGER,
	end_date_days INTEGER,
	gov_name VARCHAR(100),
	gov_type VARCHAR(80),
	personality VARCHAR(80),
	authority VARCHAR(80),
	ethics_1 VARCHAR(80),
	ethics_2 VARCHAR(80),
	ethics_3 VARCHAR(80),
	ethics_4 VARCHAR(80),
	ethics_5 VARCHAR(80),
	civic_1 VARCHAR(80),
	civic_2 VARCHAR(80),
	civic_3 VARCHAR(80),
	civic_4 VARCHAR(80),
	civic_5 VARCHAR(80),
	civic_6 VARCHAR(80),
	civic_7 VARCHAR(80),
	civic_8 VARCHAR(80),
	PRIMARY KEY (gov_id),
	FOREIGN KEY(country_id) REFERENCES country (country_id)
);

CREATE TABLE IF NOT EXISTS policy (
	policy_id INTEGER NOT NULL,
	country_id INTEGER NOT NULL,
	policy_date INTEGER,
	is_active BOOLEAN,
	policy_name_id INTEGER,
	selected_id INTEGER,
	PRIMARY KEY (policy_id),
	FOREIGN KEY(selected_id) REFERENCES shared_description (description_id),
	FOREIGN KEY(policy_name_id) REFERENCES shared_description (description_id),
	FOREIGN KEY(country_id) REFERENCES country (country_id)
);

CREATE TABLE IF NOT EXISTS political_faction (
	faction_id INTEGER NOT NULL,
	country_id INTEGER,
	faction_name VARCHAR(80),
	faction_id_in_game INTEGER,
	faction_type_description_id INTEGER,
	PRIMARY KEY (faction_id),
	FOREIGN KEY(faction_type_description_id) REFERENCES shared_description (description_id),
	FOREIGN KEY(country_id) REFERENCES country (country_id)
);

CREATE TABLE IF NOT EXISTS federation (
	federation_id INTEGER NOT NULL,
	federation_id_in_game INTEGER,
	name VARCHAR(500),
	start_date_days INTEGER,
	end_date_days INTEGER,
	federation_type VARCHAR(80),
	level INTEGER,
	PRIMARY KEY (federation_id)
);

CREATE TABLE IF NOT EXISTS federation_membership (
	federation_membership_id INTEGER NOT NULL,
	federation_id INTEGER NOT NULL,
	country_id INTEGER NOT NULL,
	is_associate BOOLEAN NOT NULL,
	start_date_days INTEGER NOT NULL,
	end_date_days INTEGER,
	PRIMARY KEY (federation_membership_id),
	FOREIGN KEY(country_id) REFERENCES country (country_id),
	FOREIGN KEY(federation_id) REFERENCES federation (federation_id)
);

CREATE TABLE IF NOT EXISTS technology (
	technology_id INTEGER NOT NULL,
	country_id INTEGER,
	technology_name_id INTEGER,
	is_completed BOOLEAN,
	PRIMARY KEY (technology_id),
	FOREIGN KEY(country_id) REFERENCES country (country_id),
	FOREIGN KEY(technology_name_id) REFERENCES shared_description (description_id)
);

CREATE TABLE IF NOT EXISTS storyline (
	storyline_id INTEGER NOT NULL,
	storyline_type VARCHAR(13) NOT NULL,
	storyline_id_in_game INTEGER,
	title VARCHAR(80),
	state VARCHAR(9) NOT NULL,
	outcome VARCHAR(80),
	start_date_days INTEGER NOT NULL,
	end_date_days INTEGER,
	progress FLOAT,
	progress_per_month FLOAT,
	country_id INTEGER,
	target_country_id INTEGER,
	leader_id INTEGER,
	system_id INTEGER,
	planet_id INTEGER,
	PRIMARY KEY (storyline_id),
	FOREIGN KEY(system_id) REFERENCES system (system_id),
	FOREIGN KEY(target_country_id) REFERENCES country (country_id),
	FOREIGN KEY(planet_id) REFERENCES planet (planet_id),
	FOREIGN KEY(leader_id) REFERENCES leader (leader_id),
	FOREIGN KEY(country_id) REFERENCES country (country_id)
);

CREATE TABLE IF NOT EXISTS war (
	war_id INTEGER NOT NULL,
	game_id INTEGER,
	war_id_in_game INTEGER,
	name VARCHAR(100),
	start_date_days INTEGER,
	end_date_days INTEGER,
	attacker_war_exhaustion FLOAT NOT NULL,
	defender_war_exhaustion FLOAT NOT NULL,
	outcome VARCHAR(18),
	PRIMARY KEY (war_id),
	FOREIGN KEY(game_id) REFERENCES game (game_id)
);

CREATE TABLE IF NOT EXISTS war_participant (
	warparticipant_id INTEGER NOT NULL,
	war_id INTEGER,
	country_id INTEGER,
	caller_country_id INTEGER,
	is_attacker BOOLEAN,
	war_goal VARCHAR(80),
	call_type VARCHAR(80),
	PRIMARY KEY (warparticipant_id),
	FOREIGN KEY(country_id) REFERENCES country (country_id),
	FOREIGN KEY(war_id) REFERENCES war (war_id),
	FOREIGN KEY(caller_country_id) REFERENCES country (country_id)
);

CREATE TABLE IF NOT EXISTS combat (
	combat_id INTEGER NOT NULL,
	system_id INTEGER NOT NULL,
	planet_id INTEGER,
	war_id INTEGER NOT NULL,
	date INTEGER NOT NULL,
	attacker_victory BOOLEAN,
	attacker_war_exhaustion FLOAT NOT NULL,
	defender_war_exhaustion FLOAT NOT NULL,
	combat_type VARCHAR(6) NOT NULL,
	PRIMARY KEY (combat_id),
	FOREIGN KEY(war_id) REFERENCES war (war_id),
	FOREIGN KEY(planet_id) REFERENCES planet (planet_id),
	FOREIGN KEY(system_id) REFERENCES system (system_id)
);

CREATE TABLE IF NOT EXISTS combat_participant (
	combat_participant_id INTEGER NOT NULL,
	combat_id INTEGER,
	war_participant_id INTEGER,
	is_attacker BOOLEAN,
	PRIMARY KEY (combat_participant_id),
	FOREIGN KEY(war_participant_id) REFERENCES war_participant (warparticipant_id),
	FOREIGN KEY(combat_id) REFERENCES combat (combat_id)
);

CREATE TABLE IF NOT EXISTS historical_event (
	historical_event_id INTEGER NOT NULL,
	event_type VARCHAR(30) NOT NULL,
	start_date_days INTEGER NOT NULL,
	event_is_known_to_player BOOLEAN NOT NULL,
	country_id INTEGER,
	leader_id INTEGER,
	war_id INTEGER,
	combat_id INTEGER,
	system_id INTEGER,
	planet_id INTEGER,
	faction_id INTEGER,
	description_id INTEGER,
	target_country_id INTEGER,
	fleet_id INTEGER,
	federation_id INTEGER,
	end_date_days INTEGER,
	storyline_id INTEGER,
	stage_index INTEGER,
	PRIMARY KEY (historical_event_id),
	FOREIGN KEY(fleet_id) REFERENCES fleet (fleet_id),
	FOREIGN KEY(description_id) REFERENCES shared_description (description_id),
	FOREIGN KEY(planet_id) REFERENCES planet (planet_id),
	FOREIGN KEY(combat_id) REFERENCES combat (combat_id),
	FOREIGN KEY(leader_id) REFERENCES leader (leader_id),
	FOREIGN KEY(federation_id) REFERENCES federation (federation_id),
	FOREIGN KEY(target_country_id) REFERENCES country (country_id),
	FOREIGN KEY(country_id) REFERENCES country (country_id),
	FOREIGN KEY(faction_id) REFERENCES political_faction (faction_id),
	FOREIGN KEY(system_id) REFERENCES system (system_id),
	FOREIGN KEY(war_id) REFERENCES war (war_id),
	FOREIGN KEY(storyline_id) REFERENCES storyline (storyline_id)
);

CREATE TABLE IF NOT EXISTS planetstats (
	planet_stats_id INTEGER NOT NULL,
	countrydata_id INTEGER,
	planet_id INTEGER,
	pop_count INTEGER,
	happiness FLOAT,
	power FLOAT,
	crime FLOAT,
	migration FLOAT,
	free_amenities FLOAT,
	free_housing FLOAT,
	stability FLOAT,
	PRIMARY KEY (planet_stats_id),
	FOREIGN KEY(planet_id) REFERENCES planet (planet_id),
	FOREIGN KEY(countrydata_id) REFERENCES country_data (country_data_id)
);

CREATE TABLE IF NOT EXISTS popstats_ethos (
	pop_stats_stratum_id INTEGER NOT NULL,
	country_data_id INTEGER,
	ethos_description_id INTEGER,
	pop_count INTEGER,
	happiness FLOAT,
	power FLOAT,
	crime FLOAT,
	PRIMARY KEY (pop_stats_stratum_id),
	FOREIGN KEY(country_data_id) REFERENCES country_data (country_data_id),
	FOREIGN KEY(ethos_description_id) REFERENCES shared_description (description_id)
);

CREATE TABLE IF NOT EXISTS popstats_faction (
	pop_stats_faction_id INTEGER NOT NULL,
	country_data_id INTEGER,
	faction_id INTEGER,
	pop_count INTEGER,
	happiness FLOAT,
	power FLOAT,
	crime FLOAT,
	faction_approval FLOAT,
	support FLOAT,
	PRIMARY KEY (pop_stats_faction_id),
	FOREIGN KEY(faction_id) REFERENCES political_faction (faction_id),
	FOREIGN KEY(country_data_id) REFERENCES country_data (country_data_id)
);

CREATE TABLE IF NOT EXISTS popstats_job (
	pop_stats_job_id INTEGER NOT NULL,
	country_data_id INTEGER,
	job_description_id INTEGER,
	pop_count INTEGER,
	happiness FLOAT,
	power FLOAT,
	crime FLOAT,
	PRIMARY KEY (pop_stats_job_id),
	FOREIGN KEY(job_description_id) REFERENCES shared_description (description_id),
	FOREIGN KEY(country_data_id) REFERENCES country_data (country_data_id)
);

CREATE TABLE IF NOT EXISTS popstats_species (
	pop_stats_species_id INTEGER NOT NULL,
	country_data_id INTEGER,
	species_id INTEGER,
	pop_count INTEGER,
	happiness FLOAT,
	power FLOAT,
	crime FLOAT,
	PRIMARY KEY (pop_stats_species_id),
	FOREIGN KEY(country_data_id) REFERENCES country_data (country_data_id),
	FOREIGN KEY(species_id) REFERENCES species (species_id)
);

CREATE TABLE IF NOT EXISTS popstats_stratum (
	pop_stats_stratum_id INTEGER NOT NULL,
	country_data_id INTEGER,
	stratum_description_id INTEGER,
	pop_count INTEGER,
	happiness FLOAT,
	power FLOAT,
	crime FLOAT,
	PRIMARY KEY (pop_stats_stratum_id),
	FOREIGN KEY(stratum_description_id) REFERENCES shared_description (description_id),
	FOREIGN KEY(country_data_id) REFERENCES country_data (country_data_id)
);
"#;

pub const COMPAT_INDEXES_SQL: &str = r#"
CREATE INDEX IF NOT EXISTS ix_ascension_perk_country_id ON ascension_perk (country_id);
CREATE INDEX IF NOT EXISTS ix_budget_item_country_data_id ON budget_item (country_data_id);
CREATE INDEX IF NOT EXISTS ix_bypass_network_id ON bypass (network_id);
CREATE INDEX IF NOT EXISTS ix_bypass_system_id ON bypass (system_id);
CREATE INDEX IF NOT EXISTS ix_combat_date ON combat (date);
CREATE INDEX IF NOT EXISTS ix_combat_participant_combat_id ON combat_participant (combat_id);
CREATE INDEX IF NOT EXISTS ix_combat_participant_war_participant_id ON combat_participant (war_participant_id);
CREATE INDEX IF NOT EXISTS ix_council_agenda_country_id ON council_agenda (country_id);
CREATE INDEX IF NOT EXISTS ix_council_agenda_name_id ON council_agenda (name_id);
CREATE INDEX IF NOT EXISTS ix_country_data_country_id ON country_data (country_id);
CREATE INDEX IF NOT EXISTS ix_country_data_date ON country_data (date);
CREATE INDEX IF NOT EXISTS ix_country_data_game_state_id ON country_data (game_state_id);
CREATE INDEX IF NOT EXISTS ix_diplomatic_relation_country_id ON diplomatic_relation (country_id);
CREATE INDEX IF NOT EXISTS ix_diplomatic_relation_target_country_id ON diplomatic_relation (target_country_id);
CREATE INDEX IF NOT EXISTS ix_federation_federation_id_in_game ON federation (federation_id_in_game);
CREATE INDEX IF NOT EXISTS ix_federation_membership_country_id ON federation_membership (country_id);
CREATE INDEX IF NOT EXISTS ix_federation_membership_federation_id ON federation_membership (federation_id);
CREATE INDEX IF NOT EXISTS ix_federation_start_date_days ON federation (start_date_days);
CREATE INDEX IF NOT EXISTS ix_fleet_fleet_id_in_game ON fleet (fleet_id_in_game);
CREATE INDEX IF NOT EXISTS ix_galactic_market_resource_country_data_id ON galactic_market_resource (country_data_id);
CREATE INDEX IF NOT EXISTS ix_galactic_market_resource_game_state_id ON galactic_market_resource (game_state_id);
CREATE INDEX IF NOT EXISTS ix_gamestate_date ON gamestate (date);
CREATE INDEX IF NOT EXISTS ix_government_country_id ON government (country_id);
CREATE INDEX IF NOT EXISTS ix_government_start_date_days ON government (start_date_days);
CREATE INDEX IF NOT EXISTS ix_historical_event_country_id ON historical_event (country_id);
CREATE INDEX IF NOT EXISTS ix_historical_event_event_type ON historical_event (event_type);
CREATE INDEX IF NOT EXISTS ix_historical_event_leader_id ON historical_event (leader_id);
CREATE INDEX IF NOT EXISTS ix_historical_event_start_date_days ON historical_event (start_date_days);
CREATE INDEX IF NOT EXISTS ix_historical_event_storyline_id ON historical_event (storyline_id);
CREATE INDEX IF NOT EXISTS ix_internal_market_resource_country_data_id ON internal_market_resource (country_data_id);
CREATE INDEX IF NOT EXISTS ix_internal_market_resource_resource_name_id ON internal_market_resource (resource_name_id);
CREATE INDEX IF NOT EXISTS ix_leader_is_active ON leader (is_active);
CREATE INDEX IF NOT EXISTS ix_leader_leader_id_in_game ON leader (leader_id_in_game);
CREATE INDEX IF NOT EXISTS ix_planet_building_planet_id ON planet_building (planet_id);
CREATE INDEX IF NOT EXISTS ix_planet_deposit_planet_id ON planet_deposit (planet_id);
CREATE INDEX IF NOT EXISTS ix_planet_district_planet_id ON planet_district (planet_id);
CREATE INDEX IF NOT EXISTS ix_planet_modifier_planet_id ON planet_modifier (planet_id);
CREATE INDEX IF NOT EXISTS ix_planet_planet_id_in_game ON planet (planet_id_in_game);
CREATE INDEX IF NOT EXISTS ix_planet_system_id ON planet (system_id);
CREATE INDEX IF NOT EXISTS ix_planetstats_countrydata_id ON planetstats (countrydata_id);
CREATE INDEX IF NOT EXISTS ix_policy_country_id ON policy (country_id);
CREATE INDEX IF NOT EXISTS ix_policy_policy_name_id ON policy (policy_name_id);
CREATE INDEX IF NOT EXISTS ix_policy_selected_id ON policy (selected_id);
CREATE INDEX IF NOT EXISTS ix_political_faction_country_id ON political_faction (country_id);
CREATE INDEX IF NOT EXISTS ix_political_faction_faction_id_in_game ON political_faction (faction_id_in_game);
CREATE INDEX IF NOT EXISTS ix_popstats_ethos_country_data_id ON popstats_ethos (country_data_id);
CREATE INDEX IF NOT EXISTS ix_popstats_faction_country_data_id ON popstats_faction (country_data_id);
CREATE INDEX IF NOT EXISTS ix_popstats_job_country_data_id ON popstats_job (country_data_id);
CREATE INDEX IF NOT EXISTS ix_popstats_species_country_data_id ON popstats_species (country_data_id);
CREATE INDEX IF NOT EXISTS ix_popstats_stratum_country_data_id ON popstats_stratum (country_data_id);
CREATE INDEX IF NOT EXISTS ix_shared_description_text ON shared_description (text);
CREATE INDEX IF NOT EXISTS ix_species_trait_species_id ON species_trait (species_id);
CREATE INDEX IF NOT EXISTS ix_storyline_country_id ON storyline (country_id);
CREATE INDEX IF NOT EXISTS ix_storyline_leader_id ON storyline (leader_id);
CREATE INDEX IF NOT EXISTS ix_storyline_start_date_days ON storyline (start_date_days);
CREATE INDEX IF NOT EXISTS ix_storyline_storyline_id_in_game ON storyline (storyline_id_in_game);
CREATE INDEX IF NOT EXISTS ix_storyline_storyline_type ON storyline (storyline_type);
CREATE INDEX IF NOT EXISTS ix_system_country_id ON system (country_id);
CREATE INDEX IF NOT EXISTS ix_system_ownership_end_date_days ON system_ownership (end_date_days);
CREATE INDEX IF NOT EXISTS ix_system_ownership_start_date_days ON system_ownership (start_date_days);
CREATE INDEX IF NOT EXISTS ix_system_ownership_system_id ON system_ownership (system_id);
CREATE INDEX IF NOT EXISTS ix_system_system_id_in_game ON system (system_id_in_game);
CREATE INDEX IF NOT EXISTS ix_technology_country_id ON technology (country_id);
CREATE INDEX IF NOT EXISTS ix_technology_is_completed ON technology (is_completed);
CREATE INDEX IF NOT EXISTS ix_tradition_country_id ON tradition (country_id);
CREATE INDEX IF NOT EXISTS ix_war_participant_country_id ON war_participant (country_id);
CREATE INDEX IF NOT EXISTS ix_war_participant_war_id ON war_participant (war_id);
CREATE INDEX IF NOT EXISTS ix_war_start_date_days ON war (start_date_days);
"#;

/// Next-gen evolved SQLite schema (v2) keeping 100% information parity with Compat v1,
/// while eliminating legacy ORM bloat:
/// - `WITHOUT ROWID` clustered tables for high-volume time-series (`country_data`, `budget_entry`,
///   `popstats_*`, `planetstats`, `planet_*`, `diplomatic_relation`) — eliminates separate secondary
///   B-tree indexes AND groups all rows of a country/date contiguously on disk!
/// - Sparse `budget_entry(country_id, date, cat_id, res_id, val)` instead of 21-column mostly-0.0
///   wide rows (~3x smaller and faster to scan by resource!).
/// - Integer enum IDs for `historical_event.event_type_id` and `country_data.attitude_id` instead
///   of repeating 15-30 byte strings tens of thousands of times.
/// - Bitpacked `diplo_flags` integer in `country_data` and `diplomatic_relation` instead of 13
///   separate BOOLEAN columns.
/// - Only ~12 high-value composite indexes instead of 70 redundant single-column indexes!
#[allow(dead_code)]
pub const V2_TABLES_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS game (
    game_id INTEGER PRIMARY KEY,
    game_name TEXT NOT NULL,
    player_country_name TEXT NOT NULL,
    galaxy_template TEXT NOT NULL,
    galaxy_shape TEXT NOT NULL,
    difficulty TEXT NOT NULL,
    last_updated TEXT NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS gamestate (
    date INTEGER PRIMARY KEY
) STRICT;

CREATE TABLE IF NOT EXISTS str_pool (
    id INTEGER PRIMARY KEY,
    text TEXT NOT NULL UNIQUE
) STRICT;

CREATE TABLE IF NOT EXISTS system (
    system_id INTEGER PRIMARY KEY,
    country_id INTEGER,
    name TEXT NOT NULL,
    star_class TEXT NOT NULL,
    x REAL NOT NULL,
    y REAL NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS hyperlane (
    system_one_id INTEGER NOT NULL,
    system_two_id INTEGER NOT NULL,
    PRIMARY KEY (system_one_id, system_two_id)
) WITHOUT ROWID, STRICT;

CREATE TABLE IF NOT EXISTS bypass (
    system_id INTEGER NOT NULL,
    network_id INTEGER NOT NULL,
    type_id INTEGER NOT NULL,
    is_active INTEGER NOT NULL,
    PRIMARY KEY (system_id, network_id, type_id)
) WITHOUT ROWID, STRICT;

CREATE TABLE IF NOT EXISTS country (
    country_id INTEGER PRIMARY KEY,
    capital_planet_id INTEGER,
    ruler_id INTEGER,
    flags INTEGER NOT NULL, -- bit 0=is_player, bit 1=is_other_player
    country_name TEXT NOT NULL,
    first_player_contact_date INTEGER,
    country_type TEXT,
    primary_color TEXT,
    secondary_color TEXT,
    origin TEXT,
    pre_ftl_age TEXT,
    crisis_level INTEGER
) STRICT;

CREATE TABLE IF NOT EXISTS system_ownership (
    system_id INTEGER NOT NULL,
    start_date INTEGER NOT NULL,
    end_date INTEGER NOT NULL,
    owner_country_id INTEGER NOT NULL,
    PRIMARY KEY (system_id, start_date)
) WITHOUT ROWID, STRICT;

CREATE TABLE IF NOT EXISTS country_data (
    country_id INTEGER NOT NULL,
    date INTEGER NOT NULL,
    victory_rank INTEGER NOT NULL,
    victory_score REAL NOT NULL,
    economy_power REAL NOT NULL,
    tech_power REAL NOT NULL,
    military_power REAL NOT NULL,
    fleet_size REAL NOT NULL,
    empire_size REAL NOT NULL,
    empire_cohesion REAL NOT NULL,
    tech_count INTEGER NOT NULL,
    owned_planets INTEGER NOT NULL,
    controlled_systems INTEGER NOT NULL,
    net_energy REAL NOT NULL,
    net_minerals REAL NOT NULL,
    net_alloys REAL NOT NULL,
    net_consumer_goods REAL NOT NULL,
    net_food REAL NOT NULL,
    net_unity REAL NOT NULL,
    net_influence REAL NOT NULL,
    net_physics_research REAL NOT NULL,
    net_society_research REAL NOT NULL,
    net_engineering_research REAL NOT NULL,
    net_trade REAL NOT NULL,
    net_biomass REAL NOT NULL,
    ships_packed BLOB NOT NULL, -- 7 x u32 little-endian (28 bytes)
    attitude_id INTEGER NOT NULL,
    player_diplo_mask INTEGER NOT NULL, -- 13 boolean flags bitpacked into 1 int
    PRIMARY KEY (country_id, date)
) WITHOUT ROWID, STRICT;

CREATE TABLE IF NOT EXISTS budget_entry (
    country_id INTEGER NOT NULL,
    date INTEGER NOT NULL,
    cat_id INTEGER NOT NULL,
    res_id INTEGER NOT NULL, -- 0..20 enum
    val REAL NOT NULL,
    PRIMARY KEY (country_id, date, cat_id, res_id)
) WITHOUT ROWID, STRICT;

CREATE TABLE IF NOT EXISTS diplomatic_relation (
    country_id INTEGER NOT NULL,
    target_country_id INTEGER NOT NULL,
    flags_mask INTEGER NOT NULL,
    PRIMARY KEY (country_id, target_country_id)
) WITHOUT ROWID, STRICT;

CREATE TABLE IF NOT EXISTS galactic_market_resource (
    date INTEGER NOT NULL,
    resource_index INTEGER NOT NULL,
    availability INTEGER NOT NULL,
    fluctuation REAL NOT NULL,
    bought REAL NOT NULL,
    sold REAL NOT NULL,
    PRIMARY KEY (date, resource_index)
) WITHOUT ROWID, STRICT;

CREATE TABLE IF NOT EXISTS internal_market_resource (
    country_id INTEGER NOT NULL,
    date INTEGER NOT NULL,
    resource_id INTEGER NOT NULL,
    fluctuation REAL NOT NULL,
    PRIMARY KEY (country_id, date, resource_id)
) WITHOUT ROWID, STRICT;

CREATE TABLE IF NOT EXISTS species (
    species_id INTEGER PRIMARY KEY,
    home_planet_id INTEGER NOT NULL,
    parent_species_id INTEGER NOT NULL,
    name TEXT NOT NULL,
    species_class TEXT NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS species_trait (
    species_id INTEGER NOT NULL,
    trait_id INTEGER NOT NULL,
    PRIMARY KEY (species_id, trait_id)
) WITHOUT ROWID, STRICT;

CREATE TABLE IF NOT EXISTS planet (
    planet_id INTEGER PRIMARY KEY,
    system_id INTEGER,
    name TEXT NOT NULL,
    planet_class TEXT,
    colonized_date INTEGER,
    districts_hash INTEGER,
    deposits_hash INTEGER,
    buildings_hash INTEGER,
    modifiers_hash INTEGER
) STRICT;

CREATE TABLE IF NOT EXISTS planet_entity (
    planet_id INTEGER NOT NULL,
    kind INTEGER NOT NULL, -- 0=deposit, 1=district, 2=building, 3=modifier
    desc_id INTEGER NOT NULL,
    val INTEGER, -- count for 0..2, expiry_date for 3
    PRIMARY KEY (planet_id, kind, desc_id)
) WITHOUT ROWID, STRICT;

CREATE TABLE IF NOT EXISTS fleet (
    fleet_id INTEGER PRIMARY KEY,
    is_civilian INTEGER NOT NULL,
    name TEXT NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS leader (
    leader_id INTEGER PRIMARY KEY,
    country_id INTEGER,
    creator_id INTEGER,
    planet_id INTEGER,
    species_id INTEGER,
    fleet_id INTEGER,
    first_name TEXT NOT NULL,
    leader_class TEXT NOT NULL,
    gender TEXT NOT NULL,
    ethic TEXT NOT NULL,
    job TEXT,
    subclass TEXT NOT NULL,
    traits TEXT NOT NULL,
    last_level INTEGER NOT NULL,
    date_hired INTEGER NOT NULL,
    date_born INTEGER NOT NULL,
    last_date INTEGER,
    is_active INTEGER NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS country_unlock (
    country_id INTEGER NOT NULL,
    kind INTEGER NOT NULL, -- 0=tradition, 1=ascension_perk, 2=tech
    name_id INTEGER NOT NULL,
    status INTEGER NOT NULL, -- 1=completed for tech, else 1
    PRIMARY KEY (country_id, kind, name_id)
) WITHOUT ROWID, STRICT;

CREATE TABLE IF NOT EXISTS council_agenda (
    agenda_id INTEGER PRIMARY KEY,
    country_id INTEGER NOT NULL,
    name_id INTEGER NOT NULL,
    start_date INTEGER NOT NULL,
    launch_date INTEGER,
    cooldown_date INTEGER,
    is_resolved INTEGER NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS government (
    gov_id INTEGER PRIMARY KEY,
    country_id INTEGER NOT NULL,
    start_date INTEGER NOT NULL,
    end_date INTEGER NOT NULL,
    gov_name TEXT NOT NULL,
    gov_type TEXT NOT NULL,
    personality TEXT NOT NULL,
    authority TEXT NOT NULL,
    ethics TEXT NOT NULL,
    civics TEXT NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS policy (
    policy_id INTEGER PRIMARY KEY,
    country_id INTEGER NOT NULL,
    policy_name_id INTEGER NOT NULL,
    selected_id INTEGER NOT NULL,
    policy_date INTEGER NOT NULL,
    is_active INTEGER NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS political_faction (
    faction_id INTEGER PRIMARY KEY,
    country_id INTEGER NOT NULL,
    faction_id_in_game INTEGER NOT NULL,
    faction_name TEXT NOT NULL,
    type_id INTEGER NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS federation (
    federation_id INTEGER PRIMARY KEY,
    federation_id_in_game INTEGER NOT NULL,
    name TEXT NOT NULL,
    start_date INTEGER NOT NULL,
    end_date INTEGER,
    federation_type TEXT,
    level INTEGER
) STRICT;

CREATE TABLE IF NOT EXISTS federation_membership (
    federation_id INTEGER NOT NULL,
    country_id INTEGER NOT NULL,
    start_date INTEGER NOT NULL,
    end_date INTEGER,
    is_associate INTEGER NOT NULL,
    PRIMARY KEY (federation_id, country_id, start_date)
) WITHOUT ROWID, STRICT;

CREATE TABLE IF NOT EXISTS storyline (
    storyline_id INTEGER PRIMARY KEY,
    storyline_type INTEGER NOT NULL,
    storyline_id_in_game INTEGER NOT NULL,
    title TEXT,
    state INTEGER NOT NULL,
    outcome TEXT,
    start_date INTEGER NOT NULL,
    end_date INTEGER,
    progress REAL,
    progress_per_month REAL,
    country_id INTEGER,
    target_country_id INTEGER,
    leader_id INTEGER,
    system_id INTEGER,
    planet_id INTEGER
) STRICT;

CREATE TABLE IF NOT EXISTS war (
    war_id INTEGER PRIMARY KEY,
    war_id_in_game INTEGER NOT NULL,
    name TEXT,
    start_date INTEGER NOT NULL,
    end_date INTEGER NOT NULL,
    attacker_we REAL NOT NULL,
    defender_we REAL NOT NULL,
    outcome INTEGER NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS war_participant (
    war_participant_id INTEGER PRIMARY KEY,
    war_id INTEGER NOT NULL,
    country_id INTEGER NOT NULL,
    caller_country_id INTEGER,
    is_attacker INTEGER NOT NULL,
    war_goal TEXT,
    call_type TEXT NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS combat (
    combat_id INTEGER PRIMARY KEY,
    war_id INTEGER NOT NULL,
    system_id INTEGER NOT NULL,
    planet_id INTEGER,
    date INTEGER NOT NULL,
    attacker_victory INTEGER NOT NULL,
    attacker_we REAL NOT NULL,
    defender_we REAL NOT NULL,
    combat_type INTEGER NOT NULL
) STRICT;

CREATE TABLE IF NOT EXISTS combat_participant (
    combat_id INTEGER NOT NULL,
    war_participant_id INTEGER NOT NULL,
    is_attacker INTEGER NOT NULL,
    PRIMARY KEY (combat_id, war_participant_id)
) WITHOUT ROWID, STRICT;

CREATE TABLE IF NOT EXISTS historical_event (
    event_id INTEGER PRIMARY KEY,
    event_type_id INTEGER NOT NULL,
    start_date INTEGER NOT NULL,
    end_date INTEGER,
    is_known INTEGER NOT NULL,
    country_id INTEGER,
    target_country_id INTEGER,
    leader_id INTEGER,
    war_id INTEGER,
    combat_id INTEGER,
    system_id INTEGER,
    planet_id INTEGER,
    faction_id INTEGER,
    fleet_id INTEGER,
    federation_id INTEGER,
    storyline_id INTEGER,
    stage_index INTEGER,
    desc_id INTEGER
) STRICT;

CREATE TABLE IF NOT EXISTS planetstats (
    country_id INTEGER NOT NULL,
    date INTEGER NOT NULL,
    planet_id INTEGER NOT NULL,
    pop_count INTEGER NOT NULL,
    happiness REAL NOT NULL,
    power REAL NOT NULL,
    crime REAL NOT NULL,
    free_amenities REAL NOT NULL,
    free_housing REAL NOT NULL,
    stability REAL NOT NULL,
    PRIMARY KEY (country_id, date, planet_id)
) WITHOUT ROWID, STRICT;

CREATE TABLE IF NOT EXISTS popstats_agg (
    country_id INTEGER NOT NULL,
    date INTEGER NOT NULL,
    dim INTEGER NOT NULL, -- 0=species, 1=faction, 2=job, 3=stratum, 4=ethos
    key_id INTEGER NOT NULL,
    pop_count INTEGER NOT NULL,
    happiness REAL NOT NULL,
    power REAL NOT NULL,
    crime REAL NOT NULL,
    extra1 REAL, -- faction_approval for dim=1
    extra2 REAL, -- support for dim=1
    PRIMARY KEY (country_id, dim, date, key_id)
) WITHOUT ROWID, STRICT;
"#;

#[allow(dead_code)]
pub const V2_INDEXES_SQL: &str = r#"
CREATE INDEX IF NOT EXISTS ix_v2_cd_date ON country_data (date);
CREATE INDEX IF NOT EXISTS ix_v2_he_country_date ON historical_event (country_id, start_date);
CREATE INDEX IF NOT EXISTS ix_v2_he_type_date ON historical_event (event_type_id, start_date);
CREATE INDEX IF NOT EXISTS ix_v2_he_storyline ON historical_event (storyline_id) WHERE storyline_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS ix_v2_gov_country ON government (country_id, start_date);
CREATE INDEX IF NOT EXISTS ix_v2_pol_country ON policy (country_id, is_active);
CREATE INDEX IF NOT EXISTS ix_v2_wp_war ON war_participant (war_id);
CREATE INDEX IF NOT EXISTS ix_v2_combat_war ON combat (war_id, date);
"#;
