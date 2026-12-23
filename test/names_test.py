import dataclasses
import pathlib

import pytest

from stellarisdashboard import config, game_info


@dataclasses.dataclass
class NameTestcase:
    name_dict: dict
    expected: str = ""
    description: str = "test"


@pytest.mark.skip_github_actions  # requires game localization files to run
@pytest.mark.parametrize(
    "test_case",
    [
        NameTestcase(
            dict(
                key="EMPIRE_DESIGN_humans2",
                variables=[],
            ),
            expected="Commonwealth of Man",
            description="empire, built-in",
        ),
        NameTestcase(
            {"key": "civic_selective_kinship"},
            expected="Selective Kinship",
            description="yml line without number",
        ),
        NameTestcase(
            dict(
                key="EMPIRE_DESIGN_humans2",
                literal="yes",
                variables=[],
            ),
            expected="EMPIRE_DESIGN_humans2",
            description="empire, literal overrides builtin",
        ),
        NameTestcase(
            dict(
                key="format.gen_olig.1",
                variables=[
                    {"key": "generic_oli_desc", "value": {"key": "Sovereign"}},
                    {"key": "generic_states", "value": {"key": "Realms"}},
                    {"key": "This.GetSpeciesName", "value": {"key": "SPEC_Klenn"}},
                ],
            ),
            expected="Sovereign Klenn Realms",
            description="empire, template with variables",
        ),
        NameTestcase(
            dict(
                key="format.imp_spi.2",
                variables=[
                    {"key": "imperial_spi", "value": {"key": "Kingdom"}},
                    {
                        "key": "This.Capital.GetName",
                        "value": {"key": "SPEC_Hythean_planet"},
                    },
                ],
            ),
            expected="Kingdom of Hythea",
            description="empire, template with variables",
        ),
        NameTestcase(
            dict(
                key="format.gen_imp.1",
                variables=[
                    {"key": "generic_aut_desc", "value": {"key": "Combined"}},
                    {"key": "generic_states", "value": {"key": "Suns"}},
                    {"key": "This.GetSpeciesName", "value": {"key": "SPEC_Mollarnock"}},
                ],
            ),
            expected="Combined Mollarnock Suns",
            description="empire, template with variables",
        ),
        NameTestcase(
            dict(
                key="EMPIRE_DESIGN_yondar",
                variables=[],
            ),
            expected="Kingdom of Yondarim",
            description="empire, built-in",
        ),
        NameTestcase(
            dict(
                key="Commonwealth of Custom Name",
                variables=[],
                literal="yes",
            ),
            expected="Commonwealth of Custom Name",
            description="empire, custom",
        ),
        NameTestcase(
            {
                # "$PREFIX$ $NAME$"
                "key": "PREFIX_NAME_FORMAT",
                "variables": [
                    {"key": "NAME", "value": {"key": "ART2_SHIP_Rit-Kwyr"}},
                    {
                        "key": "PREFIX",
                        "value": {
                            # "[This.GetSpeciesName] <trade_league>"
                            "key": "format.trade_league.1",
                            "variables": [
                                {
                                    "key": "trade_league",
                                    "value": {"key": "Trading_Consortium"},
                                },
                                {
                                    "key": "This.GetSpeciesName",
                                    "value": {"key": "SPEC_Qiramulan"},
                                },
                            ],
                        },
                    },
                ],
            },
            expected="Qiramulan Trading Consortium Rit-Kwyr",
            description="fleet, in-game science fleet",
        ),
        NameTestcase(
            {
                "key": "%LEADER_2%",
                "variables": [
                    {"key": "1", "value": {"key": "MAM4_CHR_Tibb"}},
                    {"key": "2", "value": {"key": "MAM4_CHR_daughterofNagg"}},
                ],
            },
            expected="Tibb, daughter of Nagg",
            description="LEADER_2",
        ),
        NameTestcase(
            {
                "key": "%SEQ%",
                "variables": [
                    {"key": "fmt", "value": {"key": "MAM4_STARORDER"}},
                    {"key": "num", "value": {"key": "73"}},
                ],
            },
            expected="73rd Star Order",
            description="SEQ",
        ),
        NameTestcase(
            {
                "key": "%ADJ%",
                "variables": [
                    {
                        "key": "1",
                        "value": {
                            "key": "Democratic",
                            "variables": [
                                {
                                    "key": "1",
                                    "value": {
                                        "key": "%ADJECTIVE%",
                                        "variables": [
                                            {
                                                "key": "adjective",
                                                "value": {"key": "SPEC_Cevanti"},
                                            },
                                            {"key": "1", "value": {"key": "Assembly"}},
                                        ],
                                    },
                                }
                            ],
                        },
                    }
                ],
            },
            expected="Democratic Cevantian Assembly",
            description="nested_country_species_adjective",
        ),
        NameTestcase(
            {
                "key": "PREFIX_NAME_FORMAT",
                "variables": [
                    {"key": "NAME", "value": {"key": "PLANT2_SHIP_Perennia"}},
                    {
                        "key": "PREFIX",
                        "value": {
                            "key": "%ACRONYM%",
                            "variables": [
                                {
                                    "key": "base",
                                    "value": {
                                        "key": "%ADJECTIVE%",
                                        "variables": [
                                            {
                                                "key": "adjective",
                                                "value": {"key": "SPEC_Panaxala"},
                                            },
                                            {"key": "1", "value": {"key": "Theocracy"}},
                                        ],
                                    },
                                }
                            ],
                        },
                    },
                ],
            },
            expected="PTY Perennia",
            description="ACRONYM test",
        ),
    ],
    ids=lambda tc: tc.description,
)
@pytest.mark.skipif(not config.CONFIG.localization_files, reason="needs the localisation files of the game")
def test_name_rendering_with_game_files(test_case: NameTestcase):
    renderer = game_info.NameRenderer(config.CONFIG.localization_files)
    renderer.load_name_mapping()
    assert renderer.render_from_dict(test_case.name_dict) == test_case.expected



