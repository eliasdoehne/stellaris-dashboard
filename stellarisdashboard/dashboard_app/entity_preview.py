"""Hover previews of entity links: a compact card with an entity's key facts and latest events.

assets/preview.js fetches the card as an HTML fragment when the pointer rests on a
link to an entity's ledger page (an empire, leader, war, system or planet).
"""
import functools
import logging
from types import SimpleNamespace
from typing import Optional

from flask import abort, render_template, url_for

from stellarisdashboard import datamodel, serving_cache
from stellarisdashboard.dashboard_app import flask_app, history_ledger, ledger_timeline, utils
from stellarisdashboard.dashboard_app.ledger_index import year_of
from stellarisdashboard.i18n import N_, gettext as _, pgettext

logger = logging.getLogger(__name__)

CD = datamodel.CountryData

# the ledger details shown per kind, by their untranslated label (see history_ledger.EventTemplateDictBuilder)
FACTS = {
    "country": ["Country Type", "Government Type", "Ethics", "Origin", "Ruler"],
    "leader": ["Class", "Subclass", "Species", "Traits", "Hired", "Status"],
    "war": ["Attackers", "Defenders", "Start date", "End date", "Outcome"],
    "system": ["Owner", "Star Class", "Planets", "Resource Deposits"],
    "planet": ["Planet Class", "Districts", "Resource Deposits", "Modifiers"],
}
RECENT_EVENTS = 3
# the level for the latest events, and the one to fall back to if it has none
RECENT_LEVELS = ("notable", "detailed")
SPARK_POINTS = 60

# (CountryData column, label, visibility check); the labels are translated where they are shown
SPARKS = [
    # Translators: label of a small chart in the hover preview of an empire
    ("victory_score", N_("Victory score"), CD.show_geography_info),
    # Translators: label of a small chart in the hover preview of an empire
    ("military_power", N_("Military power"), CD.show_military_info),
]

# what the visibility checks read
_VISIBILITY_COLUMNS = [
    CD.attitude_towards_player,
    CD.has_sensor_link_with_player,
    CD.has_defensive_pact_with_player,
    CD.has_federation_with_player,
]

_PREVIEWS = serving_cache.GameCache(512)


@flask_app.route("/history/<game_id>/preview/<kind>/<int:entity_id>")
def entity_preview(game_id, kind, entity_id):
    if kind not in ledger_timeline.FOCUS_KINDS:
        abort(404)
    game_id = utils.find_game(game_id)["game_id"]
    with datamodel.get_db_session(game_id) as session:
        state = serving_cache.game_state(session, game_id)
        key = (game_id, state, kind, entity_id)
        etag = utils.make_etag("preview", *key)
        unchanged = utils.not_modified(etag)
        if unchanged:
            return unchanged
        preview = _PREVIEWS.get(key)
        if preview is None:
            entity = session.get(ledger_timeline.FOCUS_KINDS[kind][0], entity_id)
            if entity is None or _is_hidden(entity):
                abort(404)
            preview = _render_preview(session, game_id, state, kind, entity_id, entity)
            _PREVIEWS.put(key, preview)
    return utils.with_etag(preview, etag)


def _render_preview(session, game_id: str, state, kind: str, entity_id: int, entity) -> str:
    builder = history_ledger.EventTemplateDictBuilder(session, game_id)
    details = builder.get_details(entity)
    if kind == "planet" and entity.system is not None:
        details[pgettext("ledger detail", "System")] = builder.get_link(entity.system)
        if entity.system.country is not None and not entity.system.country.is_hidden_country():
            details[pgettext("ledger detail", "Owner")] = builder.get_link(entity.system.country)
    keys = (["Owner", "System"] if kind == "planet" else []) + FACTS[kind]
    if kind == "war" and entity.outcome == datamodel.WarOutcome.in_progress:
        keys.remove("End date")  # the date it was last seen
    facts = []
    for key in keys:
        label = pgettext("ledger detail", key)
        value = details.get(label)
        if value is not None and str(value).strip() not in ("", "-"):
            facts.append((label, value))
    return render_template(
        "_entity_preview.html",
        kind=kind,
        kind_label=_(ledger_timeline.FOCUS_KINDS[kind][1]),
        name=entity.rendered_name,
        is_player=getattr(entity, "is_player", False),
        facts=facts,
        sparks=_sparks(session, entity) if kind == "country" else [],
        exhaustion=_exhaustion(entity) if kind == "war" else None,
        recent=_recent(session, game_id, state, builder, kind, entity_id),
        links=builder.links,
        ledger_url=url_for("history_page", game_id=game_id, **{kind: entity_id}),
    )


