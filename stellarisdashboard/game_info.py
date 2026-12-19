import dataclasses
import functools
import json
import logging
import re
import threading
from typing import Iterable, Optional

logger = logging.getLogger(__name__)
# Regex explanation: https://regex101.com/r/qc0QhS/1
loc_re = re.compile(r'\s*(?P<key>\S+?):\d*\s*"(?P<value>.*)"\s*(#.*)?')
var_re = re.compile(r"\$(?P<key>\S+)\$")
scripted_re = re.compile(r"\[([A-Za-z_][\w.]*)\]")  # e.g. [Root.GetName]
concept_re = re.compile(r"\['(\w+)'(?:,\s*([^\]]*))?\]")  # e.g. ['concept_pop'] or ['concept_pop', Pops]
icon_re = re.compile(r"£(\w+)(?:\|[^£]*)?£")  # e.g. £energy£


class NameRenderer:
    default_name = "Unknown name"

    def __init__(self, localization_files):
        self.localization_files = localization_files
        self.name_mapping: dict[str, str] = {}
        self.adjective_templates: dict[
            str, str
        ] = {}  # map noun suffixes to adjective suffix

    def load_name_mapping(self):
        """
        Load a mapping of all name keys to their corresponding templates / localized values.

        Localization files can be passed in, by default the dashboard tries to locate them from
        """
        self.name_mapping = {"global_event_country": "Global event country"}
        self.adjective_templates = {}
        # manually parse the yaml files, yaml.safe_load doesn't seem to work
        ignored_prefixes = ("#", "\ufeffl_english:", "l_english:")
        for line in self._iter_localization_lines():
            try:
                re_match = loc_re.match(line)
                if re_match:
                    key = re_match.group("key")
                    value = re_match.group("value")
                    if key.startswith("adj_NN"):
                        key = key.removeprefix("adj_NN")
                        value = value.split("|")[0]
                        key = key.lstrip("*")
                        self.adjective_templates[key] = value
                    else:
                        self.name_mapping[key] = value
                else:
                    if not line.startswith(ignored_prefixes):
                        # This error prints the offending line as numbers because not only did we encounter whitespace,
                        # we encountered the Zero Width No-Break Space (BOM)
                        logger.debug(
                            f"Unexpected unmatched localisation line found: {line=!r}"
                        )
            except Exception as e:
                logger.warning(f"Caught exception reading localisation files: {e}")
        # Add missing format that is similar to but not the same as adj_format in practice
        if "%ADJECTIVE%" not in self.name_mapping:
            # Try to get it from game's localization config:
            adj_format = self.name_mapping.get("adj_format", "adj $1$")
            self.name_mapping["%ADJECTIVE%"] = adj_format.replace("adj", "%adjective%")
        # Alternate format with no template (meant to be concatenated?). Incomplete solution.
        #        if "%ADJ%" not in self.name_mapping:
        #          self.name_mapping["%ADJ%"] = "$1$"
        if "%LEADER_1%" not in self.name_mapping:
            self.name_mapping["%LEADER_1%"] = "$1$ $2$"
        if "%LEADER_2%" not in self.name_mapping:
            self.name_mapping["%LEADER_2%"] = "$1$ $2$"

        logger.debug(f"Found adjective templates: {self.adjective_templates}")

    def render_from_json(self, name_json: str):
        try:
            json_dict = json.loads(name_json)
        except (json.JSONDecodeError, TypeError):
            return str(name_json)
        rendered = self.render_from_dict(json_dict)
        if rendered == self.default_name:
            logger.warning(
                "Failed to resolve a name, please check if you configured localization files."
            )
            logger.warning(f"Instructions can be found in README.md")
            logger.warning(f"Failed name: {name_json!r}")
        return rendered

    def render_from_dict(self, name_dict: dict, tags: set[str] | None = None) -> str:
        if not isinstance(name_dict, dict):
            logger.warning(f"Expected name template dictionary, received {name_dict}")
            return str(name_dict)

        key = name_dict.get("key", self.default_name)
        if name_dict.get("literal") == "yes":
            return key

        render_template = self.name_mapping.get(key, key)
        render_template = self._preprocess_template(render_template, name_dict)

        # this handles tags and variants as documented in the Stellaris file localisation/99_README_GRAMMAR.txt
        # note: this does not fully implement tag forwarding (section 6) or tag-sensitive text (section 7)
        # but this seems to be "good enough" for our purposes of rendering names
        if tags is None:
            tags = set()
        render_template, added_tags = self._process_tags_and_variants(render_template, tags)
        tags.update(added_tags)

        if "value" in name_dict:
            return self.render_from_dict(name_dict["value"], tags)

        substitution_values = self._collect_substitution_values(name_dict, tags)
        render_template = self._resolve_scripted_loc(
            render_template, known={key for key, _ in substitution_values}
        )
        render_template = self._substitute_variables(
            render_template, substitution_values
        )
        render_template = self._handle_unresolved_variables(render_template)
        return _strip_markup(render_template)

    def _resolve_scripted_loc(self, template, known=frozenset(), facts=None, values=None):
        """Resolves [...] other than the known variables: given values, then scripted loc; drops the rest."""
        if "[" not in template:
            return template

        def replace_concept(match):
            return match.group(2) or self.render_from_dict({"key": match.group(1)})

        def replace_scripted(match):
            expression = match.group(1)
            if expression in known:
                return match.group(0)
            if values and expression in values:
                return values[expression]
            key = scripted_loc_key(expression.rpartition(".")[2], facts)
            return self.render_from_dict({"key": key}) if key else ""

        resolved = scripted_re.sub(replace_scripted, concept_re.sub(replace_concept, template))
        return re.sub(r" {2,}", " ", resolved).strip(" -") if resolved != template else template

    def _collect_substitution_values(self, name_dict, tags: set[str]):
        substitution_values = []
        for var in name_dict.get("variables", []):
            if "key" in var and "value" in var:
                var_key = var.get("key")
                substitution_values.append(
                    (var_key, self.render_from_dict(var["value"], tags))
                )
        return substitution_values

    def _preprocess_template(self, render_template, name_dict):
        """
        Handle some special keys.
        """
        if render_template == "%ADJ%":
            render_template = "$1$"
            if (
                "variables" in name_dict
                and "value" in name_dict["variables"][0]
                and "key" in name_dict["variables"][0]["value"]
            ):
                # substitute predefined constants
                tmp = name_dict["variables"][0]["value"]["key"]
                if tmp in self.name_mapping:
                    name_dict["variables"][0]["value"]["key"] = self.name_mapping[tmp]
                name_dict["variables"][0]["value"]["key"] += " $1$"
        elif render_template == "%SEQ%":
            render_template = "$fmt$"

        return render_template
    
    def _process_tags_and_variants(self, render_template: str, tags: set[str]):
        raw_variants = render_template.split("|||")
        raw_variants.reverse() # variants are checked right-to-left
        for variant in raw_variants:
            # tags added 
            if "&!" in variant:
                added_tags = set(variant[variant.index("&!") + 2:].split(","))
                variant = variant[0:variant.index("&!")]
            else:
                added_tags = set()

            # variants (other than first) have a comma-separated list of required tags, followed by a colon
            if ":" in variant and variant != raw_variants[-1]:
                required_tags = set(variant[0:variant.index(":")].split(","))
                variant = variant[variant.index(":") + 1:]
            else:
                required_tags = set()

            # all required tags must be present to use a variant
            if tags.issuperset(required_tags):
                return variant, added_tags

    def _substitute_variables(self, render_template, substitution_values):
        if render_template == "%ACRONYM%":
            for key, acronym_base in substitution_values:
                if key == "base":
                    render_template = "".join(
                        s[0].upper() for s in acronym_base.split()
                    )
                    render_template += acronym_base[-1].upper()
        # try all combinations of escaping identifiers
        parentheses = [
            ("<", ">"),
            ("[", "]"),
            ("$", "$"),
            ("%", "%"),
        ]
        for subst_key, subst_value in substitution_values:
            if subst_key == "num":
                try:
                    render_template = render_template.replace(
                        "$ORD$", self._fmt_ord_number(int(subst_value))
                    ).replace(
                        "$R$", self._fmt_roman_number(int(subst_value))
                    )
                except ValueError:
                    ...
            if subst_key == "adjective":
                subst_value = self._fmt_adjective(subst_value)
            for l, r in parentheses:
                render_template = render_template.replace(
                    f"{l}{subst_key}{r}", subst_value, 1
                )
        return render_template

    def _handle_unresolved_variables(self, render_template):
        # remove any identifiers remaining after substitution:
        for pattern in [
            r"\[[0-9]*\]",
            r"\$[0-9]*\$",
            r"%[0-9]*%",
            r"<[0-9]*>",
        ]:
            # in some cases, the template can be left with some unresolved fields. Example from a game:
            # LEADER_2 -> "$1$ $2$", then $2$ = MAM4_CHR_daughterofNagg -> "$1$, daughter of Nagg"
            # This last template contains another $1$ which is never resolved.
            render_template = re.sub(pattern, "", render_template)
        # a value that only references another key, e.g. "$astral_rift.2510.name$": resolve it
        # before the post-processing below splits the dotted key apart
        match_dotted_reference = re.fullmatch(r"\$([A-Za-z0-9_]+(?:\.[A-Za-z0-9_]+)+)\$", render_template)
        if match_dotted_reference:
            return lookup_key(match_dotted_reference.group(1))
        # post-processing: The above issue can cause
        render_template = ", ".join(s.strip() for s in render_template.split(","))
        render_template = ". ".join(s.strip() for s in render_template.split("."))

        # Special case: tradition and technology have same name...
        match_indirect_reference = re.match(r"\$([a-z0-9_]*)\$", render_template)
        if match_indirect_reference:
            second_lookup = match_indirect_reference.group(1)
            render_template = lookup_key(second_lookup)

        # Find variables that were not resolved so far:
        for match in var_re.findall(render_template):
            if match == "ORD" or match == "R":
                continue
            resolved = lookup_key(match)
            render_template = re.sub(rf"\${match}\$", resolved, render_template)

        # the ". " join leaves a trailing space after a final dot, e.g. "S. I. D. N. I. "
        return render_template.strip()

    def _fmt_ord_number(self, num: int):
        if num % 10 == 1:
            return f"{num}st"
        if num % 10 == 2:
            return f"{num}nd"
        if num % 10 == 3:
            return f"{num}rd"
        return f"{num}th"

    def _fmt_roman_number(self, num: int):
        ONES_SYMBOL     = ("", "I", "II", "III", "IV", "V", "VI", "VII", "VIII", "IX")
        TENS_SYMBOL     = ("", "X", "XX", "XXX", "XL", "L", "LX", "LXX", "LXXX", "XC")
        HUNDREDS_SYMBOL = ("", "C", "CC", "CCC", "CD", "D", "DC", "DCC", "DCCC", "CM")
        thousands = int(num / 1000)
        num -= thousands * 1000
        hundreds = int(num / 100)
        num -= hundreds * 100
        tens = int(num / 10)
        num -= tens * 10
        ones = num
        return "M" * thousands + HUNDREDS_SYMBOL[hundreds] + TENS_SYMBOL[tens] + ONES_SYMBOL[ones]

    def _fmt_adjective(self, noun: str) -> str:
        # {'i': '*ian $1$', 'r': '*ran $1$', 'a': '*an $1$', 'e': '*an $1$', 'us': '*an $1$',
        # 'is': '*an $1$', 'es': '*an $1$', 'ss': '*an $1$', 'id': '*an $1$', 'ed': '*an $1$',
        # 'ad': '*an $1$', 'od': '*an $1$', 'ud': '*an $1$', 'yd': '*an $1$'}
        noun_suffix = ""
        adj_template = "*"
        for suffix in sorted(self.adjective_templates, key=len, reverse=True):
            if noun.endswith(suffix):
                noun_suffix = suffix
                adj_template = self.adjective_templates[suffix]
                break
        return adj_template.replace("*", noun.removesuffix(noun_suffix))

    def _iter_localization_lines(self) -> Iterable[str]:
        for p in self.localization_files:
            with open(p, "rt", encoding="utf-8") as f:
                for line in f:
                    line = line.lstrip()
                    if line:
                        yield line


