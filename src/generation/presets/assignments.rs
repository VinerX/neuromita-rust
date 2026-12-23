use super::*;
use crate::{
    generation_contract::{CharacterSettings, OperationPresets, PresetDeletion, PresetSelection},
    identity::CharacterId,
    interaction::TurnIntent,
};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresetAssignments {
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub active: Option<PresetId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vision: Option<PresetId>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub prompt_sets: BTreeMap<CharacterId, String>,
    pub characters: BTreeMap<CharacterId, OperationPresets>,
}

impl PresetAssignments {
    pub fn profile(&self, character: CharacterId) -> CharacterSettings {
        CharacterSettings {
            presets: self.characters.get(&character).copied().unwrap_or_default(),
            prompt_set: self.prompt_sets.get(&character).cloned(),
        }
    }

    pub fn resolve(&self, character: CharacterId, intent: Option<TurnIntent>) -> Option<PresetId> {
        let slots = self.characters.get(&character).copied().unwrap_or_default();
        let selection = match intent {
            Some(TurnIntent::React(_)) => slots.react,
            Some(TurnIntent::Initiate) => slots.initiate,
            None | Some(TurnIntent::Reply(_)) => slots.reply,
        };
        match selection {
            PresetSelection::Active => self.active,
            PresetSelection::Specific(id) => Some(id),
        }
    }

    fn reassign(&mut self, deleted: PresetId, replacement: Option<PresetId>) {
        if self.active == Some(deleted) {
            self.active = replacement;
        }
        self.characters.retain(|_, slots| {
            for slot in [&mut slots.reply, &mut slots.react, &mut slots.initiate] {
                if *slot == PresetSelection::Specific(deleted) {
                    *slot = replacement.map_or(PresetSelection::Active, PresetSelection::Specific);
                }
            }
            *slots != OperationPresets::default()
        });
    }

    fn ids(&self) -> impl Iterator<Item = PresetId> + '_ {
        self.active
            .into_iter()
            .chain(self.vision)
            .chain(self.characters.values().flat_map(|slots| {
                [slots.reply, slots.react, slots.initiate]
                    .into_iter()
                    .filter_map(|s| match s {
                        PresetSelection::Active => None,
                        PresetSelection::Specific(id) => Some(id),
                    })
            }))
    }
}

impl StoredPresets {
    pub(super) fn initial(next: u32, runtime: &BTreeMap<PresetId, GenerationPreset>) -> Self {
        let mut stored = Self::empty(next);
        stored.assignments.active = runtime.get_key_value(&PresetId(0)).map(|(&id, _)| id);
        stored
    }

    pub(super) fn check_routes(
        &self,
        runtime: &BTreeMap<PresetId, GenerationPreset>,
    ) -> Result<(), PresetCatalogError> {
        for name in self.assignments.prompt_sets.values() {
            crate::prompt_contract::validate_set_name(name)
                .map_err(|error| PresetCatalogError::Invalid(error.to_string()))?;
        }
        for id in self.assignments.ids() {
            if !runtime.contains_key(&id)
                && !self
                    .entries
                    .get(&id)
                    .is_some_and(|r| !matches!(r.definition, PresetDefinition::Unconfigured))
            {
                return Err(PresetCatalogError::Invalid(format!(
                    "assigned preset {} is missing or unconfigured",
                    id.0
                )));
            }
        }
        Ok(())
    }

    pub(super) fn remove(
        &mut self,
        id: PresetId,
        runtime: &BTreeMap<PresetId, GenerationPreset>,
    ) -> Result<(), PresetCatalogError> {
        if runtime.contains_key(&id) {
            return Err(PresetCatalogError::RuntimeOnly(id));
        }
        self.entries
            .remove(&id)
            .ok_or(PresetCatalogError::NotFound(id))?;
        self.order.retain(|entry| *entry != id);
        for record in self.entries.values_mut() {
            record
                .resilience
                .fallbacks
                .retain(|fallback| fallback.preset_id != id);
        }
        self.check_routes(runtime)
    }
}

