"""What the player may see: the rules that hide what they have not discovered in the game.

The rules are functions of plain values, so that they work on the columns of a query as well as on objects.
`show_everything` is always datamodel.effective_show_everything(): the setting, or a pure observer game.

What the player sees of another empire depends on their intel on it, as in the game: the importer stores the level per
category and date (country_data), and REQUIRED_INTEL says what each piece of information needs. Information that the
game shows at no level (e.g. budgets) stays hidden. Treaties can reveal a few more things in the game than the level
of a category says; that is left out, because they also raise the intel.

Where a page applies a rule in another way than the others, it says so in a comment with the words
"visibility differs". Whether the player knows of an event is decided by the importer, when it happens
(historical_event.event_is_known_to_player), with the same levels: see importer/disclosure.rs.
"""
import functools
from typing import Iterable

from stellarisdashboard import game_info

# The levels of intel
NONE, LOW, MEDIUM, HIGH, FULL = range(5)
INTEL_CATEGORIES = ("government", "diplomacy", "economy", "technology", "military")
# The intel from which on a category is Low, Medium and High, as in importer/disclosure.rs. From 99 on, all are Full.
_THRESHOLDS = dict(zip(INTEL_CATEGORIES, ((10, 40, 70), (20, 50, 80), (30, 60, 90), (30, 60, 90), (30, 60, 90))))

# Pieces of information about a country
CONTACT = "contact"  # rank and score, systems, form of government, ruler
ORIGIN = "origin"
EMPIRE_SIZE = "empire size"
RIVALRIES = "rivalries"  # and federations
PACTS = "pacts"
ECONOMY = "economy"  # economic power, number of planets
COLONY_DETAILS = "colony details"  # pops, districts, buildings
TECHNOLOGY = "technology"  # number of technologies
MILITARY = "military"  # military strength
FLEETS = "fleets"  # number and size of ships
INCOME = "income"
INTEL = "intel"  # the intel itself, and what the player's spies do in the country

# information -> (category, level) of the intel that reveals it. No level reveals INCOME: the game only shows it for
# subjects.
REQUIRED_INTEL = {
    CONTACT: ("government", LOW),
    ORIGIN: ("government", MEDIUM),
    EMPIRE_SIZE: ("government", HIGH),
    RIVALRIES: ("diplomacy", LOW),
    PACTS: ("diplomacy", MEDIUM),
    ECONOMY: ("economy", LOW),
    COLONY_DETAILS: ("economy", HIGH),
    TECHNOLOGY: ("technology", LOW),
    MILITARY: ("military", LOW),
    FLEETS: ("military", MEDIUM),
}
EVERYTHING = frozenset({*REQUIRED_INTEL, INCOME, INTEL})

# The columns of country_data that revealed() takes, in this order
INTEL_COLUMNS = (*(f"{category}_intel" for category in INTEL_CATEGORIES), "is_subject_of_player")


# ---- countries


def is_hidden_country(is_player, is_other_player, first_contact_date, show_everything, hide_other_players) -> bool:
    """Whether the player is not to know of the country: they have not met it, or another player has it."""
    if is_other_player and hide_other_players:
        return True
    return not (is_player or first_contact_date is not None or show_everything)


def is_unknown_empire(is_real, is_player, first_contact_date, show_everything) -> bool:
    """Whether the name of the country is not to be shown. Crises and creatures are named in the game without contact."""
    return bool(is_real) and not (is_player or first_contact_date is not None or show_everything)


def is_listed_type(country_type: str, show_all_country_types) -> bool:
    """Whether the lists of empires (Codex, overview, search) have countries of the type."""
    return bool(show_all_country_types) or country_type in game_info.real_country_types()


def is_plotted_type(country_type: str, show_all_country_types) -> bool:
    """Whether the graphs that compare countries have a line for countries of the type."""
    # these are so strong, or so deep in debt, that the other lines of a graph would be flat
    out_of_scale = ("fallen_empire", "awakened_fallen_empire", "awakened_marauders")
    return is_listed_type(country_type, show_all_country_types) and (
        bool(show_all_country_types) or country_type not in out_of_scale
    )


def is_ledger_type(country_type: str, show_all_country_types) -> bool:
    """Whether the ledger has the events of countries of the type."""
    return is_listed_type(country_type, show_all_country_types) or country_type in game_info.crisis_country_types()


def is_hidden_war(is_hidden_participant: Iterable[bool]) -> bool:
    """Whether only hidden countries fight the war, given whether each participant is hidden."""
    participants = list(is_hidden_participant)
    return bool(participants) and all(participants)


# ---- the data of a country


def is_fully_visible(is_player, is_hidden, show_everything) -> bool:
    """Whether the player sees all data of a country, whatever their intel on it."""
    return bool(is_player or (show_everything and not is_hidden))


def can_choose_perspective(has_player, show_everything) -> bool:
    """Whether the graphs can show the details of any empire, like its budget, instead of only the player's."""
    return bool(show_everything or not has_player)


def level_without_reports(category: str, intel: float) -> int:
    """The level of a category that follows from the intel alone."""
    return FULL if intel >= 99 else sum(intel >= threshold for threshold in _THRESHOLDS[category])


@functools.lru_cache(maxsize=None)  # called for every row of country_data, with few distinct levels
def revealed(government: int, diplomacy: int, economy: int, technology: int, military: int, is_subject) -> frozenset:
    """The information that these levels of intel on a country reveal, at one date."""
    levels = dict(zip(INTEL_CATEGORIES, (government, diplomacy, economy, technology, military)))
    result = {information for information, (category, level) in REQUIRED_INTEL.items() if levels[category] >= level}
    result.add(INTEL)
    if is_subject:
        result.add(INCOME)
    return frozenset(result)
