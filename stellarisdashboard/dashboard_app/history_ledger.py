"""The pages of the event ledger: the timeline of a game or of one entity, and the facts about that entity."""
import collections
import html as html_lib
import logging
from typing import Dict, Iterable, List, NamedTuple, Optional

import markupsafe
from flask import abort, render_template, request, url_for

from stellarisdashboard import config, datamodel, game_info, serving_cache, visibility
from stellarisdashboard.dashboard_app import (
    event_grouping,
    event_registry,
    flask_app,
    intelligence,
    ledger_facts,
    ledger_index,
    ledger_timeline,
    shell,
    utils,
)
from stellarisdashboard.dashboard_app.ledger_index import RowRef, row_key, year_of
from stellarisdashboard.i18n import N_, gettext as _, pgettext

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


def percent(value: Optional[float]) -> str:
    """A share between 0 and 1 as a whole percentage, e.g. war exhaustion."""
    return f"{max(0, min(100, round(100 * (value or 0))))}%"


class LedgerRow(NamedTuple):
    """A rendered row of the timeline."""
    html: markupsafe.Markup  # what is inside its <li>
    category: str
    tier: int
    key: str  # see ledger_index.row_key
    is_fallback: bool  # its details could not be shown


_ROWS = serving_cache.GameCache(32 * 2**20, size_of=lambda row: len(row.html) + 400)  # bytes, roughly
_FOCUS_HEADERS = serving_cache.GameCache(256)
_VIEWED = serving_cache.RecentViews()  # URLs of ledger pages


@flask_app.route("/history")
@flask_app.route("/history/<game_id>")
@flask_app.route("/checkversion/<version>/history")
@flask_app.route("/checkversion/<version>/history/<game_id>")
def history_page(game_id="", version=None):
    game = utils.find_game(game_id)
    game_id = game["game_id"]
    params = ledger_timeline.LedgerParams.from_request(game_id)
    if params.part is None and _PREWARM not in request.environ:
        _VIEWED.add(game_id, request.full_path)
    with datamodel.get_db_session(game_id) as session:
        state = serving_cache.game_state(session, game_id)
        if params.part is None:
            etag = shell.page_etag(game_id, state, version, request.full_path)
        else:
            etag = utils.make_etag(state, game_id, version, request.full_path)
        unchanged = utils.not_modified(etag)
        if unchanged:
            return unchanged
        query = ledger_timeline.LedgerQuery(session, game_id, params, state)
        if utils.is_hidden_entity(query.focus):
            abort(404)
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
                country=game["country_name"],
                current_date=datamodel.days_to_date(utils.get_most_recent_date(session)),
                levels=[(key, _(label)) for key, label in ledger_timeline.LEVELS] if query.has_levels() else [],
                categories=list(event_registry.Category),
                category_counts=query.category_counts(),
                decades=query.decades(),
                focus=_focus_header(query, builder),
                rows_hash=utils.make_etag([row.html for rows in timeline["by_year"].values() for row in rows]),
                show_old_version_notice=version is not None and utils.is_old_version(version),
                version=utils.VERSION,
                update_version_id=version,
                **timeline,
            )
    return utils.with_etag(body, etag)


def _timeline(query: ledger_timeline.LedgerQuery, builder: "EventTemplateDictBuilder") -> dict:
    """The template variables of the years on a page."""
    years = query.window()
    last_year = years[-1] if years else None
    newest_first = query.params.newest_first
    by_year = _rows_by_year(query, builder, years)
    return dict(
        params=query.params,
        by_year=by_year,
        sections=_sections(query, by_year),
        totals=query.totals,
        more={year: query.more(year) for year in years},
        remaining=sum(1 for y in query.totals if years and (y < last_year if newest_first else y > last_year)),
        last_year=last_year,
    )