def _is_hidden(entity) -> bool:
    """The search's rules: no previews of hidden empires, their leaders, or wars only they fight."""
    if isinstance(entity, datamodel.Country):
        return entity.is_hidden_country()
    if isinstance(entity, datamodel.Leader):
        return entity.country is not None and entity.country.is_hidden_country()
    if isinstance(entity, datamodel.War):
        sides = [p.country for p in entity.participants if p.country is not None]
        return bool(sides) and all(c.is_hidden_country() for c in sides)
    return False


def _recent(session, game_id, state, builder, kind, entity_id) -> list:
    """The entity's latest ledger rows, newest first, as (date, item) pairs."""
    for level in RECENT_LEVELS:
        params = ledger_timeline.LedgerParams(game_id=game_id, level=level, focus_kind=kind, focus_id=entity_id)
        query = ledger_timeline.LedgerQuery(session, game_id, params, state)
        year_counts = query.year_counts()
        years, total = [], 0
        for year in sorted(year_counts, reverse=True):
            years.append(year)
            total += year_counts[year]
            if total >= RECENT_EVENTS:
                break
        refs = [ref for refs in query.listing(years).values() for ref in refs][:RECENT_EVENTS]
        if refs:
            events = query.events_of(refs)
            items = [builder.build_item(ref, events[ref]) for ref in refs]
            return [(item["start_date"], item) for item in items]
    return []


def _sparks(session, country) -> list:
    """Small charts of an empire's strength over time, as far as the player can see it."""
    rows = (
        session.query(CD.date, *(getattr(CD, column) for column, _label, _visible in SPARKS), *_VISIBILITY_COLUMNS)
        .filter(CD.country_id == country.country_id)
        .order_by(CD.date.asc())
        .all()
    )
    # the graphs' rule: show_everything reveals the data of every empire that isn't hidden
    override = datamodel.effective_show_everything(session, country) and not country.is_hidden_country()

    @functools.lru_cache(maxsize=None)  # the relation to the player rarely changes
    def is_visible(check, *relation) -> bool:
        cd = SimpleNamespace(country=country, **dict(zip((c.key for c in _VISIBILITY_COLUMNS), relation)))
        cd.attitude_towards_player = cd.attitude_towards_player or datamodel.Attitude.unknown
        return bool(check(cd))

    sparks = []
    for i, (_column, label, visible) in enumerate(SPARKS, 1):
        points = [
            (row[0], row[i]) for row in rows
            if row[i] is not None and (override or is_visible(visible, *row[1 + len(SPARKS):]))
        ]
        if len(points) < 2:
            continue
        sparks.append(dict(
            label=_(label),
            value=_compact(points[-1][1]),
            path=_spark_path(points),
            first_year=year_of(points[0][0]),
            last_year=year_of(points[-1][0]),
        ))
    return sparks


def _spark_path(points, width=100, height=24) -> str:
    """An SVG polyline of the points, scaled to the box, with at most SPARK_POINTS points."""
    step = max(1, len(points) // SPARK_POINTS)
    sampled = points[::step]
    if sampled[-1] is not points[-1]:
        sampled.append(points[-1])
    d0, d1 = sampled[0][0], sampled[-1][0]
    values = [v for _, v in sampled]
    lo, hi = min(values), max(values)
    x_span = (d1 - d0) or 1
    y_span = (hi - lo) or 1
    return " ".join(
        f"{width * (d - d0) / x_span:.1f},{height - 1 - (height - 2) * (v - lo) / y_span:.1f}"
        for d, v in sampled
    )


def _compact(value: float) -> str:
    for limit, suffix in ((1e6, "M"), (1e3, "k")):
        if abs(value) >= limit:
            return f"{value / limit:.1f}{suffix}"
    return f"{value:.0f}"


def _exhaustion(war: datamodel.War) -> Optional[list]:
    """(label, percent) of both sides' war exhaustion, while it is known."""
    if not (war.attacker_war_exhaustion or war.defender_war_exhaustion):
        return None
    return [
        (pgettext("ledger detail", "Attackers"), _percent(war.attacker_war_exhaustion)),
        (pgettext("ledger detail", "Defenders"), _percent(war.defender_war_exhaustion)),
    ]


def _percent(value) -> int:
    return max(0, min(100, round(100 * (value or 0))))
