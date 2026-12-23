import json
import pathlib

import pytest

from stellarisdashboard import config, datamodel, game_info
from stellarisdashboard.dashboard_app import graph_data, history_ledger


def _clear_caches():
    game_info.lookup_id_name.cache_clear()
    game_info.lookup_anomaly_category.cache_clear()
    game_info.lookup_faction_type.cache_clear()
    game_info.render_name_or_prettify.cache_clear()
    game_info.render_name.cache_clear()


@pytest.fixture
def fixture_renderer():
    """Use the localisation test files as the global renderer for the duration of a test."""
    files = list(
        (pathlib.Path(__file__).parent / "localization_test_files/english").glob(
            "*.yml"
        )
    )
    renderer = game_info.NameRenderer(files)
    renderer.load_name_mapping()
    game_info.global_renderer = renderer
    _clear_caches()
    yield renderer
    game_info.global_renderer = None
    _clear_caches()


def test_building_found_in_localisation(fixture_renderer):
    assert (
        game_info.lookup_id_name("building_research_lab_1", "building")
        == "Research Lab"
    )


def test_building_falls_back_to_prettified_id(fixture_renderer):
    assert (
        game_info.lookup_id_name("building_unknown_thing_2", "building")
        == "Unknown Thing 2"
    )


def test_district_found_in_localisation(fixture_renderer):
    assert game_info.lookup_id_name("district_city", "district") == "City District"


def test_district_falls_back_to_prettified_id(fixture_renderer):
    assert game_info.lookup_id_name("district_unknown_hab", "district") == "Unknown Hab"


@pytest.mark.parametrize(
    "faction_name, expected",
    [
        ({"key": "secret_society_test_faction"}, "Order of the Test"),
        ("secret_society_test_faction", "Order of the Test"),
        ({"key": "secret_society_missing_faction"}, "Secret Society Missing Faction"),
        ("secret_society_missing_faction", "Secret Society Missing Faction"),
        # free text and literal names are left to the regular rendering
        ({"key": "Unnamed faction"}, "Unnamed faction"),
        ({"key": "Some_Literal_Name", "literal": "yes"}, "Some_Literal_Name"),
    ],
)
def test_faction_name(fixture_renderer, faction_name, expected):
    assert game_info.render_name_or_prettify(json.dumps(faction_name)) == expected


@pytest.mark.parametrize(
    "faction_type, expected",
    [
        ("imperialist", "Imperialist Faction"),
        # secret societies append their ethic to the type, but not to the loc key
        ("the_masquerade_xenophile", "The Masquerade"),
    ],
)
def test_faction_type(fixture_renderer, faction_type, expected):
    assert game_info.lookup_faction_type(faction_type) == expected


def test_stored_name_template_passed_as_key(fixture_renderer):
    fixture_renderer.name_mapping["NAME_Two"] = "$world$ II"
    name = {"key": "NAME_Two", "variables": [{"key": "world", "value": {"key": "St. Elmo", "literal": "yes"}}]}
    assert game_info.lookup_key(json.dumps(name)) == "St. Elmo II"


def test_country_name_without_localisation_is_prettified(fixture_renderer):
    assert game_info.render_name_or_prettify('{"key": "NAME_dead_leader_country"}') == "Dead Leader Country"


@pytest.mark.parametrize(
    "object_id, expected",
    [
        ("in_progress", "In Progress"),
        ("war_in_heaven", "War in Heaven"),
        ("communications", "Communications"),
    ],
)
def test_convert_id_to_name(object_id, expected):
    assert game_info.convert_id_to_name(object_id) == expected


def test_war_goal_uses_the_game_name(fixture_renderer):
    fixture_renderer.name_mapping["war_goal_wg_conquest"] = "Conquer"
    assert datamodel.WarParticipant(war_goal="wg_conquest").get_war_goal() == "Conquer"
    assert datamodel.WarParticipant(war_goal="wg_new_goal").get_war_goal() == "New Goal"


def test_planet_modifier_uses_the_game_name(fixture_renderer):
    fixture_renderer.name_mapping["mineral_poor"] = "Poor Quality Minerals"
    description = datamodel.SharedDescription(text="pm_mineral_poor")
    assert datamodel.PlanetModifier(db_description=description).name == "Poor Quality Minerals"


def test_country_type_uses_the_game_name(fixture_renderer):
    fixture_renderer.name_mapping["awakened_fallen_empire"] = "Awakened Empire"
    assert datamodel.Country(country_type="awakened_fallen_empire").rendered_type == "Awakened Empire"
    assert datamodel.Country(country_type="default").rendered_type == "Empire"
    assert datamodel.Country(country_type="drone_faction").rendered_type == "Drone Faction"


def test_reform_uses_the_game_names(fixture_renderer):
    fixture_renderer.name_mapping.update(
        gov_machine_empire="Artificial Intelligence Network", civic_test_civic="Test Civic Name", auth_test="Test Rule"
    )
    old = datamodel.Government(gov_type="gov_machine_empire", authority="auth_old")
    new = datamodel.Government(gov_type="gov_other_type", authority="auth_test", civic_1="civic_test_civic")
    assert new.get_reform_description_lines(old) == [
        'Type changed from "Artificial Intelligence Network" to "Other Type".',
        "Authority changed from Old to Test Rule.",
        "Adopted civics Test Civic Name.",
    ]


