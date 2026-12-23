//! Explicit, bounded failover policy captured with an admitted generation request.
use super::{
    CredentialReference, GenerationError, PresetCatalogError, PresetCredentials, PresetDefinition,
    PresetId, ProviderTemplate, SecretKey,
};
use serde::{Deserialize, Serialize};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

pub const MAX_RESERVE_KEYS: usize = 16;
pub const MAX_FALLBACKS: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "StoredFallbackPreset")]
pub struct FallbackPreset {
    pub preset_id: PresetId,
}

/// The development schema used to allow a model override. Read it once as
/// discarded data; the current format writes only the selected preset ID.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredFallbackPreset {
    preset_id: PresetId,
    #[serde(default, rename = "model")]
    _obsolete_model: Option<String>,
}
impl From<StoredFallbackPreset> for FallbackPreset {
    fn from(value: StoredFallbackPreset) -> Self {
        Self {
            preset_id: value.preset_id,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresetResilience {
    pub reserve_keys: Vec<CredentialReference>,
    pub distribute: bool,
    pub fallbacks: Vec<FallbackPreset>,
}

pub enum ReserveKeyEdit {
    Keep(CredentialReference),
    Replace(SecretKey),
}

pub struct PresetResilienceEdit {
    pub reserve_keys: Vec<ReserveKeyEdit>,
    pub distribute: bool,
    pub fallbacks: Vec<FallbackPreset>,
}

fn invalid(reason: &str) -> PresetCatalogError {
    PresetCatalogError::Invalid(reason.into())
}

impl PresetResilience {
    pub fn is_empty(&self) -> bool {
        self.reserve_keys.is_empty() && !self.distribute && self.fallbacks.is_empty()
    }
    pub(super) fn validate(&self) -> Result<(), PresetCatalogError> {
        if self.reserve_keys.len() > MAX_RESERVE_KEYS || self.fallbacks.len() > MAX_FALLBACKS {
            return Err(invalid("too many reserve keys or fallback presets"));
        }
        for (i, key) in self.reserve_keys.iter().enumerate() {
            key.validate()?;
            if self.reserve_keys[..i].contains(key) {
                return Err(invalid("duplicate reserve credential"));
            }
        }
        for (i, fallback) in self.fallbacks.iter().enumerate() {
            if self.fallbacks[..i].contains(fallback) {
                return Err(invalid("duplicate fallback preset"));
            }
        }
        Ok(())
    }
    pub(super) fn apply(
        &self,
        edit: PresetResilienceEdit,
        credentials: &mut super::credentials::CredentialEdit<'_>,
    ) -> Result<Self, PresetCatalogError> {
        if edit.reserve_keys.len() > MAX_RESERVE_KEYS || edit.fallbacks.len() > MAX_FALLBACKS {
            return Err(invalid("too many reserve keys or fallback presets"));
        }
        let mut keys = Vec::new();
        let mut values = Vec::<(SecretKey, CredentialReference)>::new();
        for change in edit.reserve_keys {
            let reference = match change {
                ReserveKeyEdit::Keep(reference) => {
                    if !self.reserve_keys.contains(&reference) {
                        return Err(invalid("unknown reserve credential"));
                    }
                    reference
                }
                ReserveKeyEdit::Replace(key) => {
                    if let Some((_, reference)) = values.iter().find(|(value, _)| value == &key) {
                        reference.clone()
                    } else if let Some(existing) = self.reserve_keys.iter().find(|reference| {
                        credentials
                            .resolve(reference)
                            .is_ok_and(|value| value == key.expose())
                    }) {
                        existing.clone()
                    } else {
                        let reference = credentials.stage(&key)?;
                        values.push((key, reference.clone()));
                        reference
                    }
                }
            };
            if !keys.contains(&reference) {
                keys.push(reference);
            }
        }
        let policy = Self {
            reserve_keys: keys,
            distribute: edit.distribute,
            fallbacks: edit.fallbacks,
        };
        policy.validate()?;
        Ok(policy)
    }
}

#[derive(Debug, Clone)]
pub(super) struct AttemptGroup {
    templates: Vec<ProviderTemplate>,
    attempts: Option<usize>,
    rotation: Option<Arc<AtomicUsize>>,
}
impl AttemptGroup {
    pub(super) fn single(template: ProviderTemplate) -> Self {
        Self {
            templates: vec![template],
            attempts: None,
            rotation: None,
        }
    }
    pub(super) fn primary(&self) -> &ProviderTemplate {
        &self.templates[0]
    }
    pub(super) fn redaction_values(&self) -> impl Iterator<Item = String> + '_ {
        self.templates
            .iter()
            .flat_map(ProviderTemplate::diagnostic_redaction_values)
    }
    pub(super) fn resolve(
        definition: &PresetDefinition,
        policy: &PresetResilience,
        credentials: &dyn PresetCredentials,
        rotation: Arc<AtomicUsize>,
    ) -> Result<Self, PresetCatalogError> {
        if policy.reserve_keys.is_empty() {
            return Ok(Self::single(definition.materialize(credentials)?));
        }
        let (primary, retries) = match definition {
            PresetDefinition::OpenAi(d) => (d.credential.as_ref(), d.options.max_retries),
            PresetDefinition::Gemini(d) => (Some(&d.credential), d.options.max_retries),
            PresetDefinition::Unconfigured => return Err(invalid("preset is not configured")),
        };
        let mut templates = Vec::new();
        let mut seen = Vec::new();
        let mut last_error = None;
        for reference in primary.into_iter().chain(&policy.reserve_keys) {
            let value = match credentials.resolve(reference) {
                Ok(value) => value,
                Err(error) => {
                    last_error = Some(error);
                    continue;
                }
            };
            if seen.contains(&value) {
                continue;
            }
            let mut candidate = definition.clone();
            match &mut candidate {
                PresetDefinition::OpenAi(d) => {
                    d.credential = Some(reference.clone());
                    d.options.max_retries = 0;
                }
                PresetDefinition::Gemini(d) => {
                    d.credential = reference.clone();
                    d.options.max_retries = 0;
                }
                PresetDefinition::Unconfigured => unreachable!(),
            }
            match candidate.materialize_key(Some(&value)) {
                Ok(template) => {
                    seen.push(value);
                    templates.push(template);
                }
                Err(error) => last_error = Some(error),
            }
        }
        if templates.is_empty() {
            return Err(last_error.unwrap_or_else(|| invalid("no usable provider credentials")));
        }
        Ok(Self {
            templates,
            attempts: Some(usize::from(retries) + 1),
            rotation: policy.distribute.then_some(rotation),
        })
    }
}

pub(super) struct AttemptCursor {
    groups: Vec<AttemptGroup>,
    group: usize,
    attempt: usize,
    base: usize,
    template: ProviderTemplate,
    locked: bool,
}
impl AttemptCursor {
    pub(super) fn new(groups: Vec<AttemptGroup>) -> Self {
        let mut cursor = Self {
            template: groups[0].primary().clone(),
            groups,
            group: 0,
            attempt: 0,
            base: 0,
            locked: false,
        };
        cursor.enter();
        cursor
    }
    fn enter(&mut self) {
        let group = &self.groups[self.group];
        self.attempt = 0;
        self.base = group
            .rotation
            .as_ref()
            .map_or(0, |counter| counter.fetch_add(1, Ordering::Relaxed))
            % group.templates.len();
        self.template = group.templates[self.base].clone();
    }
    pub(super) fn template(&self) -> &ProviderTemplate {
        &self.template
    }
    pub(super) fn lock(&mut self) {
        self.locked = true;
    }
    pub(super) fn advance(&mut self, error: &GenerationError) -> Option<std::time::Duration> {
        self.advance_dialogue(error, Default::default(), None)
    }

    pub(super) fn http_policy(
        &self,
        mut policy: crate::settings::DialogueRetries,
    ) -> crate::settings::DialogueRetries {
        if self.groups[self.group].attempts.is_some() {
            // Reserve credentials share one outer budget. Their templates disable HTTP retries.
            policy.attempts = 0;
        }
        policy
    }

    pub(super) fn progress(&self, policy: crate::settings::DialogueRetries) -> Option<(usize, u8)> {
        let total = self.groups[self.group].attempts?;
        let limit = if policy.attempts == 0 {
            total as u8
        } else {
            policy.attempts
        };
        Some((self.attempt + 1, limit))
    }

    pub(super) fn advance_dialogue(
        &mut self,
        error: &GenerationError,
        policy: crate::settings::DialogueRetries,
        suggested: Option<u64>,
    ) -> Option<std::time::Duration> {
        if self.locked {
            return None;
        }
        let retry = matches!(
            error,
            GenerationError::Http(401 | 403 | 408 | 429 | 500 | 502 | 503 | 504)
                | GenerationError::Transport(_)
                | GenerationError::DeadlineExceeded
        );
        let group = &self.groups[self.group];
        if retry
            && self
                .progress(policy)
                .is_some_and(|(current, total)| current < usize::from(total))
        {
            self.attempt += 1;
            self.template =
                group.templates[(self.base + self.attempt) % group.templates.len()].clone();
            let delay = super::http::RetryPlan::new(0, policy)
                .delay(self.attempt - 1, suggested.filter(|_| policy.fixed_delay));
            return Some(std::time::Duration::from_millis(delay));
        }
        if matches!(
            error,
            GenerationError::EmptySpoken | GenerationError::Duplicate(_)
        ) || self.group + 1 >= self.groups.len()
        {
            return None;
        }
        self.group += 1;
        self.enter();
        Some(std::time::Duration::ZERO)
    }
}