@pytest.mark.parametrize(
    "test_case",
    [
        NameTestcase(
            dict(
                key="HUM2_xxPUREBLOODS_ORD",
                variables=[{"key": "O", "value": {"key": "1st", "literal": "yes"}}],
            ),
            expected="1st Purebloods",
            description="army, $ interpolation",
        ),
        NameTestcase(
            dict(
                key="HUM2_KEY_DOES_NOT_EXIST",
                variables=[{"key": "O", "value": {"key": "1st", "literal": "yes"}}],
            ),
            expected="HUM2_KEY_DOES_NOT_EXIST",
            description="army, unknown returns top-level key",
        ),
        NameTestcase(
            dict(key="HUMAN1_SHIP_SpecialSymbols"),
            expected=r"Special-Symbols. ''!$%&/()",
            description="ship, two words",
        ),
        NameTestcase(
            dict(
                key="format.gen_imp.1",
                variables=[
                    {"key": "generic_aut_desc", "value": {"key": "Combined"}},
                    {"key": "generic_states", "value": {"key": "Suns"}},
                    {"key": "This.GetSpeciesName", "value": {"key": "SPEC_Mollarnock"}},
                ],
            ),
            expected="Combined Mollarnock Suns",
            description="empire, template with variables",
        ),
        NameTestcase(
            dict(
                key="format.gen_imp.1",
                variables=[
                    {"key": "generic_aut_desc", "value": {"key": "Combined"}},
                    {"key": "generic_states", "value": {"key": "Suns"}},
                    {
                        "key": "This.GetSpeciesName",
                        "value": {"key": "SPEC_DOESNOTEXIST"},
                    },
                ],
            ),
            expected="Combined SPEC_DOESNOTEXIST Suns",
            description="empire, template with variables, nested does not exist",
        ),
        NameTestcase(
            dict(
                key="%LEADER_2%",
                variables=[
                    {"key": "1", "value": {"key": "Golveso"}},
                    {"key": "2", "value": {"key": "Selvayn"}},
                ],
            ),
            expected="Golveso Selvayn",
            description="%LEADER_2% template",
        ),
        NameTestcase(
            dict(
                key="%ADJECTIVE%",
                variables=[
                    {"key": "adjective", "value": {"key": "Nexitron"}},
                    {"key": "1", "value": {"key": "Awareness"}},
                ],
            ),
            expected="Nexitron Awareness",
            description="%ADJECTIVE% template",
        ),
        NameTestcase(
            dict(
                key="%ADJECTIVE%",
                variables=[
                    {"key": "adjective", "value": {"key": "NAME_Ketling_Multitude"}},
                    {"key": "1", "value": {"key": "Nation"}},
                ],
            ),
            expected="Ketling Star Pack Nation",
            description=":1 template",
        ),
        NameTestcase(
            dict(
                key="%ADJ%",
                variables=[
                    {
                        "key": "1",
                        "value": {
                            "key": "Allied",
                            "variables": [
                                {
                                    "key": "1",
                                    "value": {
                                        "key": "%ADJECTIVE%",
                                        "variables": [
                                            {
                                                "key": "adjective",
                                                "value": {"key": "Jing"},
                                            },
                                            {"key": "1", "value": {"key": "Systems"}},
                                        ],
                                    },
                                }
                            ],
                        },
                    }
                ],
            ),
            expected="Allied Jing Systems",
            description="%ADJ% test",
        ),
        NameTestcase(
            dict(
                key="%ADJECTIVE%",
                variables=[
                    {"key": "adjective", "value": {"key": "Quetzan"}},
                    {
                        "key": "1",
                        "value": {
                            "key": "%ADJ%",
                            "variables": [
                                {
                                    "key": "1",
                                    "value": {
                                        "key": "Consolidated",
                                        "variables": [
                                            {"key": "1", "value": {"key": "Worlds"}}
                                        ],
                                    },
                                }
                            ],
                        },
                    },
                ],
            ),
            expected="Quetzan Consolidated Worlds",
            description="Nested %ADJECTIVE% and %ADJ% test",
        ),
        NameTestcase(
            dict(
                key="%LEADER_2%",
                variables=[
                    {"key": "1", "value": {"key": "HUMAN3_CHR_Aula"}},
                    {"key": "2", "value": {"key": "HUMAN3_CHR_Aufidius"}},
                ]
            ),
            expected="Aula Aufidia",
            description="Female tagged name"
        ),
        NameTestcase(
            dict(
                key="%LEADER_2%",
                variables=[
                    {"key": "1", "value": {"key": "HUMAN3_CHR_Aulus"}},
                    {"key": "2", "value": {"key": "HUMAN3_CHR_Aufidius"}},
                ]
            ),
            expected="Aulus Aufidius",
            description="Male tagged name"
        )
    ],
    ids=lambda tc: tc.description,
)
def test_name_rendering_with_test_files_english(test_case: NameTestcase):
    renderer = game_info.NameRenderer(
        list(
            (pathlib.Path(__file__).parent / "localization_test_files/english").glob(
                "*.yml"
            )
        )
    )
    renderer.load_name_mapping()
    assert renderer.render_from_dict(test_case.name_dict) == test_case.expected


