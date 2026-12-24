use super::*;
use crate::{
    generation::{CredentialReference, SecretKey},
    generation_contract::{OperationPresets, PresetSelection},
    identity::CharacterId,
    portable::sha256_hex,
    preset_transfer::{PythonPresetStage, parse_unique_json},
    settings::python_folder::read_file,
};

type Error = PresetCatalogError;
fn invalid(message: &str) -> Error {
    Error::Invalid(message.to_owned())
}

/// UI receives only identifiers and counts, never source JSON, URLs or credentials.
pub struct PythonCatalogReview {
    owner: std::sync::Weak<PresetCatalog>,
    source: PathBuf,
    fingerprints: [String; 3],
    revision: u64,
    mapping: BTreeMap<u32, PresetId>,
    added: BTreeSet<PresetId>,
    active: Option<PresetId>,
    characters: BTreeMap<CharacterId, PresetId>,
    skipped_routes: usize,
    blocked: usize,
    skipped_ids: Vec<u32>,
    keys: usize,
    pub switch_active: bool,
    pub assign_characters: bool,
}

impl PythonCatalogReview {
    pub fn mapping(&self) -> &BTreeMap<u32, PresetId> {
        &self.mapping
    }
    pub fn added(&self) -> usize {
        self.added.len()
    }
    pub fn blocked(&self) -> usize {
        self.blocked
    }
    pub fn skipped_ids(&self) -> &[u32] {
        &self.skipped_ids
    }
    pub fn keys(&self) -> usize {
        self.keys
    }
    pub fn active(&self) -> Option<PresetId> {
        self.active
    }
    pub fn assignments(&self) -> &BTreeMap<CharacterId, PresetId> {
        &self.characters
    }
    pub fn skipped_routes(&self) -> usize {
        self.skipped_routes
    }
    pub fn actionable(&self) -> bool {
        !self.added.is_empty()
            || (self.switch_active && self.active.is_some())
            || (self.assign_characters && !self.characters.is_empty())
    }
}

pub struct PythonCatalogUndo {
    owner: std::sync::Weak<PresetCatalog>,
    revision: u64,
    added: BTreeSet<PresetId>,
    assignments: PresetAssignments,
}

struct Source {
    fingerprints: [String; 3],
    records: Vec<(PresetId, PresetRecord)>,
    keys: BTreeMap<String, String>,
    settings: serde_json::Value,
    blocked: usize,
    skipped_ids: Vec<u32>,
}

impl Source {
    fn read(path: &std::path::Path) -> Result<Self, Error> {
        let read = |file| {
            read_file(path, file).map_err(|_| {
                invalid("Expected Settings/settings.json, api_presets.json and api_templates.json")
            })
        };
        let settings = read("settings.json")?;
        let presets = read("api_presets.json")?;
        let templates = read("api_templates.json")?;
        let fingerprints = [
            sha256_hex(&settings),
            sha256_hex(&presets),
            sha256_hex(&templates),
        ];
        let settings =
            parse_unique_json(&settings).map_err(|_| invalid("Invalid Python settings"))?;
        if !settings.is_object()
            || (settings.get("settings").is_some() && settings.get("revision").is_some())
        {
            return Err(invalid("Expected Python settings"));
        }
        let (stage, blocked) = PythonPresetStage::compatible(&presets, &templates)
            .map_err(|_| invalid("Invalid Python preset files or unsupported catalog"))?;
        let skipped_ids = stage.preview.blocked_ids.clone();
        if stage.preview.converted_ids.is_empty() {
            return Ok(Self {
                fingerprints,
                settings,
                records: vec![],
                keys: BTreeMap::new(),
                blocked,
                skipped_ids,
            });
        }
        let file = |name| {
            stage
                .file(name)
                .map_err(|_| invalid("Incomplete converted catalog"))
        };
        let catalog: StoredPresets = serde_json::from_slice(file("presets.json")?)
            .map_err(|_| invalid("Invalid converted catalog"))?;
        let keys = serde_json::from_slice(file("preset-credentials.json")?)
            .map_err(|_| invalid("Invalid credential map"))?;
        Ok(Self {
            fingerprints,
            settings,
            records: catalog.ordered_records(),
            keys,
            blocked,
            skipped_ids,
        })
    }
}

fn reference(record: &mut PresetRecord) -> Option<&mut CredentialReference> {
    match &mut record.definition {
        PresetDefinition::Gemini(config) => Some(&mut config.credential),
        PresetDefinition::OpenAi(config) => config.credential.as_mut(),
        PresetDefinition::Unconfigured => None,
    }
}

fn equivalent(
    catalog: &PresetCatalog,
    candidate: &PresetRecord,
    key: Option<&SecretKey>,
    existing: &PresetRecord,
) -> bool {
    if candidate.name != existing.name {
        return false;
    }
    let mut normalized = existing.clone();
    if let Some(slot) = reference(&mut normalized) {
        let Some(source) = reference(&mut candidate.clone()).cloned() else {
            return false;
        };
        *slot = source;
    }
    matches!((serde_json::to_value(candidate), serde_json::to_value(normalized)), (Ok(a), Ok(b)) if a == b)
        && catalog
            .record_key(existing)
            .is_ok_and(|stored| stored.as_ref() == key)
}

fn number(value: &serde_json::Value) -> Option<u32> {
    value
        .as_u64()
        .and_then(|v| v.try_into().ok())
        .or_else(|| value.as_str()?.trim().parse().ok())
}

