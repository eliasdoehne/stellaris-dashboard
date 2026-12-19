use crate::loc::{convert_id_to_name, Localizer};
use crate::templates::html_escape;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Category {
    Warfare = 0,
    Diplomacy = 1,
    Galaxy = 2,
    Expansion = 3,
    Science = 4,
    Statecraft = 5,
    Leaders = 6,
    Exploration = 7,
}

impl Category {
    pub const ALL: [Category; 8] = [
        Category::Warfare,
        Category::Diplomacy,
        Category::Galaxy,
        Category::Expansion,
        Category::Science,
        Category::Statecraft,
        Category::Leaders,
        Category::Exploration,
    ];

    pub fn slug(self) -> &'static str {
        match self {
            Category::Warfare => "warfare",
            Category::Diplomacy => "diplomacy",
            Category::Galaxy => "galaxy",
            Category::Expansion => "expansion",
            Category::Science => "science",
            Category::Statecraft => "statecraft",
            Category::Leaders => "leaders",
            Category::Exploration => "exploration",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Category::Warfare => "Warfare",
            Category::Diplomacy => "Diplomacy",
            Category::Galaxy => "Galaxy",
            Category::Expansion => "Expansion",
            Category::Science => "Science",
            Category::Statecraft => "Statecraft",
            Category::Leaders => "Leaders",
            Category::Exploration => "Exploration",
        }
    }

    pub fn from_slug(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "warfare" => Some(Category::Warfare),
            "diplomacy" => Some(Category::Diplomacy),
            "galaxy" => Some(Category::Galaxy),
            "expansion" => Some(Category::Expansion),
            "science" => Some(Category::Science),
            "statecraft" => Some(Category::Statecraft),
            "leaders" => Some(Category::Leaders),
            "exploration" => Some(Category::Exploration),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tier {
    Trivia = 1,
    Routine = 2,
    Major = 3,
    Headline = 4,
}

pub const ENVOY_EVENT_TYPES: &[&str] = &[
    "envoy_community",
    "envoy_federation",
    "envoy_improving_relations",
    "envoy_harming_relations",
];

pub const MIRRORED_CONTACT_TYPES: &[&str] = &["first_contact", "first_contact_process"];

pub fn is_envoy_type(event_type: &str) -> bool {
    ENVOY_EVENT_TYPES.contains(&event_type)
}

pub fn is_mirrored_contact(event_type: &str) -> bool {
    MIRRORED_CONTACT_TYPES.contains(&event_type)
}

pub fn is_span_type(event_type: &str) -> bool {
    matches!(
        event_type,
        "first_contact_process"
            | "espionage_operation"
            | "formed_federation"
            | "defensive_pact"
            | "non_aggression_pact"
            | "commercial_pact"
            | "research_agreement"
            | "migration_treaty"
            | "embassy"
            | "closed_borders"
            | "received_closed_borders"
            | "sent_rivalry"
            | "received_rivalry"
            | "became_subject"
            | "federation_president"
            | "envoy_community"
            | "envoy_federation"
            | "envoy_improving_relations"
            | "envoy_harming_relations"
            | "joined_galactic_community"
            | "joined_galactic_council"
            | "left_galactic_community"
            | "left_galactic_council"
            | "galactic_custodian"
            | "megastructure_construction"
            | "colonization"
            | "terraforming"
            | "researched_technology"
            | "special_project"
            | "situation"
            | "edict"
            | "agenda_preparation"
            | "ruled_empire"
            | "councilor"
            | "faction_leader"
            | "governed_sector"
            | "governed_planet"
            | "fleet_command"
    )
}

pub fn event_meta(event_type: &str) -> (Category, Tier) {
    match event_type {
        // Warfare
        "war" | "peace" => (Category::Warfare, Tier::Headline),
        "conquered_system" | "founded_with_system" | "lost_system" => (Category::Warfare, Tier::Major),
        "fleet_combat" | "army_combat" => (Category::Warfare, Tier::Routine),
        // Diplomacy
        "formed_federation" | "founded_federation" | "joined_federation" | "left_federation"
        | "dissolved_federation" => (Category::Diplomacy, Tier::Headline),
        "first_contact" | "first_contact_process" | "completed_espionage_operation"
        | "defensive_pact" | "became_subject" | "federation_level_up" | "federation_renamed" => {
            (Category::Diplomacy, Tier::Major)
        }
        "first_contact_stage" | "espionage_operation" | "non_aggression_pact"
        | "commercial_pact" | "research_agreement" | "migration_treaty" | "embassy"
        | "closed_borders" | "sent_rivalry" | "federation_president" | "envoy_community"
        | "envoy_federation" | "envoy_improving_relations" | "envoy_harming_relations" => {
            (Category::Diplomacy, Tier::Routine)
        }
        "received_closed_borders" | "received_rivalry" => (Category::Diplomacy, Tier::Trivia),
        // Galaxy
        "galactic_custodian" | "country_destroyed" | "galactic_crisis" => (Category::Galaxy, Tier::Headline),
        "joined_galactic_community" | "joined_galactic_council" | "left_galactic_community"
        | "left_galactic_council" | "galactic_resolution_passed" => (Category::Galaxy, Tier::Major),
        "voted_for_resolution" | "voted_against_resolution" => (Category::Galaxy, Tier::Routine),
        // Expansion
        "planet_destroyed" => (Category::Expansion, Tier::Headline),
        "megastructure_construction" | "habitat_ringworld_construction" | "colonization"
        | "capital_relocation" => (Category::Expansion, Tier::Major),
        "terraforming" | "expanded_to_system" | "planetary_unrest" => (Category::Expansion, Tier::Routine),
        "sector_creation" => (Category::Expansion, Tier::Trivia),
        // Science
        "pre_ftl_age_change" => (Category::Science, Tier::Major),
        "researched_technology" => (Category::Science, Tier::Routine),
        "discovered_new_system" => (Category::Science, Tier::Trivia),
        // Exploration
        "excavated_dig_site" | "explored_astral_rift" | "acquired_relic"
        | "destroyed_leviathan" => (Category::Exploration, Tier::Major),
        "discovered_anomaly" | "researched_anomaly" | "special_project" => {
            (Category::Exploration, Tier::Routine)
        }
        // Statecraft
        "situation" | "situation_stage" | "crisis_level_up" | "ascension_perk"
        | "government_reform" | "species_rights_reform" => (Category::Statecraft, Tier::Major),
        "empire_renamed" | "new_faction" | "new_policy" | "changed_policy" | "tradition"
        | "agenda_launch" => (Category::Statecraft, Tier::Routine),
        "edict" | "agenda_preparation" => (Category::Statecraft, Tier::Trivia),
        // Leaders
        "ruled_empire" | "leader_died" => (Category::Leaders, Tier::Major),
        "leader_recruited" | "councilor" | "gained_trait" | "lost_trait"
        | "leader_left_country" => (Category::Leaders, Tier::Routine),
        "faction_leader" | "governed_sector" | "governed_planet" | "fleet_command"
        | "level_up" | "leader_changed_ethic" => (Category::Leaders, Tier::Trivia),
        _ => (Category::Statecraft, Tier::Trivia),
    }
}

pub fn storyline_meta(storyline_type: &str) -> (Category, Tier) {
    match storyline_type {
        "dig_site" | "astral_rift" => (Category::Exploration, Tier::Major),
        "first_contact" => (Category::Diplomacy, Tier::Major),
        "situation" => (Category::Statecraft, Tier::Major),
        _ => (Category::Statecraft, Tier::Major),
    }
}

pub fn event_types_matching(cats: &[Category], min_tier: Tier) -> Vec<&'static str> {
    const ALL_TYPES: &[&str] = &[
        "war", "peace", "conquered_system", "founded_with_system", "lost_system",
        "fleet_combat", "army_combat",
        "first_contact", "first_contact_stage", "first_contact_process",
        "espionage_operation", "completed_espionage_operation",
        "formed_federation", "founded_federation", "joined_federation",
        "left_federation", "dissolved_federation", "defensive_pact",
        "non_aggression_pact", "commercial_pact", "research_agreement",
        "migration_treaty", "embassy", "closed_borders", "received_closed_borders",
        "sent_rivalry", "received_rivalry", "became_subject",
        "federation_president", "federation_level_up", "federation_renamed",
        "envoy_community", "envoy_federation", "envoy_improving_relations",
        "envoy_harming_relations",
        "joined_galactic_community", "joined_galactic_council",
        "left_galactic_community", "left_galactic_council",
        "galactic_resolution_passed", "galactic_custodian", "country_destroyed",
        "voted_for_resolution", "voted_against_resolution", "galactic_crisis",
        "megastructure_construction", "planet_destroyed",
        "habitat_ringworld_construction", "colonization", "capital_relocation",
        "terraforming", "expanded_to_system", "sector_creation", "planetary_unrest",
        "discovered_new_system", "researched_technology", "pre_ftl_age_change",
        "discovered_anomaly", "researched_anomaly", "excavated_dig_site",
        "explored_astral_rift", "acquired_relic", "special_project",
        "destroyed_leviathan",
        "situation", "situation_stage", "crisis_level_up", "ascension_perk",
        "government_reform", "empire_renamed", "species_rights_reform",
        "new_faction", "new_policy", "changed_policy", "tradition",
        "agenda_launch", "edict", "agenda_preparation",
        "ruled_empire", "leader_died", "leader_recruited", "councilor",
        "gained_trait", "lost_trait", "leader_left_country", "faction_leader",
        "governed_sector", "governed_planet", "fleet_command", "level_up",
        "leader_changed_ethic",
    ];
    ALL_TYPES
        .iter()
        .copied()
        .filter(|t| {
            let (c, tier) = event_meta(t);
            tier >= min_tier && cats.contains(&c)
        })
        .collect()
}