def _sections(query: ledger_timeline.LedgerQuery, by_year: dict) -> list:
    """The parts of the timeline: the years with rows, and in between runs of quiet years, which have none at this
    level, as (first year, last year, number of their rows)."""
    sections = []
    for year, rows in by_year.items():
        total = query.totals.get(year, 0)
        if rows or not total:
            sections.append(dict(year=year, rows=rows))
        elif sections and "quiet" in sections[-1]:
            first, last, n = sections[-1]["quiet"]
            sections[-1]["quiet"] = (min(first, year), max(last, year), n + total)
        else:
            sections.append(dict(quiet=(year, year, total)))
    return sections


def _year_fragment(query: ledger_timeline.LedgerQuery, timeline: dict) -> str:
    """One year, expanded or collapsed in place; marks the rows that its level added to the one before."""
    params = query.params
    new_keys = {ref.key for ref in query.prominent(params.year)[query.shown_before(params.year):]}
    return render_template(
        "_ledger_year.html", year=params.year, rows=timeline["by_year"][params.year], new_keys=new_keys, **timeline)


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
        tallies=builder.get_tallies(query.index, query.focus),
        career=ledger_facts.careers(query.session, query.index, [params.focus_id]).get(params.focus_id, ())
        if params.focus_kind == "leader" else (),
        codex_links=_codex_links(query),
        dossier=intelligence.dossier(query.session, query.game_id, query.focus, builder.get_link)
        if params.focus_kind == "country" else None,
    ))


def _codex_links(query: ledger_timeline.LedgerQuery) -> list:
    """(label, URL) of the tables of the Codex to go on from an entity."""
    kind = query.params.focus_kind

    def url(table, country_id):
        return url_for("codex_page", game_id=query.game_id, kind=table, country=country_id)

    if kind == "country":
        if not visibility.is_listed_type(query.focus.country_type, config.CONFIG.show_all_country_types):
            return []  # the Codex cannot filter by it
        # Translators: links from the page of an empire to the lists of its leaders, wars and colonies
        return [(_(label), url(table, query.focus.country_id)) for label, table in (
            (N_("Leaders"), "leader"), (N_("Wars"), "war"), (N_("Colonies"), "planet"))]
    labels = {"leader": N_("All leaders"), "war": N_("All wars"), "planet": N_("All colonies")}
    return [(_(labels[kind]), url(kind, "all"))] if kind in labels else []


def _rows_by_year(query: ledger_timeline.LedgerQuery, builder: "EventTemplateDictBuilder",
                  years) -> Dict[int, List[LedgerRow]]:
    """year -> the rows that started in it, in page order. Only rows that were not rendered before for this
    state of the game are loaded and built."""
    listing = query.listing(years)
    rows = {ref: _ROWS.get((query.game_id, query.state, ref)) for refs in listing.values() for ref in refs}
    events = query.events_of(ref for ref, row in rows.items() if row is None)
    for ref in events:
        rows[ref] = row = _render_row(ref, events[ref], builder)
        if not row.is_fallback:
            _ROWS.put((query.game_id, query.state, ref), row)
    return {year: [rows[ref] for ref in listing[year] if rows[ref] is not None] for year in years}


def _render_row(ref: RowRef, events: list, builder: "EventTemplateDictBuilder") -> LedgerRow:
    """A row of the timeline; one that cannot be shown becomes a plain line, so that the page still works."""
    is_fallback = False
    try:
        item = builder.build_item(ref, events)
        html = flask_app.jinja_env.get_template("_ledger_row.html").render(
            row=_ledger_row(ref, item), item=item, links=builder.links
        )
    except Exception:
        logger.exception(f"Failed to show the ledger row {ref.key} ({events[0].event_type})")
        is_fallback = True
        html = _fallback_html(events[0])
    return LedgerRow(
        html=markupsafe.Markup(html),
        category=ref.category.name.lower(),
        tier=ref.tier,
        key=ref.key,
        is_fallback=is_fallback,
    )