def _strip_markup(text: str) -> str:
    """Removes colour codes and replaces icons by their name, e.g. "§G£energy£ +2§!" -> "Energy +2"."""
    if "§" not in text and "£" not in text:
        return text
    return icon_re.sub(lambda m: convert_id_to_name(m.group(1), remove_prefix="sr"), re.sub(r"§.", "", text))


global_renderer: NameRenderer = None
_renderer_lock = threading.Lock()  # guards lazy setup (warm-up thread vs. requests)


# Pure function of json_str for the singleton renderer; hot on the read path.
# Cache is cleared in get_global_renderer() when the renderer is rebuilt.
@functools.lru_cache(maxsize=2**14)
def render_name(json_str: str):
    return get_global_renderer().render_from_json(json_str)


def lookup_key(key: str) -> str:
    if key.startswith("{"):  # a stored name template rather than a key
        return render_name(key)
    return get_global_renderer().render_from_dict({"key": key})


def lookup_key_if_known(key: str) -> Optional[str]:
    """Localised text for the key, or None if the game's localisation has no entry for it."""
    if key not in get_global_renderer().name_mapping:
        return None
    return lookup_key(key) or None


def loc_template(key: str) -> Optional[str]:
    """The unrendered localisation value of the key, None if the game's localisation has no entry for it."""
    return get_global_renderer().name_mapping.get(key)


