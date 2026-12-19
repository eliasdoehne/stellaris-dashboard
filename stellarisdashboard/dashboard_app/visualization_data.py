import colorsys
import dataclasses
import enum
import itertools
import logging
import pathlib
import random
import re
import time
from collections import defaultdict
from typing import List, Dict, Tuple, Iterable, Union, Set, Optional, Any

import numpy as np
from scipy.spatial import Voronoi
from sqlalchemy.orm import aliased, selectinload

from stellarisdashboard import datamodel, config, game_info
from stellarisdashboard.i18n import gettext as _, N_
from stellarisdashboard.country_color_cache import GAME_COUNTRY_COLORS
from stellarisdashboard.parsing.save_parser import rust_parser

logger = logging.getLogger(__name__)

COLOR_PHYSICS = (0.12, 0.4, 0.66)
COLOR_SOCIETY = (0.23, 0.59, 0.35)
COLOR_ENGINEERING = (0.75, 0.59, 0.12)


@enum.unique
class PlotStyle(enum.Enum):
    """Defines the kind of visualization associated with a given PlotSpecification (defined below)"""

    line = 0
    stacked = 1
    budget = 2


# Which of the information a country reveals to the player a per-country plot shows (see graph_data).
GEOGRAPHY = "geography"
TECHNOLOGY = "technology"
ECONOMY = "economy"
MILITARY = "military"


@dataclasses.dataclass(frozen=True)
class CountryMetric:
    """A plot with one trace per country, for the countries whose category of information
    is visible to the player. The value is a SQL expression on the country data row "cd"."""

    sql: str
    category: str


@dataclasses.dataclass(frozen=True)
class BudgetByItem:
    """One trace per budget item of the perspective country, for a column of the budget item table."""

    column: str


@dataclasses.dataclass(frozen=True)
class PopStatsPlot:
    """One trace per row of a pop statistics table of the perspective country (species, faction,
    job, stratum, ethos or planet). Missing values are 0 with zero_default, else gaps."""

    table: str
    column: str
    zero_default: bool = False


@dataclasses.dataclass(frozen=True)
class ScienceByField:
    """The perspective country's research output by field, as stacked traces."""


@dataclasses.dataclass(frozen=True)
class FleetComposition:
    """The perspective country's fleet by ship class, in units of corvette-sized ships."""


@dataclasses.dataclass(frozen=True)
class MarketPrice:
    """Prices of a resource on the market of the perspective country; the index is the
    position of the resource in the game's list of strategic resources."""

    resource_name: str
    base_price: float
    resource_index: int


@dataclasses.dataclass
class PlotSpecification:
    """This class is used to define all available visualizations."""

    plot_id: str
    # Marked with N_() and translated by display_title(). Titles with placeholders
    # take their values from title_variables.
    title: str

    # Where the data of the plot comes from, one of the classes above; see graph_data for the queries.
    source: Any

    style: PlotStyle
    yrange: Tuple[float, float] = None

    # Translators: label of the time axis of the graphs
    x_axis_label: str = N_("Year")
    y_axis_label: str = ""
    y_axis_reversed: bool = False  # for rankings, where lower values are better

    title_variables: Dict[str, str] = dataclasses.field(default_factory=dict)

    def display_title(self) -> str:
        """The title in the current dashboard language."""
        return _(self.title, **self.title_variables)

    def display_x_axis_label(self) -> str:
        return _(self.x_axis_label) if self.x_axis_label else ""

    def display_y_axis_label(self) -> str:
        return _(self.y_axis_label) if self.y_axis_label else ""


def get_plot_specifications_for_tab_layout():
    return {
        tab: [PLOT_SPECIFICATIONS[plot] for plot in _filter_known_plot_ids(tab, plots)]
        for tab, plots in config.CONFIG.tab_layout.items()
    }


# Unknown graph IDs already warned about, so the per-request lookup logs each only once.
_WARNED_UNKNOWN_PLOT_IDS: Set[str] = set()


def _filter_known_plot_ids(tab: str, plot_ids: Iterable[str]) -> List[str]:
    known = []
    for plot_id in plot_ids:
        if plot_id in PLOT_SPECIFICATIONS:
            known.append(plot_id)
        elif plot_id not in _WARNED_UNKNOWN_PLOT_IDS:
            _WARNED_UNKNOWN_PLOT_IDS.add(plot_id)
            logger.warning(f"Ignoring unknown graph ID {plot_id} in tab {tab}")
    return known


def drop_cached_plot_data(game_name: str) -> None:
    """Forget the graph data of the game, e.g. after saves were inserted before its last known date."""
    from stellarisdashboard.dashboard_app import graph_data

    graph_data.drop_game(game_name)


def get_color_vals(
    game_id: str, key: Union[str, int], range_min: float = 0.1, range_max: float = 1.0
) -> Tuple[float, float, float]:
    """Generate RGB values for the given identifier. An int identifies a country by its
    in-game ID (names are not unique, e.g. an Astral Planes mirrored empire shares its original's name).
    Some special string values (tech categories) have hardcoded colors to roughly match the game's look and feel.

    For unknown identifiers, a random color is generated, with the key being applied as a seed to
    the random number generator. This makes colors consistent across figures and executions.
    """
    if game_id not in GAME_COUNTRY_COLORS:
        country_colors = CountryColors()
        country_colors.load(game_id)
        GAME_COUNTRY_COLORS[game_id] = country_colors
    else:
        country_colors = GAME_COUNTRY_COLORS[game_id]

    key_str = str(key)
    if isinstance(key, int):
        if country_colors.has_color_for_country(key):
            r, g, b = country_colors.get_color_by_country(key)
        else:
            r, g, b = _random_color(f"country_{key}")
    elif key_str.lower() == "physics":
        r, g, b = COLOR_PHYSICS
    elif key_str.lower() == "society":
        r, g, b = COLOR_SOCIETY
    elif key_str.lower() == "engineering":
        r, g, b = COLOR_ENGINEERING
    elif key_str == GalaxyMapData.UNCLAIMED:  # for unclaimed system in the galaxy map
        r, g, b = 255, 255, 255
    elif key_str.endswith("galactic_market"):
        r, g, b = 255, 0, 0
    elif key_str.endswith("internal_market"):
        r, g, b = 0, 0, 255
    else:
        r, g, b = _random_color(key_str)
    return r, g, b


