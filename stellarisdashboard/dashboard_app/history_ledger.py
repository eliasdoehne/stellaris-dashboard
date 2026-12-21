"""The pages of the event ledger: the timeline of a game or of one entity, and the facts about that entity."""
import collections
import html as html_lib
import logging
from typing import Dict, Iterable, List, NamedTuple, Optional

import markupsafe
from flask import render_template, request

from stellarisdashboard import datamodel, game_info, serving_cache
from stellarisdashboard.dashboard_app import (
    activity_page,
    event_grouping,
    event_registry,
    flask_app,
    ledger_search,
    ledger_timeline,
    utils,
)
from stellarisdashboard.dashboard_app.ledger_index import row_key
from stellarisdashboard.i18n import gettext as _, pgettext

logger = logging.getLogger(__name__)

# A merged envoy entry names this many envoys and counts the rest.
MAX_NAMED_ENVOYS = 3

flask_app.jinja_env.globals["render_sentence"] = event_registry.render_sentence
flask_app.jinja_env.globals["render_stage"] = event_registry.render_stage


def list_separator() -> str:
    # Translators: separates the items of a list of names, e.g. "A, B, C"
    return pgettext("list separator", ", ")


flask_app.jinja_env.globals["list_separator"] = list_separator  # to count the items of a list


def join_comma(items: Iterable[str]) -> markupsafe.Markup:
    """A list of names and links as HTML: everything that is not markup is escaped."""
    return markupsafe.Markup(list_separator()).join(items)


class LedgerRow(NamedTuple):
    """A rendered row of the timeline."""
    html: markupsafe.Markup  # what is inside its <li>
    category: str
    tier: int
    key: str  # see ledger_index.row_key
    keys: frozenset  # the keys of all sides of a first contact
    is_fallback: bool  # its details could not be shown


_ROWS = serving_cache.GameCache(32 * 2**20, size_of=lambda row: len(row.html) + 400)  # bytes, roughly
_FOCUS_HEADERS = serving_cache.GameCache(256)


@flask_app.route("/history")
@flask_app.route("/history/<game_id>")
@flask_app.route("/checkversion/<version>/history")
@flask_app.route("/checkversion/<version>/history/<game_id>")
def history_page(game_id="", version=None):
    matches = datamodel.get_known_games(game_id)
    if not matches:
        logger.warning(f"Could not find a game matching {game_id}")
        return render_template("404_page.html", game_not_found=True, missing_game=game_id)
    game_id = matches[0]
    params = ledger_timeline.LedgerParams.from_request(game_id)
    with datamodel.get_db_session(game_id) as session:
        state = serving_cache.game_state(session, game_id)
        depends_on = [state, game_id, version, request.full_path]
        games = {}
        if params.part is None:
            # what the layout shows around the ledger
            games = datamodel.get_available_games_dict()
            depends_on += [sorted(map(repr, games.values())), sorted(activity_page.run_chip(game_id, None).items())]
        etag = utils.make_etag(*depends_on)
        unchanged = utils.not_modified(etag)
        if unchanged:
            return unchanged
        query = ledger_timeline.LedgerQuery(session, game_id, params, state)
        builder = EventTemplateDictBuilder(session, game_id)
        timeline = _timeline(query, builder)
        if params.part == "year" and params.year is not None:
            body = _year_fragment(query, timeline)
        elif params.part is not None:
            body = render_template("_ledger_years.html", **timeline)
        else:
            body = render_template(
                "ledger_page.html",
                game_name=game_id,
                country=games[game_id]["country_name"],
                current_date=datamodel.days_to_date(utils.get_most_recent_date(session)),
                levels=[(key, _(label), tier) for key, label, tier in ledger_timeline.LEVELS],
                categories=list(event_registry.Category),
                category_counts=query.category_counts(),
                decades=query.decades(query.year_counts()),
                focus=_focus_header(query, builder),
                show_old_version_notice=version is not None and utils.is_old_version(version),
                version=utils.VERSION,
                update_version_id=version,
                **timeline,
            )
    return utils.with_etag(body, etag)


