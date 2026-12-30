"""What the player's intelligence service knows of other empires and does there: the levels of intel, the reports, the
spy network with its envoy and assets, and the operations.

The ledger page of an empire (its dossier) and the Codex show it. All of it belongs to the player, so that none of it
needs a rule of visibility.py, except that they have met the empire.
"""
import collections
import dataclasses
from typing import Dict, List, Optional

from sqlalchemy.orm import joinedload

from stellarisdashboard import datamodel, visibility
from stellarisdashboard.dashboard_app import overview, shell, utils
from stellarisdashboard.i18n import N_, gettext as _

CD = datamodel.CountryData
CHART_POINTS = 120

INTEL_KPI = overview.Kpi("intel", N_("Intel"), CD.intel, visibility.INTEL, "intel", "points")
# Translators: label of the infiltration level of the player's spy network in an empire
INFILTRATION_KPI = overview.Kpi(
    "infiltration", N_("Infiltration"), CD.infiltration, visibility.INTEL, "infiltration", "points")


@dataclasses.dataclass
class Knowledge:
    """What the player has on an empire at present."""

    intel: Optional[float]
    levels: Dict[str, int]  # category -> level, see visibility.py
    report_ends: Dict[str, int]  # category -> last day of the report that its level is due to
    infiltration: Optional[int]  # None without a spy network
    envoy: Optional[datamodel.Leader]
    assets: List[datamodel.EspionageAsset]
    operations: List[datamodel.Storyline]  # oldest first

    @property
    def active_operation(self) -> Optional[datamodel.Storyline]:
        return next((o for o in reversed(self.operations) if o.end_date_days is None), None)

    @property
    def num_successes(self) -> int:
        return sum(o.state == datamodel.StorylineState.completed for o in self.operations)


def get_player(session) -> Optional[datamodel.Country]:
    return session.query(datamodel.Country).filter_by(is_player=True).first()


def knowledge(session, country_ids) -> Dict[int, Knowledge]:
    """country id -> what the player has on it, for those of the countries that exist at present."""
    player = get_player(session)
    if player is None:
        return {}
    today = utils.get_most_recent_date(session)

    def by_target(model, *conditions, load=()):
        found = collections.defaultdict(list)
        for x in session.query(model).options(*map(joinedload, load)).filter(
            model.country_id == player.country_id, model.target_country_id.in_(country_ids), *conditions
        ):
            found[x.target_country_id].append(x)
        return found

    networks = by_target(
        datamodel.SpyNetwork, datamodel.SpyNetwork.end_date_days.is_(None), load=[datamodel.SpyNetwork.leader])
    assets = by_target(datamodel.EspionageAsset, datamodel.EspionageAsset.end_date_days.is_(None))
    operations = by_target(
        datamodel.Storyline, datamodel.Storyline.storyline_type == datamodel.StorylineType.espionage_operation)
    reports = _valid_reports(session, player, today)
    result = {}
    for row in session.query(CD).filter(CD.date == today, CD.country_id.in_(country_ids)):
        network = next(iter(networks[row.country_id]), None)
        result[row.country_id] = Knowledge(
            intel=row.intel,
            levels={category: getattr(row, f"{category}_intel") for category in visibility.INTEL_CATEGORIES},
            report_ends={
                category: end for category, (level, end) in reports[row.country_id].items()
                if level > visibility.level_without_reports(category, row.intel or 0)
            },
            infiltration=network.infiltration if network is not None else None,
            envoy=network.leader if network is not None else None,
            assets=assets[row.country_id],
            operations=sorted(operations[row.country_id], key=lambda o: (o.start_date_days, o.storyline_id)),
        )
    return result


def _valid_reports(session, player, today: int) -> Dict[int, Dict[str, tuple]]:
    """country id -> category -> level and end of the player's best report."""
    HE = datamodel.HistoricalEvent
    best = collections.defaultdict(dict)
    for event in session.query(HE).options(joinedload(HE.db_description)).filter(
        HE.event_type == datamodel.HistoricalEventType.intel_report, HE.country_id == player.country_id,
        HE.end_date_days >= today,
    ):
        category, level = datamodel.split_packed_description(event.db_description.text)
        found = best[event.target_country_id]
        found[category] = max(found.get(category, (0, 0)), (int(level), event.end_date_days))
    return best


def dossier(session, game_id: str, country: datamodel.Country, get_link) -> Optional[dict]:
    """The template variables of the player's knowledge of an empire, None if there is nothing to tell.

    :param get_link: function that links an entity to its ledger page"""
    known = knowledge(session, [country.country_id]).get(country.country_id)
    if country.is_player or known is None or known.intel is None:
        return None
    facts = []
    if known.infiltration is not None:
        # Translators: label: the envoy who leads the player's spy network in another empire
        facts.append((_("Spymaster"), get_link(known.envoy) if known.envoy is not None else _("None")))
    if known.assets:
        facts.append((_("Assets"), [_asset_label(asset) for asset in known.assets]))
    if known.active_operation is not None:
        # Translators: label: the espionage operation that is being run at present
        facts.append((_("Current operation"), known.active_operation.rendered_title))
    if known.operations:
        # Translators: how many of the espionage operations against an empire were successful, e.g. "4 of 6 succeeded"
        text = _("%(successes)s of %(total)s succeeded", successes=known.num_successes, total=len(known.operations))
        facts.append((_("Operations"), text))
    return dict(
        levels=[
            dict(
                category=datamodel.intel_category_name(category),
                level=level,
                name=datamodel.intel_level_name(level),
                report_end=datamodel.days_to_date(known.report_ends[category]) if category in known.report_ends else None,
            )
            for category, level in known.levels.items()
        ],
        facts=facts,
        tiles=_charts(session, game_id, country),
    )


def _asset_label(asset: datamodel.EspionageAsset) -> str:
    if asset.name is None:
        return asset.rendered_type
    # Translators: an espionage asset: the name of a person, and what they are, e.g. "Jane Doe (Hacker)"
    return _("%(name)s (%(asset_type)s)", name=asset.rendered_name, asset_type=asset.rendered_type)


def _charts(session, game_id: str, country) -> list:
    rows = session.query(CD.date, CD.intel, CD.infiltration).filter(
        CD.country_id == country.country_id, CD.intel.is_not(None)).order_by(CD.date).all()
    step = max(1, len(rows) // CHART_POINTS)
    rows = rows[::-step][::-1]  # with the latest
    tabs = overview.graph_tab_of_plots()
    tiles = []
    for kpi, series in (
        (INTEL_KPI, [(date, intel) for date, intel, _infiltration in rows]),
        (INFILTRATION_KPI, [(date, infiltration or 0) for date, _intel, infiltration in rows]),
    ):
        if len({value for _date, value in series}) > 1:
            tab = tabs.get(kpi.plot_id)
            tiles.append(overview.tile(kpi, series, href=shell.section_url("graphs", game_id, tab) if tab else None))
    return tiles