def _random_color(seed: str) -> Tuple[float, float, float]:
    # local RNG seeded on the key: deterministic per identifier without
    # perturbing the global random state that other code relies on
    rng = random.Random(seed)
    h = rng.uniform(0, 1)
    l = rng.uniform(0.4, 0.6)
    s = rng.uniform(0.5, 1)
    return tuple(255 * (x if x > 0.01 else 0) for x in colorsys.hls_to_rgb(h, l, s))


""" Define PlotSpecifications for all currently supported plots: """

PLANET_COUNT_GRAPH = PlotSpecification(
    plot_id="planet-count",
    title=N_("Owned Planets"),
    source=CountryMetric("cd.owned_planets", GEOGRAPHY),
    style=PlotStyle.line,
)
SYSTEM_COUNT_GRAPH = PlotSpecification(
    plot_id="system-count",
    title=N_("Controlled Systems"),
    source=CountryMetric("cd.controlled_systems", GEOGRAPHY),
    style=PlotStyle.line,
)
NET_MINERAL_INCOME_GRAPH = PlotSpecification(
    plot_id="net-mineral-income",
    title=N_("Net Mineral Income"),
    source=CountryMetric("cd.net_minerals", ECONOMY),
    style=PlotStyle.line,
)
NET_ENERGY_INCOME_GRAPH = PlotSpecification(
    plot_id="net-energy-income",
    title=N_("Net Energy Income"),
    source=CountryMetric("cd.net_energy", ECONOMY),
    style=PlotStyle.line,
)
NET_ALLOYS_INCOME_GRAPH = PlotSpecification(
    plot_id="net-alloys-income",
    title=N_("Net Alloys Income"),
    source=CountryMetric("cd.net_alloys", ECONOMY),
    style=PlotStyle.line,
)
NET_TRADE_INCOME_GRAPH = PlotSpecification(
    plot_id="net-trade-income",
    title=N_("Net Trade Income"),
    source=CountryMetric("cd.net_trade", ECONOMY),
    style=PlotStyle.line,
)
NET_CONSUMER_GOODS_INCOME_GRAPH = PlotSpecification(
    plot_id="net-consumer-goods-income",
    title=N_("Net Consumer Goods Income"),
    source=CountryMetric("cd.net_consumer_goods", ECONOMY),
    style=PlotStyle.line,
)
NET_FOOD_INCOME_GRAPH = PlotSpecification(
    plot_id="net-food-income",
    title=N_("Net Food Income"),
    source=CountryMetric("cd.net_food", ECONOMY),
    style=PlotStyle.line,
)
NET_BIOMASS_INCOME_GRAPH = PlotSpecification(
    plot_id="net-biomass-income",
    title=N_("Net Biomass Income"),
    source=CountryMetric("cd.net_biomass", ECONOMY),
    style=PlotStyle.line,
)
EMPIRE_SIZE_GRAPH = PlotSpecification(
    plot_id="empire-size",
    title=N_("Empire Size"),
    source=CountryMetric("cd.empire_size", ECONOMY),
    style=PlotStyle.line,
)
TECHNOLOGY_PROGRESS_GRAPH = PlotSpecification(
    plot_id="tech-count",
    title=N_("Researched Technologies"),
    source=CountryMetric("cd.tech_count", TECHNOLOGY),
    style=PlotStyle.line,
)
RESEARCH_OUTPUT_BY_CATEGORY_GRAPH = PlotSpecification(
    plot_id="empire-research-output",
    title=N_("Research Output"),
    source=ScienceByField(),
    style=PlotStyle.stacked,
)
RESEARCH_OUTPUT_GRAPH = PlotSpecification(
    plot_id="empire-research-output-comparison",
    title=N_("Total Research Output"),
    source=CountryMetric("(cd.net_physics_research + cd.net_society_research + cd.net_engineering_research)", TECHNOLOGY),
    style=PlotStyle.line,
)
MILITARY_POWER_GRAPH = PlotSpecification(
    plot_id="military-power",
    title=N_("Military Strength"),
    source=CountryMetric("cd.military_power", MILITARY),
    style=PlotStyle.line,
)
FLEET_SIZE_GRAPH = PlotSpecification(
    plot_id="fleet-size",
    title=N_("Fleet Size"),
    source=CountryMetric("cd.fleet_size", MILITARY),
    style=PlotStyle.line,
)
FLEET_COMPOSITION_GRAPH = PlotSpecification(
    plot_id="empire-fleet-composition",
    title=N_("Fleet Composition"),
    source=FleetComposition(),
    style=PlotStyle.stacked,
)
SPECIES_DISTRIBUTION_GRAPH = PlotSpecification(
    plot_id="empire-species-distribution",
    title=N_("Species Demographics"),
    source=PopStatsPlot("species", "pop_count", zero_default=True),
    style=PlotStyle.stacked,
)
SPECIES_HAPPINESS_GRAPH = PlotSpecification(
    plot_id="empire-species-happiness",
    title=N_("Happiness by Species"),
    source=PopStatsPlot("species", "happiness"),
    style=PlotStyle.line,
)
SPECIES_POWER_GRAPH = PlotSpecification(
    plot_id="empire-species-power",
    title=N_("Power by Species"),
    source=PopStatsPlot("species", "power"),
    style=PlotStyle.line,
)
SPECIES_CRIME_GRAPH = PlotSpecification(
    plot_id="empire-species-crime",
    title=N_("Crime by Species"),
    source=PopStatsPlot("species", "crime"),
    style=PlotStyle.line,
)
FACTION_DISTRIBUTION_GRAPH = PlotSpecification(
    plot_id="empire-faction-distribution",
    title=N_("Faction Demographics"),
    source=PopStatsPlot("faction", "pop_count", zero_default=True),
    style=PlotStyle.stacked,
)
FACTION_SUPPORT_GRAPH = PlotSpecification(
    plot_id="empire-faction-support",
    title=N_("Faction Support"),
    source=PopStatsPlot("faction", "support", zero_default=True),
    style=PlotStyle.stacked,
)
FACTION_APPROVAL_GRAPH = PlotSpecification(
    plot_id="empire-faction-approval",
    title=N_("Faction Approval"),
    source=PopStatsPlot("faction", "faction_approval"),
    style=PlotStyle.line,
)
FACTION_CRIME_GRAPH = PlotSpecification(
    plot_id="empire-faction-crime",
    title=N_("Crime by Faction"),
    source=PopStatsPlot("faction", "crime"),
    style=PlotStyle.line,
)
FACTION_POWER_GRAPH = PlotSpecification(
    plot_id="empire-faction-power",
    title=N_("Power by Faction"),
    source=PopStatsPlot("faction", "power"),
    style=PlotStyle.line,
)
FACTION_HAPPINESS_GRAPH = PlotSpecification(
    plot_id="empire-faction-happiness",
    title=N_("Happiness by Faction"),
    source=PopStatsPlot("faction", "happiness"),
    style=PlotStyle.line,
)
PLANET_POP_DISTRIBUTION_GRAPH = PlotSpecification(
    plot_id="empire-planet-pop-distribution",
    title=N_("Population by Planet"),
    source=PopStatsPlot("planet", "pop_count", zero_default=True),
    style=PlotStyle.stacked,
)
PLANET_AMENITIES_GRAPH = PlotSpecification(
    plot_id="empire-planet-amenities",
    title=N_("Free Amenities by Planet"),
    source=PopStatsPlot("planet", "free_amenities"),
    style=PlotStyle.line,
)
PLANET_STABILITY_GRAPH = PlotSpecification(
    plot_id="empire-planet-stability",
    title=N_("Stability by Planet"),
    source=PopStatsPlot("planet", "stability"),
    style=PlotStyle.line,
)
PLANET_HOUSING_GRAPH = PlotSpecification(
    plot_id="empire-planet-housing",
    title=N_("Free Housing by Planet"),
    source=PopStatsPlot("planet", "free_housing"),
    style=PlotStyle.line,
)
PLANET_CRIME_GRAPH = PlotSpecification(
    plot_id="empire-planet-crime",
    title=N_("Crime by Planet"),
    source=PopStatsPlot("planet", "crime"),
    style=PlotStyle.line,
)
PLANET_POWER_GRAPH = PlotSpecification(
    plot_id="empire-planet-power",
    title=N_("Power by Planet"),
    source=PopStatsPlot("planet", "power"),
    style=PlotStyle.line,
)
PLANET_HAPPINESS_GRAPH = PlotSpecification(
    plot_id="empire-planet-happiness",
    title=N_("Happiness by Planet"),
    source=PopStatsPlot("planet", "happiness"),
    style=PlotStyle.line,
)
ETHOS_DISTRIBUTION_GRAPH = PlotSpecification(
    plot_id="empire-ethos-distribution",
    title=N_("Ethos Demographics"),
    source=PopStatsPlot("ethos", "pop_count", zero_default=True),
    style=PlotStyle.stacked,
)