def render_loc_text(text: str, facts: Optional[dict] = None, values: Optional[dict] = None) -> str:
    """Renders a localisation value given what its scripted loc asks: trigger facts (see trigger_holds) and values."""
    renderer = get_global_renderer()
    text = renderer._resolve_scripted_loc(text, facts=facts, values=values)
    return _strip_markup(renderer._handle_unresolved_variables(text))


@functools.lru_cache(maxsize=2**12)
def lookup_id_name(
    object_id: str, remove_prefix: str = "", loc_prefix: str = ""
) -> str:
    """
    Localised name for a game object ID (building, district, ...), falling back to a
    prettified version of the ID if the game's localisation has no entry for it.
    loc_prefix is prepended to the ID for IDs stored without their localisation prefix.
    """
    mapping = get_global_renderer().name_mapping
    for key in (f"{loc_prefix}{object_id}", f"{loc_prefix}{object_id}_name"):
        if key in mapping:
            localised = lookup_key(key)
            if localised:
                return localised
    return convert_id_to_name(object_id, remove_prefix)


@functools.lru_cache(maxsize=2**8)
def lookup_anomaly_category(category: str) -> str:
    """Localised anomaly category: the key itself, then its _CAT variant, then a prettified ID."""
    mapping = get_global_renderer().name_mapping
    for key in (category, f"{category}_CAT"):
        if key in mapping:
            localised = lookup_key(key)
            if localised:
                return localised
    return convert_id_to_name(category, "category")


@functools.lru_cache(maxsize=2**8)
def lookup_faction_type(faction_type: str) -> str:
    """
    Localised name of a political faction type. Secret society types carry their guiding
    ethic as a suffix (the_masquerade_xenophile) that their loc key (pft_the_masquerade) lacks.
    """
    mapping = get_global_renderer().name_mapping
    key = f"pft_{faction_type}"
    base_key, _, ethic = key.rpartition("_")
    if key not in mapping and base_key in mapping and f"ethic_{ethic}" in mapping:
        key = base_key
    return lookup_key(key)


_BLOCK_START_RE = re.compile(r"([A-Za-z0-9_]+)\s*=\s*\{")
_FIELD_RE = re.compile(r'([A-Za-z0-9_]+)\s*=\s*"?([A-Za-z0-9_.]+)"?')