impl PresetCatalog {
    pub(crate) fn assigned_model(
        &self,
        character: CharacterId,
        intent: Option<TurnIntent>,
    ) -> (
        Option<PresetId>,
        Option<String>,
        Result<Option<GenerationPreset>, PresetCatalogError>,
    ) {
        let state = self.state.read().expect("preset catalog poisoned");
        let id = state.stored.assignments.resolve(character, intent);
        (
            id,
            state
                .stored
                .assignments
                .prompt_sets
                .get(&character)
                .cloned(),
            match id {
                Some(id) => self.materialize(&state, id).map(|mut model| {
                    if let (Some(model), Some(vision)) =
                        (&mut model, state.stored.assignments.vision)
                    {
                        // Never route images through the fallback list of another provider.
                        let template = state
                            .runtime
                            .get(&vision)
                            .map(|p| p.template().clone())
                            .or_else(|| {
                                state.stored.entries.get(&vision).and_then(|r| {
                                    r.definition.materialize(self.credentials.as_ref()).ok()
                                })
                            });
                        model.vision = Some(crate::generation::vision::VisionRoute::new(
                            template,
                            self.observe(),
                            state.revision,
                        ));
                    }
                    model
                }),
                None => Ok(None),
            },
        )
    }

    pub fn select_vision(
        &self,
        expected: u64,
        vision: Option<PresetId>,
    ) -> Result<u64, PresetCatalogError> {
        self.edit_assignments(Some(expected), None, |routes| routes.vision = vision)
    }

    pub fn select_active(
        &self,
        expected: Option<u64>,
        active: Option<PresetId>,
    ) -> Result<u64, PresetCatalogError> {
        self.edit_assignments(expected, None, |routes| routes.active = active)
    }

    pub fn save_profile(
        &self,
        character: CharacterId,
        expected: Option<u64>,
        profile: CharacterSettings,
    ) -> Result<u64, PresetCatalogError> {
        self.edit_assignments(expected, Some(character), |routes| {
            if profile.presets == OperationPresets::default() {
                routes.characters.remove(&character);
            } else {
                routes.characters.insert(character, profile.presets);
            }
            if let Some(name) = profile.prompt_set {
                routes.prompt_sets.insert(character, name);
            } else {
                routes.prompt_sets.remove(&character);
            }
        })
    }

    fn edit_assignments(
        &self,
        expected: Option<u64>,
        character: Option<CharacterId>,
        edit: impl FnOnce(&mut PresetAssignments),
    ) -> Result<u64, PresetCatalogError> {
        let mut state = self.state.write().expect("preset catalog poisoned");
        let last = character.map_or(state.revision, |c| state.profile_versions[c.index()]);
        if let Some(expected) = expected
            && (expected < last || expected > state.revision)
        {
            return Err(PresetCatalogError::Conflict {
                expected,
                actual: state.revision,
            });
        }
        let mut next = state.stored.clone();
        edit(&mut next.assignments);
        if next.assignments != state.stored.assignments {
            next.check_routes(&state.runtime)?;
            self.persist(&state.stored, &next, None)?;
            self.publish(&mut state, next);
        }
        Ok(state.revision)
    }

    pub fn delete_confirmed(&self, plan: PresetDeletion) -> Result<(), PresetCatalogError> {
        let mut state = self.state.write().expect("preset catalog poisoned");
        let mut next = state.stored.clone();
        let configured = next
            .effective_order()
            .into_iter()
            .filter(|key| !matches!(next.entries[key].definition, PresetDefinition::Unconfigured));
        if plan.catalog_revision != state.revision
            || Self::replacement_for(plan.id, configured) != plan.replacement
        {
            return Err(PresetCatalogError::Invalid(
                "preset deletion plan is stale".into(),
            ));
        }
        next.assignments.reassign(plan.id, plan.replacement);
        next.remove(plan.id, &state.runtime)?;
        self.persist(&state.stored, &next, None)?;
        self.publish(&mut state, next);
        self.rotations
            .lock()
            .expect("preset rotations poisoned")
            .remove(&plan.id);
        Ok(())
    }
}