pub fn leader_class_label(cls: &str) -> String {
    match cls {
        "scientist" => "Scientist".into(),
        "commander" => "Commander".into(),
        "admiral" => "Admiral".into(),
        "general" => "General".into(),
        "governor" => "Governor".into(),
        "official" => "Official".into(),
        "ruler" => "Ruler".into(),
        "envoy" => "Envoy".into(),
        other => convert_id_to_name(other, ""),
    }
}

pub fn has_own_article(name: &str) -> bool {
    name.to_ascii_lowercase().starts_with("the ")
}

pub fn the_link(plain_name: &str, link_html: &str, cap: bool) -> String {
    if has_own_article(plain_name) {
        link_html.to_string()
    } else if cap {
        format!("The {}", link_html)
    } else {
        format!("the {}", link_html)
    }
}

pub fn starts_with_vowel(s: &str) -> bool {
    matches!(
        s.trim_start_matches('"').chars().next().map(|c| c.to_ascii_lowercase()),
        Some('a' | 'e' | 'i' | 'o' | 'u')
    )
}

pub fn crisis_phrase(key: &str) -> Option<&'static str> {
    Some(match key {
        "unbidden_arrived" => "came through a dimensional portal and invaded the galaxy, starting the end-game crisis.",
        "aberrant_arrived" => "came through a second dimensional portal.",
        "vehement_arrived" => "came through a third dimensional portal.",
        "unbidden_portal_destroyed" | "aberrant_portal_destroyed" | "vehement_portal_destroyed" => "lost their dimensional portal.",
        "extradimensional_defeated" => "were defeated, ending the extradimensional invasion.",
        "prethoryn_arrived" => "arrived from beyond the galaxy, starting the end-game crisis.",
        "prethoryn_defeated" => "were defeated, ending the Prethoryn invasion.",
        "contingency_activated" => "awoke, starting the end-game crisis.",
        "contingency_defeated" => "were defeated when their last machine world fell.",
        "synth_queen_arrived" => "appeared, starting the end-game crisis.",
        "synth_queen_war" => "declared war on the galaxy.",
        "synth_queen_victorious" => "prevailed over the galaxy.",
        "synth_queen_defeated" => "were defeated, ending the crisis.",
        "gray_tempest_arrived" => "emerged as the Gray Tempest.",
        "gray_tempest_defeated" => "were defeated, ending the Gray Tempest.",
        "voidworm_plague_started" => "spread across the galaxy, starting the Voidworm Plague.",
        "voidworm_plague_ended" => "receded, ending the Voidworm Plague.",
        "great_khan_rose" => "united under the Great Khan and set out to conquer the galaxy.",
        "great_khan_defeated" => "lost the Great Khan's armada in battle; the Khan fled to raise a new one.",
        "great_khan_died" => "lost the Great Khan, who died, leaving the horde without its leader.",
        "war_in_heaven_started" => "entered the War in Heaven.",
        "war_in_heaven_ended" => "saw the War in Heaven end.",
        "crisis_stage_2" => "spread, escalating the crisis to stage 2 of 4.",
        "crisis_stage_3" => "spread further, escalating the crisis to stage 3 of 4.",
        "crisis_stage_4" => "overran the galaxy, escalating the crisis to its final stage.",
        "declared_crisis" => "were declared a crisis to the galaxy.",
        "fallen_empire_awakened" => "awoke from their long slumber.",
        "fallen_empire_awakened_upstart" => "awoke from their long slumber, alarmed by the rise of the younger empires.",
        "fallen_empire_awakened_guardian" => "awoke from their long slumber to guard the galaxy against the end-game crisis.",
        "war_in_heaven_ruled_out" => "awoke without an ancient rival, so no War in Heaven will follow.",
        "war_in_heaven_rival_chosen" => "were chosen as the ancient rival of the awakened empire, fated to wake and contest it.",
        "ancient_rival_woke" => "awoke as the ancient rival of the awakened empire, setting the War in Heaven in motion.",
        "nonaligned_league_formed" => "founded the League of Non-Aligned Powers, to stay out of the War in Heaven.",
        "nonaligned_league_war" => "led the League of Non-Aligned Powers into war against the awakened empires.",
        "fallen_empire_lost_war" => "lost a war, shattering the myth of Fallen Empire invincibility.",
        _ => return None,
    })
}