def _fallback_html(event: datamodel.HistoricalEvent) -> str:
    """A minimal row: the date and the kind of event."""
    kind = str(event.event_type).replace("_", " ").strip().capitalize()
    date = datamodel.days_to_date(event.start_date_days).partition(".")[2]
    return (
        f'\n            <time class="ledger-date">{date}</time>'
        f'\n            <span class="cat-dot" title=""></span>'
        f'\n            <span class="ledger-text">{html_lib.escape(kind)}</span>'
        "\n        "
    )


def _ledger_row(ref: RowRef, item: dict) -> dict:
    """What _ledger_row.html shows besides the sentence."""
    start_year, _, month_day = item["start_date"].partition(".")
    row = dict(
        category_label=ref.category.label,
        date=month_day,
        # only for rows dated outside the year they're listed in
        date_year=start_year if int(start_year) != year_of(ref.start) else None,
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


_PREWARM = "dashboard.prewarm"  # marks the requests of _prewarm in the WSGI environment


def _prewarm(game_id: str) -> None:
    """Render the ledger pages that were viewed lately."""
    client = flask_app.test_client()
    for url in _VIEWED.get(game_id):
        client.get(url, environ_overrides={_PREWARM: True})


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
        "subject": pgettext("war call type", "subject"),
        "trade_deal": pgettext("war call type", "trade deal"),
    }
    return labels.get(call_type) or str(call_type)


def gender_label(gender: str) -> str:
    return game_info.lookup_id_name("OTHER" if gender == "other" else gender)


def _known_or_unknown(key: str, loc_prefix: str = "") -> str:
    """The game's name for a property of a government, some countries have none in the save."""
    if key in ("other", "unknown_personality"):
        return _("Unknown")
    return game_info.lookup_id_name(key, loc_prefix=loc_prefix)


