use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

const MAX_SKILLS: usize = 64;
const MAX_BODY_CHARS: usize = 20_000;
const MAX_CATALOG_CHARS: usize = 1_200;
const MAX_EAGER_CHARS: usize = 12_000;
const MIN_EAGER_BODY_CHARS: usize = 200;
const MAX_LOADED_SKILLS: usize = 2;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(try_from = "Vec<Skill>")]
pub struct GameSkills(BTreeMap<String, Skill>);

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Skill {
    id: String,
    title: String,
    description: String,
    body: String,
}

impl TryFrom<Vec<Skill>> for GameSkills {
    type Error = &'static str;

    fn try_from(entries: Vec<Skill>) -> Result<Self, Self::Error> {
        if entries.len() > MAX_SKILLS {
            return Err("game skill catalog has too many entries");
        }
        let mut skills = BTreeMap::new();
        for mut entry in entries {
            let id = &entry.id;
            let mut bytes = id.bytes();
            let first_valid = bytes
                .next()
                .is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit());
            if id.len() > 40
                || !first_valid
                || !bytes.all(|byte| {
                    byte.is_ascii_lowercase()
                        || byte.is_ascii_digit()
                        || matches!(byte, b'-' | b'_')
                })
            {
                return Err("invalid game skill id");
            }
            if entry.body.trim().is_empty() {
                return Err("game skill has no body");
            }
            entry.body = clip(entry.body.trim(), MAX_BODY_CHARS);
            entry.title = clip(entry.title.trim(), 120);
            entry.description = clip(entry.description.trim(), 240);
            if skills.insert(entry.id.clone(), entry).is_some() {
                return Err("duplicate game skill id");
            }
        }
        Ok(Self(skills))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Availability {
    Available,
    Missing,
    Unavailable,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Mechanic<'a> {
    pub name: &'a str,
    pub skill: &'a str,
    pub state: Availability,
    pub preload: bool,
}

impl<'a> Mechanic<'a> {
    fn parse(entry: &'a serde_json::Value) -> Option<Self> {
        let name = entry
            .as_str()
            .or_else(|| entry.get("mechanic").or_else(|| entry.get("id"))?.as_str())?
            .trim();
        if name.is_empty() {
            return None;
        }
        let skill = entry
            .get("skill")
            .or_else(|| entry.get("skill_id"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(name);
        let state = match entry.get("state") {
            None => Availability::Available,
            Some(value) => match value.as_str().unwrap_or_default().trim() {
                s if s.eq_ignore_ascii_case("available") => Availability::Available,
                s if s.eq_ignore_ascii_case("missing") => Availability::Missing,
                _ => Availability::Unavailable,
            },
        };
        let preload = entry.get("preload").and_then(|v| v.as_bool()) == Some(true);
        Some(Self {
            name,
            skill,
            state,
            preload,
        })
    }
}

pub(crate) struct SceneSkills<'a> {
    entries: BTreeMap<&'a str, &'a Skill>,
    pub(super) mechanics: Vec<Mechanic<'a>>,
}

impl super::GameRuntimeContext {
    pub(super) fn uses_scene_mechanics(&self) -> bool {
        self.world
            .get("prompt_contract_version")
            .and_then(|v| v.as_u64())
            .is_some_and(|version| version >= 2)
    }

    pub(crate) fn scene_skills(&self) -> SceneSkills<'_> {
        let mut entries: BTreeMap<_, _> = self
            .skills
            .0
            .iter()
            .map(|(id, skill)| (id.as_str(), skill))
            .collect();
        let mut mechanics: Vec<Mechanic<'_>> = Vec::new();
        if self.uses_scene_mechanics() {
            let mut declared = BTreeSet::new();
            let mut seen: BTreeMap<String, usize> = BTreeMap::new();
            for entry in self
                .world
                .get("scene_mechanics")
                .and_then(|v| v.as_array())
                .into_iter()
                .flatten()
                .filter_map(Mechanic::parse)
            {
                declared.insert(entry.skill);
                let key = entry.name.to_ascii_lowercase();
                if let Some(&index) = seen.get(&key) {
                    let prior = &mut mechanics[index];
                    if *prior != entry {
                        prior.state = Availability::Unavailable;
                    }
                } else {
                    seen.insert(key, mechanics.len());
                    mechanics.push(entry);
                }
            }
            // Shared instructions remain usable if any other active mechanic requires them.
            for entry in &mechanics {
                if entry.state == Availability::Available {
                    declared.remove(entry.skill);
                }
            }
            for blocked in declared {
                entries.remove(blocked);
            }
        }
        SceneSkills { entries, mechanics }
    }
}

impl SceneSkills<'_> {
    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub(crate) fn catalog(&self) -> String {
        let mut text = String::from(concat!(
            "[SKILLS]\n",
            "Use load_skill to read one or two relevant skills by ID when the current scene needs them.\n",
        ));
        let closing = "[/SKILLS]";
        let mut size = text.chars().count() + closing.len();
        for skill in self.entries.values() {
            let line = if skill.description.is_empty() {
                format!("- {}: {}\n", skill.id, skill.title)
            } else {
                format!("- {}: {} — {}\n", skill.id, skill.title, skill.description)
            };
            size += line.chars().count();
            if size > MAX_CATALOG_CHARS {
                break;
            }
            text.push_str(&line);
        }
        text.push_str(closing);
        text
    }