def parse_top_level_fields(lines: Iterable[str], field: str) -> dict[str, str]:
    """Maps each top-level block of a game script file to the value of its own (not nested) field."""
    values = {}
    block, depth = None, 0
    for line in lines:
        line = line.split("#", 1)[0]
        if depth == 0:
            match = _BLOCK_START_RE.match(line)
            block = match.group(1) if match else None
        elif depth == 1 and block is not None:
            match = _FIELD_RE.match(line.strip())
            if match and match.group(1) == field:
                values.setdefault(block, match.group(2))
        depth = max(0, depth + line.count("{") - line.count("}"))
    return values


def _read_common_scripts(subdir: str) -> Iterable[str]:
    """The text of each file common/<subdir>/*.txt of the game, then of enabled mods."""
    from stellarisdashboard import config

    try:
        data_dirs = [d for d in config.CONFIG.game_data_dirs if d is not None]
    except Exception:
        logger.warning("Could not determine the game data directories", exc_info=True)
        return
    for data_dir in data_dirs:
        for path in sorted((data_dir / "common" / subdir).glob("*.txt")):
            try:
                with open(path, "rt", encoding="utf-8-sig", errors="replace") as f:
                    yield f.read()
            except OSError:
                logger.warning(f"Could not read game file {path}")


@functools.lru_cache(maxsize=8)
def _common_block_fields(subdir: str, field: str) -> dict[str, str]:
    """The field per block over common/<subdir>/*.txt of the game and enabled mods; later files override."""
    values = {}
    for text in _read_common_scripts(subdir):
        values.update(parse_top_level_fields(text.splitlines(), field))
    return values


_SCRIPT_TOKEN_RE = re.compile(r'#[^\n]*|"[^"\n]*"|[{}]|[=<>]+|[^\s{}=<>"#]+')


def parse_script(text: str) -> list:
    """Parses game script into (key, value) pairs in file order; the value of a block is a list of pairs."""
    root = []
    stack = [root]
    key = None
    for token in _SCRIPT_TOKEN_RE.findall(text):
        if token[0] in "#=<>":
            continue
        if token == "{":
            block = []
            stack[-1].append((key, block))
            stack.append(block)
            key = None
        elif token == "}":
            if len(stack) > 1:
                stack.pop()
            key = None
        elif key is None:
            key = token.strip('"')
        else:
            stack[-1].append((key, token.strip('"')))
            key = None
    return root


def trigger_holds(trigger: list, facts: Optional[dict]) -> Optional[bool]:
    """Evaluates parsed trigger conditions against facts (scopes are nested dicts); None if unknown."""
    if not isinstance(trigger, list):
        return None
    results = [_condition_holds(key, value, facts or {}) for key, value in trigger]
    return False if False in results else None if None in results else True


def _condition_holds(key: str, value, facts: dict) -> Optional[bool]:
    if isinstance(value, list):
        if key in ("AND", "hidden_trigger"):
            return trigger_holds(value, facts)
        if key in ("OR", "NOT", "NOR"):
            results = [_condition_holds(k, v, facts) for k, v in value]
            any_holds = True if True in results else None if None in results else False
            return any_holds if key == "OR" or any_holds is None else not any_holds
        return trigger_holds(value, facts[key]) if isinstance(facts.get(key), dict) else None
    if key == "exists":
        return facts[value] is not None if value in facts else None
    known = facts.get(key)
    if known is None or isinstance(known, dict):
        return None
    if isinstance(known, (set, frozenset)):
        return value in known
    return known == (value == "yes")


def _script_text(value) -> Optional[str]:
    """A script value where text is expected; mods can put a block there."""
    return value if isinstance(value, str) else None


@functools.lru_cache(maxsize=1)
def _scripted_loc() -> dict[str, tuple[list, Optional[str]]]:
    """Every defined_text of common/scripted_loc by name: its [(trigger, key)] and its default key."""
    scripted = {}
    for text in _read_common_scripts("scripted_loc"):
        for block_type, block in parse_script(text):
            if block_type != "defined_text" or not isinstance(block, list):
                continue
            fields = dict(block)
            variants = []
            for field, variant in block:
                if field == "text" and isinstance(variant, list):
                    variant_fields = dict(variant)
                    variants.append((variant_fields.get("trigger", []), _script_text(variant_fields.get("localization_key"))))
            if isinstance(fields.get("name"), str):
                scripted[fields["name"]] = (variants, _script_text(fields.get("default")))
    return scripted


def scripted_loc_key(name: str, facts: Optional[dict] = None) -> Optional[str]:
    """The localisation key a defined_text picks: the first variant known to apply, else its default."""
    variants, default = _scripted_loc().get(name, ((), None))
    for trigger, key in variants:
        if trigger_holds(trigger, facts) is True:
            return key
    return default or (variants[0][1] if variants else None)


def ruler_title(gov_type: Optional[str]) -> Optional[str]:
    """The ruler title of a government type, None if unknown."""
    title = _common_block_fields("governments", "ruler_title").get(gov_type)
    return lookup_key(title) if title else None


def dig_site_stage_count(site_type: str) -> Optional[int]:
    """The number of chapters of an archaeological site type, None if the game files are unavailable."""
    stages = _common_block_fields("archaeological_site_types", "stages").get(site_type)
    return int(stages) if stages is not None and stages.isdigit() else None