def _timeline(query: ledger_timeline.LedgerQuery, builder: "EventTemplateDictBuilder") -> dict:
    """The template variables of the years on a page."""
    year_counts = query.year_counts()
    years = query.window(year_counts)
    last_year = years[-1] if years else None
    newest_first = query.params.newest_first
    return dict(
        params=query.params,
        by_year=_rows_by_year(query, builder, years),
        hidden_counts=query.hidden_counts(year_counts),
        next_level=query.next_level(),
        remaining=sum(1 for y in year_counts if years and (y < last_year if newest_first else y > last_year)),
        last_year=last_year,
    )


def _year_fragment(query: ledger_timeline.LedgerQuery, timeline: dict) -> str:
    """One year, expanded or collapsed in place; marks the rows that its level added to the one before."""
    params = query.params
    rows = timeline["by_year"][params.year]
    new_keys = set()
    previous_level = query.previous_level()
    if params.level != params.base_level and previous_level is not None:
        seen = query.row_keys(params.year, previous_level)
        new_keys = {row.key for row in rows if not row.keys & seen}
    return render_template("_ledger_year.html", year=params.year, rows=rows, new_keys=new_keys, **timeline)


def _focus_header(query: ledger_timeline.LedgerQuery, builder: "EventTemplateDictBuilder") -> Optional[dict]:
    """The name and the facts of the entity that the page is about."""
    if query.focus is None:
        return None
    params = query.params
    return _FOCUS_HEADERS.get_or_build((query.game_id, query.state, params.focus_kind, params.focus_id), lambda: dict(
        kind=_(ledger_timeline.FOCUS_KINDS[params.focus_kind][1]),
        name=query.focus.rendered_name,
        is_player=getattr(query.focus, "is_player", False),
        details=builder.get_details(query.focus),
    ))


def _rows_by_year(query: ledger_timeline.LedgerQuery, builder: "EventTemplateDictBuilder",
                  years) -> Dict[int, List[LedgerRow]]:
    """year -> the rows that started in it, in page order. Only rows that were not rendered before for this
    state of the game are loaded and built."""
    listing = query.listing(years)
    refs = [(year, ref) for year in years for ref in listing[year]]
    rows = {ref: _ROWS.get((query.game_id, query.state, ref)) for _, ref in refs}
    missing = {key: (year, ref) for year, ref in refs if rows[ref] is None for key in ref.item_keys}
    if missing:
        events = query.events_by_ids(i for _, ref in missing.values() for i in ref.ids)
        for item in builder.build_items(events):
            if item["key"] not in missing:
                logger.error(f"The ledger row {item['key']} is grouped differently than in the index")
                continue
            year, ref = missing[item["key"]]
            rows[ref] = row = _render_row(item, year, builder.links)
            if not row.is_fallback:
                _ROWS.put((query.game_id, query.state, ref), row)
    return {year: [rows[ref] for ref in listing[year] if rows[ref] is not None] for year in years}


def _render_row(item: dict, year: int, links: dict) -> LedgerRow:
    """The row of an item of build_items; one that cannot be rendered becomes a plain line."""
    is_fallback = "fallback" in item
    if not is_fallback:
        try:
            row = _ledger_row(item, year)
            html = flask_app.jinja_env.get_template("_ledger_row.html").render(row=row, item=item, links=links)
        except Exception:
            logger.exception(f"Failed to render the ledger row {item['key']}")
            is_fallback = True
    if is_fallback:
        html = _fallback_html(item)
    category, tier = event_registry.describe(item)
    return LedgerRow(
        html=markupsafe.Markup(html),
        category=category.name.lower() if category else "other",
        tier=int(tier) if tier else 2,
        key=item["key"],
        keys=frozenset((item["key"], *item.get("side_keys", ()))),
        is_fallback=is_fallback,
    )


def _fallback_html(item) -> str:
    """A minimal row: the date and the kind of event, for a row whose details cannot be shown."""
    kind = str(item.get("storyline_type") or item.get("event_type", "")).replace("_", " ").strip().capitalize()
    date = html_lib.escape(str(item.get("start_date", "")).partition(".")[2])
    return (
        f'\n            <time class="ledger-date">{date}</time>'
        f'\n            <span class="cat-dot" title=""></span>'
        f'\n            <span class="ledger-text">{html_lib.escape(kind)}</span>'
        "\n        "
    )