class EventTemplateDictBuilder:
    """Turns events into items, the dicts that the sentences of event_registry and the ledger templates read,
    and entities into the facts shown about them."""

    def __init__(self, db_session, game_id):
        self.game_id = game_id
        self.links = {}  # entity -> its HTML link, for the entities of the items built so far
        self._session = db_session
        self._contacts = None  # see _contact_storylines
        self._most_recent_date = utils.get_most_recent_date(db_session)
        self._revealed = {}  # country -> what the player sees of it at present, see visibility.py

    def _sees(self, country: datamodel.Country, information: str) -> bool:
        if country not in self._revealed:
            self._revealed[country] = country.revealed()
        return information in self._revealed[country]

    def build_item(self, ref: RowRef, events: list) -> dict:
        """The item of a row of the ledger index, from its events (see LedgerQuery.events_of)."""
        if ref.side_keys:
            return self._storyline_item(ref, events)
        if ref.kind == ledger_index.MIRRORED:
            events = [event_grouping.shown_contact(events)]
        event = events[0]
        end = event_grouping.envoy_group_end(events) if ref.kind == ledger_index.ENVOY else event.end_date_days
        description = event.description
        if isinstance(description, str):
            if description.startswith("{"):
                description = game_info.render_name(description)
            else:
                description = game_info.lookup_key(description)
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
        if len(events) > 1:
            leaders = list(dict.fromkeys(e.leader for e in events if e.leader is not None))
            if leaders:
                item["leaders"] = leaders[:MAX_NAMED_ENVOYS]
                item["other_envoy_count"] = len(leaders) - MAX_NAMED_ENVOYS
            item["assignment_count"] = len(events)
        for grouped_event in events:
            self._add_event_links(grouped_event)
        return item

    def _contact_storylines(self, storyline: datamodel.Storyline) -> list:
        """The state and dates of the first contact storylines of both countries that overlap this one, also those
        hidden from this view, but not those of an unknown empire."""
        if self._contacts is None:
            S = datamodel.Storyline
            self._contacts = collections.defaultdict(list)
            for row in self._session.query(
                S.state, S.start_date_days, S.end_date_days, S.country_id, S.target_country_id
            ).filter(
                S.storyline_type == datamodel.StorylineType.first_contact,
                S.country_id.is_not(None), S.target_country_id.is_not(None),
            ):
                self._contacts[event_grouping.contact_pair(row)].append(row)
        contacts = self._contacts.get(event_grouping.contact_pair(storyline), ())
        unknown = {
            c.country_id for c in (storyline.country, storyline.target_country) if c is not None and c.is_unknown_empire()}
        return [s for s in contacts if event_grouping.spans_overlap(s, storyline) and s.country_id not in unknown]

    def _combine_contact_sides(self, item, sides):
        """One first contact card for both sides: the state and end of the contact as a whole, both envoys,
        and the system where contact was made."""
        everything = [*sides, *self._contact_storylines(sides[0])]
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
        item["start_date"] = datamodel.days_to_date(start)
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

    def get_details(self, entity) -> Dict[str, str]:
        """The facts about an entity that has a ledger page, from the method <kind>_details."""
        return getattr(self, f"{ledger_timeline.focus_kind(entity)}_details")(entity)

    @staticmethod
    def get_tallies(index: ledger_index.LedgerIndex, entity) -> list:
        """The numbers of an entity that has a ledger page, see ledger_facts."""
        kind = ledger_timeline.focus_kind(entity)
        attackers = frozenset(p.country_id for p in entity.attackers) if kind == "war" else frozenset()
        return ledger_facts.tallies(index, kind, getattr(entity, f"{kind}_id"), attackers)

    def _add_event_links(self, event) -> None:
        self._add_links(*event.involved_countries(), event.planet, event.leader, event.system, event.war)

    def _add_links(self, *entities) -> None:
        for entity in entities:
            if entity is not None and entity not in self.links:
                self.links[entity] = self.get_link(entity)

    def _storyline_item(self, ref: RowRef, events: list) -> dict:
        storylines = {row_key(None, event.storyline_id): event.storyline for event in events}
        sides = [storylines[key] for key in ref.side_keys]  # one, or both of a first contact
        storyline = sides[0]
        end_date = None
        if storyline.end_date_days is not None:
            end_date = datamodel.days_to_date(storyline.end_date_days)
        item = dict(
            event_type="storyline",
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
        stages = []
        for event in events:
            if event.stage_index is not None:
                stages.append(((event.start_date_days, event.stage_index), self._stage_dict(event), event.country))
            s = event.storyline
            self._add_links(s.country, s.target_country, s.leader, s.system, s.planet)
            self._add_event_links(event)
        stages.sort(key=lambda s: s[0])
        # the furthest stage reached, including stages hidden from the player
        item["stage_count"] = max((stage["index"] for _, stage, _ in stages), default=0)
        if storyline.storyline_type == datamodel.StorylineType.first_contact:
            self._combine_contact_sides(item, sides)
            if len(sides) > 1:
                stages = event_grouping.label_contact_stages(stages)
            item["stage_count"] = len(stages)
        item["stages"] = [stage for _, stage, _ in stages]
        if storyline.storyline_type == datamodel.StorylineType.situation:
            definition = game_info.situation_type(storyline.title or "")
            item["negative"] = definition is not None and definition.negative
        return item

    @staticmethod
    def _stage_dict(event: datamodel.HistoricalEvent) -> dict:
        """A compact stage line: country and leader only where they differ from the storyline's."""
        storyline = event.storyline
        stage = dict(
            start_date=datamodel.days_to_date(event.start_date_days),
            index=event.stage_index,
            detail=event.stage_detail,
            country=event.country if event.country is not storyline.country else None,
            leader=event.leader if event.leader is not storyline.leader else None,
        )
        return {k: v for (k, v) in stage.items() if v is not None}

    def get_link(self, entity) -> markupsafe.Markup:
        """The name of an entity, linked to its ledger page if it has one."""
        if entity is None:
            return markupsafe.escape(_("None"))
        kind = ledger_timeline.focus_kind(entity)
        if kind is not None and utils.is_hidden_entity(entity):
            return markupsafe.escape(entity.rendered_name)
        if kind is None:
            return markupsafe.escape(str(entity))
        return utils.preformat_history_url(
            entity.rendered_name, game_id=self.game_id, **{kind: getattr(entity, f"{kind}_id")}
        )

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
            pgettext("ledger detail", "Class"): class_and_country,
            pgettext("ledger detail", "Subclass"): subclass or "",
            pgettext("ledger detail", "Level"): self.leader_level(leader_model),
            pgettext("ledger detail", "Traits"): join_comma(leader_model.rendered_traits),
            pgettext("ledger detail", "Species"): leader_model.species.rendered_name,
            pgettext("ledger detail", "Gender"): gender_label(leader_model.gender),
            pgettext("ledger detail", "Ethic"): game_info.lookup_key(leader_model.ethic),
            pgettext("ledger detail", "Previous Position"): game_info.lookup_key(f"job_{leader_model.job}")
            if leader_model.job is not None else "",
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

    @staticmethod
    def leader_level(leader: datamodel.Leader) -> str:
        """The last known level of a leader, if the player may know it."""
        country = leader.country
        is_visible = country is not None and visibility.is_fully_visible(
            country.is_player, country.is_hidden_country(), datamodel.effective_show_everything(country=country))
        return str(leader.last_level) if is_visible and leader.last_level else ""

    def country_details(self, country_model: datamodel.Country) -> Dict[str, str]:
        details = {
            pgettext("ledger detail", "Country Type"): country_model.rendered_type,
        }
        gov = country_model.get_current_government()
        if gov is not None and self._sees(country_model, visibility.CONTACT):
            details.update(
                {
                    pgettext("ledger detail", "Personality"): _known_or_unknown(gov.personality, "personality_"),
                    pgettext("ledger detail", "Government Type"): _known_or_unknown(gov.gov_type),
                    pgettext("ledger detail", "Authority"): _known_or_unknown(gov.authority),
                    pgettext("ledger detail", "Ethics"): join_comma(
                        [game_info.lookup_key(e) for e in sorted(gov.ethics)]
                    ),
                    pgettext("ledger detail", "Civics"): join_comma(
                        [game_info.lookup_key(c) for c in sorted(gov.civics)]
                    ),
                    pgettext("ledger detail", "Origin"): game_info.lookup_key(country_model.origin or "UNKNOWN")
                    if self._sees(country_model, visibility.ORIGIN) else "",
                    pgettext("ledger detail", "Ruler"): self.get_link(country_model.ruler),
                }
            )
        active_councilor_events = (
            self._session.query(datamodel.HistoricalEvent)
            .filter_by(country=country_model, event_type=datamodel.HistoricalEventType.councilor, end_date_days=None)
        )
        if not visibility.is_fully_visible(
            country_model.is_player, country_model.is_hidden_country(),
            datamodel.effective_show_everything(country=country_model),
        ):
            active_councilor_events = ()  # no window of the game shows the council of another empire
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
            information = visibility.RIVALRIES if key in ("rivalries", "federations") else visibility.PACTS
            relations_to_display = [
                self.get_link(c)
                for c in sorted(countries, key=lambda c: c.country_name)
                if not c.is_hidden_country()
                and (self._sees(country_model, information) or self._sees(c, information))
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
        system = planet_model.system
        if system is not None:
            details[pgettext("ledger detail", "System")] = self.get_link(system)
            if system.country is not None and not system.country.is_hidden_country():
                details[pgettext("ledger detail", "Owner")] = self.get_link(system.country)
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
            # a modifier may be listed twice, e.g. as mineral_poor and pm_mineral_poor
            details[pgettext("ledger detail", "Modifiers")] = join_comma(sorted(set(modifiers)))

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

        owner = system.country if system is not None else None
        if owner is not None and not self._sees(owner, visibility.COLONY_DETAILS):
            return details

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
            details[pgettext("ledger detail", "Attacker exhaustion")] = percent(war.attacker_war_exhaustion)
            details[pgettext("ledger detail", "Defender exhaustion")] = percent(war.defender_war_exhaustion)
        if war.end_date_days and war.outcome != datamodel.WarOutcome.in_progress:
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