@dataclasses.dataclass(frozen=True)
class SituationType:
    title: Optional[str]  # loc key of the name, if it differs from the situation key
    stages: tuple[str, ...]
    show_in_outliner: bool
    negative: bool  # whether reaching the end of the bar is the bad outcome (a deficit, a revolt)


@functools.lru_cache(maxsize=1)
def _situation_types() -> dict[str, SituationType]:
    """The situation types of common/situations by key."""
    types = {}
    for text in _read_common_scripts("situations"):
        for key, block in parse_script(text):
            if not isinstance(block, list):
                continue
            fields = dict(block)
            stages = fields.get("stages")
            types[key] = SituationType(
                title=_script_text(fields.get("title")),
                stages=tuple(stage for stage, _ in stages) if isinstance(stages, list) else (),
                show_in_outliner=fields.get("show_in_outliner") != "no",
                negative=fields.get("complete_category", fields.get("category")) == "negative",
            )
    return types


def situation_type(key: str) -> Optional[SituationType]:
    """The definition of a situation type, None if unknown."""
    return _situation_types().get(key)


def parse_script_items(text: str) -> list:
    """Like parse_script, but also preserves bare list tokens (e.g. `upgrade_from = { foo bar }`) as `(None, token)`."""
    root = []
    stack = [root]
    pending = None
    saw_op = False
    for token in _SCRIPT_TOKEN_RE.findall(text):
        if token[0] == "#":
            continue
        if token[0] in "=<>":
            saw_op = True
            continue
        if token == "{":
            block = []
            stack[-1].append((pending, block))
            stack.append(block)
            pending = None
            saw_op = False
        elif token == "}":
            if pending is not None:
                stack[-1].append((None, pending))
                pending = None
            saw_op = False
            if len(stack) > 1:
                stack.pop()
        else:
            val = token.strip('"')
            if pending is None:
                pending = val
                saw_op = False
            elif saw_op:
                stack[-1].append((pending, val))
                pending = None
                saw_op = False
            else:
                stack[-1].append((None, pending))
                pending = val
                saw_op = False
    if pending is not None:
        stack[-1].append((None, pending))
    return root


def _block_has_kv(block, key: str, value: str) -> bool:
    if not isinstance(block, list):
        return False
    for k, v in block:
        if k == key and v == value:
            return True
        if isinstance(v, list) and _block_has_kv(v, key, value):
            return True
    return False


def _collect_block_values(block, key: str) -> set[str]:
    found: set[str] = set()
    if not isinstance(block, list):
        return found
    for k, v in block:
        if k == key and isinstance(v, str):
            found.add(v)
        elif isinstance(v, list):
            found.update(_collect_block_values(v, key))
    return found


@functools.lru_cache(maxsize=1)
def _discovered_colonizable_planet_classes() -> frozenset[str]:
    return frozenset(
        pc
        for pc, val in _common_block_fields("planet_classes", "colonizable").items()
        if val == "yes"
    )


def colonizable_planet_classes() -> frozenset[str]:
    """Colonizable planet classes from common/planet_classes/*.txt, falling back to vanilla defaults."""
    return _discovered_colonizable_planet_classes() or frozenset(COLONIZABLE_PLANET_CLASSES)


@functools.lru_cache(maxsize=1)
def _discovered_real_country_types() -> frozenset[str]:
    return frozenset(
        ct
        for ct, val in _common_block_fields("country_types", "counts_for_victory").items()
        if val == "yes"
    )


def real_country_types() -> frozenset[str]:
    """Playable/major empire country types (counts_for_victory = yes), falling back to vanilla defaults."""
    return _discovered_real_country_types() or DEFAULT_REAL_COUNTRY_TYPES


@functools.lru_cache(maxsize=1)
def _discovered_end_game_crisis_types() -> frozenset[str]:
    return frozenset(
        ct
        for ct, val in _common_block_fields("country_types", "end_game_crisis").items()
        if val == "yes"
    )


def end_game_crisis_country_types() -> frozenset[str]:
    """Endgame crisis country types (end_game_crisis = yes), falling back to vanilla defaults."""
    return _discovered_end_game_crisis_types() or DEFAULT_END_GAME_CRISIS_TYPES


@functools.lru_cache(maxsize=1)
def _discovered_crisis_country_types() -> frozenset[str]:
    found: set[str] = set()
    for text in _read_common_scripts("scripted_triggers"):
        if "is_crisis_faction" not in text:
            continue
        for name, block in parse_script(text):
            if name == "is_crisis_faction" and isinstance(block, list):
                found.update(_collect_block_values(block, "is_country_type"))
    found.update(_discovered_end_game_crisis_types())
    return frozenset(found)


def crisis_country_types() -> frozenset[str]:
    """All crisis country types (is_crisis_faction scripted trigger + end_game_crisis), with vanilla fallback."""
    return _discovered_crisis_country_types() or DEFAULT_CRISIS_COUNTRY_TYPES


