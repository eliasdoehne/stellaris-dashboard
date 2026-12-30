import colorsys
import dataclasses
import enum
import itertools
import logging
import pathlib
import random
import re
from typing import Any, Dict, Iterable, List, Set, Tuple, Union

from stellarisdashboard import config, datamodel, game_info, serving_cache
from stellarisdashboard.i18n import gettext as _, N_
from stellarisdashboard.visibility import CONTACT, ECONOMY, EMPIRE_SIZE, FLEETS, INCOME, INTEL, MILITARY, TECHNOLOGY

logger = logging.getLogger(__name__)

_COUNTRY_COLORS = serving_cache.GameCache(16)  # (game ID, install path) -> CountryColors

COLOR_PHYSICS = (62, 142, 214)
COLOR_SOCIETY = (72, 170, 104)
COLOR_ENGINEERING = (217, 154, 43)


@enum.unique
class PlotStyle(enum.Enum):
    """Defines the kind of visualization associated with a given PlotSpecification (defined below)"""

    line = 0
    stacked = 1
    budget = 2


@dataclasses.dataclass(frozen=True)
class CountryMetric:
    """A plot with one trace per country, for the countries whose information (see visibility.py)
    is visible to the player. The value is a SQL expression on the country data row "cd"."""

    sql: str
    information: str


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


def get_color_vals(
    game_id: str, key: Union[str, int], range_min: float = 0.1, range_max: float = 1.0
) -> Tuple[float, float, float]:
    """Generate RGB values for the given identifier. An int identifies a country by its
    in-game ID (names are not unique, e.g. an Astral Planes mirrored empire shares its original's name).
    Some special string values (tech categories) have hardcoded colors to roughly match the game's look and feel.

    For unknown identifiers, a random color is generated, with the key being applied as a seed to
    the random number generator. This makes colors consistent across figures and executions.
    """
    country_colors = _COUNTRY_COLORS.get_or_build(
        (game_id, config.CONFIG.stellaris_install_path), lambda: CountryColors.of_game(game_id)
    )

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


def _per_country(plot_id: str, title: str, sql: str, information: str, **kwargs) -> PlotSpecification:
    return PlotSpecification(plot_id, title, CountryMetric(sql, information), PlotStyle.line, **kwargs)


def _total(plot_id: str, title: str, limit: str, column: str) -> PlotSpecification:
    """The sum of the budget items above (limit "MAX") or below ("MIN") zero, per country."""
    sql = f"(SELECT SUM({limit}(0, {column})) FROM budget_item WHERE country_data_id = cd.country_data_id)"
    return _per_country(plot_id, title, sql, INCOME)


def _budget(plot_id: str, title: str, column: str) -> PlotSpecification:
    return PlotSpecification(plot_id, title, BudgetByItem(column), PlotStyle.budget)


def _pop_shares(plot_id: str, title: str, table: str, column: str) -> PlotSpecification:
    return PlotSpecification(plot_id, title, PopStatsPlot(table, column, zero_default=True), PlotStyle.stacked)


def _pop_stats(plot_id: str, title: str, table: str, column: str) -> PlotSpecification:
    return PlotSpecification(plot_id, title, PopStatsPlot(table, column), PlotStyle.line)