impl PresetCatalog {
    fn plan_python<'a>(
        self: &'a Arc<Self>,
        source: PathBuf,
        input: Source,
        state: &CatalogState,
    ) -> Result<(PythonCatalogReview, StoredPresets, CredentialEdit<'a>), Error> {
        let mut next = state.stored.clone();
        let mut credentials = CredentialEdit::new(self.credentials.as_ref());
        let mut mapping = BTreeMap::new();
        let mut added = BTreeSet::new();
        let mut used = BTreeSet::new();
        let mut keys = 0;
        next.order = next.effective_order();
        for (old, mut record) in input.records {
            let key = match reference(&mut record) {
                Some(CredentialReference::Local(name)) => Some(SecretKey::new(
                    input
                        .keys
                        .get(name.as_str())
                        .ok_or_else(|| invalid("Missing imported key"))?
                        .clone(),
                )),
                Some(_) => return Err(invalid("Unexpected external credential")),
                None => None,
            };
            let existing = state.stored.entries.iter().find_map(|(&id, r)| {
                (!used.contains(&id) && equivalent(self, &record, key.as_ref(), r)).then_some(id)
            });
            let id = if let Some(id) = existing {
                id
            } else {
                if let Some(key) = &key {
                    *reference(&mut record).ok_or_else(|| invalid("Missing key slot"))? =
                        credentials.stage(key)?;
                    keys += 1;
                }
                let id = PresetId(next.next_id.max(1));
                next.next_id = id.0.checked_add(1).ok_or(Error::IdExhausted)?;
                next.entries.insert(id, record);
                next.order.push(id);
                added.insert(id);
                id
            };
            used.insert(id);
            mapping.insert(old.0, id);
        }
        let mut skipped_routes = 0;
        let mut characters = BTreeMap::new();
        let mut active = None;
        for (name, value) in input.settings.as_object().unwrap() {
            if name == "LAST_API_PRESET_ID" {
                active = number(value).and_then(|n| mapping.get(&n).copied());
                if active.is_none() {
                    skipped_routes += 1;
                }
            } else if let Some(name) = name.strip_prefix("CHAR_PROVIDER_") {
                if let (Some(actor), Some(&id)) = (
                    CharacterId::parse(name),
                    number(value).and_then(|n| mapping.get(&n)),
                ) {
                    characters.insert(actor, id);
                } else {
                    skipped_routes += 1;
                }
            }
        }
        Ok((
            PythonCatalogReview {
                owner: Arc::downgrade(self),
                source,
                fingerprints: input.fingerprints,
                revision: state.revision,
                mapping,
                added,
                active,
                characters,
                skipped_routes,
                keys,
                blocked: input.blocked,
                skipped_ids: input.skipped_ids,
                switch_active: false,
                assign_characters: false,
            },
            next,
            credentials,
        ))
    }

    pub(crate) fn python_review(
        self: &Arc<Self>,
        root: PathBuf,
    ) -> Result<PythonCatalogReview, Error> {
        let input = Source::read(&root)?;
        let state = self.state.read().expect("preset catalog poisoned");
        Ok(self.plan_python(root, input, &state)?.0)
    }

    pub(crate) fn python_apply(
        self: &Arc<Self>,
        review: PythonCatalogReview,
    ) -> Result<PythonCatalogUndo, Error> {
        if !review.actionable() || !review.owner.ptr_eq(&Arc::downgrade(self)) {
            return Err(invalid("Preset preview is no longer applicable"));
        }
        let input = Source::read(&review.source)?;
        let mut state = self.state.write().expect("preset catalog poisoned");
        if state.revision != review.revision || input.fingerprints != review.fingerprints {
            return Err(invalid("Preset source or target changed. Review again."));
        }
        let (actual, mut next, credentials) = self.plan_python(review.source, input, &state)?;
        if actual.mapping != review.mapping || actual.added != review.added {
            return Err(invalid("Preset mapping changed. Review again."));
        }
        let assignments = state.stored.assignments.clone();
        if review.switch_active && actual.active.is_some() {
            next.assignments.active = actual.active;
        }
        if review.assign_characters {
            for (actor, id) in actual.characters {
                let route = PresetSelection::Specific(id);
                next.assignments.characters.insert(
                    actor,
                    OperationPresets {
                        reply: route,
                        react: route,
                        initiate: route,
                    },
                );
            }
        }
        next.check_routes(&state.runtime)?;
        self.persist(&state.stored, &next, Some(&credentials))?;
        self.publish(&mut state, next);
        Ok(PythonCatalogUndo {
            owner: actual.owner,
            revision: state.revision,
            added: actual.added,
            assignments,
        })
    }

    pub(crate) fn python_undo(self: &Arc<Self>, undo: PythonCatalogUndo) -> Result<(), Error> {
        let mut state = self.state.write().expect("preset catalog poisoned");
        if !undo.owner.ptr_eq(&Arc::downgrade(self)) || state.revision != undo.revision {
            return Err(invalid("Cannot undo after the preset catalog changed"));
        }
        let mut next = state.stored.clone();
        next.assignments = undo.assignments;
        for id in undo.added {
            next.remove(id, &state.runtime)?;
        }
        next.check_routes(&state.runtime)?;
        self.persist(&state.stored, &next, None)?;
        self.publish(&mut state, next);
        Ok(())
    }
}