def _ledger_row(item: dict, year: int) -> dict:
    """What _ledger_row.html shows besides the sentence."""
    category = event_registry.describe(item)[0]
    start_year, _, month_day = item["start_date"].partition(".")
    row = dict(
        category_label=category.label if category else "",
        date=month_day,
        # only for rows dated outside the year they're listed in
        date_year=start_year if int(start_year) != year else None,
    )
    if item["event_type"] == "storyline":
        row.update(
            is_storyline=True,
            state_label=event_registry.state_label(item),
            stage_count_label=event_registry.stage_count_label(item) if item.get("stage_count") else "",
        )
    elif event_registry.is_span(item):
        row["end_date"] = item.get("end_date")
    return row


def _prewarm(game_id: str) -> None:
    """Render what the first visit of the ledger opens: the latest years of the galaxy and of the player."""
    ledger_search.get_index(game_id)
    client = flask_app.test_client()
    for query in ("", "?focus=player"):
        client.get(f"/history/{game_id}{query}")


serving_cache.PREWARMER.hooks.append(_prewarm)


def _name_and_count(name: str, count) -> str:
    # Translators: something and how many there are, e.g. "Mining Station: 3"
    return _("%(name)s: %(count)s", name=name, count=count)


def diplo_relation_label(key: str) -> str:
    """Label of a kind of diplomatic relation in the detail box of a country."""
    labels = {
        "rivalries": pgettext("diplomatic relation", "Rivalries"),
        "defensive_pacts": pgettext("diplomatic relation", "Defensive Pacts"),
        "federations": pgettext("diplomatic relation", "Federations"),
        "non_aggression_pacts": pgettext("diplomatic relation", "Non Aggression Pacts"),
        "closed_borders": pgettext("diplomatic relation", "Closed Borders"),
        "communications": pgettext("diplomatic relation", "Communications"),
        "migration_treaties": pgettext("diplomatic relation", "Migration Treaties"),
        "commercial_pacts": pgettext("diplomatic relation", "Commercial Pacts"),
        "neighbors": pgettext("diplomatic relation", "Neighbors"),
        "research_agreements": pgettext("diplomatic relation", "Research Agreements"),
        "embassies": pgettext("diplomatic relation", "Embassies"),
    }
    return labels.get(key) or game_info.convert_id_to_name(key)


def war_call_type_label(call_type: str) -> str:
    """How a country entered a war (the participant's call type), for the detail box of a war."""
    labels = {
        "primary": pgettext("war call type", "primary"),
        "overlord": pgettext("war call type", "overlord"),
        "offensive": pgettext("war call type", "offensive"),
        "defensive": pgettext("war call type", "defensive"),
        "alliance": pgettext("war call type", "alliance"),
    }
    return labels.get(call_type) or str(call_type)