# All graphs except those of the market, by the ID used in the tab layout of the settings.
PLOT_SPECIFICATIONS = {
    "planet_count_graph": _per_country("planet-count", N_("Owned Planets"), "cd.owned_planets", ECONOMY),
    "system_count_graph": _per_country(
        "system-count", N_("Controlled Systems"), "cd.controlled_systems", CONTACT
    ),
    "net_energy_income_graph": _per_country(
        "net-energy-income", N_("Net Energy Income"), "cd.net_energy", INCOME
    ),
    "net_mineral_income_graph": _per_country(
        "net-mineral-income", N_("Net Mineral Income"), "cd.net_minerals", INCOME
    ),
    "net_alloys_income_graph": _per_country(
        "net-alloys-income", N_("Net Alloys Income"), "cd.net_alloys", INCOME
    ),
    "net_consumer_goods_income_graph": _per_country(
        "net-consumer-goods-income", N_("Net Consumer Goods Income"), "cd.net_consumer_goods", INCOME
    ),
    "net_trade_income_graph": _per_country("net-trade-income", N_("Net Trade Income"), "cd.net_trade", INCOME),
    "net_food_income_graph": _per_country("net-food-income", N_("Net Food Income"), "cd.net_food", INCOME),
    "net_biomass_income_graph": _per_country(
        "net-biomass-income", N_("Net Biomass Income"), "cd.net_biomass", INCOME
    ),
    "total_energy_income_graph": _total("total-energy-income", N_("Total Energy Income"), "MAX", "net_energy"),
    "total_mineral_income_graph": _total(
        "total-mineral-income", N_("Total Mineral Income"), "MAX", "net_minerals"
    ),
    "total_alloys_income_graph": _total("total-alloys-income", N_("Total Alloys Income"), "MAX", "net_alloys"),
    "total_consumer_goods_income_graph": _total(
        "total-consumer-goods-income", N_("Total Consumer Goods Income"), "MAX", "net_consumer_goods"
    ),
    "total_food_income_graph": _total("total-food-income", N_("Total Food Income"), "MAX", "net_food"),
    "total_energy_expense_graph": _total("total-energy-expense", N_("Total Energy Expenses"), "MIN", "net_energy"),
    "total_mineral_expense_graph": _total(
        "total-mineral-expense", N_("Total Mineral Expenses"), "MIN", "net_minerals"
    ),
    "total_alloys_expense_graph": _total("total-alloys-expense", N_("Total Alloys Expenses"), "MIN", "net_alloys"),
    "total_consumer_goods_expense_graph": _total(
        "total-consumer-goods-expense", N_("Total Consumer Goods Expenses"), "MIN", "net_consumer_goods"
    ),
    "total_food_expense_graph": _total("total-food-expense", N_("Total Food Expenses"), "MIN", "net_food"),
    "empire_size_graph": _per_country("empire-size", N_("Empire Size"), "cd.empire_size", EMPIRE_SIZE),
    "energy_budget": _budget("empire-energy-budget", N_("Energy Budget"), "net_energy"),
    "mineral_budget": _budget("empire-mineral-budget", N_("Mineral Budget"), "net_minerals"),
    "consumer_goods_budget": _budget(
        "empire-consumer-goods-budget", N_("Consumer Goods Budget"), "net_consumer_goods"
    ),
    "alloys_budget": _budget("empire-alloys-budget", N_("Alloys Budget"), "net_alloys"),
    "trade_budget": _budget("empire-trade-budget", N_("Trade Budget"), "net_trade"),
    # Translators: title of the budget graph of a resource, use the name of the resource in the game
    "food_budget": _budget("empire-food-budget", N_("Food"), "net_food"),
    # Translators: title of the budget graph of a resource, use the name of the resource in the game
    "influence_budget": _budget("empire-influence-budget", N_("Influence"), "net_influence"),
    # Translators: title of the budget graph of a resource, use the name of the resource in the game
    "unity_budget": _budget("empire-unity-budget", N_("Unity"), "net_unity"),
    # Translators: title of the budget graph of a resource, use the name of the resource in the game
    "volatile_motes_budget": _budget("empire-volatile-motes-budget", N_("Volatile Motes"), "net_volatile_motes"),
    # Translators: title of the budget graph of a resource, use the name of the resource in the game
    "exotic_gases_budget": _budget("empire-exotic-gas-budget", N_("Exotic Gases"), "net_exotic_gases"),
    # Translators: title of the budget graph of a resource, use the name of the resource in the game
    "rare_crystals_budget": _budget("empire-rare-crystals-budget", N_("Rare Crystals"), "net_rare_crystals"),
    # Translators: title of the budget graph of a resource, use the name of the resource in the game
    "living_metal_budget": _budget("empire-living-metal-budget", N_("Living Metal"), "net_living_metal"),
    # Translators: title of the budget graph of a resource, use the name of the resource in the game
    "zro_budget": _budget("empire-zro-budget", N_("Zro"), "net_zro"),
    # Translators: title of the budget graph of a resource, use the name of the resource in the game
    "dark_matter_budget": _budget("empire-dark-matter-budget", N_("Dark Matter"), "net_dark_matter"),
    # Translators: title of the budget graph of a resource, use the name of the resource in the game
    "nanites_budget": _budget("empire-nanites-budget", N_("Nanites"), "net_nanites"),
    "minor_artifacts_budget": _budget(
        "empire-minor-artifacts-budget", N_("Minor Artifacts Budget"), "net_minor_artifacts"
    ),
    "astral_threads_budget": _budget(
        "empire-astral-threads-budget", N_("Astral Threads Budget"), "net_astral_threads"
    ),
    "biomass_budget": _budget("empire-biomass-budget", N_("Biomass Budget"), "net_biomass"),
    "species_distribution_graph": _pop_shares(
        "empire-species-distribution", N_("Species Demographics"), "species", "pop_count"
    ),
    "species_happiness_graph": _pop_stats(
        "empire-species-happiness", N_("Happiness by Species"), "species", "happiness"
    ),
    "species_crime_graph": _pop_stats("empire-species-crime", N_("Crime by Species"), "species", "crime"),
    "species_power_graph": _pop_stats("empire-species-power", N_("Power by Species"), "species", "power"),
    "ethos_distribution_graph": _pop_shares(
        "empire-ethos-distribution", N_("Ethos Demographics"), "ethos", "pop_count"
    ),
    "ethos_happiness_graph": _pop_stats("empire-ethos-happiness", N_("Happiness by Ethos"), "ethos", "happiness"),
    "ethos_crime_graph": _pop_stats("empire-ethos-crime", N_("Crime by Ethos"), "ethos", "crime"),
    "ethos_power_graph": _pop_stats("empire-ethos-power", N_("Power by Ethos"), "ethos", "power"),
    "strata_distribution_graph": _pop_shares(
        "empire-strata-distribution", N_("Stratum Demographics"), "stratum", "pop_count"
    ),
    "strata_happiness_graph": _pop_stats(
        "empire-strata-happiness", N_("Happiness by Stratum"), "stratum", "happiness"
    ),
    "strata_crime_graph": _pop_stats("empire-strata-crime", N_("Crime by Stratum"), "stratum", "crime"),
    "strata_power_graph": _pop_stats("empire-strata-power", N_("Power by Stratum"), "stratum", "power"),
    "job_distribution_graph": _pop_shares("empire-job-distribution", N_("Job Demographics"), "job", "pop_count"),
    "job_happiness_graph": _pop_stats("empire-job-happiness", N_("Happiness by Job"), "job", "happiness"),
    "job_crime_graph": _pop_stats("empire-job-crime", N_("Crime by Job"), "job", "crime"),
    "job_power_graph": _pop_stats("empire-job-power", N_("Power by Job"), "job", "power"),
    "faction_distribution_graph": _pop_shares(
        "empire-faction-distribution", N_("Faction Demographics"), "faction", "pop_count"
    ),
    "faction_approval_graph": _pop_stats(
        "empire-faction-approval", N_("Faction Approval"), "faction", "faction_approval"
    ),
    "faction_happiness_graph": _pop_stats(
        "empire-faction-happiness", N_("Happiness by Faction"), "faction", "happiness"
    ),
    "faction_support_graph": _pop_shares("empire-faction-support", N_("Faction Support"), "faction", "support"),
    "faction_crime_graph": _pop_stats("empire-faction-crime", N_("Crime by Faction"), "faction", "crime"),
    "faction_power_graph": _pop_stats("empire-faction-power", N_("Power by Faction"), "faction", "power"),
    "planet_pop_distribution_graph": _pop_shares(
        "empire-planet-pop-distribution", N_("Population by Planet"), "planet", "pop_count"
    ),
    "planet_stability_graph": _pop_stats(
        "empire-planet-stability", N_("Stability by Planet"), "planet", "stability"
    ),
    "planet_happiness_graph": _pop_stats(
        "empire-planet-happiness", N_("Happiness by Planet"), "planet", "happiness"
    ),
    "planet_amenities_graph": _pop_stats(
        "empire-planet-amenities", N_("Free Amenities by Planet"), "planet", "free_amenities"
    ),
    "planet_housing_graph": _pop_stats(
        "empire-planet-housing", N_("Free Housing by Planet"), "planet", "free_housing"
    ),
    "planet_crime_graph": _pop_stats("empire-planet-crime", N_("Crime by Planet"), "planet", "crime"),
    "planet_power_graph": _pop_stats("empire-planet-power", N_("Power by Planet"), "planet", "power"),
    "technology_progress_graph": _per_country(
        "tech-count", N_("Researched Technologies"), "cd.tech_count", TECHNOLOGY
    ),
    "research_output_graph": _per_country(
        "empire-research-output-comparison", N_("Total Research Output"), "(cd.net_physics_research + cd.net_society_research + cd.net_engineering_research)", INCOME
    ),
    "research_output_by_category_graph": PlotSpecification(
        "empire-research-output", N_("Research Output"), ScienceByField(), PlotStyle.stacked
    ),
    "fleet_size_graph": _per_country("fleet-size", N_("Fleet Size"), "cd.fleet_size", FLEETS),
    "military_power_graph": _per_country("military-power", N_("Military Strength"), "cd.military_power", MILITARY),
    "fleet_composition_graph": PlotSpecification(
        "empire-fleet-composition", N_("Fleet Composition"), FleetComposition(), PlotStyle.stacked
    ),
    "intel_graph": _per_country("intel", N_("Intel on Other Empires"), "cd.intel", INTEL),
    # Translators: title of a graph: how far the player's spy networks have infiltrated other empires
    "infiltration_graph": _per_country("infiltration", N_("Infiltration of Other Empires"), "cd.infiltration", INTEL),
    "victory_rank_graph": _per_country(
        "victory-rank", N_("Victory Rank"), "cd.victory_rank", CONTACT, y_axis_reversed=True
    ),
    "victory_score_graph": _per_country("victory-score", N_("Victory Score"), "cd.victory_score", CONTACT),
    "victory_economy_score_graph": _per_country(
        "victory-economy-score", N_("Victory Economic Score"), "cd.economy_power", ECONOMY
    ),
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


_MIN_V = 0.4
_MAX_V = 1.0
_V_SHIFTS = [
    0.2,
    0.4,
    0.6,
]
_GRAYSCALE_S = 0.2


# flags/colors.txt: colors = { red = { flag = rgb { 1 2 3 } map = hsv { 0.1 0.2 0.3 } ... } ... }
_COLOR_SWATCH = re.compile(r"(\w+)\s*=\s*\{((?:[^{}]|\{[^{}]*\})*)\}")
_MAP_COLOR = re.compile(r"\bmap\s*=\s*(?P<space>rgb|hsv)\s*\{(?P<values>[^}]*)\}")


class CountryColors:
    def __init__(self):
        self.map_colors: Dict[str, tuple] = {}
        self.country_id_to_primary_color: Dict[int, tuple] = {}
        self._used_hsv = set()

    @classmethod
    def of_game(cls, game_id: str) -> "CountryColors":
        colors = cls()
        colors.load(game_id)
        return colors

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
        text = re.sub(r"#[^\n]*", "", path.read_text())
        map_colors = {}
        for key, swatch in _COLOR_SWATCH.findall(text.partition("{")[2]):
            color = _MAP_COLOR.search(swatch)
            if color is None:
                continue
            values = [float(v) for v in color["values"].split()]
            if color["space"] == "hsv":
                values = [v * 255 for v in colorsys.hsv_to_rgb(*values)]
            map_colors[key] = tuple(int(v) for v in values)
        return map_colors