@functools.lru_cache(maxsize=1)
def megastructure_stages() -> dict[str, tuple[str, bool]]:
    """
    Major multi-stage megastructure upgrade chains from common/megastructures/*.txt.

    Maps each stage key to `(canonical_final_stage_key, is_finished)`. Only includes major
    multi-stage megastructures (those not marked `construction_blocks_and_blocked_by = none|self_type`,
    excluding ruined/restored/destroyed variants). Empty if game files are unavailable.
    """
    megas: dict[str, tuple[list[str], bool]] = {}
    for text in _read_common_scripts("megastructures"):
        for key, block in parse_script_items(text):
            if not key or not isinstance(block, list) or key.startswith("@"):
                continue
            fields: dict[str, object] = {}
            for fk, fv in block:
                if fk is not None and fk not in fields:
                    fields[fk] = fv
            if fields.get("construction_blocks_and_blocked_by") in ("none", "self_type"):
                continue
            if any(s in key for s in ("_ruined", "_restored", "_destroyed")):
                continue
            up = fields.get("upgrade_from")
            parents = (
                [v for _, v in up if isinstance(v, str)]
                if isinstance(up, list)
                else []
            )
            marks_complete = _block_has_kv(
                fields.get("on_build_complete"),
                "set_country_flag",
                "has_built_or_repaired_megastructure",
            )
            megas[key] = (parents, marks_complete)

    children: dict[str, list[str]] = {k: [] for k in megas}
    for key, (parents, _) in megas.items():
        for parent in parents:
            if parent in children:
                children[parent].append(key)

    stages: dict[str, tuple[str, bool]] = {}
    roots = [
        k
        for k, (parents, _) in megas.items()
        if not any(p in megas for p in parents) and children[k]
    ]
    for root in sorted(roots):
        comp: list[str] = []
        seen: set[str] = {root}
        queue = [root]
        while queue:
            cur = queue.pop(0)
            comp.append(cur)
            for ch in children[cur]:
                if ch not in seen:
                    seen.add(ch)
                    queue.append(ch)
        finished = {x for x in comp if not children[x] or megas[x][1]}
        if not finished:
            continue
        canonical = min(finished)
        for stage_key in comp:
            stages[stage_key] = (canonical, stage_key in finished)
    return stages


def _ship_hull_idx_from_slot(ship_class: str, slot_size: int) -> int:
    if ship_class == "shipclass_military_special" and slot_size >= 16:
        return 6  # colossus
    if slot_size <= 1:
        return 1  # corvette
    if slot_size == 2:
        return 2  # destroyer
    if slot_size == 3:
        return 3  # cruiser
    if slot_size <= 7:
        return 4  # battleship
    return 5  # titan


@functools.lru_cache(maxsize=1)
def ship_size_metadata() -> tuple[dict[str, int], frozenset[str]]:
    """
    Ship-size classification from common/ship_sizes/*.txt:
    - `ship_size_hulls`: fallback hull bucket (0..6) for designable military ships by fleet_slot_size
    - `science_ship_sizes`: ship sizes with `class = shipclass_science_ship`
    """
    hulls: dict[str, int] = {}
    science_ships: set[str] = set()
    for text in _read_common_scripts("ship_sizes"):
        for key, block in parse_script_items(text):
            if not key or not isinstance(block, list) or key.startswith("@"):
                continue
            fields: dict[str, object] = {}
            for fk, fv in block:
                if fk is not None and fk not in fields:
                    fields[fk] = fv
            ship_class = _script_text(fields.get("class"))
            if ship_class == "shipclass_science_ship":
                science_ships.add(key)
                continue
            if ship_class not in ("shipclass_military", "shipclass_military_special"):
                continue
            if fields.get("is_designable") == "no":
                continue
            if fields.get("is_civilian") == "yes" or fields.get("is_space_station") == "yes":
                continue
            slot_str = _script_text(fields.get("fleet_slot_size"))
            if slot_str is not None and slot_str.isdigit():
                hulls[key] = _ship_hull_idx_from_slot(ship_class, int(slot_str))
    return hulls, frozenset(science_ships)


@dataclasses.dataclass(frozen=True)
class ImporterMetadata:
    dig_site_stages: dict[str, int]
    hidden_situations: set[str]
    colonizable_planet_classes: set[str]
    real_country_types: set[str]
    crisis_country_types: set[str]
    end_game_crisis_types: set[str]
    megastructure_stages: dict[str, tuple[str, bool]]
    ship_size_hulls: dict[str, int]
    science_ship_sizes: set[str]

    def as_kwargs(self) -> dict:
        return {
            "dig_site_stages": self.dig_site_stages or None,
            "hidden_situations": self.hidden_situations or None,
            "colonizable_planet_classes": self.colonizable_planet_classes or None,
            "real_country_types": self.real_country_types or None,
            "crisis_country_types": self.crisis_country_types or None,
            "end_game_crisis_types": self.end_game_crisis_types or None,
            "megastructure_stages": self.megastructure_stages or None,
            "ship_size_hulls": self.ship_size_hulls or None,
            "science_ship_sizes": self.science_ship_sizes or None,
        }


def importer_metadata() -> ImporterMetadata:
    """Game-install metadata dynamically discovered for the native Rust importer."""
    dig_stages = {
        site_type: int(stages)
        for site_type, stages in _common_block_fields("archaeological_site_types", "stages").items()
        if stages is not None and stages.isdigit()
    }
    hidden_situations = {
        key for key, definition in _situation_types().items() if not definition.show_in_outliner
    }
    ship_hulls, science_ships = ship_size_metadata()
    return ImporterMetadata(
        dig_site_stages=dig_stages,
        hidden_situations=hidden_situations,
        colonizable_planet_classes=set(_discovered_colonizable_planet_classes()),
        real_country_types=set(_discovered_real_country_types()),
        crisis_country_types=set(_discovered_crisis_country_types()),
        end_game_crisis_types=set(_discovered_end_game_crisis_types()),
        megastructure_stages=dict(megastructure_stages()),
        ship_size_hulls=dict(ship_hulls),
        science_ship_sizes=set(science_ships),
    )


