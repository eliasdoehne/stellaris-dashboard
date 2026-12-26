-- Generated from datamodel.py by stellarisdashboard/schema.py, do not edit.
CREATE TABLE ascension_perk (
	tradition_id INTEGER NOT NULL,
	country_id INTEGER,
	perk_name_id INTEGER,
	PRIMARY KEY (tradition_id),
	FOREIGN KEY(country_id) REFERENCES country (country_id),
	FOREIGN KEY(perk_name_id) REFERENCES shared_description (description_id)
);
CREATE TABLE budget_item (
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
	FOREIGN KEY(country_data_id) REFERENCES country_data (country_data_id),
	FOREIGN KEY(budget_item_description_id) REFERENCES shared_description (description_id)
);
CREATE TABLE bypass (
	bypass_id INTEGER NOT NULL,
	system_id INTEGER NOT NULL,
	bypass_type_description_id INTEGER NOT NULL,
	network_id INTEGER NOT NULL,
	is_active BOOLEAN NOT NULL,
	PRIMARY KEY (bypass_id),
	FOREIGN KEY(system_id) REFERENCES system (system_id),
	FOREIGN KEY(bypass_type_description_id) REFERENCES shared_description (description_id)
);
CREATE TABLE combat (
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
	FOREIGN KEY(system_id) REFERENCES system (system_id),
	FOREIGN KEY(planet_id) REFERENCES planet (planet_id),
	FOREIGN KEY(war_id) REFERENCES war (war_id)
);
CREATE TABLE combat_participant (
	combat_participant_id INTEGER NOT NULL,
	combat_id INTEGER,
	war_participant_id INTEGER,
	is_attacker BOOLEAN,
	PRIMARY KEY (combat_participant_id),
	FOREIGN KEY(combat_id) REFERENCES combat (combat_id),
	FOREIGN KEY(war_participant_id) REFERENCES war_participant (warparticipant_id)
);
CREATE TABLE council_agenda (
	agenda_id INTEGER NOT NULL,
	country_id INTEGER NOT NULL,
	start_date INTEGER,
	launch_date INTEGER,
	cooldown_date INTEGER,
	is_resolved BOOLEAN,
	name_id INTEGER,
	PRIMARY KEY (agenda_id),
	FOREIGN KEY(country_id) REFERENCES country (country_id),
	FOREIGN KEY(name_id) REFERENCES shared_description (description_id)
);
CREATE TABLE country (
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
CREATE TABLE country_data (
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
	net_trade FLOAT NOT NULL,
	net_biomass FLOAT NOT NULL,
	ship_count_frigate INTEGER NOT NULL,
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
	is_subject_of_player BOOLEAN,
	intel FLOAT,
	government_intel INTEGER NOT NULL,
	diplomacy_intel INTEGER NOT NULL,
	economy_intel INTEGER NOT NULL,
	technology_intel INTEGER NOT NULL,
	military_intel INTEGER NOT NULL,
	infiltration INTEGER,
	has_galactic_market_access BOOLEAN,
	PRIMARY KEY (country_data_id),
	FOREIGN KEY(country_id) REFERENCES country (country_id),
	FOREIGN KEY(game_state_id) REFERENCES gamestate (gamestate_id)
);
CREATE TABLE diplomatic_relation (
	diplo_relation_id INTEGER NOT NULL,
	country_id INTEGER NOT NULL,
	target_country_id INTEGER NOT NULL,
	rivalry BOOLEAN,
	defensive_pact BOOLEAN,
	federation BOOLEAN,
	non_aggression_pact BOOLEAN,
	closed_borders BOOLEAN,
	communications BOOLEAN,
	migration_treaty BOOLEAN,
	commercial_pact BOOLEAN,
	neighbor BOOLEAN,
	research_agreement BOOLEAN,
	embassy BOOLEAN,
	PRIMARY KEY (diplo_relation_id),
	FOREIGN KEY(country_id) REFERENCES country (country_id),
	FOREIGN KEY(target_country_id) REFERENCES country (country_id)
);
CREATE TABLE espionage_asset (
	espionage_asset_id INTEGER NOT NULL,
	espionage_asset_id_in_game INTEGER,
	country_id INTEGER NOT NULL,
	target_country_id INTEGER NOT NULL,
	asset_type VARCHAR(80) NOT NULL,
	name VARCHAR(500),
	start_date_days INTEGER NOT NULL,
	end_date_days INTEGER,
	operation_id INTEGER,
	PRIMARY KEY (espionage_asset_id),
	FOREIGN KEY(country_id) REFERENCES country (country_id),
	FOREIGN KEY(target_country_id) REFERENCES country (country_id),
	FOREIGN KEY(operation_id) REFERENCES storyline (storyline_id)
);
CREATE TABLE federation (
	federation_id INTEGER NOT NULL,
	federation_id_in_game INTEGER,
	name VARCHAR(500),
	start_date_days INTEGER,
	end_date_days INTEGER,
	federation_type VARCHAR(80),
	level INTEGER,
	PRIMARY KEY (federation_id)
);
CREATE TABLE federation_membership (
	federation_membership_id INTEGER NOT NULL,
	federation_id INTEGER NOT NULL,
	country_id INTEGER NOT NULL,
	is_associate BOOLEAN NOT NULL,
	start_date_days INTEGER NOT NULL,
	end_date_days INTEGER,
	PRIMARY KEY (federation_membership_id),
	FOREIGN KEY(federation_id) REFERENCES federation (federation_id),
	FOREIGN KEY(country_id) REFERENCES country (country_id)
);
CREATE TABLE fleet (
	fleet_id INTEGER NOT NULL,
	fleet_id_in_game INTEGER NOT NULL,
	is_civilian_fleet BOOLEAN NOT NULL,
	name VARCHAR(80),
	PRIMARY KEY (fleet_id)
);
CREATE TABLE galactic_market_resource (
	galactic_market_resource_id INTEGER NOT NULL,
	game_state_id INTEGER,
	country_data_id INTEGER,
	resource_index INTEGER,
	availability INTEGER,
	fluctuation FLOAT,
	resources_bought FLOAT,
	resources_sold FLOAT,
	PRIMARY KEY (galactic_market_resource_id),
	FOREIGN KEY(game_state_id) REFERENCES gamestate (gamestate_id),
	FOREIGN KEY(country_data_id) REFERENCES country_data (country_data_id)
);
CREATE TABLE game (
	game_id INTEGER NOT NULL,
	game_name VARCHAR(50),
	player_country_name VARCHAR(100),
	db_galaxy_template VARCHAR(100),
	db_galaxy_shape VARCHAR(100),
	db_difficulty VARCHAR(100),
	db_last_updated DATETIME,
	PRIMARY KEY (game_id)
);
CREATE TABLE gamestate (
	gamestate_id INTEGER NOT NULL,
	game_id INTEGER,
	date INTEGER NOT NULL,
	PRIMARY KEY (gamestate_id),
	FOREIGN KEY(game_id) REFERENCES game (game_id)
);
CREATE TABLE government (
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
CREATE TABLE historical_event (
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
	FOREIGN KEY(country_id) REFERENCES country (country_id),
	FOREIGN KEY(leader_id) REFERENCES leader (leader_id),
	FOREIGN KEY(war_id) REFERENCES war (war_id),
	FOREIGN KEY(combat_id) REFERENCES combat (combat_id),
	FOREIGN KEY(system_id) REFERENCES system (system_id),
	FOREIGN KEY(planet_id) REFERENCES planet (planet_id),
	FOREIGN KEY(faction_id) REFERENCES political_faction (faction_id),
	FOREIGN KEY(description_id) REFERENCES shared_description (description_id),
	FOREIGN KEY(target_country_id) REFERENCES country (country_id),
	FOREIGN KEY(fleet_id) REFERENCES fleet (fleet_id),
	FOREIGN KEY(federation_id) REFERENCES federation (federation_id),
	FOREIGN KEY(storyline_id) REFERENCES storyline (storyline_id)
);
CREATE TABLE hyperlane (
	hyperlane_id INTEGER NOT NULL,
	system_one_id INTEGER,
	system_two_id INTEGER,
	PRIMARY KEY (hyperlane_id),
	FOREIGN KEY(system_one_id) REFERENCES system (system_id),
	FOREIGN KEY(system_two_id) REFERENCES system (system_id)
);
CREATE TABLE internal_market_resource (
	internal_market_resource_id INTEGER NOT NULL,
	country_data_id INTEGER,
	resource_name_id INTEGER,
	fluctuation FLOAT,
	PRIMARY KEY (internal_market_resource_id),
	FOREIGN KEY(country_data_id) REFERENCES country_data (country_data_id),
	FOREIGN KEY(resource_name_id) REFERENCES shared_description (description_id)
);
CREATE TABLE leader (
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
	FOREIGN KEY(game_id) REFERENCES game (game_id),
	FOREIGN KEY(country_id) REFERENCES country (country_id),
	FOREIGN KEY(creator_id) REFERENCES country (country_id),
	FOREIGN KEY(planet_id) REFERENCES planet (planet_id),
	FOREIGN KEY(species_id) REFERENCES species (species_id),
	FOREIGN KEY(fleet_id) REFERENCES fleet (fleet_id)
);
CREATE TABLE nebula (
	nebula_id INTEGER NOT NULL,
	game_id INTEGER,
	name VARCHAR(80),
	coordinate_x FLOAT,
	coordinate_y FLOAT,
	radius FLOAT,
	PRIMARY KEY (nebula_id),
	FOREIGN KEY(game_id) REFERENCES game (game_id)
);
CREATE TABLE planet (
	planet_id INTEGER NOT NULL,
	planet_name VARCHAR(50),
	planet_class VARCHAR(20),
	planet_id_in_game INTEGER,
	system_id INTEGER,
	colonized_date INTEGER,
	created_date INTEGER,
	planet_size INTEGER,
	orbit FLOAT NOT NULL,
	coordinate_x FLOAT NOT NULL,
	coordinate_y FLOAT NOT NULL,
	moon_of INTEGER,
	districts_hash INTEGER,
	deposits_hash INTEGER,
	buildings_hash INTEGER,
	modifiers_hash INTEGER,
	PRIMARY KEY (planet_id),
	FOREIGN KEY(system_id) REFERENCES system (system_id)
);
CREATE TABLE planet_building (
	building_id INTEGER NOT NULL,
	planet_id INTEGER NOT NULL,
	description_id INTEGER NOT NULL,
	count INTEGER,
	PRIMARY KEY (building_id),
	FOREIGN KEY(planet_id) REFERENCES planet (planet_id),
	FOREIGN KEY(description_id) REFERENCES shared_description (description_id)
);
CREATE TABLE planet_deposit (
	deposit_id INTEGER NOT NULL,
	planet_id INTEGER NOT NULL,
	description_id INTEGER NOT NULL,
	count INTEGER,
	PRIMARY KEY (deposit_id),
	FOREIGN KEY(planet_id) REFERENCES planet (planet_id),
	FOREIGN KEY(description_id) REFERENCES shared_description (description_id)
);
CREATE TABLE planet_district (
	district_id INTEGER NOT NULL,
	planet_id INTEGER NOT NULL,
	description_id INTEGER NOT NULL,
	count INTEGER,
	PRIMARY KEY (district_id),
	FOREIGN KEY(planet_id) REFERENCES planet (planet_id),
	FOREIGN KEY(description_id) REFERENCES shared_description (description_id)
);
CREATE TABLE planet_modifier (
	modifier_id INTEGER NOT NULL,
	planet_id INTEGER NOT NULL,
	description_id INTEGER NOT NULL,
	expiry_date INTEGER,
	PRIMARY KEY (modifier_id),
	FOREIGN KEY(planet_id) REFERENCES planet (planet_id),
	FOREIGN KEY(description_id) REFERENCES shared_description (description_id)
);
CREATE TABLE planetstats (
	planet_stats_id INTEGER NOT NULL,
	countrydata_id INTEGER,
	planet_id INTEGER,
	pop_count INTEGER,
	happiness FLOAT,
	power FLOAT,
	crime FLOAT,
	free_amenities FLOAT,
	free_housing FLOAT,
	stability FLOAT,
	PRIMARY KEY (planet_stats_id),
	FOREIGN KEY(countrydata_id) REFERENCES country_data (country_data_id),
	FOREIGN KEY(planet_id) REFERENCES planet (planet_id)
);
CREATE TABLE policy (
	policy_id INTEGER NOT NULL,
	country_id INTEGER NOT NULL,
	policy_date INTEGER,
	is_active BOOLEAN,
	policy_name_id INTEGER,
	selected_id INTEGER,
	PRIMARY KEY (policy_id),
	FOREIGN KEY(country_id) REFERENCES country (country_id),
	FOREIGN KEY(policy_name_id) REFERENCES shared_description (description_id),
	FOREIGN KEY(selected_id) REFERENCES shared_description (description_id)
);
CREATE TABLE political_faction (
	faction_id INTEGER NOT NULL,
	country_id INTEGER,
	faction_name VARCHAR(80),
	faction_id_in_game INTEGER,
	faction_type_description_id INTEGER,
	PRIMARY KEY (faction_id),
	FOREIGN KEY(country_id) REFERENCES country (country_id),
	FOREIGN KEY(faction_type_description_id) REFERENCES shared_description (description_id)
);
CREATE TABLE popstats_ethos (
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
CREATE TABLE popstats_faction (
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
	FOREIGN KEY(country_data_id) REFERENCES country_data (country_data_id),
	FOREIGN KEY(faction_id) REFERENCES political_faction (faction_id)
);
CREATE TABLE popstats_job (
	pop_stats_job_id INTEGER NOT NULL,
	country_data_id INTEGER,
	job_description_id INTEGER,
	pop_count INTEGER,
	happiness FLOAT,
	power FLOAT,
	crime FLOAT,
	PRIMARY KEY (pop_stats_job_id),
	FOREIGN KEY(country_data_id) REFERENCES country_data (country_data_id),
	FOREIGN KEY(job_description_id) REFERENCES shared_description (description_id)
);
CREATE TABLE popstats_species (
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
CREATE TABLE popstats_stratum (
	pop_stats_stratum_id INTEGER NOT NULL,
	country_data_id INTEGER,
	stratum_description_id INTEGER,
	pop_count INTEGER,
	happiness FLOAT,
	power FLOAT,
	crime FLOAT,
	PRIMARY KEY (pop_stats_stratum_id),
	FOREIGN KEY(country_data_id) REFERENCES country_data (country_data_id),
	FOREIGN KEY(stratum_description_id) REFERENCES shared_description (description_id)
);
CREATE TABLE save_import (
	save_import_id INTEGER NOT NULL,
	finished_at FLOAT NOT NULL,
	save_path VARCHAR NOT NULL,
	date INTEGER,
	save_size INTEGER,
	db_size INTEGER,
	parse_seconds FLOAT NOT NULL,
	import_seconds FLOAT NOT NULL,
	failed_stage VARCHAR(20),
	error VARCHAR,
	PRIMARY KEY (save_import_id)
);
CREATE TABLE shared_description (
	description_id INTEGER NOT NULL,
	text VARCHAR(500),
	PRIMARY KEY (description_id)
);
CREATE TABLE species (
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
CREATE TABLE species_trait (
	trait_id INTEGER NOT NULL,
	description_id INTEGER,
	species_id INTEGER,
	PRIMARY KEY (trait_id),
	FOREIGN KEY(description_id) REFERENCES shared_description (description_id),
	FOREIGN KEY(species_id) REFERENCES species (species_id)
);
CREATE TABLE spy_network (
	spy_network_id INTEGER NOT NULL,
	spy_network_id_in_game INTEGER,
	country_id INTEGER NOT NULL,
	target_country_id INTEGER NOT NULL,
	leader_id INTEGER,
	progress FLOAT NOT NULL,
	infiltration INTEGER NOT NULL,
	start_date_days INTEGER NOT NULL,
	end_date_days INTEGER,
	PRIMARY KEY (spy_network_id),
	FOREIGN KEY(country_id) REFERENCES country (country_id),
	FOREIGN KEY(target_country_id) REFERENCES country (country_id),
	FOREIGN KEY(leader_id) REFERENCES leader (leader_id)
);
CREATE TABLE storyline (
	storyline_id INTEGER NOT NULL,
	storyline_type VARCHAR(19) NOT NULL,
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
	FOREIGN KEY(country_id) REFERENCES country (country_id),
	FOREIGN KEY(target_country_id) REFERENCES country (country_id),
	FOREIGN KEY(leader_id) REFERENCES leader (leader_id),
	FOREIGN KEY(system_id) REFERENCES system (system_id),
	FOREIGN KEY(planet_id) REFERENCES planet (planet_id)
);
CREATE TABLE system (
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
CREATE TABLE system_object (
	system_object_id INTEGER NOT NULL,
	system_id INTEGER NOT NULL,
	planet_id INTEGER,
	country_id INTEGER,
	kind VARCHAR(20) NOT NULL,
	object_id_in_game INTEGER NOT NULL,
	description_id INTEGER NOT NULL,
	coordinate_x FLOAT NOT NULL,
	coordinate_y FLOAT NOT NULL,
	start_date_days INTEGER,
	end_date_days INTEGER,
	PRIMARY KEY (system_object_id),
	FOREIGN KEY(system_id) REFERENCES system (system_id),
	FOREIGN KEY(planet_id) REFERENCES planet (planet_id),
	FOREIGN KEY(country_id) REFERENCES country (country_id),
	FOREIGN KEY(description_id) REFERENCES shared_description (description_id)
);
CREATE TABLE system_ownership (
	system_ownership_id INTEGER NOT NULL,
	system_id INTEGER,
	owner_country_id INTEGER,
	start_date_days INTEGER,
	end_date_days INTEGER,
	PRIMARY KEY (system_ownership_id),
	FOREIGN KEY(system_id) REFERENCES system (system_id),
	FOREIGN KEY(owner_country_id) REFERENCES country (country_id)
);
CREATE TABLE technology (
	technology_id INTEGER NOT NULL,
	country_id INTEGER,
	technology_name_id INTEGER,
	is_completed BOOLEAN,
	PRIMARY KEY (technology_id),
	FOREIGN KEY(country_id) REFERENCES country (country_id),
	FOREIGN KEY(technology_name_id) REFERENCES shared_description (description_id)
);
CREATE TABLE tradition (
	tradition_id INTEGER NOT NULL,
	country_id INTEGER,
	tradition_name_id INTEGER,
	PRIMARY KEY (tradition_id),
	FOREIGN KEY(country_id) REFERENCES country (country_id),
	FOREIGN KEY(tradition_name_id) REFERENCES shared_description (description_id)
);
CREATE TABLE war (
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
CREATE TABLE war_participant (
	warparticipant_id INTEGER NOT NULL,
	war_id INTEGER,
	country_id INTEGER,
	caller_country_id INTEGER,
	is_attacker BOOLEAN,
	war_goal VARCHAR(80),
	call_type VARCHAR(80),
	PRIMARY KEY (warparticipant_id),
	FOREIGN KEY(war_id) REFERENCES war (war_id),
	FOREIGN KEY(country_id) REFERENCES country (country_id),
	FOREIGN KEY(caller_country_id) REFERENCES country (country_id)
);
CREATE INDEX ix_ascension_perk_country_id ON ascension_perk (country_id);
CREATE INDEX ix_budget_item_country_data_id ON budget_item (country_data_id);
CREATE INDEX ix_bypass_network_id ON bypass (network_id);
CREATE INDEX ix_bypass_system_id ON bypass (system_id);
CREATE INDEX ix_combat_date ON combat (date);
CREATE INDEX ix_combat_participant_combat_id ON combat_participant (combat_id);
CREATE INDEX ix_combat_participant_war_participant_id ON combat_participant (war_participant_id);
CREATE INDEX ix_council_agenda_country_id ON council_agenda (country_id);
CREATE INDEX ix_council_agenda_name_id ON council_agenda (name_id);
CREATE INDEX ix_country_data_country_id ON country_data (country_id);
CREATE INDEX ix_country_data_country_id_date ON country_data (country_id, date);
CREATE INDEX ix_country_data_date ON country_data (date);
CREATE INDEX ix_country_data_game_state_id ON country_data (game_state_id);
CREATE INDEX ix_diplomatic_relation_country_id ON diplomatic_relation (country_id);
CREATE INDEX ix_diplomatic_relation_target_country_id ON diplomatic_relation (target_country_id);
CREATE INDEX ix_espionage_asset_country_id ON espionage_asset (country_id);
CREATE INDEX ix_espionage_asset_espionage_asset_id_in_game ON espionage_asset (espionage_asset_id_in_game);
CREATE INDEX ix_federation_federation_id_in_game ON federation (federation_id_in_game);
CREATE INDEX ix_federation_membership_country_id ON federation_membership (country_id);
CREATE INDEX ix_federation_membership_federation_id ON federation_membership (federation_id);
CREATE INDEX ix_federation_start_date_days ON federation (start_date_days);
CREATE INDEX ix_fleet_fleet_id_in_game ON fleet (fleet_id_in_game);
CREATE INDEX ix_galactic_market_resource_country_data_id ON galactic_market_resource (country_data_id);
CREATE INDEX ix_galactic_market_resource_game_state_id ON galactic_market_resource (game_state_id);
CREATE INDEX ix_gamestate_date ON gamestate (date);
CREATE INDEX ix_government_country_id ON government (country_id);
CREATE INDEX ix_government_start_date_days ON government (start_date_days);
CREATE INDEX ix_historical_event_country_id ON historical_event (country_id);
CREATE INDEX ix_historical_event_event_type ON historical_event (event_type);
CREATE INDEX ix_historical_event_leader_id ON historical_event (leader_id);
CREATE INDEX ix_historical_event_start_date_days ON historical_event (start_date_days);
CREATE INDEX ix_historical_event_storyline_id ON historical_event (storyline_id);
CREATE INDEX ix_internal_market_resource_country_data_id ON internal_market_resource (country_data_id);
CREATE INDEX ix_internal_market_resource_resource_name_id ON internal_market_resource (resource_name_id);
CREATE INDEX ix_leader_is_active ON leader (is_active);
CREATE INDEX ix_leader_leader_id_in_game ON leader (leader_id_in_game);
CREATE INDEX ix_planet_building_planet_id ON planet_building (planet_id);
CREATE INDEX ix_planet_deposit_planet_id ON planet_deposit (planet_id);
CREATE INDEX ix_planet_district_planet_id ON planet_district (planet_id);
CREATE INDEX ix_planet_modifier_planet_id ON planet_modifier (planet_id);
CREATE INDEX ix_planet_planet_id_in_game ON planet (planet_id_in_game);
CREATE INDEX ix_planet_system_id ON planet (system_id);
CREATE INDEX ix_planetstats_countrydata_id ON planetstats (countrydata_id);
CREATE INDEX ix_policy_country_id ON policy (country_id);
CREATE INDEX ix_policy_policy_name_id ON policy (policy_name_id);
CREATE INDEX ix_policy_selected_id ON policy (selected_id);
CREATE INDEX ix_political_faction_country_id ON political_faction (country_id);
CREATE INDEX ix_political_faction_faction_id_in_game ON political_faction (faction_id_in_game);
CREATE INDEX ix_popstats_ethos_country_data_id ON popstats_ethos (country_data_id);
CREATE INDEX ix_popstats_faction_country_data_id ON popstats_faction (country_data_id);
CREATE INDEX ix_popstats_job_country_data_id ON popstats_job (country_data_id);
CREATE INDEX ix_popstats_species_country_data_id ON popstats_species (country_data_id);
CREATE INDEX ix_popstats_stratum_country_data_id ON popstats_stratum (country_data_id);
CREATE INDEX ix_shared_description_text ON shared_description (text);
CREATE INDEX ix_species_trait_species_id ON species_trait (species_id);
CREATE INDEX ix_spy_network_country_id ON spy_network (country_id);
CREATE INDEX ix_spy_network_spy_network_id_in_game ON spy_network (spy_network_id_in_game);
CREATE INDEX ix_storyline_country_id ON storyline (country_id);
CREATE INDEX ix_storyline_leader_id ON storyline (leader_id);
CREATE INDEX ix_storyline_start_date_days ON storyline (start_date_days);
CREATE INDEX ix_storyline_storyline_id_in_game ON storyline (storyline_id_in_game);
CREATE INDEX ix_storyline_storyline_type ON storyline (storyline_type);
CREATE INDEX ix_system_country_id ON system (country_id);
CREATE INDEX ix_system_object_system_id ON system_object (system_id);
CREATE INDEX ix_system_ownership_end_date_days ON system_ownership (end_date_days);
CREATE INDEX ix_system_ownership_start_date_days ON system_ownership (start_date_days);
CREATE INDEX ix_system_ownership_system_id ON system_ownership (system_id);
CREATE INDEX ix_system_system_id_in_game ON system (system_id_in_game);
CREATE INDEX ix_technology_country_id ON technology (country_id);
CREATE INDEX ix_technology_is_completed ON technology (is_completed);
CREATE INDEX ix_tradition_country_id ON tradition (country_id);
CREATE INDEX ix_war_participant_country_id ON war_participant (country_id);
CREATE INDEX ix_war_participant_war_id ON war_participant (war_id);
CREATE INDEX ix_war_start_date_days ON war (start_date_days);