ETHOS_CRIME_GRAPH = PlotSpecification(
    plot_id="empire-ethos-crime",
    title=N_("Crime by Ethos"),
    source=PopStatsPlot("ethos", "crime"),
    style=PlotStyle.line,
)

ETHOS_POWER_GRAPH = PlotSpecification(
    plot_id="empire-ethos-power",
    title=N_("Power by Ethos"),
    source=PopStatsPlot("ethos", "power"),
    style=PlotStyle.line,
)
ETHOS_HAPPINESS_GRAPH = PlotSpecification(
    plot_id="empire-ethos-happiness",
    title=N_("Happiness by Ethos"),
    source=PopStatsPlot("ethos", "happiness"),
    style=PlotStyle.line,
)
STRATA_DISTRIBUTION_GRAPH = PlotSpecification(
    plot_id="empire-strata-distribution",
    title=N_("Stratum Demographics"),
    source=PopStatsPlot("stratum", "pop_count", zero_default=True),
    style=PlotStyle.stacked,
)
STRATA_CRIME_GRAPH = PlotSpecification(
    plot_id="empire-strata-crime",
    title=N_("Crime by Stratum"),
    source=PopStatsPlot("stratum", "crime"),
    style=PlotStyle.line,
)
STRATA_POWER_GRAPH = PlotSpecification(
    plot_id="empire-strata-power",
    title=N_("Power by Stratum"),
    source=PopStatsPlot("stratum", "power"),
    style=PlotStyle.line,
)
STRATA_HAPPINESS_GRAPH = PlotSpecification(
    plot_id="empire-strata-happiness",
    title=N_("Happiness by Stratum"),
    source=PopStatsPlot("stratum", "happiness"),
    style=PlotStyle.line,
    yrange=(0, 1.0),
)
JOB_DISTRIBUTION_GRAPH = PlotSpecification(
    plot_id="empire-job-distribution",
    title=N_("Job Demographics"),
    source=PopStatsPlot("job", "pop_count", zero_default=True),
    style=PlotStyle.stacked,
)
JOB_CRIME_GRAPH = PlotSpecification(
    plot_id="empire-job-crime",
    title=N_("Crime by Job"),
    source=PopStatsPlot("job", "crime"),
    style=PlotStyle.line,
)
JOB_POWER_GRAPH = PlotSpecification(
    plot_id="empire-job-power",
    title=N_("Power by Job"),
    source=PopStatsPlot("job", "power"),
    style=PlotStyle.line,
)
JOB_HAPPINESS_GRAPH = PlotSpecification(
    plot_id="empire-job-happiness",
    title=N_("Happiness by Job"),
    source=PopStatsPlot("job", "happiness"),
    style=PlotStyle.line,
    yrange=(0, 1.0),
)
ENERGY_BUDGET = PlotSpecification(
    plot_id="empire-energy-budget",
    title=N_("Energy Budget"),
    source=BudgetByItem("net_energy"),
    style=PlotStyle.budget,
)
MINERAL_BUDGET = PlotSpecification(
    plot_id="empire-mineral-budget",
    title=N_("Mineral Budget"),
    source=BudgetByItem("net_minerals"),
    style=PlotStyle.budget,
)
CONSUMER_GOODS_BUDGET = PlotSpecification(
    plot_id="empire-consumer-goods-budget",
    title=N_("Consumer Goods Budget"),
    source=BudgetByItem("net_consumer_goods"),
    style=PlotStyle.budget,
)
TRADE_BUDGET = PlotSpecification(
    plot_id="empire-trade-budget",
    title=N_("Trade Budget"),
    source=BudgetByItem("net_trade"),
    style=PlotStyle.budget,
)
ALLOYS_BUDGET = PlotSpecification(
    plot_id="empire-alloys-budget",
    title=N_("Alloys Budget"),
    source=BudgetByItem("net_alloys"),
    style=PlotStyle.budget,
)
FOOD_BUDGET = PlotSpecification(
    plot_id="empire-food-budget",
    # Translators: title of the budget graph of a resource, use the name of the resource in the game
    title=N_("Food"),
    source=BudgetByItem("net_food"),
    style=PlotStyle.budget,
)
VOLATILE_MOTES_BUDGET = PlotSpecification(
    plot_id="empire-volatile-motes-budget",
    # Translators: title of the budget graph of a resource, use the name of the resource in the game
    title=N_("Volatile Motes"),
    source=BudgetByItem("net_volatile_motes"),
    style=PlotStyle.budget,
)
EXOTIC_GASES_BUDGET = PlotSpecification(
    plot_id="empire-exotic-gas-budget",
    # Translators: title of the budget graph of a resource, use the name of the resource in the game
    title=N_("Exotic Gases"),
    source=BudgetByItem("net_exotic_gases"),
    style=PlotStyle.budget,
)
RARE_CRYSTALS_BUDGET = PlotSpecification(
    plot_id="empire-rare-crystals-budget",
    # Translators: title of the budget graph of a resource, use the name of the resource in the game
    title=N_("Rare Crystals"),
    source=BudgetByItem("net_rare_crystals"),
    style=PlotStyle.budget,
)
LIVING_METAL_BUDGET = PlotSpecification(
    plot_id="empire-living-metal-budget",
    # Translators: title of the budget graph of a resource, use the name of the resource in the game
    title=N_("Living Metal"),
    source=BudgetByItem("net_living_metal"),
    style=PlotStyle.budget,
)
ZRO_BUDGET = PlotSpecification(
    plot_id="empire-zro-budget",
    # Translators: title of the budget graph of a resource, use the name of the resource in the game
    title=N_("Zro"),
    source=BudgetByItem("net_zro"),
    style=PlotStyle.budget,
)
DARK_MATTER_BUDGET = PlotSpecification(
    plot_id="empire-dark-matter-budget",
    # Translators: title of the budget graph of a resource, use the name of the resource in the game
    title=N_("Dark Matter"),
    source=BudgetByItem("net_dark_matter"),
    style=PlotStyle.budget,
)
NANITES_BUDGET = PlotSpecification(
    plot_id="empire-nanites-budget",
    # Translators: title of the budget graph of a resource, use the name of the resource in the game
    title=N_("Nanites"),
    source=BudgetByItem("net_nanites"),
    style=PlotStyle.budget,
)
MINOR_ARTIFACTS_BUDGET = PlotSpecification(
    plot_id="empire-minor-artifacts-budget",
    title=N_("Minor Artifacts Budget"),
    source=BudgetByItem("net_minor_artifacts"),
    style=PlotStyle.budget,
)
ASTRAL_THREADS_BUDGET = PlotSpecification(
    plot_id="empire-astral-threads-budget",
    title=N_("Astral Threads Budget"),
    source=BudgetByItem("net_astral_threads"),
    style=PlotStyle.budget,
)
BIOMASS_BUDGET = PlotSpecification(
    plot_id="empire-biomass-budget",
    title=N_("Biomass Budget"),
    source=BudgetByItem("net_biomass"),
    style=PlotStyle.budget,
)
INFLUENCE_BUDGET = PlotSpecification(
    plot_id="empire-influence-budget",
    # Translators: title of the budget graph of a resource, use the name of the resource in the game
    title=N_("Influence"),
    source=BudgetByItem("net_influence"),
    style=PlotStyle.budget,
)
UNITY_BUDGET = PlotSpecification(
    plot_id="empire-unity-budget",
    # Translators: title of the budget graph of a resource, use the name of the resource in the game
    title=N_("Unity"),
    source=BudgetByItem("net_unity"),
    style=PlotStyle.budget,
)
VICTORY_RANK_GRAPH = PlotSpecification(
    plot_id="victory-rank",
    title=N_("Victory Rank"),
    source=CountryMetric("cd.victory_rank", GEOGRAPHY),
    style=PlotStyle.line,
    y_axis_reversed=True,
)
VICTORY_SCORE_GRAPH = PlotSpecification(
    plot_id="victory-score",
    title=N_("Victory Score"),
    source=CountryMetric("cd.victory_score", GEOGRAPHY),
    style=PlotStyle.line,
)
VICTORY_ECONOMY_SCORE_GRAPH = PlotSpecification(
    plot_id="victory-economy-score",
    title=N_("Victory Economic Score"),
    source=CountryMetric("cd.economy_power", GEOGRAPHY),
    style=PlotStyle.line,
)