def clear_game_info_caches() -> None:
    """Clears all cached game-file metadata (e.g. when game_data_dirs changes)."""
    _common_block_fields.cache_clear()
    _scripted_loc.cache_clear()
    _situation_types.cache_clear()
    _first_contact_stages.cache_clear()
    _discovered_colonizable_planet_classes.cache_clear()
    _discovered_real_country_types.cache_clear()
    _discovered_end_game_crisis_types.cache_clear()
    _discovered_crisis_country_types.cache_clear()
    megastructure_stages.cache_clear()
    ship_size_metadata.cache_clear()


def situation_name(key: str) -> str:
    """The name of a situation type, e.g. "Planetary Revolt": its own name if that needs no target, else its type name."""
    definition = situation_type(key)
    for loc_key in (definition.title if definition else None, key, f"{key}_type"):
        text = loc_template(loc_key) if loc_key else None
        if text and "[" not in text:
            return lookup_key(loc_key)
    return convert_id_to_name(key, remove_prefix="situation")


_GENERIC_STAGE_RE = re.compile(r"stage_\d+(_alt)?|high_level")


def situation_stage_name(key: str, stage: int) -> Optional[str]:
    """The name of a situation's stage (0-based), None for generic ones like "Stage II"."""
    definition = situation_type(key)
    if definition is None or not 0 <= stage < len(definition.stages):
        return None
    stage_key = definition.stages[stage]
    if _GENERIC_STAGE_RE.fullmatch(stage_key):
        return None
    return lookup_key_if_known(stage_key)


@functools.lru_cache(maxsize=1)
def _first_contact_stages() -> dict[str, list[tuple[Optional[str], Optional[str]]]]:
    """(icon, summary) of each outcome (stage_event) per first contact stage; the stage's icon is the default."""
    stages = {}
    for text in _read_common_scripts("first_contact"):
        for stage, block in parse_script(text):
            if not isinstance(block, list):
                continue
            fields = dict(block)
            outcomes = [dict(event) for field, event in block if field == "stage_event" and isinstance(event, list)]
            stages[stage] = [
                (_script_text(outcome.get("icon", fields.get("icon"))), _script_text(outcome.get("summary")))
                for outcome in outcomes
            ] or [(_script_text(fields.get("icon")), None)]
    return stages


def first_contact_stage_role(stage: str) -> Optional[str]:
    """The role of a first contact stage from its icons (starter, progress, success, question, fail), the first of those."""
    icons = {icon for icon, _ in _first_contact_stages().get(stage, ()) if icon}
    roles = {icon.removeprefix("GFX_firstcontact_icon_").removeprefix("warship_") for icon in icons}
    return next((role for role in ("starter", "progress", "success", "question", "fail") if role in roles), None)


def shared_clause(texts: list[str]) -> str:
    """The start of the first sentence shared by all texts, if it has at least three words."""
    words = []
    for parts in zip(*(text.split() for text in texts)):
        if len(set(parts)) > 1:
            break
        words.append(parts[0])
        if parts[0].endswith("."):
            break
    return " ".join(words) if len(words) >= 3 else ""


_FIRST_PERSON_RE = re.compile(r"\b(we|us|our)\b", re.I)


def first_contact_stage_summary(stage: str, values: dict) -> Optional[str]:
    """
    The game's text for a first contact stage as a third-person phrase: the summary of its outcomes, or what
    those share since saves don't tell the outcome. None if there is no such phrase or it needs other values.
    """
    mapping = get_global_renderer().name_mapping
    summaries = []
    for _, key in _first_contact_stages().get(stage, ()):
        text = mapping.get(key) if key else None
        while text and (reference := re.fullmatch(r"\$(\w+)\$", text)):
            text = mapping.get(reference.group(1))
        if text and text not in summaries:
            summaries.append(text)
    text = summaries[0] if len(summaries) == 1 else shared_clause(summaries) if summaries else ""
    text = text.removeprefix("Our ")
    if not text or _FIRST_PERSON_RE.search(text) or not set(scripted_re.findall(text)) <= set(values):
        return None
    if text[0].isalpha():
        text = text[0].lower() + text[1:]
    return render_loc_text(text, values=values).rstrip(".").replace("the The ", "the ")


_KEY_LIKE_RE = re.compile(r"[A-Za-z0-9_.]+")


@functools.lru_cache(maxsize=2**12)
def render_name_or_prettify(name_json: str) -> str:
    """
    Like render_name, but a name that is just a localisation key without any entry in
    the game's localisation (e.g. secret society factions) is prettified instead of
    being shown as the raw key.
    """
    try:
        name = json.loads(name_json)
    except (json.JSONDecodeError, TypeError):
        return str(name_json)
    is_bare_key = isinstance(name, str)
    if is_bare_key:
        name = {"key": name}
    if isinstance(name, dict):
        key = name.get("key")
        if (
            isinstance(key, str)
            and name.get("literal") != "yes"
            and "value" not in name
            and not name.get("variables")
            and key not in get_global_renderer().name_mapping
            and "_" in key
            and _KEY_LIKE_RE.fullmatch(key)
        ):
            return convert_id_to_name(key.replace(".", "_"), remove_prefix="NAME")
        if is_bare_key:
            return get_global_renderer().render_from_dict(name)
    return render_name(name_json)