class EventTemplateDictBuilder:
    """Turns events into items, the dicts that the sentences of event_registry and the ledger templates read,
    and entities into the facts shown about them."""

    def __init__(self, db_session, game_id):
        self.game_id = game_id
        self.links = {}  # entity -> its HTML link, for the entities of the items built so far
        self._session = db_session
        self._most_recent_date = utils.get_most_recent_date(db_session)

    def build_items(self, events) -> List[dict]:
        """One item per event, merged envoy assignment or storyline, in the order of their first event.

        Takes events that the ledger shows (see LedgerIndex), in the order of LedgerQuery.events_by_ids. An
        item that cannot be built is replaced by a plain line, so that it does not take the page down."""
        items = []
        storylines = {}  # storyline ID -> its item, which both sides of a first contact share
        contacts = collections.defaultdict(list)  # contact_pair -> first contact items
        for group in event_grouping.group_envoy_assignments(event_grouping.drop_mirrored_contacts(events)):
            event = group.events[0]
            try:
                if event.storyline_id is None:
                    items.append(self._event_item(group))
                    continue
                if event.storyline_id not in storylines:
                    item = event_grouping.find_contact_partner(contacts, event.storyline)
                    if item is None:
                        item = self._storyline_item(event.storyline)
                        items.append(item)
                        if "sides" in item:
                            contacts[event_grouping.contact_pair(event.storyline)].append(item)
                    else:
                        item["sides"].append(event.storyline)
                    storylines[event.storyline_id] = item
                self._add_stage(storylines[event.storyline_id], event)
            except Exception:
                logger.exception(f"Failed to build the ledger row of event {event.historical_event_id} ({event.event_type})")
                if event.storyline_id not in storylines:
                    item = dict(
                        event_type=str(event.event_type),
                        start_date=datamodel.days_to_date(event.start_date_days),
                        start_date_days=event.start_date_days,
                        key=row_key(event.historical_event_id, event.storyline_id),
                        fallback=True,
                    )
                    items.append(item)
                    if event.storyline_id is not None:
                        storylines[event.storyline_id] = item

        all_sides = self._all_contact_sides([item for item in items if "sides" in item])
        for item in items:
            if "stages" not in item:
                continue
            try:
                self._finish_storyline(item, all_sides)
            except Exception:
                logger.exception(f"Failed to build the ledger storyline row {item['key']}")
                shown = ("event_type", "storyline_type", "start_date", "start_date_days", "key", "side_keys")
                plain = {key: item[key] for key in shown if key in item}
                item.clear()
                item.update(plain, fallback=True)
        return items

    def _event_item(self, group: event_grouping.EventGroup) -> dict:
        """The item of an event outside storylines, or of a run of envoy assignments."""
        event = group.events[0]
        description = event.description
        if isinstance(description, str):
            if description.startswith("{"):
                description = game_info.render_name(description)
            else:
                description = game_info.lookup_key(description)
        end = group.end_date_days
        system = event.system
        if system is None and event.planet is not None:
            system = event.planet.system  # None for planets carried by ships (nomad arkships)
        item = dict(
            country=event.country,
            start_date=datamodel.days_to_date(event.start_date_days),
            is_active=end is None or end >= self._most_recent_date,
            end_date=datamodel.days_to_date(end) if end is not None else None,
            event_type=str(event.event_type),
            war=event.war,
            leader=event.leader,
            system=system,
            planet=event.planet,
            faction=event.faction,
            faction_type=event.faction.rendered_type if event.faction is not None else None,
            target_country=event.target_country,
            description=description,
            fleet=event.fleet,
        )
        item = {k: v for k, v in item.items() if v is not None}
        # the parts of the description, for sentences that depend on them
        item.update(event.description_fields)
        if event.combat:
            item.update(self._combat_dict(event.combat))
        if event.federation is not None:
            item.update(self._federation_dict(event))
        if len(group.events) > 1:
            leaders = list(dict.fromkeys(e.leader for e in group.events if e.leader is not None))
            if leaders:
                item["leaders"] = leaders[:MAX_NAMED_ENVOYS]
                item["other_envoy_count"] = len(leaders) - MAX_NAMED_ENVOYS
            item["assignment_count"] = len(group.events)
        item["start_date_days"] = event.start_date_days
        item["key"] = row_key(event.historical_event_id, None)
        for grouped_event in group.events:
            self._add_event_links(grouped_event)
        return item

    def _add_stage(self, item: dict, event: datamodel.HistoricalEvent) -> None:
        """Add an event to the item of its storyline."""
        if "fallback" in item:
            return
        if event.stage_index is not None:
            stage = self._stage_dict(event, datamodel.days_to_date(event.start_date_days))
            item["stages"].append(((event.start_date_days, event.stage_index), stage, event.country))
        self._add_links(
            event.storyline.country, event.storyline.target_country, event.storyline.leader, event.storyline.system,
            event.storyline.planet,
        )
        self._add_event_links(event)

    def _finish_storyline(self, item: dict, all_sides: dict) -> None:
        """Order the stages, once all events of the storyline were added."""
        stages = sorted(item["stages"], key=lambda s: s[0])
        sides = item.pop("sides", None)
        if sides is None:
            item["stages"] = [stage for _, stage, _ in stages]
            # the furthest stage reached, including stages hidden from the player
            item["stage_count"] = max((stage["index"] for stage in item["stages"]), default=0)
            return
        item["side_keys"] = [row_key(None, s.storyline_id) for s in sides]
        partners = [s for s in all_sides.get(event_grouping.contact_pair(sides[0]), ())
                    if event_grouping.spans_overlap(s, sides[0])]
        self._combine_contact_sides(item, sides, partners)
        if len(sides) > 1:
            stages = event_grouping.label_contact_stages(stages)
        item["stages"] = [stage for _, stage, _ in stages]
        item["stage_count"] = len(stages)

    def _all_contact_sides(self, contact_items) -> dict:
        """Every first contact storyline of the shown pairs, including sides hidden from this view."""
        country_ids = {
            country_id
            for item in contact_items
            for s in item["sides"]
            for country_id in (s.country_id, s.target_country_id)
            if country_id is not None
        }
        if not country_ids:
            return {}
        result = collections.defaultdict(list)
        for storyline in self._session.query(datamodel.Storyline).filter(
            datamodel.Storyline.storyline_type == datamodel.StorylineType.first_contact,
            datamodel.Storyline.country_id.in_(country_ids),
            datamodel.Storyline.target_country_id.in_(country_ids),
        ):
            result[event_grouping.contact_pair(storyline)].append(storyline)
        return result

    def _combine_contact_sides(self, item, sides, partners):
        """One first contact card for both sides: the state and end of the contact as a whole, both envoys,
        and the system where contact was made."""
        everything = list({s.storyline_id: s for s in [*sides, *partners]}.values())
        state = event_grouping.combined_contact_state([s.state for s in everything])
        item["state"] = str(state)
        item["is_active"] = state == datamodel.StorylineState.active
        ends = [s.end_date_days for s in everything if s.end_date_days is not None]
        item["end_date"] = None if item["is_active"] or not ends else datamodel.days_to_date(max(ends))
        if len(sides) == 1:
            return
        sides = sorted(sides, key=lambda s: event_grouping.STATE_RANK.index(s.state))
        main = sides[0]
        first, second = main.country, main.target_country
        if second is not None and second.is_player and not (first is not None and first.is_player):
            first, second = second, first
        item.update(country=first, target_country=second)
        start = min(s.start_date_days for s in sides)
        item.update(start_date_days=start, start_date=datamodel.days_to_date(start))
        # the system of the side that got furthest; the envoys in the order of the countries
        system = next((s.system for s in sides if s.system is not None), None)
        leaders = list(dict.fromkeys(
            s.leader for s in sorted(sides, key=lambda s: s.country is not first) if s.leader is not None
        ))
        for key, value in (("system", system), ("leader", leaders[0] if leaders else None)):
            item.pop(key, None)
            if value is not None:
                item[key] = value
        if len(leaders) > 1:
            item.update(leaders=leaders, other_envoy_count=0)

    def get_details(self, key) -> Dict[str, str]:
        if isinstance(key, datamodel.Country):
            return self.country_details(key)
        elif isinstance(key, datamodel.System):
            return self.system_details(key)
        elif isinstance(key, datamodel.Leader):
            return self.leader_details(key)
        elif isinstance(key, datamodel.War):
            return self.war_details(key)
        elif isinstance(key, datamodel.Planet):
            return self.planet_details(key)
        else:
            return {}

    def _add_event_links(self, event) -> None:
        self._add_links(*event.involved_countries(), event.planet, event.leader, event.system, event.war)

    def _add_links(self, *entities) -> None:
        for entity in entities:
            if entity is not None and entity not in self.links:
                self.links[entity] = self.get_link(entity)

    def _storyline_item(self, storyline: datamodel.Storyline) -> dict:
        end_date = None
        if storyline.end_date_days is not None:
            end_date = datamodel.days_to_date(storyline.end_date_days)
        item = dict(
            event_type="storyline",
            start_date_days=storyline.start_date_days,
            storyline_type=str(storyline.storyline_type),
            state=str(storyline.state),
            title=storyline.rendered_title,
            start_date=datamodel.days_to_date(storyline.start_date_days),
            end_date=end_date,
            is_active=storyline.end_date_days is None,
            country=storyline.country,
            target_country=storyline.target_country,
            leader=storyline.leader,
            system=storyline.system,
            planet=storyline.planet,
            progress=storyline.progress,
        )
        item = {k: v for (k, v) in item.items() if v is not None}
        item["key"] = row_key(None, storyline.storyline_id)
        item["stages"] = []
        if storyline.storyline_type == datamodel.StorylineType.first_contact:
            item["sides"] = [storyline]  # each empire's own process; build_items merges the pair
        elif storyline.storyline_type == datamodel.StorylineType.situation:
            definition = game_info.situation_type(storyline.title or "")
            item["negative"] = definition is not None and definition.negative
        return item

    @staticmethod
    def _stage_dict(event: datamodel.HistoricalEvent, start_date: str) -> dict:
        """A compact stage line: country and leader only where they differ from the storyline's."""
        storyline = event.storyline
        stage = dict(
            start_date=start_date,
            index=event.stage_index,
            detail=event.stage_detail,
            country=event.country if event.country is not storyline.country else None,
            leader=event.leader if event.leader is not storyline.leader else None,
        )
        return {k: v for (k, v) in stage.items() if v is not None}

    def get_link(self, key) -> markupsafe.Markup:
        if isinstance(key, datamodel.Country):
            return utils.preformat_history_url(
                key.rendered_name,
                country=key.country_id,
                game_id=self.game_id,
            )
        elif isinstance(key, datamodel.System):
            return utils.preformat_history_url(
                key.rendered_name,
                system=key.system_id,
                game_id=self.game_id,
            )
        elif isinstance(key, datamodel.Leader):
            return utils.preformat_history_url(
                key.rendered_name,
                leader=key.leader_id,
                game_id=self.game_id,
            )
        elif isinstance(key, datamodel.Planet):
            return utils.preformat_history_url(
                key.rendered_name,
                planet=key.planet_id,
                game_id=self.game_id,
            )
        elif isinstance(key, datamodel.War):
            return utils.preformat_history_url(
                key.rendered_name,
                war=key.war_id,
                game_id=self.game_id,
            )
        else:
            return markupsafe.escape(str(key))

    def system_details(self, system_model: datamodel.System) -> Dict[str, str]:
        star_class = game_info.lookup_id_name(
            system_model.star_class, remove_prefix="sc"
        )
        details = {
            pgettext("ledger detail", "Star Class"): star_class,
        }
        hyperlane_targets = sorted(
            system_model.neighbors, key=lambda s: s.rendered_name
        )
        details[pgettext("ledger detail", "Hyperlanes")] = join_comma(
            self.get_link(s) for s in hyperlane_targets
        )

        bypasses = []
        for bp in system_model.bypasses:
            if bp.db_description.text == "lgate":
                bypasses.append(bp.name)
            if bp.is_active:
                targets = (
                    self._session.query(datamodel.Bypass)
                    .filter_by(network_id=bp.network_id)
                    .all()
                )
                details[bp.name] = join_comma(
                    self.get_link(t.system) for t in targets if t != bp
                )
            else:
                bypasses.append(bp.name)
        if bypasses:
            details[pgettext("ledger detail", "Unknown Bypasses")] = join_comma(bypasses)

        if system_model.country is not None and not system_model.country.is_hidden_country():
            details[pgettext("ledger detail", "Owner")] = self.get_link(system_model.country)

        details[pgettext("ledger detail", "Planets")] = join_comma(
            self.get_link(p) for p in system_model.planets
        )

        deposits = collections.Counter()
        for p in system_model.planets:
            for d in p.deposits:
                if d.is_resource_deposit:
                    deposits[d.name] += d.count

        details[pgettext("ledger detail", "Resource Deposits")] = join_comma(
            _name_and_count(key, val) for key, val in sorted(deposits.items())
        )
        return details

    def leader_details(self, leader_model: datamodel.Leader) -> Dict[str, str]:
        country_url = self.get_link(leader_model.country)
        # the stored subclass may be unknown to the game's localisation
        subclass = game_info.lookup_key(leader_model.subclass)
        # Translators: class of a leader and the empire they serve, e.g. "Scientist in the United Nations of Earth".
        # %(leader_class)s is the leader class, %(country)s is the name of the empire (a link)
        class_and_country = event_registry.sentence_gettext(
            "%(leader_class)s in the %(country)s",
            leader_class=event_registry.leader_class_label(leader_model.leader_class),
            country=country_url,
        )
        details = {
            pgettext("ledger detail", "Leader Name"): leader_model.rendered_name,
            pgettext("ledger detail", "Class"): class_and_country,
            pgettext("ledger detail", "Subclass"): subclass or _("None"),
            pgettext("ledger detail", "Traits"): join_comma(leader_model.rendered_traits),
            pgettext("ledger detail", "Species"): leader_model.species.rendered_name,
            pgettext("ledger detail", "Gender"): game_info.convert_id_to_name(leader_model.gender),
            pgettext("ledger detail", "Ethic"): game_info.lookup_key(leader_model.ethic),
            pgettext("ledger detail", "Previous Position"): game_info.lookup_key(f"job_{leader_model.job}")
            if leader_model.job is not None else _("None"),
            pgettext("ledger detail", "Home Planet"): self.get_link(leader_model.planet),
            pgettext("ledger detail", "Country of Origin"): self.get_link(leader_model.creator),
            pgettext("ledger detail", "Born"): datamodel.days_to_date(leader_model.date_born),
            pgettext("ledger detail", "Hired"): datamodel.days_to_date(leader_model.date_hired),
            pgettext("ledger detail", "Last active"): datamodel.days_to_date(
                utils.get_most_recent_date(self._session)
                if leader_model.is_active
                else leader_model.last_date
            ),
            pgettext("ledger detail", "Status"): _("Active") if leader_model.is_active else _("Dead or retired"),
        }
        return details

    def country_details(self, country_model: datamodel.Country) -> Dict[str, str]:
        details = {
            pgettext("ledger detail", "Country Type"): country_model.rendered_type,
        }
        gov = country_model.get_current_government()
        if gov is not None:
            details.update(
                {
                    pgettext("ledger detail", "Personality"): game_info.lookup_id_name(gov.personality, loc_prefix="personality_"),
                    pgettext("ledger detail", "Government Type"): game_info.lookup_key(gov.gov_type),
                    pgettext("ledger detail", "Authority"): game_info.lookup_key(gov.authority),
                    pgettext("ledger detail", "Ethics"): join_comma(
                        [game_info.lookup_key(e) for e in sorted(gov.ethics)]
                    ),
                    pgettext("ledger detail", "Civics"): join_comma(
                        [game_info.lookup_key(c) for c in sorted(gov.civics)]
                    ),
                    pgettext("ledger detail", "Origin"): game_info.lookup_key(country_model.origin or "UNKNOWN"),
                    pgettext("ledger detail", "Ruler"): self.get_link(country_model.ruler),
                }
            )
        active_councilor_events = (
            self._session.query(datamodel.HistoricalEvent)
            .filter_by(country=country_model, event_type=datamodel.HistoricalEventType.councilor, end_date_days=None)
        )
        details[pgettext("ledger detail", "Council")] = join_comma(
            # if leader name is the same as council position, only show the link
            # this is the case in hive minds, which have eg leader "Growth Node" serving as council position "Growth Node"
            self.get_link(event.leader)
            if event.description == event.leader.rendered_name
            # Translators: a council position and the leader holding it, e.g. "Chancellor <leader name>".
            # %(position)s is the position, %(leader)s is the name of the leader (a link)
            else event_registry.sentence_gettext(
                "%(position)s %(leader)s",
                position=event.description,
                leader=self.get_link(event.leader),
            )
            for event in active_councilor_events
        )
        for key, countries in country_model.diplo_relation_details().items():
            relation_type = diplo_relation_label(key)
            relations_to_display = [
                self.get_link(c)
                for c in sorted(countries, key=lambda c: c.country_name)
                if not c.is_hidden_country()
            ]
            if relations_to_display:
                details[relation_type] = join_comma(relations_to_display)

        return details

    def planet_details(self, planet_model: datamodel.Planet):
        details = {}

        if planet_model.planet_class is None:
            details[pgettext("ledger detail", "Planet Class")] = _("Destroyed (no trace remains)")
        else:
            details[pgettext("ledger detail", "Planet Class")] = game_info.lookup_id_name(
                planet_model.planet_class, remove_prefix="pc"
            )
        modifiers = []
        for modifier in planet_model.modifiers:
            if modifier.expiry_date is not None:
                # Translators: a planet modifier that runs out; %(modifier)s is its name, %(date)s the date it expires
                m = _(
                    "%(modifier)s (expires %(date)s)",
                    modifier=modifier.name,
                    date=datamodel.days_to_date(modifier.expiry_date),
                )
            else:
                m = modifier.name
            modifiers.append(m)
        if modifiers:
            details[pgettext("ledger detail", "Modifiers")] = join_comma(sorted(modifiers))

        resource_deposits = []
        other_deposits = []
        for d in planet_model.deposits:
            if d.is_resource_deposit:
                resource_deposits.append(d.name)
            else:
                other_deposits.append(d.name)
        if resource_deposits:
            details[pgettext("ledger detail", "Resource Deposits")] = join_comma(sorted(resource_deposits))
        if other_deposits:
            details[pgettext("ledger detail", "Blockers and Features")] = join_comma(sorted(other_deposits))

        districts = collections.Counter()
        for district in planet_model.districts:
            districts[district.name] += district.count
        if districts:
            details[pgettext("ledger detail", "Districts")] = join_comma(
                _name_and_count(k, v) for k, v in sorted(districts.items())
            )

        buildings = collections.Counter()
        for building in planet_model.buildings:
            buildings[building.name] += building.count
        if buildings:
            details[pgettext("ledger detail", "Buildings")] = join_comma(
                _name_and_count(k, v) for k, v in sorted(buildings.items()) if v > 0
            )

        return details

    def war_details(self, war):
        start = datamodel.days_to_date(war.start_date_days)

        attacker = next(war.attackers, None)
        defender = next(war.defenders, None)
        details = {
            pgettext("ledger detail", "Start date"): start,
            pgettext("ledger detail", "End date"): "-",
            pgettext("ledger detail", "Attackers"): join_comma(
                self._participant_with_call_type(wp) for wp in war.attackers
            ),
            pgettext("ledger detail", "Attacker War Goal"): attacker.get_war_goal() if attacker is not None else _("Unknown"),
            pgettext("ledger detail", "Defenders"): join_comma(
                self._participant_with_call_type(wp) for wp in war.defenders
            ),
            pgettext("ledger detail", "Defender War Goal"): defender.get_war_goal() if defender is not None else _("Unknown"),
            pgettext("ledger detail", "Outcome"): war.outcome,
        }
        if war.attacker_war_exhaustion or war.defender_war_exhaustion:
            details[pgettext("ledger detail", "Attacker exhaustion")] = war.attacker_war_exhaustion
            details[pgettext("ledger detail", "Defender exhaustion")] = war.defender_war_exhaustion
        if war.end_date_days:
            details[pgettext("ledger detail", "End date")] = datamodel.days_to_date(war.end_date_days)

        return details

    def _participant_with_call_type(self, participant: datamodel.WarParticipant) -> str:
        # Translators: an empire in a war and how it joined, e.g. "United Nations of Earth (primary)".
        # %(country)s is the name of the empire (a link), %(call_type)s how it entered the war
        return event_registry.sentence_gettext(
            "%(country)s (%(call_type)s)",
            country=self.get_link(participant.country),
            call_type=war_call_type_label(participant.call_type),
        )

    def _combat_dict(self, combat: datamodel.Combat):
        # country lists; the sentence templates add the links and articles
        attackers = sorted((cp.country for cp in combat.attackers), key=lambda c: c.rendered_name)
        defenders = sorted((cp.country for cp in combat.defenders), key=lambda c: c.rendered_name)
        return dict(
            combat_type=combat.combat_type,
            attackers=attackers,
            defenders=defenders,
            attacker_victory=combat.attacker_victory,
            attacker_exhaustion=f"{100 * combat.attacker_war_exhaustion:.1f}%",
            defender_exhaustion=f"{100 * combat.defender_war_exhaustion:.1f}%",
        )

    def _federation_dict(self, event: datamodel.HistoricalEvent):
        federation = event.federation
        result = dict(federation_name=federation.rendered_name, federation_title=federation.rendered_title)
        if event.event_type == datamodel.HistoricalEventType.federation_renamed:
            result["old_federation_name"] = event.description
        if event.event_type == datamodel.HistoricalEventType.founded_federation:
            # co-founders are the other full members since the founding date
            partners = [
                m.country
                for m in federation.memberships
                if m.start_date_days == federation.start_date_days
                and not m.is_associate
                and m.country_id != event.country_id
            ]
            partners = sorted(partners, key=lambda c: c.rendered_name)
            self._add_links(*partners)
            if partners:
                result["federation_partners"] = partners
        elif event.event_type == datamodel.HistoricalEventType.joined_federation:
            membership = next(
                (
                    m
                    for m in federation.memberships
                    if m.country_id == event.country_id
                    and m.start_date_days == event.start_date_days
                ),
                None,
            )
            result["is_associate"] = membership is not None and membership.is_associate
            # a membership ending the day before means the country switched between full and associate
            result["changed_role"] = any(
                m.country_id == event.country_id
                and m.end_date_days == event.start_date_days - 1
                for m in federation.memberships
            )
            result["federation_member_count"] = len(
                federation.members_at(event.start_date_days)
            )
        return result