# Below are not shown by default, but can be enabled in configuration
TOTAL_MINERAL_INCOME_GRAPH = PlotSpecification(
    plot_id="total-mineral-income",
    title=N_("Total Mineral Income"),
    source=CountryMetric("(SELECT SUM(MAX(0, net_minerals)) FROM budget_item WHERE country_data_id = cd.country_data_id)", ECONOMY),
    style=PlotStyle.line,
)
TOTAL_ENERGY_INCOME_GRAPH = PlotSpecification(
    plot_id="total-energy-income",
    title=N_("Total Energy Income"),
    source=CountryMetric("(SELECT SUM(MAX(0, net_energy)) FROM budget_item WHERE country_data_id = cd.country_data_id)", ECONOMY),
    style=PlotStyle.line,
)
TOTAL_ALLOYS_INCOME_GRAPH = PlotSpecification(
    plot_id="total-alloys-income",
    title=N_("Total Alloys Income"),
    source=CountryMetric("(SELECT SUM(MAX(0, net_alloys)) FROM budget_item WHERE country_data_id = cd.country_data_id)", ECONOMY),
    style=PlotStyle.line,
)
TOTAL_CONSUMER_GOODS_INCOME_GRAPH = PlotSpecification(
    plot_id="total-consumer-goods-income",
    title=N_("Total Consumer Goods Income"),
    source=CountryMetric("(SELECT SUM(MAX(0, net_consumer_goods)) FROM budget_item WHERE country_data_id = cd.country_data_id)", ECONOMY),
    style=PlotStyle.line,
)
TOTAL_FOOD_INCOME_GRAPH = PlotSpecification(
    plot_id="total-food-income",
    title=N_("Total Food Income"),
    source=CountryMetric("(SELECT SUM(MAX(0, net_food)) FROM budget_item WHERE country_data_id = cd.country_data_id)", ECONOMY),
    style=PlotStyle.line,
)
# Below are not shown by default, but can be enabled in configuration
TOTAL_MINERAL_EXPENSE_GRAPH = PlotSpecification(
    plot_id="total-mineral-expense",
    title=N_("Total Mineral Expenses"),
    source=CountryMetric("(SELECT SUM(MIN(0, net_minerals)) FROM budget_item WHERE country_data_id = cd.country_data_id)", ECONOMY),
    style=PlotStyle.line,
)
TOTAL_ENERGY_EXPENSE_GRAPH = PlotSpecification(
    plot_id="total-energy-expense",
    title=N_("Total Energy Expenses"),
    source=CountryMetric("(SELECT SUM(MIN(0, net_energy)) FROM budget_item WHERE country_data_id = cd.country_data_id)", ECONOMY),
    style=PlotStyle.line,
)
TOTAL_ALLOYS_EXPENSE_GRAPH = PlotSpecification(
    plot_id="total-alloys-expense",
    title=N_("Total Alloys Expenses"),
    source=CountryMetric("(SELECT SUM(MIN(0, net_alloys)) FROM budget_item WHERE country_data_id = cd.country_data_id)", ECONOMY),
    style=PlotStyle.line,
)
TOTAL_CONSUMER_GOODS_EXPENSE_GRAPH = PlotSpecification(
    plot_id="total-consumer-goods-expense",
    title=N_("Total Consumer Goods Expenses"),
    source=CountryMetric("(SELECT SUM(MIN(0, net_consumer_goods)) FROM budget_item WHERE country_data_id = cd.country_data_id)", ECONOMY),
    style=PlotStyle.line,
)
TOTAL_FOOD_EXPENSE_GRAPH = PlotSpecification(
    plot_id="total-food-expense",
    title=N_("Total Food Expenses"),
    source=CountryMetric("(SELECT SUM(MIN(0, net_food)) FROM budget_item WHERE country_data_id = cd.country_data_id)", ECONOMY),
    style=PlotStyle.line,
)

