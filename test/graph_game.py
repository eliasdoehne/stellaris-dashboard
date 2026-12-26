"""A small synthetic game database for the tests of the graphs page.

It covers what decides which values the graphs show: countries with every kind of visibility
(player, intel that rises during the game, little or no intel, a subject, never met, other player,
fallen empire), budgets with items that come and go, pop statistics of every kind and the
market rows. Everything is derived from the date and country index, so the same database can
be rebuilt to compare against stored expectations (test/data/graph_golden.json).
"""
import datetime
import math

from stellarisdashboard import datamodel, serving_cache, visibility
from stellarisdashboard.dashboard_app import graph_data
from game_db import write_session

GAME_ID = "graph_game"
DATES = [0, 30, 60, 90, 120, 150, 360, 390, 420, 450, 480, 3600]

A = datamodel.Attitude


def load_tab(game_id, tab, perspective=None) -> bytes:
    """A tab of the graphs, for the present state of the game."""
    with datamodel.get_db_session(game_id) as session:
        state = serving_cache.game_state(session, game_id)
    return graph_data.get_tab(game_id, tab, perspective, state)


# (id_in_game, name, type, is_player, is_other_player, contact date, first gamestate index)
COUNTRIES = [
    (0, "Player Empire", "default", True, False, 0, 0),
    (1, "Friendly Federation", "default", False, False, 0, 0),
    (2, "Cordial Cats", "default", False, False, 30, 0),
    (3, "Unknown Ants", "default", False, False, 30, 0),
    (4, "Unmet Umbrae", "default", False, False, None, 0),
    (5, "Other Player", "default", False, True, 0, 0),
    (6, "Fallen Fenix", "fallen_empire", False, False, 60, 0),
    (7, "Null Nomads", "default", False, False, 30, 0),
    (8, "Late Lords", "default", False, False, 360, 6),
    (9, "Pact Partners", "default", False, False, 0, 0),
]

BUDGET_ITEMS = ["ships", "pop_jobs", "trade_routes", "country_base"]
JOBS = ["job_miner", "job_clerk", "job_researcher"]
STRATA = ["worker", "specialist"]
ETHOS = ["ethic_materialist", "ethic_egalitarian", "ethic_xenophile"]
BUDGET_COLUMNS = [
    "net_energy", "net_minerals", "net_food", "net_alloys", "net_consumer_goods", "net_trade",
    "net_volatile_motes", "net_exotic_gases", "net_rare_crystals", "net_living_metal", "net_zro",
    "net_dark_matter", "net_nanites", "net_minor_artifacts", "net_astral_threads", "net_biomass",
    "net_unity", "net_influence",
]


def _attitude(cid: int, k: int):
    return {
        0: A.is_player,
        1: A.friendly,
        2: A.cordial,
        3: A.unknown,
        4: A.friendly,
        5: A.wary,
        6: A.neutral,
        7: None,
        8: A.protective,
        9: A.neutral,
    }[cid]


