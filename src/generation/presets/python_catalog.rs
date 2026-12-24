mod extensions;
use super::*;
use crate::generation::{FallbackPreset, PresetResilienceEdit, ReserveKeyEdit};
use crate::{
    generation::{CredentialReference, SecretKey},
    generation_contract::{OperationPresets, PresetSelection},
    identity::CharacterId,
    portable::sha256_hex,
    preset_transfer::{PythonPresetStage, parse_unique_json},
    settings::python_folder::read_file,
};
use extensions::Extensions;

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
    removed_positions: usize,
    skipped_ids: Vec<u32>,
    notes: BTreeMap<u32, Vec<&'static str>>,
    skip_reasons: BTreeMap<u32, &'static str>,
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
    pub fn removed_positions(&self) -> usize {
        self.removed_positions
    }
    pub fn blocked(&self) -> usize {
        self.blocked
    }
    pub fn skipped_ids(&self) -> &[u32] {
        &self.skipped_ids
    }
    pub fn skip_reason(&self, id: u32) -> &'static str {
        self.skip_reasons.get(&id).copied().unwrap_or("unsupported")
    }
    pub fn notes(&self) -> &BTreeMap<u32, Vec<&'static str>> {
        &self.notes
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
    extensions: Extensions,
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
        let mut source = parse_unique_json(&presets)
            .and_then(|v| crate::preset_transfer::normalize_python_preset_source(&v))
            .map_err(|_| invalid("Invalid Python preset source"))?;
        let mut extensions = Extensions::default();
        extensions.extract(&mut source);
        extensions.removed_positions = PythonPresetStage::clean_display_order(&mut source);
        let presets = serde_json::to_vec(&source).map_err(|_| invalid("Invalid Python presets"))?;
        let (stage, blocked) = PythonPresetStage::compatible(&presets, &templates)
            .map_err(|_| invalid("Invalid Python preset files or unsupported catalog"))?;
        let skipped_ids = stage.preview.blocked_ids.clone();
        let templates =
            parse_unique_json(&templates).map_err(|_| invalid("Invalid Python templates"))?;
        for &id in &skipped_ids {
            let item = &source["presets"][id.to_string()];
            let base = item.get("base").and_then(|v| {
                v.as_str()
                    .map(str::to_owned)
                    .or_else(|| v.as_u64().map(|n| n.to_string()))
            });
            let template = base
                .as_ref()
                .and_then(|key| templates["templates"].get(key));
            let protocol = template
                .and_then(|t| t["protocol_id"].as_str())
                .filter(|s| !s.is_empty())
                .or_else(|| item["protocol_id"].as_str());
            let reason = match protocol {
                Some("chatgpt_plan_default") => "oauth",
                Some("google_gemini_default") if item["key"].as_str().is_none_or(str::is_empty) => {
                    "key"
                }
                _ if item["default_model"].as_str().is_none_or(str::is_empty) => "model",
                _ => "unsupported",
            };
            extensions.skip_reasons.insert(id, reason);
        }
        if stage.preview.converted_ids.is_empty() {
            return Ok(Self {
                fingerprints,
                settings,
                extensions,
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
            extensions,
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
    reserves: &[SecretKey],
    existing: &PresetRecord,
) -> bool {
    if candidate.name != existing.name {
        return false;
    }
    if reserves.len() != existing.resilience.reserve_keys.len()
        || !reserves
            .iter()
            .zip(&existing.resilience.reserve_keys)
            .all(|(expected, reference)| {
                catalog
                    .credentials
                    .resolve(reference)
                    .is_ok_and(|value| SecretKey::new(value) == *expected)
            })
    {
        return false;
    }
    let mut normalized = existing.clone();
    normalized.resilience.reserve_keys.clear();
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
        let mut extensions = input.extensions;
        let mut pending = input.records;
        let order: Vec<_> = pending.iter().map(|(id, _)| id.0).collect();
        extensions.notes.retain(|id, _| order.contains(id));
        // Resolve fallback destinations before comparing a preset against the local catalog.
        // Never bind a Python number directly to a Rust entry.
        while !pending.is_empty() {
            let at = pending
                .iter()
                .position(|(id, _)| {
                    extensions.policies.get(&id.0).is_none_or(|p| {
                        p.targets
                            .iter()
                            .all(|target| !order.contains(target) || mapping.contains_key(target))
                    })
                })
                .unwrap_or(0);
            let (old, mut record) = pending.remove(at);
            let policy = extensions.policies.remove(&old.0).unwrap_or_default();
            if let Some(flag) = policy.tools_native {
                let PresetDefinition::OpenAi(config) = &mut record.definition else {
                    return Err(invalid("Expected OpenAI options"));
                };
                config
                    .options
                    .parameters
                    .as_mut()
                    .ok_or_else(|| invalid("Missing model schema"))?
                    .support_overrides
                    .tools_native = Some(flag);
            }
            record.resilience.distribute = policy.distribute;
            for target in policy.targets {
                if let Some(&preset_id) = mapping.get(&target) {
                    record
                        .resilience
                        .fallbacks
                        .push(FallbackPreset { preset_id });
                } else {
                    extensions
                        .notes
                        .entry(old.0)
                        .or_default()
                        .push("unresolved_fallback");
                }
            }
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
                (!used.contains(&id)
                    && equivalent(self, &record, key.as_ref(), &policy.reserves, r))
                .then_some(id)
            });
            let id = if let Some(id) = existing {
                id
            } else {
                if let Some(key) = &key {
                    *reference(&mut record).ok_or_else(|| invalid("Missing key slot"))? =
                        credentials.stage(key)?;
                    keys += 1;
                }
                record.resilience = record.resilience.apply(
                    PresetResilienceEdit {
                        reserve_keys: policy
                            .reserves
                            .into_iter()
                            .map(ReserveKeyEdit::Replace)
                            .collect(),
                        distribute: policy.distribute,
                        fallbacks: record.resilience.fallbacks.clone(),
                    },
                    &mut credentials,
                )?;
                record.validate()?;
                let id = PresetId(next.next_id.max(1));
                next.next_id = id.0.checked_add(1).ok_or(Error::IdExhausted)?;
                next.entries.insert(id, record);

                added.insert(id);
                id
            };
            used.insert(id);
            mapping.insert(old.0, id);
        }
        next.order.extend(
            order
                .iter()
                .filter_map(|id| mapping.get(id))
                .filter(|id| added.contains(id))
                .copied(),
        );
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
                removed_positions: extensions.removed_positions,
                notes: extensions.notes,
                skip_reasons: extensions.skip_reasons,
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