PLOT_SPECIFICATIONS = {
    "planet_count_graph": PLANET_COUNT_GRAPH,
    "system_count_graph": SYSTEM_COUNT_GRAPH,
    "net_energy_income_graph": NET_ENERGY_INCOME_GRAPH,
    "net_mineral_income_graph": NET_MINERAL_INCOME_GRAPH,
    "net_alloys_income_graph": NET_ALLOYS_INCOME_GRAPH,
    "net_consumer_goods_income_graph": NET_CONSUMER_GOODS_INCOME_GRAPH,
    "net_trade_income_graph": NET_TRADE_INCOME_GRAPH,
    "net_food_income_graph": NET_FOOD_INCOME_GRAPH,
    "net_biomass_income_graph": NET_BIOMASS_INCOME_GRAPH,
    "total_energy_income_graph": TOTAL_ENERGY_INCOME_GRAPH,
    "total_mineral_income_graph": TOTAL_MINERAL_INCOME_GRAPH,
    "total_alloys_income_graph": TOTAL_ALLOYS_INCOME_GRAPH,
    "total_consumer_goods_income_graph": TOTAL_CONSUMER_GOODS_INCOME_GRAPH,
    "total_food_income_graph": TOTAL_FOOD_INCOME_GRAPH,
    "total_energy_expense_graph": TOTAL_ENERGY_EXPENSE_GRAPH,
    "total_mineral_expense_graph": TOTAL_MINERAL_EXPENSE_GRAPH,
    "total_alloys_expense_graph": TOTAL_ALLOYS_EXPENSE_GRAPH,
    "total_consumer_goods_expense_graph": TOTAL_CONSUMER_GOODS_EXPENSE_GRAPH,
    "total_food_expense_graph": TOTAL_FOOD_EXPENSE_GRAPH,
    "empire_size_graph": EMPIRE_SIZE_GRAPH,
    "energy_budget": ENERGY_BUDGET,
    "mineral_budget": MINERAL_BUDGET,
    "consumer_goods_budget": CONSUMER_GOODS_BUDGET,
    "alloys_budget": ALLOYS_BUDGET,
    "trade_budget": TRADE_BUDGET,
    "food_budget": FOOD_BUDGET,
    "influence_budget": INFLUENCE_BUDGET,
    "unity_budget": UNITY_BUDGET,
    "volatile_motes_budget": VOLATILE_MOTES_BUDGET,
    "exotic_gases_budget": EXOTIC_GASES_BUDGET,
    "rare_crystals_budget": RARE_CRYSTALS_BUDGET,
    "living_metal_budget": LIVING_METAL_BUDGET,
    "zro_budget": ZRO_BUDGET,
    "dark_matter_budget": DARK_MATTER_BUDGET,
    "nanites_budget": NANITES_BUDGET,
    "minor_artifacts_budget": MINOR_ARTIFACTS_BUDGET,
    "astral_threads_budget": ASTRAL_THREADS_BUDGET,
    "biomass_budget": BIOMASS_BUDGET,
    "species_distribution_graph": SPECIES_DISTRIBUTION_GRAPH,
    "species_happiness_graph": SPECIES_HAPPINESS_GRAPH,
    "species_crime_graph": SPECIES_CRIME_GRAPH,
    "species_power_graph": SPECIES_POWER_GRAPH,
    "ethos_distribution_graph": ETHOS_DISTRIBUTION_GRAPH,
    "ethos_happiness_graph": ETHOS_HAPPINESS_GRAPH,
    "ethos_crime_graph": ETHOS_CRIME_GRAPH,
    "ethos_power_graph": ETHOS_POWER_GRAPH,
    "strata_distribution_graph": STRATA_DISTRIBUTION_GRAPH,
    "strata_happiness_graph": STRATA_HAPPINESS_GRAPH,
    "strata_crime_graph": STRATA_CRIME_GRAPH,
    "strata_power_graph": STRATA_POWER_GRAPH,
    "job_distribution_graph": JOB_DISTRIBUTION_GRAPH,
    "job_happiness_graph": JOB_HAPPINESS_GRAPH,
    "job_crime_graph": JOB_CRIME_GRAPH,
    "job_power_graph": JOB_POWER_GRAPH,
    "faction_distribution_graph": FACTION_DISTRIBUTION_GRAPH,
    "faction_approval_graph": FACTION_APPROVAL_GRAPH,
    "faction_happiness_graph": FACTION_HAPPINESS_GRAPH,
    "faction_support_graph": FACTION_SUPPORT_GRAPH,
    "faction_crime_graph": FACTION_CRIME_GRAPH,
    "faction_power_graph": FACTION_POWER_GRAPH,
    "planet_pop_distribution_graph": PLANET_POP_DISTRIBUTION_GRAPH,
    "planet_stability_graph": PLANET_STABILITY_GRAPH,
    "planet_happiness_graph": PLANET_HAPPINESS_GRAPH,
    "planet_amenities_graph": PLANET_AMENITIES_GRAPH,
    "planet_housing_graph": PLANET_HOUSING_GRAPH,
    "planet_crime_graph": PLANET_CRIME_GRAPH,
    "planet_power_graph": PLANET_POWER_GRAPH,
    "technology_progress_graph": TECHNOLOGY_PROGRESS_GRAPH,
    "research_output_graph": RESEARCH_OUTPUT_GRAPH,
    "research_output_by_category_graph": RESEARCH_OUTPUT_BY_CATEGORY_GRAPH,
    "fleet_size_graph": FLEET_SIZE_GRAPH,
    "military_power_graph": MILITARY_POWER_GRAPH,
    "fleet_composition_graph": FLEET_COMPOSITION_GRAPH,
    "victory_rank_graph": VICTORY_RANK_GRAPH,
    "victory_score_graph": VICTORY_SCORE_GRAPH,
    "victory_economy_score_graph": VICTORY_ECONOMY_SCORE_GRAPH,
}