@pytest.mark.parametrize("number, text", [(1, "1st"), (2, "2nd"), (3, "3rd"), (4, "4th"), (11, "11th"), (12, "12th"), (13, "13th"), (21, "21st"), (111, "111th"), (112, "112th"), (122, "122nd")])
def test_ordinal_numbers(number, text):
    assert game_info.NameRenderer([])._fmt_ord_number(number) == text


@pytest.mark.parametrize("rule, expected", [
    ("n100+10+(0-9):$C$th, n10+1:$C$st, n10+2:$C$nd, n10+3:$C$rd, def:$C$th", ["1st", "2nd", "3rd", "4th", "11th", "13th", "21st", "112th"]),
    ("def:$C$.", ["1.", "2.", "3.", "4.", "11.", "13.", "21.", "112."]),
    ("1:1ère, def:$C$ème|||masc: 1:1er, def:$C$ème", ["1ère", "2ème", "3ème", "4ème", "11ème", "13ème", "21ème", "112ème"]),
    ("def:N.ª|||masc: def:N.º", ["1.ª", "2.ª", "3.ª", "4.ª", "11.ª", "13.ª", "21.ª", "112.ª"]),
    ("def:第$C$", ["第1", "第2", "第3", "第4", "第11", "第13", "第21", "第112"]),
])
def test_ordinal_numbers_by_the_rule_of_the_game(rule, expected):
    renderer = game_info.NameRenderer([])
    renderer.name_mapping = {"ORD": rule}
    assert [renderer._fmt_ord_number(n) for n in (1, 2, 3, 4, 11, 13, 21, 112)] == expected


def test_a_pattern_for_adjectives_replaces_the_default_format():
    renderer = game_info.NameRenderer([])
    renderer.name_mapping = {"%ADJECTIVE%": "%adjective%-$1$", "Society": "Gesellschaft", "war_vs_adjectives": "$1$ - $2$ Krieg"}
    renderer.adjective_templates = {"o": "*o $1$", "i": "* $1$"}

    def adjective(noun, *variables):
        return {"key": "%ADJECTIVE%", "variables": [{"key": "adjective", "value": {"key": noun}}, *variables]}

    society = {"key": "1", "value": {"key": "Society"}}
    assert renderer.render_from_dict(adjective("Karkato", society)) == "Karkato Gesellschaft"
    assert renderer.render_from_dict(adjective("Quetzan", society)) == "Quetzan-Gesellschaft"  # no pattern for it
    sides = [{"key": "1", "value": adjective("Karkato")}, {"key": "2", "value": adjective("Moltari")}]
    assert renderer.render_from_dict({"key": "war_vs_adjectives", "variables": sides}) == "Karkato - Moltar Krieg"


def test_escaped_quotes_are_loaded_as_quotes(tmp_path):
    file = tmp_path / "test_l_german.yml"
    file.write_text('\ufeffl_german:\n whale: "Das Wesen heißt \\"Sternenwal\\" (Tier)"\n', encoding="utf-8")
    renderer = game_info.NameRenderer([file])
    renderer.load_name_mapping()
    assert renderer.name_mapping["whale"] == 'Das Wesen heißt "Sternenwal" (Tier)'