def intel_levels(cid: int, k: int) -> tuple:
    """The levels of the player's intel on a country: government, diplomacy, economy, technology, military."""
    return {
        1: (min(k // 2, 4),) * 5,
        2: (3, 2, 1, 0, 1 if k >= 8 else 0),
        4: (4, 4, 4, 4, 4),
        5: (4, 4, 4, 4, 4),
        6: (1, 0, 0, 0, 0),
        7: (0, 0, 0, 1, 2) if k >= 6 else (0, 0, 0, 0, 0),
        8: (2, 1, 1, 1, 1),
        9: (1, 1, 1, 0, 0),
    }.get(cid, (0, 0, 0, 0, 0))


def is_subject(cid: int, k: int) -> bool:
    return cid == 9 and k >= 3


def _intel(cid: int, k: int) -> dict:
    return dict(
        zip(visibility.INTEL_COLUMNS, (*intel_levels(cid, k), is_subject(cid, k))),
        intel=None if cid in (0, 4) else 10.0 * k,
        infiltration=2 * k if cid == 1 and k >= 3 else None,
    )


def _wave(cid: int, k: int, scale: float = 1.0) -> float:
    return round(scale * (math.sin(k * 0.7 + cid) * 40 + 10 * cid + k * 1.25), 4)


def seed_graph_game(game_id: str = GAME_ID, observer: bool = False):
    """Seed the game; as a pure observer game, nobody is the player or another player."""
    player_country_name = "Observer Mode" if observer else "Player Empire"
    with write_session(game_id) as session:
        game = datamodel.Game(
            game_name=game_id,
            player_country_name=player_country_name,
            db_galaxy_template="medium",
            db_galaxy_shape="elliptical",
            db_difficulty="ensign",
            db_last_updated=datetime.datetime(2300, 1, 1),
        )
        session.add(game)
        session.flush()

        descriptions = {}

        def description(text):
            if text not in descriptions:
                descriptions[text] = datamodel.SharedDescription(text=text)
                session.add(descriptions[text])
                session.flush()
            return descriptions[text]

        countries = {}
        for cid, name, ctype, is_player, is_other, contact, _first in COUNTRIES:
            countries[cid] = datamodel.Country(
                game_id=game.game_id,
                country_name=name,
                country_id_in_game=cid,
                country_type=ctype,
                is_player=is_player and not observer,
                is_other_player=is_other and not observer,
                first_player_contact_date=contact,
            )
            session.add(countries[cid])
        species = [
            datamodel.Species(game_id=game.game_id, species_id_in_game=i, species_name=n, species_class="HUM")
            for i, n in enumerate(["Humans", "Zorg"])
        ]
        planets = [
            datamodel.Planet(planet_name=f"Planet {i}", planet_class="pc_continental", planet_id_in_game=100 + i)
            for i in range(3)
        ]
        session.add_all(species + planets)
        session.flush()
        factions = {
            cid: [
                datamodel.PoliticalFaction(
                    country_id=countries[cid].country_id,
                    faction_name=f"Faction {cid}-{i}",
                    faction_id_in_game=10 * cid + i,
                    faction_type_description_id=description("faction_type").description_id,
                )
                for i in range(2)
            ]
            for cid in (0, 1)
        }
        session.add_all([f for fs in factions.values() for f in fs])
        session.flush()

        for k, date in enumerate(DATES):
            gs = datamodel.GameState(game_id=game.game_id, date=date)
            session.add(gs)
            session.flush()
            for cid, _name, _type, _player, _other, _contact, first in COUNTRIES:
                if k < first:
                    continue
                attitude = _attitude(cid, k)
                if observer and attitude == A.is_player:
                    attitude = A.neutral
                cd = datamodel.CountryData(
                    country_id=countries[cid].country_id,
                    game_state_id=gs.gamestate_id,
                    date=date,
                    attitude_towards_player=attitude,
                    has_galactic_market_access=(k >= 6),
                    victory_rank=None if cid == 8 else cid + 1 + (k % 3),
                    victory_score=_wave(cid, k, 100),
                    economy_power=_wave(cid, k, 10),
                    military_power=_wave(cid, k, 1000) if cid != 3 else None,
                    fleet_size=_wave(cid, k, 5),
                    empire_size=_wave(cid, k, 2),
                    tech_count=5 * k + cid,
                    owned_planets=3 + k + cid,
                    controlled_systems=2 * (k + cid) if cid != 9 else None,
                    net_energy=_wave(cid, k) - 20,
                    net_minerals=_wave(cid, k, 0.5),
                    net_alloys=_wave(cid, k, 0.25),
                    net_consumer_goods=0.0 if k < 3 else _wave(cid, k, 0.3),
                    net_food=_wave(cid, k, 0.1) - 3,
                    net_trade=_wave(cid, k, 0.7),
                    net_biomass=0.0,
                    net_physics_research=_wave(cid, k, 0.5) if k % 4 else 0.0,
                    net_society_research=_wave(cid, k, 0.4),
                    net_engineering_research=0.0 if k < 5 else _wave(cid, k, 0.3),
                    ship_count_frigate=k + 1,
                    ship_count_corvette=0 if k < 4 else k,
                    ship_count_destroyer=k // 2,
                    ship_count_cruiser=k // 3,
                    ship_count_battleship=k // 4,
                    ship_count_titan=0,
                    ship_count_colossus=1 if k == 11 else 0,
                    **_intel(cid, k),
                )
                session.add(cd)
                session.flush()
                if cid in (0, 1):
                    _add_perspective_rows(session, cd, cid, k, description, species, planets, factions[cid])
                if cid == 2:
                    # budgets of other countries feed the total income / expense plots
                    session.add(datamodel.BudgetItem(
                        country_data_id=cd.country_data_id,
                        budget_item_description_id=description("ships").description_id,
                        net_energy=-4.0 - k, net_minerals=2.0, net_food=0.0,
                    ))
                    session.add(datamodel.BudgetItem(
                        country_data_id=cd.country_data_id,
                        budget_item_description_id=description("pop_jobs").description_id,
                        net_energy=9.5 + k, net_minerals=0.0, net_food=1.25,
                    ))
            for index in range(24):
                session.add(datamodel.GalacticMarketResource(
                    game_state_id=gs.gamestate_id,
                    resource_index=index,
                    availability=0 if (index == 11 and k % 2) else 1,
                    fluctuation=round(5 * math.sin(k + index), 3),
                ))
        session.commit()
    return game_id


def _add_perspective_rows(session, cd, cid, k, description, species, planets, factions):
    # budget: "ships" is negative, "trade_routes" changes sign, "country_base" is missing for a while,
    # and no items at all in the third gamestate
    if k != 2:
        items = {
            "ships": {c: -3.0 - k * 0.5 for c in BUDGET_COLUMNS[:6]},
            "pop_jobs": {c: 5.0 + k for c in BUDGET_COLUMNS[:3]},
            "trade_routes": {"net_energy": 2.0 - k * 0.8, "net_trade": 3.0},
        }
        if k >= 5:
            items["country_base"] = {"net_energy": 1.0, "net_unity": 0.5, "net_influence": -0.25, "net_biomass": 0.0}
        for name, values in items.items():
            session.add(datamodel.BudgetItem(
                country_data_id=cd.country_data_id,
                budget_item_description_id=description(name).description_id,
                **values,
            ))
    # internal market rows: the resources that are not always tradeable need one
    session.add(datamodel.InternalMarketResource(
        country_data_id=cd.country_data_id,
        resource_name_id=description("volatile_motes").description_id,
        fluctuation=-5.0 + k,
    ))
    if k == 1:
        return  # no pop statistics in this gamestate
    for i, sp in enumerate(species):
        session.add(datamodel.PopStatsBySpecies(
            country_data_id=cd.country_data_id, species_id=sp.species_id,
            pop_count=0 if (i == 1 and k < 4) else 10 * (i + 1) + k,
            happiness=None if (i == 1 and k == 3) else 0.5 + 0.01 * k + 0.1 * i,
            power=100.0 * (i + 1) + k, crime=0.0 if k < 3 else 0.2 * i,
        ))
    for i, faction in enumerate(factions):
        if i == 1 and k < 2:
            continue
        session.add(datamodel.PopStatsByFaction(
            country_data_id=cd.country_data_id, faction_id=faction.faction_id,
            pop_count=7 * (i + 1) + k, happiness=0.4 + 0.02 * k, power=20.0 + k, crime=0.1 * i,
            faction_approval=0.6 - 0.01 * k, support=0.0 if k < 4 else 0.3 * (i + 1),
        ))
    for i, job in enumerate(JOBS):
        session.add(datamodel.PopStatsByJob(
            country_data_id=cd.country_data_id, job_description_id=description(job).description_id,
            pop_count=4 * (i + 1) + k, happiness=0.55 + 0.01 * i, power=3.0 * i + k, crime=0.05 * k,
        ))
    for i, stratum in enumerate(STRATA):
        session.add(datamodel.PopStatsByStratum(
            country_data_id=cd.country_data_id, stratum_description_id=description(stratum).description_id,
            pop_count=12 * (i + 1) - k, happiness=0.6, power=1.0 + i, crime=0.0,
        ))
    for i, ethos in enumerate(ETHOS):
        if i == 2 and k % 3 == 0:
            continue
        session.add(datamodel.PopStatsByEthos(
            country_data_id=cd.country_data_id, ethos_description_id=description(ethos).description_id,
            pop_count=5 * (i + 1) + k, happiness=0.3 + 0.1 * i, power=2.0 + i, crime=0.02 * k,
        ))
    for i, planet in enumerate(planets):
        if i == 2 and k < 5:
            continue
        session.add(datamodel.PlanetStats(
            countrydata_id=cd.country_data_id, planet_id=planet.planet_id,
            pop_count=8 * (i + 1) + k, happiness=0.5 + 0.05 * i, power=4.0 * i, crime=0.01 * k,
            free_amenities=3.5 + i - k * 0.1, free_housing=10.0 - k, stability=60.0 + 2 * i + k,
        ))