pub struct SentenceCtx<'a> {
    pub event_type: &'a str,
    pub desc_raw: &'a str,
    pub desc_rendered: String,
    pub country: Option<(String, String)>,        // (plain, link_html)
    pub target: Option<(String, String)>,         // (plain, link_html)
    pub leader: Option<(String, String, String)>, // (class_label, plain, link_html)
    pub leaders: Vec<(String, String, String)>,
    pub other_envoys: i64,
    pub assignment_count: usize,
    pub system: Option<(String, String)>,
    pub planet: Option<(String, String, Option<String>)>, // (plain, link_html, class_label)
    pub war: Option<(String, String, bool)>,              // (plain, link_html, has_ingame_name)
    pub federation_name: Option<String>,
    pub federation_title: Option<String>,
    pub faction_name: Option<String>,
    pub fleet_name: Option<(String, bool)>, // (name, is_civilian)
    pub end_date: Option<String>,
    pub combat: Option<CombatInfo>,
    pub loc: &'a Localizer,
}

pub struct CombatInfo {
    pub attackers: Vec<(String, String)>,
    pub defenders: Vec<(String, String)>,
    pub attacker_victory: bool,
    pub att_exh: String,
    pub def_exh: String,
}

fn join_and(items: &[String]) -> String {
    match items.len() {
        0 => String::new(),
        1 => items[0].clone(),
        2 => format!("{} and {}", items[0], items[1]),
        _ => format!("{}, and {}", items[..items.len() - 1].join(", "), items[items.len() - 1]),
    }
}