def market_graph_id(resource_config) -> str:
    return f"trade-price-{resource_config['name']}"


def market_graph_title_variables(resource_config) -> Dict[str, str]:
    # the resource name comes from the game's localisation (or is prettified from its ID)
    return dict(
        resource=game_info.lookup_id_name(resource_config["name"], remove_prefix="sr")
    )


def get_market_graphs(resource_config) -> List[PlotSpecification]:
    res = []
    for idx, rc in enumerate(resource_config):
        if rc["base_price"] is not None:
            res.append(
                PlotSpecification(
                    plot_id=market_graph_id(rc),
                    # Translators: title of the price graph of a resource on the market, e.g. "Energy Credits market price"
                    title=N_("%(resource)s market price"),
                    title_variables=market_graph_title_variables(rc),
                    source=MarketPrice(
                        resource_name=rc["name"],
                        base_price=rc["base_price"],
                        resource_index=idx,
                    ),
                    style=PlotStyle.line,
                )
            )
    return res


GalaxyMapCoordinate = Tuple[float, float]


class GalaxyMapData:
    """Maintains the data for the historical galaxy map."""

    UNCLAIMED = "Unclaimed"
    ARTIFICIAL_NODE = "artificial-node"
    _UNCLAIMED_TUPLE = (None, UNCLAIMED, UNCLAIMED)

    def __init__(self, game_id: str):
        self.game_id = game_id
        self.galaxy_graph: "networkx.Graph" = None

    def initialize_galaxy_graph(self):
        """Load the systems and hyperlanes of the game and build the graph (see initialize_from_rows)."""
        with datamodel.get_db_session(self.game_id) as session:
            systems = session.query(
                datamodel.System.system_id,
                datamodel.System.system_id_in_game,
                datamodel.System.name,
                datamodel.System.coordinate_x,
                datamodel.System.coordinate_y,
            ).all()
            lanes = self.query_hyperlanes(session)
        self.initialize_from_rows(systems, lanes)

    @staticmethod
    def query_hyperlanes(session) -> List[Tuple[int, int]]:
        """(in-game ID, in-game ID) of the systems each hyperlane connects, in one query."""
        one = aliased(datamodel.System)
        two = aliased(datamodel.System)
        return (
            session.query(one.system_id_in_game, two.system_id_in_game)
            .select_from(datamodel.HyperLane)
            .join(one, one.system_id == datamodel.HyperLane.system_one_id)
            .join(two, two.system_id == datamodel.HyperLane.system_two_id)
            .all()
        )

    def initialize_from_rows(self, systems, lanes):
        """Build the graph from (system_id, system_id_in_game, name, x, y) rows and
        (in-game ID, in-game ID) hyperlane rows, and compute the Voronoi shapes."""
        start_time = time.process_time()
        import networkx  # only needed for the timelapse export, ~20 MB

        self.galaxy_graph = networkx.Graph()
        for system_id, system_id_in_game, name, x, y in systems:
            self.galaxy_graph.add_node(
                system_id_in_game,
                name=game_info.render_name(name),
                # "country" is the owner's key: in-game country ID, or UNCLAIMED
                country=GalaxyMapData.UNCLAIMED,
                country_name=GalaxyMapData.UNCLAIMED,
                system_id=system_id,
                country_id=None,
                pos=[-x, -y],
            )
        for sys_one, sys_two in lanes:
            self.galaxy_graph.add_edge(sys_one, sys_two, country=self.UNCLAIMED)

        self._prepare_system_shapes()

        logger.debug(
            f"Initialized galaxy graph in {time.process_time() - start_time} seconds."
        )

    def update_graph_for_date(self, time_days: int):
        """
        Update all time-variable properties of the galaxy in the networkx graph (primarily system ownership).
        """
        start_time = time.process_time()
        systems_by_owner = self._get_system_ids_by_owner(time_days)
        owner_by_system = {}
        for country_tuple, nodes in systems_by_owner.items():
            country_id, country_key, country_name = country_tuple
            for node in nodes:
                owner_by_system[node] = country_key
                self.galaxy_graph.nodes[node]["country"] = country_key
                self.galaxy_graph.nodes[node]["country_name"] = country_name
                self.galaxy_graph.nodes[node]["country_id"] = country_id

        for edge in self.galaxy_graph.edges:
            i, j = edge
            i_country = owner_by_system.get(i, self.UNCLAIMED)
            j_country = owner_by_system.get(j, self.UNCLAIMED)
            if i_country == j_country:
                self.galaxy_graph.edges[edge]["country"] = i_country
            else:
                self.galaxy_graph.edges[edge]["country"] = self.UNCLAIMED

        logger.debug(
            f"Updated galaxy graph in {time.process_time() - start_time:5.3f} seconds."
        )

    def get_country_border_ridges(
        self,
        country_ridges: Dict[str, Set[Tuple[GalaxyMapCoordinate, GalaxyMapCoordinate]]],
    ) -> Iterable[Tuple[List[float], List[float]]]:
        """
        :param country_ridges: Dict mapping country key (see _country_display_tuple) to ridges (defined by pairs of vertices)
        :return: Iterate over those ridges which lie at the border of a country (to another country,
            to unclaimed space, or to the edge of the galaxy)
        """
        for (_, r1), (_, r2) in itertools.combinations(country_ridges.items(), 2):
            for rv1, rv2 in r1 & r2:
                yield [rv1[0], rv2[0]], [rv1[1], rv2[1]]

    def _get_system_ids_by_owner(
        self, time_days
    ) -> Dict[Tuple[Optional[int], Union[int, str], str], Set[int]]:
        owned_systems = set()
        systems_by_owner = {self._UNCLAIMED_TUPLE: set()}

        with datamodel.get_db_session(self.game_id) as session:
            # eager-load to avoid an N+1 lazy SELECT per system in get_owner_country_at
            systems = session.query(datamodel.System).options(
                selectinload(datamodel.System.ownership_history).selectinload(
                    datamodel.SystemOwnership.country
                ),
                selectinload(datamodel.System.country),
            )
            for system in systems:
                country = system.get_owner_country_at(time_days)
                country_tuple = self._country_display_tuple(country)
                owned_systems.add(system.system_id_in_game)
                if country_tuple not in systems_by_owner:
                    systems_by_owner[country_tuple] = set()
                systems_by_owner[country_tuple].add(system.system_id_in_game)

        systems_by_owner[self._UNCLAIMED_TUPLE] |= (
            set(self.galaxy_graph.nodes) - owned_systems
        )
        return systems_by_owner

    def _prepare_system_shapes(self):
        points = [
            self.galaxy_graph.nodes[node]["pos"]
            for node in sorted(self.galaxy_graph.nodes)
        ]

        min_radius = float("inf")
        max_radius = float("-inf")
        for x, y in points:
            radius = np.sqrt(x**2 + y**2)
            min_radius = min(min_radius, radius)
            max_radius = max(max_radius, radius)

        # add artificial points around the galaxy and the center to make a clean boundary
        angles = np.linspace(0, 2 * np.pi, 32)
        _sin = np.sin(angles)
        _cos = np.cos(angles)
        outer = 1.1 * max_radius
        points += [[outer * _c, outer * _s] for _c, _s in zip(_sin, _cos)]
        inner = 0.8 * min_radius
        points += [[inner * _c, inner * _s] for _c, _s in zip(_sin, _cos)]

        voronoi = Voronoi(np.array(points))
        for i, node in enumerate(sorted(self.galaxy_graph.nodes)):
            region = voronoi.regions[voronoi.point_region[i]]

            vertices = [voronoi.vertices[v] for v in region if v != -1]
            shape_x, shape_y = zip(
                *[
                    v
                    for v in vertices
                    if 0.5 * min_radius
                    <= np.sqrt(v[0] ** 2 + v[1] ** 2)
                    <= 1.5 * max_radius
                ]
            )
            self.galaxy_graph.nodes[node]["shape"] = shape_x, shape_y

        self._extract_voronoi_ridges(voronoi)

    def _extract_voronoi_ridges(self, voronoi: Voronoi):
        """
        Adjacent systems in the Voronoi diagram are separated by ridges, which can be described in two ways:
        - ridge points: Index to the pair of input points separated by the ridge
        - ridge vertices: Index to the pair of "output" points connected by the ridge

        For each node, we collect all ridges for which it is a ridge point, transform the ridge vertices
        into map coordinates, and store these in the graph metadata. Ridge vertices for artificial nodes are stored
        as well (so the borders can also be drawn around the edge of the galaxy).
        """
        self.galaxy_graph.graph["system_borders"] = defaultdict(set)
        # the Voronoi input points are the sorted nodes, followed by the artificial points
        nodes = sorted(self.galaxy_graph.nodes)

        for ridge_points, ridge_vertices in zip(
            voronoi.ridge_points, voronoi.ridge_vertices
        ):
            for rp in ridge_points:
                if rp < len(nodes):
                    rp = nodes[rp]
                else:
                    # substitute placeholder for artificial nodes
                    rp = GalaxyMapData.ARTIFICIAL_NODE

                rv1, rv2 = ridge_vertices
                rv_tuple = (tuple(voronoi.vertices[rv1]), tuple(voronoi.vertices[rv2]))

                self.galaxy_graph.graph["system_borders"][rp].add(rv_tuple)

    def _country_display_tuple(
        self, country: datamodel.Country
    ) -> Tuple[Optional[int], Union[int, str], str]:
        """(database ID, key, display name) of the country shown as owner. The key is
        the in-game ID, as names are not unique."""
        if country is None:
            return self._UNCLAIMED_TUPLE
        if datamodel.effective_show_everything(country=country):
            return (
                country.country_id,
                country.country_id_in_game,
                country.rendered_name,
            )
        if not country.has_met_player():
            return self._UNCLAIMED_TUPLE
        return (country.country_id, country.country_id_in_game, country.rendered_name)