    fn priority_skills(&self) -> BTreeSet<&str> {
        self.mechanics
            .iter()
            .filter(|entry| entry.preload && entry.state == Availability::Available)
            .map(|entry| entry.skill)
            .filter(|id| self.entries.contains_key(id))
            .collect()
    }

    pub(crate) fn preloaded(&self) -> Option<String> {
        let priority = self.priority_skills();
        (!priority.is_empty())
            .then(|| Self::render_loaded(priority.iter().map(|id| self.entries[id])))
    }

    pub(crate) fn eager(&self) -> String {
        let priority = self.priority_skills();
        let first = priority.iter().map(|id| self.entries[id]);
        let rest = self
            .entries
            .values()
            .copied()
            .filter(|skill| !priority.contains(skill.id.as_str()));
        Self::render_loaded(first.chain(rest))
    }

    fn render_loaded<'a>(skills: impl Iterator<Item = &'a Skill>) -> String {
        let mut text = String::from(concat!(
            "[LOADED SKILLS]\n",
            "These instructions describe the current scene. Follow current observations and character rules.\n",
        ));
        let closing = "[/LOADED SKILLS]";
        let mut remaining = MAX_EAGER_CHARS - text.chars().count() - closing.len();
        for skill in skills {
            let header = format!("## {} ({})\n", skill.title, skill.id);
            let overhead = header.chars().count() + 1;
            let body_budget = remaining.saturating_sub(overhead);
            if body_budget < MIN_EAGER_BODY_CHARS {
                break;
            }
            let body = clip(&skill.body, body_budget);
            remaining -= overhead + body.chars().count();
            text.push_str(&header);
            text.push_str(&body);
            text.push('\n');
        }
        text.push_str(closing);
        text
    }

    pub(super) fn body(&self, id: &str) -> Option<&str> {
        self.entries.get(id).map(|skill| skill.body.as_str())
    }

    pub(crate) fn load(&self, ids: &[&str]) -> Result<String, &'static str> {
        if ids.is_empty() || ids.len() > MAX_LOADED_SKILLS {
            return Err("pass one or two skill ids");
        }
        let mut unique = BTreeSet::new();
        let mut text = String::new();
        for id in ids.iter().copied().filter(|id| unique.insert(*id)) {
            if let Some(skill) = self.entries.get(id) {
                text.push_str(&format!("[skill:{}]\n{}\n[/skill]\n", skill.id, skill.body));
            } else {
                text.push_str(&format!(
                    "Unknown skill {:?}. See the current game catalog.\n",
                    clip(id, 40)
                ));
            }
        }
        Ok(text)
    }
}

fn clip(text: &str, limit: usize) -> String {
    if text.chars().nth(limit).is_none() {
        return text.to_owned();
    }
    let end = text
        .char_indices()
        .nth(limit - 1)
        .expect("positive character limit")
        .0;
    format!("{}…", text[..end].trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn game_skill_bodies_remain_on_demand_and_preserve_twenty_thousand_characters() {
        let body = "я".repeat(20_001);
        let catalog: GameSkills = serde_json::from_value(json!([{
            "id": "wardrobe", "title": "Wardrobe", "description": "Choose an outfit", "body": body
        }]))
        .unwrap();
        let runtime = super::super::GameRuntimeContext {
            skills: catalog,
            ..Default::default()
        };
        let catalog = runtime.scene_skills();
        assert!(catalog.catalog().contains("Wardrobe"));
        assert!(!catalog.catalog().contains('я'));
        let result = catalog.load(&["wardrobe", "wardrobe"]).unwrap();
        let rendered_body = result.lines().nth(1).unwrap();
        assert_eq!(rendered_body.chars().count(), 20_000);
        assert!(rendered_body.ends_with('…'));
        assert_eq!(result.matches("[skill:wardrobe]").count(), 1);
    }
}
