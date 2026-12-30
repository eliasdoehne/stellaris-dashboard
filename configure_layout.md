# Configuring the graph layout

Disabling some graphs means that the dashboard has to do less work, making it faster to browse. Also, you can remove any graphs that you don't care about and arrange them into tabs in whatever way you prefer.

The configuration is written in YAML format which is quite easy to understand. You can chose almost any name for the tabs, except for "Markets" and "Galaxy Map", which are reserved names and are ignored if used here.

For example this would be a valid configuration you can add to the config.yml:
```yaml
tab_layout:
  my-first-tab:
    - net_mineral_income_graph
    - net_energy_income_graph
  my-second-tab:
    - system_count_graph
```
This will make the graph dashboard appear like this:

![Custom Tab Layout](img/custom_tab_layout.png)

If there is no config.yml yet, create it (see [Settings](README.md#settings) for where it is). The `tab_layout` section lists the complete layout: tabs that are not listed are not shown.

The dashboard keeps your `tab_layout` when it saves settings from the settings page, but it rewrites the file without comments, so I recommend to make a backup copy of the config.yml after customizing it. An invalid `tab_layout` is reported in the dashboard output, and the default layout is used instead.

To reset the default layout, simply delete the `tab_layout` section from your config.yml or delete the entire file to reset all default settings.

Changes to the tab layout will only apply after restarting the dashboard.

## Graph IDs

Some special graphs are created in the code and cannot be configured manually:
- Market prices

The galaxy map has its own **Galaxy Map** page and is not configured here.

Graphs that are disabled by default, you can enable them by adding them to your configuration file:
- `total_energy_income_graph`
- `total_mineral_income_graph`
- `total_alloys_income_graph`
- `total_consumer_goods_income_graph`
- `total_food_income_graph`
- `total_energy_expense_graph`
- `total_mineral_expense_graph`
- `total_alloys_expense_graph`
- `total_consumer_goods_expense_graph`
- `total_food_expense_graph`

Graphs that are enabled by default:
- `planet_count_graph`
- `system_count_graph`
- `net_mineral_income_graph`
- `net_energy_income_graph`
- `net_alloys_income_graph`
- `net_consumer_goods_income_graph`
- `net_food_income_graph`
- `technology_progress_graph`
- `research_output_by_category_graph`
- `research_output_graph`
- `military_power_graph`
- `fleet_size_graph`
- `fleet_composition_graph`
- `species_distribution_graph`
- `species_happiness_graph`
- `species_power_graph`
- `species_crime_graph`
- `faction_distribution_graph`
- `faction_support_graph`
- `faction_approval_graph`
- `faction_crime_graph`
- `faction_power_graph`
- `faction_happiness_graph`
- `planet_pop_distribution_graph`
- `planet_amenities_graph`
- `planet_stability_graph`
- `planet_housing_graph`
- `planet_crime_graph`
- `planet_power_graph`
- `planet_happiness_graph`
- `ethos_distribution_graph`
- `ethos_crime_graph`
- `ethos_power_graph`
- `ethos_happiness_graph`
- `strata_distribution_graph`
- `strata_crime_graph`
- `strata_power_graph`
- `strata_happiness_graph`
- `job_distribution_graph`
- `job_crime_graph`
- `job_power_graph`
- `job_happiness_graph`
- `energy_budget`
- `mineral_budget`
- `consumer_goods_budget`
- `alloys_budget`
- `food_budget`
- `volatile_motes_budget`
- `exotic_gases_budget`
- `rare_crystals_budget`
- `living_metal_budget`
- `zro_budget`
- `dark_matter_budget`
- `nanites_budget`
- `influence_budget`
- `unity_budget`
- `intel_graph`
- `infiltration_graph`
- `victory_rank_graph`
- `victory_score_graph`
- `victory_economy_score_graph`