fn fmt_leader(l: &(String, String, String)) -> String {
    format!("{} {}", html_escape(&l.0), l.2)
}

fn fmt_planet_with_class(p: &(String, String, Option<String>)) -> String {
    match &p.2 {
        Some(cls) => format!("the {} {}", html_escape(cls), p.1),
        None => p.1.clone(),
    }
}

fn fmt_war(w: &(String, String, bool)) -> String {
    if w.2 {
        w.1.clone()
    } else {
        format!("{} war", w.1)
    }
}

pub fn render_event_sentence(ctx: &SentenceCtx<'_>) -> String {
    let c_plain = ctx.country.as_ref().map(|x| x.0.as_str()).unwrap_or("Unknown");
    let c_link = ctx.country.as_ref().map(|x| x.1.as_str()).unwrap_or("Unknown");
    let t_plain = ctx.target.as_ref().map(|x| x.0.as_str()).unwrap_or("Unknown");
    let t_link = ctx.target.as_ref().map(|x| x.1.as_str()).unwrap_or("Unknown");
    let the_c_cap = the_link(c_plain, c_link, true);
    let the_c = the_link(c_plain, c_link, false);
    let the_t = the_link(t_plain, t_link, false);
    let ruled = if let Some(ref l) = ctx.leader {
        format!("Under {}, {}", fmt_leader(l), the_c)
    } else {
        the_c_cap.clone()
    };
    let leader_subj = ctx
        .leader
        .as_ref()
        .map(fmt_leader)
        .unwrap_or_else(|| "An unknown leader".into());
    let leader_obj = ctx
        .leader
        .as_ref()
        .map(fmt_leader)
        .unwrap_or_else(|| "an unknown leader".into());
    let in_sys = ctx
        .system
        .as_ref()
        .map(|s| format!(" in the {} system", s.1))
        .unwrap_or_default();
    let during_war = ctx
        .war
        .as_ref()
        .map(|w| format!(" during the {}", fmt_war(w)))
        .unwrap_or_default();
    let war_str = ctx.war.as_ref().map(fmt_war).unwrap_or_else(|| "war".into());
    let desc = html_escape(&ctx.desc_rendered);

    let envoys_str = || -> String {
        if !ctx.leaders.is_empty() {
            let parts: Vec<String> = ctx.leaders.iter().map(fmt_leader).collect();
            if ctx.other_envoys > 0 {
                let noun = if ctx.other_envoys == 1 { "envoy" } else { "envoys" };
                format!("{} and {} other {}", parts.join(", "), ctx.other_envoys, noun)
            } else {
                join_and(&parts)
            }
        } else {
            leader_obj.clone()
        }
    };
    let envoy_suffix = if ctx.assignment_count > 1 {
        format!(" ({} assignments).", ctx.assignment_count)
    } else {
        ".".into()
    };

    match ctx.event_type {
        "war" => match ctx.desc_raw {
            "primary" => format!("{} entered the {} as a primary party.", ruled, war_str),
            "overlord" => format!("{} entered the {}, called in by their overlord {}.", ruled, war_str, the_t),
            "subject" => format!("{} entered the {}, called in by their subject {}.", ruled, war_str, the_t),
            "secret_fealty" => format!("{} entered the {}, called in by their secret overlord {}.", ruled, war_str, the_t),
            "offensive" => format!("{} entered the {}, attacking alongside {}.", ruled, war_str, the_t),
            "defensive" => format!("{} entered the {}, honoring their defensive pact with {}.", ruled, war_str, the_t),
            "alliance" => format!("{} entered the {}, honoring their alliance with {}.", ruled, war_str, the_t),
            "guarantee" => format!("{} entered the {}, honoring their guarantee of independence for {}.", ruled, war_str, the_t),
            "trade_deal" => format!("{} entered the {}, honoring a deal with {}.", ruled, war_str, the_t),
            _ if ctx.target.is_some() => format!("{} entered the {}, called in by {}.", ruled, war_str, the_t),
            _ => format!("{} entered the {}.", ruled, war_str),
        },
        "peace" => format!("{} made peace in the {}.", ruled, war_str),
        "conquered_system" => {
            let sys = ctx.system.as_ref().map(|s| s.1.as_str()).unwrap_or("unknown");
            let from = if ctx.target.is_some() { format!(" from {}", the_t) } else { String::new() };
            format!("{} conquered the {} system{}{}.", the_c_cap, sys, from, during_war)
        }
        "founded_with_system" => {
            let sys = ctx.system.as_ref().map(|s| s.1.as_str()).unwrap_or("unknown");
            let held = if ctx.target.is_some() { format!(", formerly held by {}", the_t) } else { String::new() };
            format!("{} was founded with the {} system{}.", the_c_cap, sys, held)
        }
        "lost_system" => {
            let sys = ctx.system.as_ref().map(|s| s.1.as_str()).unwrap_or("unknown");
            if ctx.target.is_some() {
                format!("{} lost control of the {} system to {}.", the_c_cap, sys, the_t)
            } else {
                format!("{} lost control of the {} system, leaving it unclaimed.", the_c_cap, sys)
            }
        }
        "fleet_combat" | "army_combat" => {
            let Some(ref cb) = ctx.combat else {
                return format!("{} fought a battle{}.", the_c_cap, in_sys);
            };
            let att_cap: Vec<String> = cb.attackers.iter().enumerate().map(|(i, (p, l))| the_link(p, l, i == 0)).collect();
            let att_low: Vec<String> = cb.attackers.iter().map(|(p, l)| the_link(p, l, false)).collect();
            let def_cap: Vec<String> = cb.defenders.iter().enumerate().map(|(i, (p, l))| the_link(p, l, i == 0)).collect();
            let def_low: Vec<String> = cb.defenders.iter().map(|(p, l)| the_link(p, l, false)).collect();
            let exh = format!(" (exhaustion: attackers {}, defenders {}).", cb.att_exh, cb.def_exh);
            if ctx.event_type == "army_combat" {
                let planet_str = ctx.planet.as_ref().map(|p| format!("the planet {}", p.1)).unwrap_or_else(|| "a planet".into());
                if cb.attacker_victory {
                    format!("{} invaded {}{}, defeating {}{}{}", join_and(&att_cap), planet_str, in_sys, join_and(&def_low), during_war, exh)
                } else {
                    format!("{} fought off an invasion of {}{} by {}{}{}", join_and(&def_cap), planet_str, in_sys, join_and(&att_low), during_war, exh)
                }
            } else if cb.attacker_victory {
                format!("{} defeated {} in a space battle{}{}{}", join_and(&att_cap), join_and(&def_low), in_sys, during_war, exh)
            } else {
                format!("{} repelled an attack by {} in a space battle{}{}{}", join_and(&def_cap), join_and(&att_low), in_sys, during_war, exh)
            }
        }
        "first_contact" => format!("{} established first contact with {}.", ruled, the_t),
        "first_contact_stage" => format!("{}'s first contact with {}: {}.", the_c_cap, the_t, desc),
        "first_contact_process" => {
            let verb = match ctx.desc_raw {
                "in_progress" => "began first contact with",
                "aborted" => "abandoned first contact with",
                _ => "made first contact with",
            };
            format!("{} {} {}{}.", the_c_cap, verb, the_t, in_sys)
        }
        "espionage_operation" => format!(r#"{} ran the "{}" operation against {}."#, the_c_cap, desc, the_t),
        "completed_espionage_operation" => format!(r#"{} completed the "{}" operation against {}."#, the_c_cap, desc, the_t),
        "formed_federation" => format!(r#"{} allied with {} in the "{}" federation."#, ruled, the_t, desc),
        "founded_federation" => {
            let fname = html_escape(ctx.federation_name.as_deref().unwrap_or(&ctx.desc_rendered));
            format!(r#"{} founded the "{}" federation."#, the_c_cap, fname)
        }
        "joined_federation" => {
            let fname = html_escape(ctx.federation_name.as_deref().unwrap_or(&ctx.desc_rendered));
            format!(r#"{} joined the "{}" federation."#, the_c_cap, fname)
        }
        "left_federation" => {
            let fname = html_escape(ctx.federation_name.as_deref().unwrap_or(&ctx.desc_rendered));
            format!(r#"{} left the "{}" federation."#, the_c_cap, fname)
        }
        "dissolved_federation" => {
            let fname = html_escape(ctx.federation_name.as_deref().unwrap_or(&ctx.desc_rendered));
            format!(r#"The "{}" federation of {} was dissolved."#, fname, the_c)
        }
        "federation_president" => {
            let ftitle = html_escape(ctx.federation_title.as_deref().unwrap_or(&ctx.desc_rendered));
            format!("{} held the presidency of the {}.", the_c_cap, ftitle)
        }
        "federation_level_up" => {
            let ftitle = html_escape(ctx.federation_title.as_deref().unwrap_or("federation"));
            format!("Under the presidency of {}, the {} reached level {}.", the_c, ftitle, desc)
        }
        "federation_renamed" => {
            let fname = html_escape(ctx.federation_name.as_deref().unwrap_or(""));
            format!(r#"Under the presidency of {}, the "{}" federation was renamed "{}"."#, the_c, desc, fname)
        }
        "defensive_pact" => format!("{} entered a defensive pact with {}.", ruled, the_t),
        "non_aggression_pact" => format!("{} entered a non-aggression pact with {}.", ruled, the_t),
        "commercial_pact" => format!("{} entered a commercial pact with {}.", ruled, the_t),
        "research_agreement" => format!("{} entered a research agreement with {}.", ruled, the_t),
        "migration_treaty" => format!("{} entered a migration treaty with {}.", ruled, the_t),
        "embassy" => format!("{} established an embassy with {}.", the_c_cap, the_t),
        "closed_borders" => format!("{} closed their borders to {}.", ruled, the_t),
        "received_closed_borders" => format!("{} lost border access to {}.", the_c_cap, the_t),
        "sent_rivalry" => format!("{} declared {} a rival.", ruled, the_t),
        "received_rivalry" => format!("{} was declared a rival by {}.", ruled, the_t),
        "became_subject" => {
            let art = if starts_with_vowel(&ctx.desc_rendered) { "an" } else { "a" };
            format!("{} became {} {} of {}.", the_c_cap, art, desc, the_t)
        }
        "envoy_community" => format!("{} sent {} to increase their diplomatic weight in the Galactic Community{}", the_c_cap, envoys_str(), envoy_suffix),
        "envoy_federation" => format!("{} sent {} to improve the cohesion of the {}{}", the_c_cap, envoys_str(), desc, envoy_suffix),
        "envoy_improving_relations" => format!("{} sent {} to improve relations with {}{}", the_c_cap, envoys_str(), the_t, envoy_suffix),
        "envoy_harming_relations" => format!("{} sent {} to harm relations with {}{}", the_c_cap, envoys_str(), the_t, envoy_suffix),
        "joined_galactic_community" => format!("{} joined the Galactic Community.", ruled),
        "joined_galactic_council" => format!("{} joined the Galactic Council.", ruled),
        "left_galactic_community" => format!("{} left the Galactic Community.", ruled),
        "left_galactic_council" => format!("{} left the Galactic Council.", ruled),
        "galactic_resolution_passed" => format!("The Galactic Community passed the resolution {}{}.", desc, if ctx.country.is_some() { format!(", proposed by {}", the_c) } else { String::new() }),
        "galactic_custodian" => format!("{} held the office of {}.", the_c_cap, desc),
        "country_destroyed" => match ctx.desc_raw {
            "war" if ctx.target.is_some() => format!("{} ceased to exist after losing a war against {}.", the_c_cap, the_t),
            "subject" if ctx.target.is_some() => format!("{} ceased to exist after being integrated by {}.", the_c_cap, the_t),
            _ => format!("{} ceased to exist.", the_c_cap),
        },
        "galactic_crisis" => {
            if let Some(phrase) = crisis_phrase(ctx.desc_raw) {
                format!("{} {}", the_c_cap, phrase)
            } else {
                format!("{} {}.", the_c_cap, desc)
            }
        }
        "megastructure_construction" => {
            let verb = if ctx.end_date.is_some() { "built" } else { "began building" };
            format!("{} {} the {}{}.", the_c_cap, verb, desc, in_sys)
        }
        "planet_destroyed" => {
            let pl = ctx.planet.as_ref().map(|p| p.1.as_str()).unwrap_or("unknown");
            let own = if ctx.country.is_some() { format!(", owned by {},", the_c) } else { String::new() };
            let tail = match ctx.planet.as_ref().and_then(|p| p.2.as_deref()) {
                Some(cls) => format!(" It is now {} {}.", if starts_with_vowel(cls) { "an" } else { "a" }, html_escape(cls)),
                None => " No trace remains.".into(),
            };
            format!("The planet {}{}{} was destroyed.{}", pl, in_sys, own, tail)
        }
        "habitat_ringworld_construction" => format!("{} finished building {}{}.", the_c_cap, desc, in_sys),
        "colonization" => {
            let pl = ctx.planet.as_ref().map(fmt_planet_with_class).unwrap_or_else(|| "a planet".into());
            format!("{} colonized {}{}.", the_c_cap, pl, in_sys)
        }
        "capital_relocation" => {
            let pl = ctx.planet.as_ref().map(fmt_planet_with_class).unwrap_or_else(|| "a planet".into());
            format!("{} relocated their capital to {}{}.", ruled, pl, in_sys)
        }
        "terraforming" => {
            let pl = ctx.planet.as_ref().map(|p| p.1.as_str()).unwrap_or("a planet");
            let (old_pc, new_pc) = ctx.desc_raw.split_once(',').unwrap_or((ctx.desc_raw, ""));
            let old_l = html_escape(&ctx.loc.lookup_key(old_pc));
            let new_l = html_escape(&ctx.loc.lookup_key(new_pc));
            format!("{} terraformed the planet {}{} from {} to {}.", the_c_cap, pl, in_sys, old_l, new_l)
        }
        "expanded_to_system" => {
            let sys = ctx.system.as_ref().map(|s| s.1.as_str()).unwrap_or("unknown");
            format!("{} built an outpost in the {} system.", the_c_cap, sys)
        }
        "sector_creation" => format!("{} created the {} sector.", ruled, desc),
        "discovered_new_system" => {
            let sys = ctx.system.as_ref().map(|s| s.1.as_str()).unwrap_or("unknown");
            format!("{} discovered the previously unknown {} system.", the_c_cap, sys)
        }
        "researched_technology" => format!(r#"{} researched the "{}" technology."#, the_c_cap, desc),
        "pre_ftl_age_change" => {
            let parts: Vec<&str> = ctx.desc_raw.split('|').collect();
            if parts.len() >= 2 {
                format!("{} changed from the {} to the {}.", the_c_cap, html_escape(&ctx.loc.lookup_key(parts[0])), html_escape(&ctx.loc.lookup_key(parts[1])))
            } else {
                format!("{} changed technology age ({}).", the_c_cap, desc)
            }
        }
        "discovered_anomaly" => {
            let pl = ctx.planet.as_ref().map(fmt_planet_with_class).unwrap_or_else(|| "a planet".into());
            format!(r#"{} discovered the "{}" anomaly on {}{}."#, the_c_cap, desc, pl, in_sys)
        }
        "researched_anomaly" => {
            let pl = ctx.planet.as_ref().map(fmt_planet_with_class).unwrap_or_else(|| "a planet".into());
            format!(r#"{} finished researching the "{}" anomaly on {}{}."#, the_c_cap, desc, pl, in_sys)
        }
        "excavated_dig_site" => {
            let pl = ctx.planet.as_ref().map(fmt_planet_with_class).unwrap_or_else(|| "a planet".into());
            format!(r#"{} completed an excavation at the "{}" archaeological site on {}{}."#, the_c_cap, desc, pl, in_sys)
        }
        "explored_astral_rift" => format!(r#"{} explored the astral rift "{}"{}."#, the_c_cap, desc, in_sys),
        "acquired_relic" => format!(r#"{} acquired the "{}" relic."#, the_c_cap, desc),
        "special_project" => {
            let (proj, outcome) = ctx.desc_raw.split_once('|').unwrap_or((ctx.desc_raw, ""));
            let pn = html_escape(&ctx.loc.lookup_key(proj));
            match outcome {
                "completed" => format!(r#"{} completed the special project "{}"."#, the_c_cap, pn),
                "" => format!(r#"{} began the special project "{}"."#, the_c_cap, pn),
                _ => format!(r#"The special project "{}" of {} ended unfinished."#, pn, the_c),
            }
        }
        "destroyed_leviathan" => {
            if ctx.target.is_some() {
                format!("{} destroyed a leviathan guarded by {}.", the_c_cap, the_t)
            } else {
                format!("{} destroyed a leviathan.", the_c_cap)
            }
        }
        "crisis_level_up" => {
            let lvl = html_escape(&convert_id_to_name(ctx.desc_raw, "crisis_level"));
            if ctx.desc_raw.starts_with("crisis_defender_") {
                format!(r#"{} became a "{}"-rank Defender of the Galaxy."#, the_c_cap, lvl)
            } else {
                format!(r#"{} became a "{}"-level threat to the galaxy."#, the_c_cap, lvl)
            }
        }
        "ascension_perk" => format!(r#"{} unlocked the "{}" ascension perk."#, ruled, desc),
        "government_reform" => {
            if ctx.desc_rendered.is_empty() {
                format!("{} reformed their government.", ruled)
            } else {
                format!("{} reformed their government: {}", ruled, desc)
            }
        }
        "empire_renamed" => {
            let (old_n, new_n) = ctx.desc_raw.split_once('\n').unwrap_or((ctx.desc_raw, ""));
            format!(
                "{} was renamed from {} to {}.",
                ruled,
                html_escape(&ctx.loc.render_name(old_n)),
                html_escape(&ctx.loc.render_name(new_n))
            )
        }
        "new_faction" => {
            let fn_s = html_escape(ctx.faction_name.as_deref().unwrap_or(&ctx.desc_rendered));
            format!(r#"The "{}" faction emerged in {}."#, fn_s, the_c)
        }
        "new_policy" => {
            let (pol, sel) = ctx.desc_raw.split_once('|').unwrap_or((ctx.desc_raw, ""));
            format!(r#"{} set their policy on "{}" to "{}"."#, ruled, html_escape(&ctx.loc.lookup_id_name(pol, "policy", "")), html_escape(&ctx.loc.lookup_key(sel)))
        }
        "changed_policy" => {
            let parts: Vec<&str> = ctx.desc_raw.split('|').collect();
            if parts.len() >= 3 {
                format!(
                    r#"{} changed their policy on "{}" from "{}" to "{}"."#,
                    ruled,
                    html_escape(&ctx.loc.lookup_id_name(parts[0], "policy", "")),
                    html_escape(&ctx.loc.lookup_key(parts[1])),
                    html_escape(&ctx.loc.lookup_key(parts[2]))
                )
            } else {
                format!("{} changed a policy ({}).", ruled, desc)
            }
        }
        "tradition" => format!(r#"{} adopted the "{}" tradition."#, ruled, desc),
        "agenda_launch" => format!(r#"{} launched the "{}" agenda."#, ruled, desc),
        "edict" => format!(r#"{} enacted the "{}" edict."#, ruled, desc),
        "agenda_preparation" => format!(r#"{} prepared the "{}" agenda."#, ruled, desc),
        "ruled_empire" => format!("{} ruled {}.", leader_subj, the_c),
        "leader_died" => format!("{} died or retired.", leader_subj),
        "leader_recruited" => format!("{} hired {}.", the_c_cap, leader_obj),
        "councilor" => {
            if let Some(ref l) = ctx.leader {
                if ctx.desc_rendered == l.1 || ctx.desc_rendered.is_empty() {
                    format!("{} served on the council of {}.", leader_subj, the_c)
                } else {
                    format!("{} served as {} on the council of {}.", leader_subj, desc, the_c)
                }
            } else {
                format!("{} served on the council of {}.", leader_subj, the_c)
            }
        }
        "gained_trait" => {
            if ctx.desc_rendered.is_empty() {
                format!("{} gained a trait.", leader_subj)
            } else {
                format!(r#"{} gained the "{}" trait."#, leader_subj, desc)
            }
        }
        "lost_trait" => {
            if ctx.desc_rendered.is_empty() {
                format!("{} lost a trait.", leader_subj)
            } else {
                format!(r#"{} lost the "{}" trait."#, leader_subj, desc)
            }
        }
        "leader_left_country" => format!("{} left the service of {}.", leader_subj, the_c),
        "faction_leader" => {
            let fn_s = html_escape(ctx.faction_name.as_deref().unwrap_or(&ctx.desc_rendered));
            format!(r#"{} led the "{}" faction."#, leader_subj, fn_s)
        }
        "governed_sector" => format!("{} governed the {} sector.", leader_subj, desc),
        "governed_planet" => {
            let pl = ctx.planet.as_ref().map(|p| p.1.as_str()).unwrap_or("a planet");
            format!("{} governed the planet {}{}.", leader_subj, pl, in_sys)
        }
        "fleet_command" => {
            let (fn_s, is_civ) = ctx.fleet_name.as_ref().map(|(n, c)| (html_escape(n), *c)).unwrap_or((desc, false));
            if is_civ {
                format!(r#"{} commanded the science ship "{}"."#, leader_subj, fn_s)
            } else {
                format!(r#"{} led the fleet "{}"."#, leader_subj, fn_s)
            }
        }
        "level_up" => format!("{} reached level {}.", leader_subj, desc),
        "leader_changed_ethic" => format!("{} changed their ethic to {}.", leader_subj, desc),
        other => {
            let verb = convert_id_to_name(other, "");
            if desc.is_empty() {
                format!("{}: {}.", the_c_cap, html_escape(&verb))
            } else {
                format!("{}: {} ({}).", the_c_cap, html_escape(&verb), desc)
            }
        }
    }
}

pub fn render_storyline_sentence(
    storyline_type: &str,
    title: &str,
    country: Option<&(String, String)>,
    target: Option<&(String, String)>,
    leader: Option<&(String, String, String)>,
    system: Option<&(String, String)>,
    planet: Option<&(String, String, Option<String>)>,
) -> String {
    let t_html = html_escape(title);
    let in_sys = system.map(|s| format!(" in the {} system", s.1)).unwrap_or_default();
    let by_c = country.map(|c| format!(" by {}", the_link(&c.0, &c.1, false))).unwrap_or_default();
    let on_p = planet.map(|p| format!(" on {}", fmt_planet_with_class(p))).unwrap_or_default();
    let ldr = leader.map(|l| format!(" ({})", fmt_leader(l))).unwrap_or_default();
    match storyline_type {
        "dig_site" => format!(r#"Excavation of the "{}" archaeological site{}{}{}{}"#, t_html, on_p, in_sys, by_c, ldr),
        "astral_rift" => format!(r#"Exploration of the astral rift "{}"{}{}{}"#, t_html, in_sys, by_c, ldr),
        "first_contact" => {
            let c1 = country.map(|c| the_link(&c.0, &c.1, false)).unwrap_or_else(|| "unknown".into());
            let c2 = target.map(|c| the_link(&c.0, &c.1, false)).unwrap_or_else(|| "unknown".into());
            format!("First contact between {} and {}{}{}", c1, c2, in_sys, ldr)
        }
        "situation" => {
            let c1 = country.map(|c| the_link(&c.0, &c.1, false)).unwrap_or_else(|| "unknown".into());
            let conc = target.map(|c| format!(" concerning {}", the_link(&c.0, &c.1, false))).unwrap_or_default();
            format!(r#"The "{}" situation of {}{}{}"#, t_html, c1, on_p, conc)
        }
        _ => format!(r#"{}{}"#, t_html, by_c),
    }
}

pub fn storyline_state_label(stype: &str, state: &str, negative: bool, progress: Option<f64>) -> String {
    let base = match (stype, state, negative) {
        ("dig_site", "active", _) => "excavating",
        ("dig_site", "paused", _) => "paused",
        ("dig_site", "completed", _) => "fully excavated",
        ("astral_rift", "active", _) => "exploring",
        ("astral_rift", "paused", _) => "paused",
        ("astral_rift", "completed", _) => "fully explored",
        ("first_contact", "active", _) => "in progress",
        ("first_contact", "completed", _) => "contact made",
        ("first_contact", "abandoned", _) => "abandoned",
        ("situation", "completed", true) => "escalated",
        ("situation", "failed", true) => "averted",
        ("situation", "active", _) => "in progress",
        ("situation", "completed", _) => "completed",
        ("situation", "failed", _) => "failed",
        ("situation", "abandoned", _) => "ended",
        _ => state,
    };
    if state == "active" {
        if let Some(p) = progress {
            return format!("{}, {}%", base, (100.0 * p).round() as i64);
        }
    }
    base.to_string()
}

pub fn stage_count_label(stype: &str, count: usize) -> String {
    match stype {
        "dig_site" => format!("{} {}", count, if count == 1 { "chapter" } else { "chapters" }),
        "astral_rift" => format!("{} {}", count, if count == 1 { "step" } else { "steps" }),
        "situation" => format!("stage {}", count),
        _ => format!("{} {}", count, if count == 1 { "stage" } else { "stages" }),
    }
}
