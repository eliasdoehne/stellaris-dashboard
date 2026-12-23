"""What the player may see: the rules that hide what they have not discovered in the game.

The rules are functions of plain values, so that they work on the columns of a query as well as on objects.
`show_everything` is always datamodel.effective_show_everything(): the setting, or a pure observer game.

Where a page applies a rule in another way than the others, it says so in a comment with the words
"visibility differs". Whether the player knows of an event is decided by the importer, when it happens
(historical_event.event_is_known_to_player).
"""
import functools
from typing import Iterable, Optional

from stellarisdashboard import game_info

# The categories of information about a country
GEOGRAPHY = "geography"
TECHNOLOGY = "technology"
ECONOMY = "economy"
DEMOGRAPHICS = "demographics"
MILITARY = "military"
ALL_CATEGORIES = frozenset({GEOGRAPHY, TECHNOLOGY, ECONOMY, DEMOGRAPHICS, MILITARY})

# The attitudes towards the player that reveal a category. The importer has its own copy of the
# first three (clausewitz_json.rs), which decides whether the player knows of an event.
_MILITARY_ATTITUDES = frozenset({"friendly", "loyal", "disloyal", "overlord", "is_player"})
_TECHNOLOGY_ATTITUDES = _MILITARY_ATTITUDES | {"protective"}
_ECONOMY_ATTITUDES = _TECHNOLOGY_ATTITUDES | {"cordial", "receptive"}
_DEMOGRAPHICS_ATTITUDES = _ECONOMY_ATTITUDES | {"neutral", "wary"}

# The columns of country_data that revealed_categories() takes, in this order
RELATION_COLUMNS = (
    "attitude_towards_player",
    "has_research_agreement_with_player",
    "has_sensor_link_with_player",
    "has_migration_treaty_with_player",
    "has_defensive_pact_with_player",
    "has_federation_with_player",
)


# ---- countries


def is_hidden_country(is_player, is_other_player, first_contact_date, show_everything, hide_other_players) -> bool:
    """Whether the player is not to know of the country: they have not met it, or another player has it."""
    if is_other_player and hide_other_players:
        return True
    return not (is_player or first_contact_date is not None or show_everything)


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
    """Whether the player sees all categories of a country, whatever its relation to them."""
    return bool(is_player or (show_everything and not is_hidden))


def can_choose_perspective(has_player, show_everything) -> bool:
    """Whether the graphs can show the details of any empire, like its budget, instead of only the player's."""
    return bool(show_everything or not has_player)


@functools.lru_cache(maxsize=None)  # called for every row of country_data, with few distinct relations
def revealed_categories(
    attitude: Optional[str], research_agreement, sensor_link, migration_treaty, defensive_pact, federation
) -> frozenset:
    """The categories that the relation of a country to the player reveals, at one date."""
    is_revealed = {
        GEOGRAPHY: attitude is not None and attitude != "unknown",
        TECHNOLOGY: attitude in _TECHNOLOGY_ATTITUDES or research_agreement,
        ECONOMY: attitude in _ECONOMY_ATTITUDES or sensor_link,
        DEMOGRAPHICS: attitude in _DEMOGRAPHICS_ATTITUDES or sensor_link or migration_treaty,
        MILITARY: attitude in _MILITARY_ATTITUDES or sensor_link or defensive_pact or federation,
    }
    return frozenset(category for category, revealed in is_revealed.items() if revealed)