_MIN_V = 0.4
_MAX_V = 1.0
_V_SHIFTS = [
    0.2,
    0.4,
    0.6,
]
_GRAYSCALE_S = 0.2


class CountryColors:
    def __init__(self):
        self.map_colors: Dict[str, tuple] = {}
        self.country_id_to_primary_color: Dict[int, tuple] = {}
        self._used_hsv = set()

    def load(self, game_id: str):
        for game_data_dir in reversed(config.CONFIG.game_data_dirs):
            colors_path = game_data_dir / "flags/colors.txt"
            if colors_path.exists():
                self.map_colors = self._parse_map_colors(colors_path)
                break

        with datamodel.get_db_session(game_id) as session:
            for c in session.query(datamodel.Country).order_by("country_id_in_game"):
                # avoid grayscale colors if possible; they can be hard to distinguish
                color = (
                    c.secondary_color
                    if self._is_grayscale_color(c.primary_color)
                    and not self._is_grayscale_color(c.secondary_color)
                    else c.primary_color
                )
                # try to avoid duplicate colors
                # don't bother for non-default-or-fallen-empire countries, so that the "real" countries are more likely to get their color
                rgb = self._get_rgb(color, avoid_used=c.is_real_country())
                self.country_id_to_primary_color[c.country_id_in_game] = rgb

    def _get_rgb(self, key: str, avoid_used: bool):
        r, g, b = self.map_colors.get(key, (0, 0, 0))
        h, s, v = colorsys.rgb_to_hsv(r / 255.0, g / 255.0, b / 255.0)
        v = min(v, _MAX_V)
        v = max(v, _MIN_V)
        if avoid_used:
            for shift in itertools.chain([0.0], *((dv, -dv) for dv in _V_SHIFTS)):
                v_shifted = v + shift
                if (
                    v_shifted >= _MIN_V
                    and v_shifted <= _MAX_V
                    and self._round_hsv(h, s, v_shifted) not in self._used_hsv
                ):
                    v = v_shifted
                    break
            self._used_hsv.add(self._round_hsv(h, s, v))
        return tuple(int(v * 255) for v in colorsys.hsv_to_rgb(h, s, v))

    @staticmethod
    def _round_hsv(h: float, s: float, v: float):
        return round(h, 1), round(s, 1), round(v, 1)

    def _is_grayscale_color(self, key: str):
        r, g, b = self.map_colors.get(key, (0, 0, 0))
        _, s, _ = colorsys.rgb_to_hsv(r / 255.0, g / 255.0, b / 255.0)
        return s < _GRAYSCALE_S

    def has_color_for_country(self, country_id_in_game: int):
        return country_id_in_game in self.country_id_to_primary_color

    def get_color_by_country(self, country_id_in_game: int):
        return self.country_id_to_primary_color[country_id_in_game]

    @staticmethod
    def _parse_map_colors(path: pathlib.Path):
        with open(path, "r") as f:
            prepared_str = re.sub(r"#[^\n]*", "", f.read())  # strip out comments
            data = rust_parser.parse_save_from_string(prepared_str)

            colors = data.get("colors", {})
            map_colors = {}
            for key in colors:
                space, v1, v2, v3 = colors[key]["map"]
                if space == "rgb":
                    map_colors[key] = (int(v1), int(v2), int(v3))
                elif space == "hsv":
                    rgb = tuple(int(v * 255) for v in colorsys.hsv_to_rgb(v1, v2, v3))
                    map_colors[key] = rgb
                else:
                    raise RuntimeError(f"Unexpected color space: {space}")
            return map_colors