def test_ethic_found_in_localisation(fixture_renderer):
    assert game_info.lookup_id_name("ethic_xenophile", "ethic") == "Xenophile"


def test_ethic_without_localisation_falls_back_to_prettified_id(fixture_renderer):
    assert game_info.lookup_id_name("ethic_no_ethos", "ethic") == "No Ethos"


@pytest.mark.parametrize(
    "job_id, expected",
    [
        ("miner", "Miner"),
        ("fe_guardian_bot", "Guardian"),
        ("unknown_job", "Unknown Job"),
    ],
)
def test_job_label(fixture_renderer, job_id, expected):
    assert game_info.lookup_id_name(job_id, loc_prefix="job_") == expected


@pytest.mark.parametrize(
    "stratum_id, expected",
    [
        ("worker", "Worker"),
        # pop_cat_ takes precedence over the bare ruler key
        ("ruler", "Elite"),
        ("unknown_stratum", "Unknown Stratum"),
    ],
)
def test_stratum_label(fixture_renderer, stratum_id, expected):
    assert game_info.lookup_id_name(stratum_id, loc_prefix="pop_cat_") == expected


@pytest.mark.parametrize(
    "category, expected",
    [
        ("STORMS_ANOM_TRAVELLERS", "Aftermath Distress Signal"),
        ("AIANOM_LUMP", "Orbital Debris"),
        # the _CAT value references another key
        ("AIANOM_RESEARCHDEPO", "Mining Deposit"),
        ("unknown_thing_category", "Unknown Thing"),
    ],
)
def test_anomaly_category(fixture_renderer, category, expected):
    assert game_info.lookup_anomaly_category(category) == expected


@pytest.mark.parametrize(
    "text, expected",
    [
        ("test_rift|test_rift.2", "Siege on Paradise: Rift Anomaly"),
        # a step titled like the rift itself is not repeated
        ("test_rift|test_rift.1", "Siege on Paradise"),
        ("test_rift|", "Siege on Paradise"),
    ],
)
def test_astral_rift_description(fixture_renderer, text, expected):
    assert datamodel.render_astral_rift_description(text) == expected


def test_astral_rift_description_has_no_double_quotes(fixture_renderer):
    fixture_renderer.name_mapping["astral_rift.1.name"] = 'Impossible "Glass"'
    assert datamodel.render_astral_rift_description("corridors|astral_rift.1") == "Corridors: Impossible 'Glass'"


def test_difficulty(fixture_renderer):
    fixture_renderer.name_mapping.update(DIFFICULTY_CADET="Kadett", admiral="Leader class", DIFFICULTY_ADMIRAL="Admiral")
    names = {key: datamodel.Game(db_difficulty=key).difficulty for key in ("cadet", "admiral", "from_a_mod")}
    assert names == {"cadet": "Kadett", "admiral": "Admiral", "from_a_mod": "from_a_mod"}


def test_icons_are_replaced_by_the_name_of_the_game(fixture_renderer):
    fixture_renderer.name_mapping.update(
        energy="$concept_energy$", concept_energy="Energie-Credits", concept_trade="Handel", sr_dark_matter="Dunkle Materie"
    )
    text = "§G£energy£ +2§!, £trade_value£ +1, £sr_dark_matter£ +1, £from_a_mod£ +1"
    assert fixture_renderer.strip_markup(text) == "Energie-Credits +2, Handel +1, Dunkle Materie +1, From A Mod +1"


def test_country_types_with_another_key(fixture_renderer):
    fixture_renderer.name_mapping["voidworms_plural"] = "Leerenwürmer"
    types = ("voidworms", "enclave", "guardian_sphere", "primal_mind")
    names = [datamodel.Country(country_type=t).rendered_type for t in types]
    assert names == ["Leerenwürmer", "Enclave", "Guardian", "Primal Mind"]


def test_planet_modifier_with_another_key(fixture_renderer):
    fixture_renderer.name_mapping["lush_planet"] = "Üppig"
    description = datamodel.SharedDescription(text="pm_lush")
    assert datamodel.PlanetModifier(db_description=description).name == "Üppig"


def test_details_of_leaders_and_governments(fixture_renderer):
    fixture_renderer.name_mapping.update(female="Weiblich", OTHER="Andere", personality_hegemonic="Hegemonial")
    assert [history_ledger.gender_label(g) for g in ("female", "other")] == ["Weiblich", "Andere"]
    keys = [("unknown_personality", "personality_"), ("hegemonic", "personality_"), ("other", "")]
    assert [history_ledger._known_or_unknown(*k) for k in keys] == ["Unknown", "Hegemonial", "Unknown"]


def test_legend_of_pops_without_faction_or_ethos(fixture_renderer, monkeypatch):
    monkeypatch.setattr(config.CONFIG, "stellaris_language", "l_german")
    faction, ethos = (graph_data._pop_stats_label_function(table) for table in ("faction", "ethos"))
    assert [faction("No faction (enslaved)"), faction("Some Faction")] == ["Keine Fraktion (versklavt)", "Some Faction"]
    assert [ethos("ethic_no_ethos"), ethos("ethic_xenophile")] == ["Kein Ethos", "Xenophile"]