def get_global_renderer() -> NameRenderer:
    global global_renderer
    if global_renderer is None:
        with _renderer_lock:
            if global_renderer is None:  # double-checked
                from stellarisdashboard import config

                renderer = NameRenderer(config.CONFIG.localization_files)
                renderer.load_name_mapping()
                # publish only once loaded, so no thread sees a half-loaded renderer
                global_renderer = renderer
                # drop names cached against the old renderer
                render_name.cache_clear()
                lookup_id_name.cache_clear()
                lookup_faction_type.cache_clear()
                render_name_or_prettify.cache_clear()
    return global_renderer


DEFAULT_REAL_COUNTRY_TYPES = frozenset({
    "default",
    "fallen_empire",
    "awakened_fallen_empire",
})

DEFAULT_END_GAME_CRISIS_TYPES = frozenset({
    "swarm",
    "extradimensional",
    "extradimensional_2",
    "extradimensional_3",
    "ai_empire",
    "synth_queen",
    "awakened_synth_queen",
    "synth_queen_storm",
})

DEFAULT_CRISIS_COUNTRY_TYPES = DEFAULT_END_GAME_CRISIS_TYPES | frozenset({
    "gray_goo",
    "awakened_marauders",
    "voidworms_crisis",
})

COLONIZABLE_PLANET_CLASSES_PLANETS = {
    "pc_desert",
    "pc_arid",
    "pc_savannah",
    "pc_tropical",
    "pc_continental",
    "pc_ocean",
    "pc_tundra",
    "pc_arctic",
    "pc_alpine",
    "pc_volcanic",
    "pc_gaia",
    "pc_nuked",
    "pc_machine",
    "pc_hive",
    "pc_relic",
    "pc_city",
    "pc_nanotech",
    "pc_cosmogenesis_world",
    "pc_ark",
}
COLONIZABLE_PLANET_CLASSES_MEGA_STRUCTURES = {
    "pc_ringworld_habitable",
    "pc_shattered_ring_habitable",
    "pc_habitat",
    "pc_crystal_habitat",
    "pc_warden_guardian",
}

# Planet classes for the planetary diversity mod
# (see https://steamcommunity.com/workshop/filedetails/discussion/1466534202/3397295779078104093/)
COLONIZABLE_PLANET_CLASSES_PD_PLANETS = {
    "pc_antarctic",
    "pc_deadcity",
    "pc_retinal",
    "pc_irradiated_terrestrial",
    "pc_lush",
    "pc_geocrystalline",
    "pc_marginal",
    "pc_irradiated_marginal",
    "pc_marginal_cold",
    "pc_crystal",
    "pc_floating",
    "pc_graveyard",
    "pc_mushroom",
    "pc_city",
    "pc_archive",
    "pc_biolumen",
    "pc_technoorganic",
    "pc_tidallylocked",
    "pc_glacial",
    "pc_frozen_desert",
    "pc_steppe",
    "pc_hadesert",
    "pc_boreal",
    "pc_sandsea",
    "pc_subarctic",
    "pc_geothermal",
    "pc_cascadian",
    "pc_swamp",
    "pc_mangrove",
    "pc_desertislands",
    "pc_mesa",
    "pc_oasis",
    "pc_hajungle",
    "pc_methane",
    "pc_ammonia",
}
COLONIZABLE_PLANET_CLASSES = (
    COLONIZABLE_PLANET_CLASSES_PLANETS
    | COLONIZABLE_PLANET_CLASSES_MEGA_STRUCTURES
    | COLONIZABLE_PLANET_CLASSES_PD_PLANETS
)

DESTROYED_BY_WEAPONS_PLANET_CLASSES = {
    "pc_shattered",
    "pc_shielded",
    "pc_ringworld_shielded",
    "pc_habitat_shielded",
    "pc_ringworld_habitable_damaged",
}
DESTROYED_BY_EVENTS_AND_CRISES_PLANET_CLASSES = {
    "pc_egg_cracked",
    # not pc_shrouded: phase-shifting worlds cycle in and out of it
    "pc_ai",
    "pc_infested",
    "pc_gray_goo",
}
DESTROYED_PLANET_CLASSES = (
    DESTROYED_BY_WEAPONS_PLANET_CLASSES | DESTROYED_BY_EVENTS_AND_CRISES_PLANET_CLASSES
)


def is_destroyed_planet(planet_class):
    return planet_class in DESTROYED_PLANET_CLASSES


def is_colonizable_planet(planet_class):
    return planet_class in colonizable_planet_classes()


def is_colonizable_megastructure(planet_class):
    return planet_class in COLONIZABLE_PLANET_CLASSES_MEGA_STRUCTURES


LOWERCASE_WORDS = {"the", "in", "of", "for", "is", "over", "under"}
WORD_REPLACEMENT = {
    "Ai": "AI",
    "Ftl": "FTL",
    "Tb": "Tile Blocker",
    "Communations": "Communications",  # the game's own spelling in saves
}


def convert_id_to_name(object_id: str, remove_prefix="") -> str:
    words = [word for word in object_id.split("_") if word != remove_prefix]
    words = [
        word.capitalize() if i == 0 or word not in LOWERCASE_WORDS else word
        for i, word in enumerate(words)
    ]
    words = [WORD_REPLACEMENT.get(word, word) for word in words]
    return " ".join(words)
