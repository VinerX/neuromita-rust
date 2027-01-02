use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    path::PathBuf,
    sync::{Arc, RwLock},
    time::Duration,
};

pub use neuromita_generation::{PresetCatalogError, PresetProtocol};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use super::{
    GenerationPreset, ProviderTemplate,
    credentials::CredentialEdit,
    gemini::{GeminiTemplate, GenerationSettings},
};

pub use crate::generation_contract::PresetId;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GeminiPresetDefinition {
    pub options: super::gemini::GeminiRequestOptions,
    pub transforms: Vec<super::MessageTransform>,
    pub endpoint: String,
    pub model: String,
    /// Explicit credential source; never the secret value itself.
    pub credential: super::CredentialReference,
    pub temperature: f32,
    pub max_output_tokens: u32,
    pub timeout_ms: u64,
}

pub struct PresetTemplate {
    pub protocol: PresetProtocol,
    pub send_temperature: bool,
    pub send_max_output_tokens: bool,
    pub endpoint: String,
    pub credential: super::CredentialReference,
    pub temperature: f32,
    pub max_output_tokens: u32,
    pub timeout_ms: u64,
}

impl PresetTemplate {
    pub fn output_token_wire_key(&self) -> &'static str {
        match self.protocol {
            PresetProtocol::Gemini => "maxOutputTokens",
            PresetProtocol::OpenAi(super::openai::OpenAiProtocol::Responses) => "max_output_tokens",
            PresetProtocol::OpenAi(_) => "max_tokens",
        }
    }
    pub fn named(id: &str) -> Result<Self, PresetCatalogError> {
        use super::openai::OpenAiProtocol::*;
        if id == "gemini" {
            return Ok(Self::for_provider(super::ProviderKind::Gemini));
        }
        let (protocol, endpoint, credential) = match id {
            "compatible" => (
                Compatible,
                "https://api.openai.com/v1/chat/completions",
                "OPENAI_API_KEY",
            ),
            "mistral" => (
                Mistral,
                "https://api.mistral.ai/v1/chat/completions",
                "MISTRAL_API_KEY",
            ),
            "openrouter" => (
                OpenRouter,
                "https://openrouter.ai/api/v1/chat/completions",
                "OPENROUTER_API_KEY",
            ),
            "aiio" => (
                Aiio,
                "https://api.intelligence.io.solutions/api/v1/chat/completions",
                "AIIO_API_KEY",
            ),
            "proxyapi" => (
                ProxyApi,
                "https://openai.api.proxyapi.ru/v1/chat/completions",
                "PROXYAPI_KEY",
            ),
            "groq" => (
                Groq,
                "https://api.groq.com/openai/v1/chat/completions",
                "GROQ_API_KEY",
            ),
            "together" => (
                Together,
                "https://api.together.ai/v1/chat/completions",
                "TOGETHER_API_KEY",
            ),
            "chutes" => (
                Chutes,
                "https://llm.chutes.ai/v1/chat/completions",
                "CHUTES_API_KEY",
            ),
            "kodikrouter" => (
                KodikRouter,
                "https://api.kodikrouter.ru/v1/chat/completions",
                "KODIKROUTER_API_KEY",
            ),
            "lmstudio" => (
                LmStudio,
                "http://127.0.0.1:1234/v1/chat/completions",
                "LMSTUDIO_API_KEY",
            ),
            "ollama" => (
                Ollama,
                "http://127.0.0.1:11434/v1/chat/completions",
                "OLLAMA_API_KEY",
            ),
            "openai" => (
                Responses,
                "https://api.openai.com/v1/responses",
                "OPENAI_API_KEY",
            ),
            _ => {
                return Err(PresetCatalogError::Invalid(format!(
                    "unsupported provider template: {id}"
                )));
            }
        };
        Ok(Self {
            protocol: PresetProtocol::OpenAi(protocol),
            endpoint: endpoint.into(),
            credential: credential.into(),
            temperature: 0.7,
            max_output_tokens: 3000,
            timeout_ms: 60_000,
            send_temperature: true,
            send_max_output_tokens: true,
        })
    }

    pub fn for_provider(provider: super::ProviderKind) -> Self {
        match provider {
            super::ProviderKind::OpenAi => {
                Self::named("compatible").expect("built-in compatible template")
            }
            super::ProviderKind::Gemini => Self {
                protocol: PresetProtocol::Gemini,
                send_temperature: true,
                send_max_output_tokens: true,
                endpoint: GeminiTemplate::GOOGLE_ENDPOINT.into(),
                credential: "GEMINI_API_KEY".into(),
                temperature: 0.7,
                max_output_tokens: 3000,
                timeout_ms: 60_000,
            },
        }
    }

    pub fn configure(
        &self,
        name: String,
        model: String,
        credential: super::CredentialReference,
    ) -> Result<PresetRecord, PresetCatalogError> {
        if let PresetProtocol::OpenAi(protocol) = self.protocol {
            let record = PresetRecord {
                manual: false,
                resilience: Default::default(),
                name,
                definition: PresetDefinition::OpenAi(super::openai::OpenAiPresetDefinition {
                    protocol,
                    endpoint: self.endpoint.clone(),
                    model,
                    credential: Some(credential),
                    temperature: self.temperature,
                    max_output_tokens: self.max_output_tokens,
                    timeout_ms: self.timeout_ms,
                    options: {
                        let mut options = protocol.options();
                        options.send_temperature = self.send_temperature;
                        options.send_max_output_tokens = self.send_max_output_tokens;
                        options
                    },
                    transforms: protocol.transforms(),
                }),
            };
            record.validate()?;
            return Ok(record);
        }
        let record = PresetRecord {
            manual: false,
            resilience: Default::default(),
            name,
            definition: PresetDefinition::Gemini(GeminiPresetDefinition {
                options: super::gemini::GeminiRequestOptions {
                    send_temperature: self.send_temperature,
                    send_max_output_tokens: self.send_max_output_tokens,
                    ..Default::default()
                },
                transforms: Vec::new(),
                endpoint: self.endpoint.clone(),
                model,
                credential,
                temperature: self.temperature,
                max_output_tokens: self.max_output_tokens,
                timeout_ms: self.timeout_ms,
            }),
        };
        record.validate()?;
        Ok(record)
    }
}

impl GeminiPresetDefinition {
    fn validate(&self) -> Result<(), PresetCatalogError> {
        self.credential.validate()?;
        self.template("validation-key").map(|_| ())
    }

    pub(super) fn template(&self, credential: &str) -> Result<GeminiTemplate, PresetCatalogError> {
        let settings = GenerationSettings::new(
            self.temperature,
            self.max_output_tokens,
            Duration::from_millis(self.timeout_ms),
        )
        .map_err(|err| PresetCatalogError::Invalid(err.to_string()))?;
        GeminiTemplate::new(&self.endpoint, &self.model, credential, settings)
            .and_then(|template| {
                template
                    .with_transforms(self.transforms.clone())
                    .with_options(self.options.clone())
            })
            .map_err(|err| PresetCatalogError::Invalid(err.to_string()))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "provider", content = "configuration", rename_all = "snake_case")]
pub enum PresetDefinition {
    Unconfigured,
    Gemini(GeminiPresetDefinition),
    OpenAi(super::openai::OpenAiPresetDefinition),
}

impl PresetDefinition {
    fn validate(&self) -> Result<(), PresetCatalogError> {
        match self {
            Self::Unconfigured => Ok(()),
            Self::Gemini(config) => config.validate(),
            Self::OpenAi(config) => super::openai::OpenAiTemplate::new(
                config.clone(),
                config.credential.as_ref().map(|_| "validation-key"),
            )
            .map(|_| ()),
        }
    }

    pub(super) fn materialize(
        &self,
        credentials: &dyn PresetCredentials,
    ) -> Result<ProviderTemplate, PresetCatalogError> {
        let credential = match self {
            Self::Unconfigured => None,
            Self::OpenAi(config) => config.credential.as_ref(),
            Self::Gemini(config) => Some(&config.credential),
        }
        .map(|reference| credentials.resolve(reference))
        .transpose()?;
        self.materialize_key(credential.as_deref())
    }

    pub(super) fn materialize_key(
        &self,
        key: Option<&str>,
    ) -> Result<ProviderTemplate, PresetCatalogError> {
        match self {
            Self::Unconfigured => Err(PresetCatalogError::Invalid(
                "preset is not configured".into(),
            )),
            Self::OpenAi(config) => Ok(ProviderTemplate::OpenAi(
                super::openai::OpenAiTemplate::new(config.clone(), key)?,
            )),
            Self::Gemini(config) => Ok(ProviderTemplate::Gemini(config.template(
                key.ok_or_else(|| {
                    PresetCatalogError::Invalid("Gemini requires a credential".into())
                })?,
            )?)),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresetRecord {
    /// Only an explicit manual selection sets this. Legacy records retain their template.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub manual: bool,
    #[serde(default, skip_serializing_if = "super::PresetResilience::is_empty")]
    pub resilience: super::PresetResilience,
    pub name: String,
    pub definition: PresetDefinition,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PresetAdvancedEdit {
    pub top_p: Option<f32>,
    pub top_k: Option<u32>,
    pub presence_penalty: Option<f32>,
    pub frequency_penalty: Option<f32>,
    pub thinking: Option<super::gemini::GeminiThinking>,
}

/// Connection/settings fields editable independently of the provider pipeline.
pub struct PresetGenerationEdit {
    pub manual: bool,
    pub parameters: Option<super::parameter_schema::Document>,
    pub routing: Option<super::openrouter_routing::OpenRouterRouting>,
    pub transforms: Option<Vec<super::MessageTransform>>,
    pub advanced: Option<PresetAdvancedEdit>,
    pub protocol: PresetProtocol,
    pub send_temperature: bool,
    pub send_max_output_tokens: bool,
    pub stream: bool,
    pub max_retries: u8,
    pub endpoint: String,
    pub model: String,
    pub credential: Option<super::CredentialReference>,
    pub temperature: f32,
    pub max_output_tokens: u32,
    pub timeout_ms: u64,
}

pub struct PresetConnectionEdit {
    pub resilience: Option<super::PresetResilienceEdit>,
    pub key: Option<super::SecretKey>,
    pub name: String,
    pub connection: Option<PresetGenerationEdit>,
}

impl PresetRecord {
    pub const MANUAL_PROTOCOL: PresetProtocol =
        PresetProtocol::OpenAi(super::openai::OpenAiProtocol::Compatible);

    fn check_manual(
        manual: bool,
        protocol: Option<PresetProtocol>,
    ) -> Result<(), PresetCatalogError> {
        if manual && protocol != Some(Self::MANUAL_PROTOCOL) {
            return Err(PresetCatalogError::Invalid(
                "manual connection requires OpenAI Compatible".into(),
            ));
        }
        Ok(())
    }

    pub(super) fn validate(&self) -> Result<(), PresetCatalogError> {
        Self::check_manual(
            self.manual,
            match &self.definition {
                PresetDefinition::OpenAi(config) => Some(PresetProtocol::OpenAi(config.protocol)),
                _ => None,
            },
        )?;
        if self.name.trim().is_empty() {
            return Err(PresetCatalogError::Invalid(
                "preset name must not be empty".into(),
            ));
        }
        if matches!(self.definition, PresetDefinition::Unconfigured) && !self.resilience.is_empty()
        {
            return Err(PresetCatalogError::Invalid(
                "unconfigured preset cannot own failover policy".into(),
            ));
        }
        self.resilience.validate()?;
        self.definition.validate()
    }
}

pub trait PresetCredentials: Send + Sync {
    fn store(
        &self,
        _key: &super::SecretKey,
    ) -> Result<super::CredentialReference, PresetCatalogError> {
        Err(PresetCatalogError::Storage(
            "credential store is read-only".into(),
        ))
    }
    /// Publish one complete batch. Success is a durability barrier for a later
    /// catalog publication; failure may leave only unreferenced staged keys.
    fn store_catalog_batch(
        &self,
        keys: &[(String, super::SecretKey)],
    ) -> Result<(), PresetCatalogError> {
        if keys.is_empty() {
            Ok(())
        } else {
            Err(PresetCatalogError::Storage(
                "credential store does not support catalog transactions".into(),
            ))
        }
    }
    /// Called by the exclusive catalog owner after durable publication.
    fn retain_catalog_keys(&self, _live: &BTreeSet<&str>) -> Result<(), PresetCatalogError> {
        Ok(())
    }
    fn discard_catalog_keys(&self, _keys: &BTreeSet<&str>) -> Result<(), PresetCatalogError> {
        Ok(())
    }
    fn get(&self, key: &str) -> Result<String, PresetCatalogError>;
    fn resolve(
        &self,
        reference: &super::CredentialReference,
    ) -> Result<String, PresetCatalogError> {
        reference.validate()?;
        match reference {
            super::CredentialReference::Environment(name) => self.get(name),
            super::CredentialReference::Local(_) => {
                Err(PresetCatalogError::MissingCredential(reference.to_string()))
            }
        }
    }
}

pub struct EnvironmentPresetCredentials;

impl PresetCredentials for EnvironmentPresetCredentials {
    fn get(&self, key: &str) -> Result<String, PresetCatalogError> {
        std::env::var(key)
            .ok()
            .filter(|value| !value.is_empty())
            .ok_or_else(|| PresetCatalogError::MissingCredential(key.into()))
    }
}

mod assignments;
pub use assignments::PresetAssignments;
mod origin;
mod python_catalog;
pub use python_catalog::{PythonCatalogReview, PythonCatalogUndo};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoredPresets {
    schema_version: u32,
    pub(crate) assignments: PresetAssignments,
    next_id: u32,
    entries: BTreeMap<PresetId, PresetRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    order: Vec<PresetId>,
}

impl StoredPresets {
    pub(super) fn from_records(
        entries: BTreeMap<PresetId, PresetRecord>,
    ) -> Result<Self, PresetCatalogError> {
        let next_id = entries.keys().next_back().map_or(Ok(0), |id| {
            id.0.checked_add(1).ok_or(PresetCatalogError::IdExhausted)
        })?;
        let order = entries.keys().copied().collect();
        let stored = Self {
            schema_version: 2,
            assignments: Default::default(),
            next_id,
            entries,
            order,
        };
        stored.validate()?;
        Ok(stored)
    }

    /// Form a reviewed offline snapshot without reusing retired IDs or changing existing records.
    pub(crate) fn merge_for_import(
        existing: Option<&Self>,
        imported: &Self,
    ) -> Result<Self, PresetCatalogError> {
        imported.validate()?;
        let mut merged = existing.cloned().unwrap_or_else(|| Self::empty(1));
        merged.validate()?;
        if imported
            .entries
            .keys()
            .any(|id| id.0 == 0 || id.0 < merged.next_id || merged.entries.contains_key(id))
        {
            return Err(PresetCatalogError::Invalid(
                "imported preset ID overlaps existing or retired ID space".into(),
            ));
        }
        let existing_order = merged.effective_order();
        let imported_order = imported.effective_order();
        merged.entries.extend(imported.entries.clone());
        merged.order = existing_order.into_iter().chain(imported_order).collect();
        merged.next_id = merged.next_id.max(imported.next_id);
        merged.validate()?;
        Ok(merged)
    }

    pub(crate) fn with_order(mut self, ids: &[PresetId]) -> Result<Self, PresetCatalogError> {
        self.order = ids.to_vec();
        self.validate_order(true)?;
        Ok(self)
    }

    fn effective_order(&self) -> Vec<PresetId> {
        let mut result = self.order.clone();
        let specified: BTreeSet<PresetId> = result.iter().copied().collect();
        result.extend(
            self.entries
                .keys()
                .filter(|id| !specified.contains(id))
                .copied(),
        );
        result
    }

    fn ordered_records(&self) -> Vec<(PresetId, PresetRecord)> {
        self.effective_order()
            .into_iter()
            .filter_map(|id| self.entries.get(&id).cloned().map(|record| (id, record)))
            .collect()
    }

    fn validate_order(&self, complete: bool) -> Result<(), PresetCatalogError> {
        let unique: BTreeSet<_> = self.order.iter().copied().collect();
        if unique.len() != self.order.len()
            || self.order.iter().any(|id| !self.entries.contains_key(id))
            || (complete && self.order.len() != self.entries.len())
        {
            return Err(PresetCatalogError::Invalid(
                "preset display order must contain each existing user preset exactly once".into(),
            ));
        }
        Ok(())
    }

    pub(crate) fn id_values(&self) -> Vec<u32> {
        self.entries.keys().map(|id| id.0).collect()
    }

    pub(crate) fn local_credentials(&self) -> BTreeSet<&str> {
        self.entries
            .values()
            .flat_map(|record| {
                let primary = match &record.definition {
                    PresetDefinition::Unconfigured => None,
                    PresetDefinition::Gemini(config) => Some(&config.credential),
                    PresetDefinition::OpenAi(config) => config.credential.as_ref(),
                };
                primary.into_iter().chain(&record.resilience.reserve_keys)
            })
            .filter_map(|reference| match reference {
                super::CredentialReference::Local(name) => Some(name.as_str()),
                super::CredentialReference::Environment(_) => None,
            })
            .collect()
    }

    pub(crate) fn validate_for_activation(&self) -> Result<(), PresetCatalogError> {
        self.check_routes(&BTreeMap::new())?;
        self.validate()
    }

    fn empty(next_id: u32) -> Self {
        Self {
            schema_version: 2,
            assignments: Default::default(),
            next_id,
            entries: BTreeMap::new(),
            order: Vec::new(),
        }
    }

    fn validate(&self) -> Result<(), PresetCatalogError> {
        if self.schema_version != 2 {
            return Err(PresetCatalogError::Storage(
                "unsupported preset catalog schema".into(),
            ));
        }
        if self.entries.keys().any(|id| id.0 >= self.next_id) {
            return Err(PresetCatalogError::Storage(
                "invalid preset identifier sequence".into(),
            ));
        }
        self.validate_order(false)?;
        for value in self.entries.values() {
            value.validate()?;
        }
        for (id, record) in &self.entries {
            for fallback in &record.resilience.fallbacks {
                if fallback.preset_id == *id {
                    return Err(PresetCatalogError::Invalid(
                        "a preset cannot be its own fallback".into(),
                    ));
                }
                if !self.entries.contains_key(&fallback.preset_id) {
                    return Err(PresetCatalogError::NotFound(fallback.preset_id));
                }
            }
        }
        Ok(())
    }
}

pub trait PresetRepository: Send + Sync {
    fn load(&self) -> Result<Option<StoredPresets>, PresetCatalogError>;
    fn save(&self, value: &StoredPresets) -> Result<(), PresetCatalogError>;
    /// An error means publication did not occur. A successful but unconfirmed
    /// publication must still be reflected in the live catalog.
    fn save_report(
        &self,
        value: &StoredPresets,
    ) -> Result<crate::portable::PublicationDurability, PresetCatalogError> {
        self.save(value)?;
        Ok(
            crate::portable::PublicationDurability::PublishedDurabilityUnconfirmed(
                "repository does not report durability".into(),
            ),
        )
    }
}

pub struct JsonPresetRepository {
    path: PathBuf,
}

impl JsonPresetRepository {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }
}

impl PresetRepository for JsonPresetRepository {
    fn load(&self) -> Result<Option<StoredPresets>, PresetCatalogError> {
        let bytes = match std::fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(PresetCatalogError::Storage(error.to_string())),
        };
        let mut stored: StoredPresets = serde_json::from_slice(&bytes)
            .map_err(|error| PresetCatalogError::Storage(error.to_string()))?;
        // Former overrides could select the main preset or repeat one preset
        // with different models. Neither has a meaning in the new contract.
        for (id, record) in &mut stored.entries {
            let mut seen = BTreeSet::from([*id]);
            record
                .resilience
                .fallbacks
                .retain(|fallback| seen.insert(fallback.preset_id));
        }
        stored.validate()?;
        Ok(Some(stored))
    }

    fn save(&self, value: &StoredPresets) -> Result<(), PresetCatalogError> {
        let bytes = serde_json::to_vec_pretty(value)
            .map_err(|error| PresetCatalogError::Storage(error.to_string()))?;
        crate::portable::file_publication::atomic_replace(&self.path, &bytes)
            .map_err(|error| PresetCatalogError::Storage(error.to_string()))
    }

    fn save_report(
        &self,
        value: &StoredPresets,
    ) -> Result<crate::portable::PublicationDurability, PresetCatalogError> {
        let bytes = serde_json::to_vec_pretty(value)
            .map_err(|error| PresetCatalogError::Storage(error.to_string()))?;
        crate::portable::file_publication::atomic_replace_report(&self.path, &bytes)
            .map_err(|error| PresetCatalogError::Storage(error.to_string()))
    }
}

#[derive(Debug, Clone)]
pub struct PresetCatalogSnapshot {
    pub assignments: PresetAssignments,
    pub revision: u64,
    pub entries: BTreeMap<PresetId, PresetRecord>,
    pub order: Vec<PresetId>,
}

pub(crate) struct PresetEditorRecord {
    pub id: PresetId,
    pub record: PresetRecord,
    pub primary: Result<Option<super::SecretKey>, PresetCatalogError>,
    pub reserve_keys: Vec<Option<super::SecretKey>>,
}

struct CatalogState {
    profile_versions: [u64; crate::identity::CharacterId::ALL.len()],
    runtime: BTreeMap<PresetId, GenerationPreset>,
    stored: StoredPresets,
    revision: u64,
}

pub struct PresetCatalog {
    state: RwLock<CatalogState>,
    repository: Option<Arc<dyn PresetRepository>>,
    credentials: Arc<dyn PresetCredentials>,
    changes: watch::Sender<Arc<PresetCatalogSnapshot>>,
    rotations: std::sync::Mutex<BTreeMap<PresetId, Arc<std::sync::atomic::AtomicUsize>>>,
}

impl fmt::Debug for PresetCatalog {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PresetCatalog").finish_non_exhaustive()
    }
}

impl PresetCatalog {
    pub fn new(entries: BTreeMap<PresetId, GenerationPreset>) -> Self {
        let next_id = entries
            .keys()
            .next_back()
            .and_then(|id| id.0.checked_add(1))
            .unwrap_or(1);
        let stored = StoredPresets::initial(next_id, &entries);
        let (changes, _) = watch::channel(Arc::new(PresetCatalogSnapshot {
            revision: 0,
            assignments: stored.assignments.clone(),
            entries: stored.entries.clone(),
            order: stored.effective_order(),
        }));
        Self {
            state: RwLock::new(CatalogState {
                profile_versions: Default::default(),
                runtime: entries,
                stored,
                revision: 0,
            }),
            repository: None,
            credentials: Arc::new(EnvironmentPresetCredentials),
            changes,
            rotations: Default::default(),
        }
    }

    pub fn single(preset: GenerationPreset) -> Self {
        Self::new(BTreeMap::from([(PresetId(0), preset)]))
    }

    pub fn open(
        runtime: BTreeMap<PresetId, GenerationPreset>,
        repository: Arc<dyn PresetRepository>,
        credentials: Arc<dyn PresetCredentials>,
    ) -> Result<Self, PresetCatalogError> {
        let min_next = runtime
            .keys()
            .next_back()
            .map_or(0, |id| id.0.saturating_add(1));
        let stored = repository
            .load()?
            .unwrap_or_else(|| StoredPresets::initial(min_next, &runtime));
        stored.check_routes(&runtime)?;
        stored.validate()?;
        if stored.entries.keys().any(|id| runtime.contains_key(id)) {
            return Err(PresetCatalogError::Storage(
                "persisted ID conflicts with runtime preset".into(),
            ));
        }
        if stored.next_id < min_next {
            return Err(PresetCatalogError::Storage(
                "persisted catalog overlaps reserved runtime IDs".into(),
            ));
        }
        let (changes, _) = watch::channel(Arc::new(PresetCatalogSnapshot {
            revision: 0,
            assignments: stored.assignments.clone(),
            entries: stored.entries.clone(),
            order: stored.effective_order(),
        }));
        Ok(Self {
            state: RwLock::new(CatalogState {
                profile_versions: Default::default(),
                runtime,
                stored,
                revision: 0,
            }),
            repository: Some(repository),
            credentials,
            changes,
            rotations: Default::default(),
        })
    }

    /// Check an identifier without materializing a provider or resolving credentials.
    pub fn contains_id(&self, id: PresetId) -> bool {
        let state = self.state.read().expect("preset catalog poisoned");
        state.runtime.contains_key(&id) || state.stored.entries.contains_key(&id)
    }

    pub fn get(&self, id: PresetId) -> Result<Option<GenerationPreset>, PresetCatalogError> {
        let state = self.state.read().expect("preset catalog poisoned");
        self.materialize(&state, id)
    }

    fn materialize(
        &self,
        state: &CatalogState,
        id: PresetId,
    ) -> Result<Option<GenerationPreset>, PresetCatalogError> {
        if let Some(preset) = state.runtime.get(&id) {
            return Ok(Some(preset.clone()));
        }
        let Some(record) = state.stored.entries.get(&id) else {
            return Ok(None);
        };
        let mut definitions = vec![(id, record.clone())];
        for fallback in &record.resilience.fallbacks {
            if let Some(target) = state.stored.entries.get(&fallback.preset_id) {
                definitions.push((fallback.preset_id, target.clone()));
            }
        }
        let definitions: Vec<_> = {
            let mut rotations = self.rotations.lock().expect("preset rotations poisoned");
            definitions
                .into_iter()
                .map(|(id, record)| {
                    let counter = if record.resilience.distribute {
                        rotations.entry(id).or_default().clone()
                    } else {
                        Default::default()
                    };
                    (id, record, counter)
                })
                .collect()
        };
        let mut seen = BTreeSet::new();
        let mut groups = Vec::new();
        let mut last_error = None;
        for (id, record, rotation) in definitions {
            if !seen.insert(id) {
                continue;
            }
            if matches!(record.definition, PresetDefinition::Unconfigured) {
                last_error = Some(PresetCatalogError::Invalid(
                    "preset is not configured".into(),
                ));
                continue;
            }
            match super::resilience::AttemptGroup::resolve(
                &record.definition,
                &record.resilience,
                self.credentials.as_ref(),
                rotation,
            ) {
                Ok(group) => groups.push(group),
                Err(error) => last_error = Some(error),
            }
        }
        if groups.is_empty() {
            return Err(last_error
                .unwrap_or_else(|| PresetCatalogError::Invalid("no usable preset".into())));
        }
        Ok(Some(GenerationPreset::with_groups(groups)))
    }

    pub fn observe(&self) -> watch::Receiver<Arc<PresetCatalogSnapshot>> {
        self.changes.subscribe()
    }

    pub fn list(&self) -> Vec<(PresetId, PresetRecord)> {
        self.state
            .read()
            .expect("preset catalog poisoned")
            .stored
            .ordered_records()
    }

    /// Persist a complete user-preset display order without changing IDs or definitions.
    pub fn reorder(&self, order: &[PresetId]) -> Result<(), PresetCatalogError> {
        let mut state = self.state.write().expect("preset catalog poisoned");
        let next = state.stored.clone().with_order(order)?;
        if state.stored.effective_order() == next.effective_order() {
            return Ok(());
        }
        next.check_routes(&state.runtime)?;
        self.persist(&state.stored, &next, None)?;
        self.publish(&mut state, next);
        Ok(())
    }

    /// Move a persisted user preset one position inside a single catalog transaction.
    pub fn move_one(&self, id: PresetId, step: i32) -> Result<(), PresetCatalogError> {
        if step != -1 && step != 1 {
            return Err(PresetCatalogError::Invalid(
                "preset move direction must be -1 or 1".into(),
            ));
        }
        let mut state = self.state.write().expect("preset catalog poisoned");
        if state.runtime.contains_key(&id) {
            return Err(PresetCatalogError::RuntimeOnly(id));
        }
        let mut order = state.stored.effective_order();
        let position = order
            .iter()
            .position(|candidate| *candidate == id)
            .ok_or(PresetCatalogError::NotFound(id))?;
        let destination = if step < 0 {
            position.checked_sub(1)
        } else {
            (position + 1 < order.len()).then_some(position + 1)
        };
        let Some(destination) = destination else {
            return Ok(());
        };
        order.swap(position, destination);
        let next = state.stored.clone().with_order(&order)?;
        next.check_routes(&state.runtime)?;
        self.persist(&state.stored, &next, None)?;
        self.publish(&mut state, next);
        Ok(())
    }

    pub(crate) fn has_configured(&self) -> bool {
        let state = self.state.read().expect("preset catalog poisoned");
        !state.runtime.is_empty()
            || state
                .stored
                .entries
                .values()
                .any(|record| !matches!(record.definition, PresetDefinition::Unconfigured))
    }

    pub fn configured(&self, id: PresetId) -> Result<bool, PresetCatalogError> {
        let state = self.state.read().expect("preset catalog poisoned");
        if state.runtime.contains_key(&id) {
            return Ok(true);
        }
        match state.stored.entries.get(&id) {
            Some(record) => Ok(!matches!(record.definition, PresetDefinition::Unconfigured)),
            None => Err(PresetCatalogError::NotFound(id)),
        }
    }

    pub fn resolve_editor_key(
        &self,
        reference: &super::CredentialReference,
    ) -> Option<super::SecretKey> {
        self.credentials
            .resolve(reference)
            .ok()
            .map(super::SecretKey::new)
    }

    pub fn editor_key(&self, id: PresetId) -> Result<Option<super::SecretKey>, PresetCatalogError> {
        let state = self.state.read().expect("preset catalog poisoned");
        let record = state
            .stored
            .entries
            .get(&id)
            .ok_or(PresetCatalogError::NotFound(id))?;
        self.record_key(record)
    }

    fn record_key(
        &self,
        record: &PresetRecord,
    ) -> Result<Option<super::SecretKey>, PresetCatalogError> {
        record
            .primary_reference()
            .map(|reference| {
                self.credentials
                    .resolve(reference)
                    .map(super::SecretKey::new)
            })
            .transpose()
    }

    pub(crate) fn editor_snapshot(&self) -> (u64, PresetAssignments, Vec<PresetEditorRecord>) {
        let state = self.state.read().expect("preset catalog poisoned");
        let records = state
            .stored
            .ordered_records()
            .into_iter()
            .map(|(id, record)| {
                let primary = self.record_key(&record);
                let reserve_keys = record
                    .resilience
                    .reserve_keys
                    .iter()
                    .map(|reference| self.resolve_editor_key(reference))
                    .collect();
                PresetEditorRecord {
                    id,
                    record,
                    primary,
                    reserve_keys,
                }
            })
            .collect();
        (state.revision, state.stored.assignments.clone(), records)
    }

    pub fn contains(&self, id: PresetId) -> bool {
        let state = self.state.read().expect("preset catalog poisoned");
        state.runtime.contains_key(&id) || state.stored.entries.contains_key(&id)
    }

    pub fn create(&self, record: PresetRecord) -> Result<PresetId, PresetCatalogError> {
        record.validate()?;
        let mut state = self.state.write().expect("preset catalog poisoned");
        let id = PresetId(state.stored.next_id);
        state.stored.check_references(id, &record)?;
        let next_id = id.0.checked_add(1).ok_or(PresetCatalogError::IdExhausted)?;
        let mut next = state.stored.clone();
        next.next_id = next_id;
        next.entries.insert(id, record);
        next.order = next.effective_order();
        next.check_routes(&state.runtime)?;
        self.persist(&state.stored, &next, None)?;
        self.publish(&mut state, next);
        Ok(id)
    }

    pub fn update(&self, id: PresetId, record: PresetRecord) -> Result<(), PresetCatalogError> {
        record.validate()?;
        let mut state = self.state.write().expect("preset catalog poisoned");
        if state.runtime.contains_key(&id) {
            return Err(PresetCatalogError::RuntimeOnly(id));
        }
        if !state.stored.entries.contains_key(&id) {
            return Err(PresetCatalogError::NotFound(id));
        }
        state.stored.check_references(id, &record)?;
        let mut next = state.stored.clone();
        next.entries.insert(id, record);
        next.check_routes(&state.runtime)?;
        self.persist(&state.stored, &next, None)?;
        self.publish(&mut state, next);
        Ok(())
    }

    pub fn delete(&self, id: PresetId) -> Result<(), PresetCatalogError> {
        let mut state = self.state.write().expect("preset catalog poisoned");
        let mut next = state.stored.clone();
        next.remove(id, &state.runtime)?;
        self.persist(&state.stored, &next, None)?;
        self.publish(&mut state, next);
        self.rotations
            .lock()
            .expect("preset rotations poisoned")
            .remove(&id);
        Ok(())
    }

    pub(crate) fn replacement_for(
        id: PresetId,
        mut configured: impl Iterator<Item = PresetId>,
    ) -> Option<PresetId> {
        configured.find(|candidate| *candidate != id)
    }

    pub fn update_connection(
        &self,
        id: PresetId,
        edit: PresetConnectionEdit,
    ) -> Result<(), PresetCatalogError> {
        self.update_connection_checked(id, None, edit)
    }

    pub fn update_connection_checked(
        &self,
        id: PresetId,
        expected_revision: Option<u64>,
        edit: PresetConnectionEdit,
    ) -> Result<(), PresetCatalogError> {
        let mut state = self.state.write().expect("preset catalog poisoned");
        if let Some(expected) = expected_revision
            && state.revision != expected
        {
            return Err(PresetCatalogError::Invalid(format!(
                "preset catalog revision conflict: expected {expected}, actual {}",
                state.revision
            )));
        }
        if state.runtime.contains_key(&id) {
            return Err(PresetCatalogError::RuntimeOnly(id));
        }
        let current = state
            .stored
            .entries
            .get(&id)
            .ok_or(PresetCatalogError::NotFound(id))?;
        let mut credentials = CredentialEdit::new(self.credentials.as_ref());
        let manual = edit.connection.as_ref().is_some_and(|c| c.manual);
        PresetRecord::check_manual(manual, edit.connection.as_ref().map(|c| c.protocol))?;
        if let Some(connection) = &edit.connection {
            let mut keys: Vec<_> = edit.key.iter().collect();
            let mut added = &[][..];
            if let Some(policy) = &edit.resilience {
                added = &policy.fallbacks;
                for change in &policy.reserve_keys {
                    if let super::ReserveKeyEdit::Replace(key) = change {
                        keys.push(key);
                    }
                }
            }
            state.stored.check_replacements(
                current,
                &connection.endpoint,
                added,
                &keys,
                self.credentials.as_ref(),
            )?;
        }
        let resilience = if edit.connection.is_none() {
            Default::default()
        } else {
            match edit.resilience {
                Some(policy) => current.resilience.apply(policy, &mut credentials)?,
                None => current.resilience.clone(),
            }
        };
        let edit_name = edit.name;
        let definition = match edit.connection {
            None => PresetDefinition::Unconfigured,
            Some(mut connection) => {
                if let Some(key) = edit.key {
                    connection.credential = if key.expose().is_empty() {
                        None
                    } else {
                        let previous = current.primary_reference();
                        if let Some(reference) = previous.filter(|r| {
                            self.credentials
                                .resolve(r)
                                .is_ok_and(|value| value == key.expose())
                        }) {
                            Some(reference.clone())
                        } else {
                            Some(credentials.stage(&key)?)
                        }
                    };
                }
                let edit = connection;
                if let PresetProtocol::OpenAi(protocol) = edit.protocol {
                    let (transforms, mut options) = match &current.definition {
                        PresetDefinition::OpenAi(config) if config.protocol == protocol => {
                            (config.transforms.clone(), config.options.clone())
                        }
                        _ => (protocol.transforms(), protocol.options()),
                    };
                    options.send_temperature = edit.send_temperature;
                    options.send_max_output_tokens = edit.send_max_output_tokens;
                    options.stream = edit.stream;
                    options.max_retries = edit.max_retries;
                    if let Some(parameters) = edit.parameters {
                        options.parameters = Some(parameters);
                        options.top_p = None;
                        options.presence_penalty = None;
                        options.frequency_penalty = None;
                        options.reasoning_enabled = None;
                    }
                    if let Some(routing) = edit.routing {
                        if protocol != super::openai::OpenAiProtocol::OpenRouter {
                            return Err(PresetCatalogError::Invalid(
                                "routing belongs to OpenRouter".into(),
                            ));
                        }
                        options.routing = Some(routing);
                    }
                    if let Some(advanced) = edit.advanced {
                        if advanced.top_k.is_some() || advanced.thinking.is_some() {
                            return Err(PresetCatalogError::Invalid(
                                "Gemini sampling options on OpenAI transport".into(),
                            ));
                        }
                        options.top_p = advanced.top_p;
                        options.presence_penalty = advanced.presence_penalty;
                        options.frequency_penalty = advanced.frequency_penalty;
                    }
                    PresetDefinition::OpenAi(super::openai::OpenAiPresetDefinition {
                        protocol,
                        endpoint: edit.endpoint,
                        model: edit.model,
                        credential: edit.credential,
                        temperature: edit.temperature,
                        max_output_tokens: edit.max_output_tokens,
                        timeout_ms: edit.timeout_ms,
                        options,
                        transforms: edit.transforms.unwrap_or(transforms),
                    })
                } else {
                    if edit.routing.is_some() {
                        return Err(PresetCatalogError::Invalid(
                            "routing belongs to OpenRouter".into(),
                        ));
                    }
                    let (transforms, mut options) = match &current.definition {
                        PresetDefinition::Gemini(config) => {
                            (config.transforms.clone(), config.options.clone())
                        }
                        PresetDefinition::OpenAi(_) | PresetDefinition::Unconfigured => {
                            (Vec::new(), super::gemini::GeminiRequestOptions::default())
                        }
                    };
                    options.send_temperature = edit.send_temperature;
                    options.send_max_output_tokens = edit.send_max_output_tokens;
                    options.stream = edit.stream;
                    options.max_retries = edit.max_retries;
                    if let Some(parameters) = edit.parameters {
                        options.parameters = Some(parameters);
                        options.top_p = None;
                        options.top_k = None;
                        options.thinking = None;
                    }
                    if let Some(advanced) = edit.advanced {
                        if advanced.presence_penalty.is_some()
                            || advanced.frequency_penalty.is_some()
                        {
                            return Err(PresetCatalogError::Invalid(
                                "OpenAI penalties on Gemini transport".into(),
                            ));
                        }
                        options.top_p = advanced.top_p;
                        options.top_k = advanced.top_k;
                        options.thinking = advanced.thinking;
                    }
                    PresetDefinition::Gemini(GeminiPresetDefinition {
                        endpoint: edit.endpoint,
                        model: edit.model,
                        credential: edit.credential.ok_or_else(|| {
                            PresetCatalogError::Invalid(
                                "Gemini requires a credential reference".into(),
                            )
                        })?,
                        temperature: edit.temperature,
                        max_output_tokens: edit.max_output_tokens,
                        timeout_ms: edit.timeout_ms,
                        transforms: edit.transforms.unwrap_or(transforms),
                        options,
                    })
                }
            }
        };
        let record = PresetRecord {
            manual,
            resilience,
            name: edit_name,
            definition,
        };
        state.stored.check_references(id, &record)?;
        let mut next = state.stored.clone();
        next.entries.insert(id, record);
        next.check_routes(&state.runtime)?;
        self.persist(&state.stored, &next, Some(&credentials))?;
        self.publish(&mut state, next);
        Ok(())
    }

    fn publish(&self, state: &mut CatalogState, stored: StoredPresets) {
        state.revision += 1;
        for character in crate::identity::CharacterId::ALL {
            if state.stored.assignments.profile(character) != stored.assignments.profile(character)
            {
                state.profile_versions[character.index()] = state.revision;
            }
        }
        state.stored = stored;
        self.changes.send_replace(Arc::new(PresetCatalogSnapshot {
            revision: state.revision,
            assignments: state.stored.assignments.clone(),
            entries: state.stored.entries.clone(),
            order: state.stored.effective_order(),
        }));
    }

    fn persist(
        &self,
        previous: &StoredPresets,
        value: &StoredPresets,
        credentials: Option<&CredentialEdit<'_>>,
    ) -> Result<(), PresetCatalogError> {
        value.validate()?;
        // Keep old catalogs editable, but never introduce a new unusable fallback.
        for (id, record) in &value.entries {
            for fallback in &record.resilience.fallbacks {
                let target = fallback.preset_id;
                if matches!(
                    value.entries[&target].definition,
                    PresetDefinition::Unconfigured
                ) && !(previous
                    .entries
                    .get(id)
                    .is_some_and(|old| old.resilience.fallbacks.contains(fallback))
                    && previous.entries.get(&target).is_some_and(|old| {
                        matches!(old.definition, PresetDefinition::Unconfigured)
                    }))
                {
                    return Err(PresetCatalogError::Invalid(
                        "fallback preset must be configured".into(),
                    ));
                }
            }
        }
        let old_keys = previous.local_credentials();
        let new_keys = value.local_credentials();
        for name in new_keys
            .difference(&old_keys)
            .filter(|name| super::credentials::managed_name(name))
        {
            if !credentials.is_some_and(|edit| edit.owns(name)) {
                return Err(PresetCatalogError::MissingCredential(format!(
                    "local:{name}"
                )));
            }
        }
        if let Some(edit) = credentials {
            edit.commit()?;
        }
        if let Some(repo) = &self.repository {
            let receipt = match repo.save_report(value) {
                Ok(receipt) => receipt,
                Err(error) => {
                    if let Some(edit) = credentials {
                        edit.rollback_unpublished();
                    }
                    return Err(error);
                }
            };
            match receipt {
                crate::portable::PublicationDurability::Durable => {
                    if let Err(error) = self.credentials.retain_catalog_keys(&new_keys) {
                        tracing::warn!(%error, "preset published; managed credential retirement deferred");
                    }
                }
                crate::portable::PublicationDurability::PublishedDurabilityUnconfirmed(reason) => {
                    tracing::warn!(%reason, "preset published; durability unconfirmed, credential retirement deferred");
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct TestCredentials(Mutex<BTreeMap<String, String>>);
    impl PresetCredentials for TestCredentials {
        fn get(&self, key: &str) -> Result<String, PresetCatalogError> {
            self.0
                .lock()
                .unwrap()
                .get(key)
                .cloned()
                .ok_or_else(|| PresetCatalogError::MissingCredential(key.into()))
        }
    }

    fn example(model: &str) -> PresetRecord {
        PresetRecord {
            manual: false,
            resilience: Default::default(),
            name: model.into(),
            definition: PresetDefinition::Gemini(GeminiPresetDefinition {
                options: Default::default(),
                transforms: Vec::new(),
                endpoint: "http://127.0.0.1:8888/v1beta/".into(),
                model: model.into(),
                credential: "MY_TEST_API_KEY".into(),
                temperature: 0.7,
                max_output_tokens: 200,
                timeout_ms: 4000,
            }),
        }
    }

    fn credential_edit(name: &str, secret: &str) -> PresetConnectionEdit {
        PresetConnectionEdit {
            resilience: None,
            key: Some(super::super::SecretKey::new(secret)),
            name: name.into(),
            connection: Some(PresetGenerationEdit {
                manual: false,
                parameters: None,
                routing: None,
                transforms: None,
                advanced: None,
                protocol: PresetProtocol::Gemini,
                send_temperature: true,
                send_max_output_tokens: true,
                endpoint: "http://127.0.0.1:8888/v1beta/".into(),
                model: "model".into(),
                credential: None,
                temperature: 0.7,
                max_output_tokens: 128,
                timeout_ms: 1000,
                stream: false,
                max_retries: 0,
            }),
        }
    }

    #[test]
    fn slot5319_probe_and_save_bind_credentials_to_origin() {
        use crate::generation::{
            CredentialReference, FallbackPreset, PresetResilienceEdit, ReserveKeyEdit, SecretKey,
        };
        struct Memory(Mutex<BTreeMap<String, String>>);
        impl PresetCredentials for Memory {
            fn get(&self, name: &str) -> Result<String, PresetCatalogError> {
                self.0
                    .lock()
                    .unwrap()
                    .get(name)
                    .cloned()
                    .ok_or_else(|| PresetCatalogError::MissingCredential("fixture".into()))
            }
            fn resolve(
                &self,
                reference: &CredentialReference,
            ) -> Result<String, PresetCatalogError> {
                match reference {
                    CredentialReference::Local(n) | CredentialReference::Environment(n) => {
                        self.get(n)
                    }
                }
            }
            fn store_catalog_batch(
                &self,
                keys: &[(String, SecretKey)],
            ) -> Result<(), PresetCatalogError> {
                self.0.lock().unwrap().extend(
                    keys.iter()
                        .map(|(name, key)| (name.clone(), key.expose().to_owned())),
                );
                Ok(())
            }
        }
        let mut catalog = PresetCatalog::new(BTreeMap::new());
        catalog.credentials = Arc::new(Memory(Mutex::new(
            ["primary", "reserve", "backup", "spare"]
                .map(|n| (n.to_owned(), format!("fixture-{n}")))
                .into(),
        )));
        let make = |name: &str, spare: &str| {
            let mut r = example(name);
            let PresetDefinition::Gemini(c) = &mut r.definition else {
                unreachable!()
            };
            c.endpoint = format!("https://{name}.invalid/v1beta/");
            c.credential = CredentialReference::Local(name.into());
            r.resilience.reserve_keys.push(spare.into());
            r
        };
        let backup = catalog.create(make("backup", "spare")).unwrap();
        let mut main = make("primary", "reserve");
        main.resilience
            .fallbacks
            .push(FallbackPreset { preset_id: backup });
        let id = catalog.create(main.clone()).unwrap();
        let same = "https://PRIMARY.invalid:443/other/";
        let other = "https://other.invalid/v1beta/";
        let revision = catalog.observe().borrow().revision;
        assert!(
            catalog
                .probe_key(id, same, None)
                .unwrap()
                .is_some_and(|k| k.expose() == "fixture-primary")
        );
        for url in [
            other,
            "https://primary.invalid:444/",
            "http://primary.invalid/",
            "https://primary.invalid.other.invalid/",
            "https://user@primary.invalid/",
            "bad",
        ] {
            assert!(catalog.probe_key(id, url, None).is_err());
        }
        assert!(
            catalog
                .probe_key(id, other, Some(SecretKey::new("")))
                .unwrap()
                .unwrap()
                .expose()
                .is_empty()
        );
        assert!(
            catalog
                .probe_key(id, other, Some(SecretKey::new("fresh")))
                .is_ok()
        );
        let change = |key: &str| {
            let mut edit = credential_edit("moved", key);
            edit.connection.as_mut().unwrap().endpoint = other.into();
            edit.resilience = Some(PresetResilienceEdit {
                distribute: false,
                reserve_keys: vec![],
                fallbacks: main.resilience.fallbacks.clone(),
            });
            edit
        };
        for name in ["primary", "reserve", "backup", "spare"] {
            let value = format!("fixture-{name}");
            assert!(
                catalog
                    .probe_key(id, other, Some(SecretKey::new(&value)))
                    .is_err()
            );
            assert!(catalog.update_connection(id, change(&value)).is_err());
            let mut edit = change("fresh");
            edit.resilience
                .as_mut()
                .unwrap()
                .reserve_keys
                .push(ReserveKeyEdit::Replace(SecretKey::new(value)));
            assert!(catalog.update_connection(id, edit).is_err());
        }
        let mut keep = change("fresh");
        keep.resilience = None;
        assert!(catalog.update_connection(id, keep).is_err());
        let mut keep = change("fresh");
        keep.resilience
            .as_mut()
            .unwrap()
            .reserve_keys
            .push(ReserveKeyEdit::Keep("reserve".into()));
        assert!(catalog.update_connection(id, keep).is_err());
        let mut borrowed = change("fresh");
        borrowed.key = None;
        borrowed.connection.as_mut().unwrap().credential =
            Some(CredentialReference::Local("backup".into()));
        assert!(catalog.update_connection(id, borrowed).is_err());
        let mut clone = main.clone();
        let PresetDefinition::Gemini(c) = &mut clone.definition else {
            unreachable!()
        };
        c.endpoint = other.into();
        assert!(catalog.create(clone.clone()).is_err());
        assert!(catalog.update(id, clone).is_err());
        assert_eq!(catalog.observe().borrow().revision, revision);
        let PresetDefinition::Gemini(c) = &mut main.definition else {
            unreachable!()
        };
        c.endpoint = same.into();
        catalog.update(id, main).unwrap();
        let mut fresh = credential_edit("moved", "fresh");
        fresh.connection.as_mut().unwrap().endpoint = other.into();
        fresh.resilience = Some(PresetResilienceEdit {
            distribute: true,
            reserve_keys: vec![ReserveKeyEdit::Replace(SecretKey::new("new-reserve"))],
            fallbacks: vec![FallbackPreset { preset_id: backup }],
        });
        catalog.update_connection(id, fresh).unwrap();
        assert!(
            catalog
                .probe_key(id, other, None)
                .unwrap()
                .is_some_and(|k| k.expose() == "fresh")
        );
        assert!(
            catalog
                .probe_key(backup, "https://backup.invalid/v1/", None)
                .unwrap()
                .is_some_and(|k| k.expose() == "fixture-backup")
        );
        let saved = catalog
            .list()
            .into_iter()
            .find(|(i, _)| *i == id)
            .unwrap()
            .1;
        assert_eq!(saved.resilience.fallbacks[0].preset_id, backup);
        assert!(
            catalog
                .resolve_editor_key(&saved.resilience.reserve_keys[0])
                .is_some_and(|k| k.expose() == "new-reserve")
        );
    }

    fn primary_reference(record: &PresetRecord) -> super::super::CredentialReference {
        match &record.definition {
            PresetDefinition::Gemini(config) => config.credential.clone(),
            _ => panic!("expected Gemini definition"),
        }
    }

    struct CredentialFixture {
        root: PathBuf,
        repo: Arc<JsonPresetRepository>,
        credentials: Arc<super::super::ApplicationPresetCredentials>,
    }

    impl CredentialFixture {
        fn new() -> Self {
            let root =
                std::env::temp_dir().join(format!("credential-lifetime-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir(&root).unwrap();
            let repo = Arc::new(JsonPresetRepository::new(root.join("presets.json")));
            let credentials = Arc::new(super::super::ApplicationPresetCredentials::new(
                root.join("keys.json"),
            ));
            Self {
                root,
                repo,
                credentials,
            }
        }
        fn catalog(&self) -> PresetCatalog {
            PresetCatalog::open(
                Default::default(),
                self.repo.clone(),
                self.credentials.clone(),
            )
            .unwrap()
        }
        fn keys(&self) -> BTreeMap<String, String> {
            match std::fs::read(self.root.join("keys.json")) {
                Ok(bytes) => serde_json::from_slice(&bytes).unwrap(),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Default::default(),
                Err(error) => panic!("credential read: {error}"),
            }
        }
    }

    #[test]
    #[ignore = "read-only review of an explicitly selected Python Settings folder"]
    fn python_catalog_live_preview_external() {
        let path = std::env::var_os("NM_PYTHON_REVIEW_SETTINGS").expect("select a test folder");
        let fixture = CredentialFixture::new();
        let catalog = Arc::new(fixture.catalog());
        let review = catalog.python_review(path.into()).unwrap();
        println!(
            "converted {:?}, skipped {:?}, notes {:?}",
            review.mapping().keys(),
            review.skipped_ids(),
            review.notes()
        );
        assert!(fixture.keys().is_empty());
    }
    #[test]
    fn python_catalog_live_preserves_chat_schema_and_previews_unsupported_accounts() {
        use serde_json::json;
        let fixture = CredentialFixture::new();
        let root = fixture.root.join("Settings");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("settings.json"), "{}").unwrap();
        std::fs::write(root.join("api_templates.json"),json!({"templates":{"1":{"name":"Go","protocol_id":"opencode_go_chat","url":"https://example.test/v1/chat/completions","default_model":"demo"}}}).to_string()).unwrap();
        let preset = json!({"id":31,"base":1,"name":"Go","protocol_overrides":{"transforms":[{"id":"normalize_system_messages"}]},
            "default_model":"demo","key":"demo-key","known_models":["demo"],"model_settings":{"values":{"temperature":1.0,"max_tokens":3000,"reasoning_effort":"none"},"enabled":["reasoning_effort"],"support_overrides":{"tools_native":false}}});
        std::fs::write(root.join("api_presets.json"), json!({"presets":{"31":preset,"32":{"id":32,"protocol_id":"chatgpt_plan_default"},"33":{"id":33,"protocol_id":"google_gemini_default","key":""}}}).to_string()).unwrap();
        let catalog = Arc::new(fixture.catalog());
        let review = catalog.python_review(root.clone()).unwrap();
        assert_eq!(review.blocked(), 2);
        assert_eq!(review.skip_reason(32), "oauth");
        assert_eq!(review.skip_reason(33), "key");
        let id = review.mapping()[&31];
        let undo = catalog.python_apply(review).unwrap();
        let restored = fixture.catalog();
        let state = restored.state.read().unwrap();
        let PresetDefinition::OpenAi(ref cfg) = state.stored.entries[&id].definition else {
            panic!()
        };
        let params = cfg.options.parameters.as_ref().unwrap();
        assert_eq!(cfg.endpoint, "https://example.test/v1/chat/completions");
        assert_eq!(
            cfg.options.output,
            crate::generation::openai::JsonOutput::Object
        );
        assert!(!params.native_tools());
        assert_eq!(
            params
                .compile(crate::generation::parameter_schema::Dialect::OpenaiChatCompletions)
                .unwrap()["reasoning_effort"],
            "none"
        );
        assert_eq!(cfg.transforms.len(), 1);
        assert!(!catalog.python_review(root).unwrap().actionable());
        catalog.python_undo(undo).unwrap();
        assert!(fixture.keys().is_empty());
    }
    #[test]
    fn python_catalog_live_remaps_reserves_and_forward_routes() {
        use serde_json::json;
        let fixture = CredentialFixture::new();
        let root = fixture.root.join("Settings");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("settings.json"), "{}").unwrap();
        std::fs::write(root.join("api_templates.json"), r#"{"templates":{}}"#).unwrap();
        let mut preset = json!({"id":20,"name":"A","protocol_id":"google_gemini_default","protocol_overrides":{},
            "default_model":"gemini-2.5-flash","key":"private-main","reserve_keys":["private-backup"],"reserve_keys_distribute":true,
            "fallbacks":[{"preset_id":22,"model":""},{"preset_id":0,"model":""}],
            "model_settings":{"values":{"temperature":1.0,"max_tokens":3000},"enabled":["max_tokens"],"sparse_response":true}});
        let first = preset.clone();
        preset["id"] = json!(22);
        preset["name"] = json!("B");
        preset["fallbacks"] = json!([]);
        std::fs::write(
            root.join("api_presets.json"),
            json!({"presets":{"20":first,"22":preset},"order":[20,22]}).to_string(),
        )
        .unwrap();
        let catalog = Arc::new(fixture.catalog());
        catalog.create(example("local-zero")).unwrap();
        let review = catalog.python_review(root.clone()).unwrap();
        let a = review.mapping()[&20];
        let b = review.mapping()[&22];
        assert!(review.notes()[&20].contains(&"unresolved_fallback"));
        let undo = catalog.python_apply(review).unwrap();
        let restored = fixture.catalog();
        let state = restored.state.read().unwrap();
        assert_eq!(state.stored.effective_order(), vec![PresetId(0), a, b]);
        let policy = &state.stored.entries[&a].resilience;
        assert!(policy.distribute);
        assert_eq!(policy.fallbacks.len(), 1);
        assert_eq!(policy.fallbacks[0].preset_id, b);
        assert_eq!(policy.reserve_keys.len(), 1);
        assert!(
            restored
                .credentials
                .resolve(&policy.reserve_keys[0])
                .is_ok_and(|v| v == "private-backup")
        );
        assert!(
            !std::fs::read_to_string(fixture.root.join("presets.json"))
                .unwrap()
                .contains("private-")
        );
        drop(state);
        assert!(!catalog.python_review(root).unwrap().actionable());
        catalog.python_undo(undo).unwrap();
        assert!(fixture.keys().is_empty());
    }

    #[test]
    fn python_catalog_live_reports_all_blocked_without_changes() {
        let fixture = CredentialFixture::new();
        let root = fixture.root.join("Settings");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("settings.json"), "{}").unwrap();
        std::fs::write(root.join("api_templates.json"), r#"{"templates":{}}"#).unwrap();
        std::fs::write(
            root.join("api_presets.json"),
            r#"{"presets":{"7":{"id":7,"base":999}}}"#,
        )
        .unwrap();
        let catalog = Arc::new(fixture.catalog());
        let review = catalog.python_review(root).unwrap();
        assert_eq!(review.skipped_ids(), &[7]);
        assert!(!review.actionable());
        assert!(catalog.python_apply(review).is_err());
    }

    #[test]
    fn python_catalog_live_import_rekeys_routes_rechecks_and_undoes_one_publication() {
        use crate::identity::CharacterId;
        use serde_json::json;
        let fixture = CredentialFixture::new();
        let root = fixture.root.join("Settings");
        std::fs::create_dir(&root).unwrap();
        let source = root.join("settings.json");
        let settings =
            json!({"LAST_API_PRESET_ID":1,"CHAR_PROVIDER_Crazy":"1","CHAR_PROVIDER_Kind":999});
        std::fs::write(&source, settings.to_string()).unwrap();
        std::fs::write(root.join("api_templates.json"), json!({"templates":{"3":{
            "name":"Google","protocol_id":"google_gemini_default","url":"","default_model":"gemini-2.5-flash"
        }}}).to_string()).unwrap();
        let preset = json!({"id":1,"name":"Fixture","base":3,"protocol_id":"","protocol_overrides":{},
            "url":"","default_model":"gemini-2.5-flash","key":"private-fixture",
            "openrouter_routing":{"enabled":false,"tail_system_to_user":true,"order":""},
            "model_settings":{"values":{"temperature":1.0,"max_tokens":3000,"thinking_level":"minimal"},
            "enabled":["max_tokens","thinking_level"]}});
        std::fs::write(
            root.join("api_presets.json"),
            json!({"presets":{"1":preset,"7":{"id":7,"base":999}},
            "order":[7,1,1,999]})
            .to_string(),
        )
        .unwrap();
        let catalog = Arc::new(fixture.catalog());
        catalog.create(example("local-zero")).unwrap();
        let original = catalog.create(example("local-one")).unwrap();
        assert_eq!(original, PresetId(1));
        let before = std::fs::read(fixture.root.join("presets.json")).unwrap();
        let stale = catalog.python_review(root.clone()).unwrap();
        std::fs::write(&source, "{}").unwrap();
        assert!(catalog.python_apply(stale).is_err());
        assert_eq!(
            std::fs::read(fixture.root.join("presets.json")).unwrap(),
            before
        );
        assert!(fixture.keys().is_empty());
        std::fs::write(&source, settings.to_string()).unwrap();
        let mut review = catalog.python_review(root.clone()).unwrap();
        assert_eq!(review.removed_positions(), 2);
        let imported = review.mapping()[&1];
        assert_ne!(imported, original);
        assert_eq!(
            (
                review.added(),
                review.blocked(),
                review.keys(),
                review.skipped_routes()
            ),
            (1, 1, 1, 1)
        );
        assert!(!review.assign_characters && !review.switch_active);
        review.assign_characters = true;
        review.switch_active = true;
        let stale = catalog.python_review(root.clone()).unwrap();
        let undo = catalog.python_apply(review).unwrap();
        assert!(catalog.python_apply(stale).is_err());
        let restored = fixture.catalog();
        let state = restored.state.read().unwrap();
        assert_eq!(state.stored.assignments.active, Some(imported));
        assert!(
            state
                .stored
                .assignments
                .characters
                .contains_key(&CharacterId::Crazy)
        );
        assert!(
            !state
                .stored
                .assignments
                .characters
                .contains_key(&CharacterId::Kind)
        );
        assert_eq!(state.stored.entries[&original].name, "local-one");
        drop(state);
        assert!(
            !std::fs::read_to_string(fixture.root.join("presets.json"))
                .unwrap()
                .contains("private-fixture")
        );
        assert_eq!(fixture.keys().len(), 1);
        assert!(!catalog.python_review(root.clone()).unwrap().actionable());
        catalog.python_undo(undo).unwrap();
        assert!(fixture.keys().is_empty());
        assert!(!fixture.catalog().contains(imported));
        let review = catalog.python_review(root).unwrap();
        assert!(review.mapping()[&1].0 > imported.0);
        let undo = catalog.python_apply(review).unwrap();
        assert!(
            catalog
                .state
                .read()
                .unwrap()
                .stored
                .assignments
                .active
                .is_none()
        );
        catalog.create(example("later")).unwrap();
        assert!(catalog.python_undo(undo).is_err());
    }

    impl Drop for CredentialFixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn rejected_preset_candidate_never_materializes_staged_keys() {
        let fixture = CredentialFixture::new();
        let catalog = fixture.catalog();
        let id = catalog.create(example("main")).unwrap();
        let before = catalog.observe().borrow().revision;
        let mut edit = credential_edit("candidate", "new-primary-key");
        edit.resilience = Some(super::super::PresetResilienceEdit {
            reserve_keys: vec![super::super::ReserveKeyEdit::Replace(
                super::super::SecretKey::new("new-reserve-key"),
            )],
            distribute: false,
            fallbacks: vec![super::super::FallbackPreset { preset_id: id }],
        });
        assert!(catalog.update_connection(id, edit).is_err());
        assert!(!fixture.root.join("keys.json").exists());
        assert_eq!(catalog.observe().borrow().revision, before);
        assert_eq!(catalog.list()[0].1.name, "main");
        let mut invalid = credential_edit("candidate", "new-primary-key");
        invalid.connection.as_mut().unwrap().model = "bad/model".into();
        assert!(catalog.update_connection(id, invalid).is_err());
        assert!(fixture.keys().is_empty());
    }

    #[test]
    fn profile_conflicts_are_per_character_and_reject_aba() {
        use crate::identity::CharacterId::{Crazy, Kind};
        use crate::settings::CharacterSettings;

        let fixture = CredentialFixture::new();
        let catalog = PresetCatalog::open(
            Default::default(),
            fixture.repo.clone(),
            fixture.credentials.clone(),
        )
        .unwrap();
        let base = catalog.observe().borrow().revision;
        let profile = CharacterSettings {
            prompt_set: Some("Custom".into()),
            ..Default::default()
        };
        let saved = catalog
            .save_profile(Crazy, Some(base), profile.clone())
            .unwrap();
        catalog
            .save_profile(Kind, Some(base), profile.clone())
            .unwrap();
        catalog
            .save_profile(Crazy, Some(saved), CharacterSettings::default())
            .unwrap();
        assert!(matches!(
            catalog.save_profile(Crazy, Some(base), profile),
            Err(PresetCatalogError::Conflict { .. })
        ));
    }

    #[tokio::test]
    async fn confirmed_preset_delete_reassigns_and_then_allows_empty_catalog() {
        use crate::presentation::PresetsPresenter;
        use crate::settings::PresetSelection;

        let fixture = CredentialFixture::new();
        let repo = Arc::new(FaultRepository {
            inner: fixture.repo.clone(),
            fault: Default::default(),
        });
        let catalog = PresetCatalog::open(
            Default::default(),
            repo.clone(),
            fixture.credentials.clone(),
        )
        .unwrap();
        let first = catalog.create(example("first")).unwrap();
        let second = catalog.create(example("second")).unwrap();
        let catalog = Arc::new(catalog);
        let character = crate::identity::CharacterId::Crazy;
        let mut profile = crate::settings::CharacterSettings::default();
        profile.presets.reply = PresetSelection::Specific(first);
        profile.presets.react = PresetSelection::Specific(second);
        profile.prompt_set = Some("Custom".into());
        catalog.select_active(None, Some(first)).unwrap();
        catalog.save_profile(character, None, profile).unwrap();
        let presets = PresetsPresenter::new(Arc::clone(&catalog));
        assert!(presets.delete(first).is_err());
        let plan = presets.snapshot().deletion(first).unwrap();
        assert_eq!(plan.replacement, Some(second));
        assert!(
            catalog
                .delete_confirmed(crate::settings::PresetDeletion {
                    replacement: None,
                    ..plan
                })
                .is_err()
        );
        assert!(
            catalog
                .delete_confirmed(crate::settings::PresetDeletion {
                    catalog_revision: plan.catalog_revision + 1,
                    ..plan
                })
                .is_err()
        );
        assert_eq!(catalog.observe().borrow().assignments.active, Some(first));
        repo.fault.store(1, std::sync::atomic::Ordering::SeqCst);
        assert!(catalog.delete_confirmed(plan).is_err());
        assert!(catalog.contains(first));
        let restored = repo.load().unwrap().unwrap().assignments;
        assert_eq!(restored.active, Some(first));
        assert_eq!(
            restored.characters[&character].reply,
            PresetSelection::Specific(first)
        );
        repo.fault.store(0, std::sync::atomic::Ordering::SeqCst);
        let plan = presets.snapshot().deletion(first).unwrap();
        catalog.delete_confirmed(plan).unwrap();
        let saved = repo.load().unwrap().unwrap().assignments;
        assert_eq!(saved.active, Some(second));
        let slots = saved
            .characters
            .get(&character)
            .copied()
            .unwrap_or_default();
        assert_eq!(slots.reply, PresetSelection::Specific(second));
        assert_eq!(slots.react, PresetSelection::Specific(second));
        assert_eq!(slots.initiate, PresetSelection::Active);
        assert!(!catalog.contains(first));
        let reopened = PresetCatalog::open(
            Default::default(),
            repo.clone(),
            fixture.credentials.clone(),
        )
        .unwrap();
        assert_eq!(reopened.observe().borrow().assignments, saved);
        assert!(!reopened.contains(first));
        assert!(reopened.delete(second).is_err());

        let plan = presets.snapshot().deletion(second).unwrap();
        assert_eq!(plan.replacement, None);
        catalog.delete_confirmed(plan).unwrap();
        let saved = repo.load().unwrap().unwrap().assignments;
        assert_eq!(saved.active, None);
        assert_eq!(
            saved
                .characters
                .get(&character)
                .copied()
                .unwrap_or_default(),
            Default::default()
        );
        assert!(!catalog.has_configured());
        assert!(presets.snapshot().records.is_empty());
        assert_eq!(saved.prompt_sets[&character], "Custom");
        drop(presets);
        drop(catalog);
        drop(reopened);
        let reopened = Arc::new(
            PresetCatalog::open(Default::default(), repo, fixture.credentials.clone()).unwrap(),
        );
        assert!(!reopened.has_configured());
        let empty = PresetsPresenter::new(reopened).snapshot();
        assert_eq!(empty.assignments, saved);
        assert!(empty.records.is_empty());
    }

    #[test]
    fn managed_keys_are_retired_only_after_last_reference_and_requests_own_their_keys() {
        let fixture = CredentialFixture::new();
        let external = fixture
            .credentials
            .store(&super::super::SecretKey::new("independent-key"))
            .unwrap();
        let catalog = fixture.catalog();
        let first = catalog.create(example("first")).unwrap();
        let mut edit = credential_edit("first", "primary-v1");
        edit.resilience = Some(super::super::PresetResilienceEdit {
            reserve_keys: vec![super::super::ReserveKeyEdit::Replace(
                super::super::SecretKey::new("reserve-v1"),
            )],
            distribute: false,
            fallbacks: Vec::new(),
        });
        catalog.update_connection(first, edit).unwrap();
        let record = catalog.list()[0].1.clone();
        let original = primary_reference(&record);
        let reserve = record.resilience.reserve_keys[0].clone();
        let request = catalog.get(first).unwrap().unwrap();
        let second = catalog.create(record.clone()).unwrap();
        catalog
            .update_connection(first, credential_edit("first", "primary-v2"))
            .unwrap();
        assert_eq!(
            fixture.credentials.resolve(&original).unwrap(),
            "primary-v1"
        );
        assert_eq!(fixture.credentials.resolve(&reserve).unwrap(), "reserve-v1");
        catalog.delete(second).unwrap();
        assert!(fixture.credentials.resolve(&original).is_err());
        // The first preset's unchanged failover policy still references reserve-v1.
        assert_eq!(fixture.credentials.resolve(&reserve).unwrap(), "reserve-v1");
        assert!(catalog.create(record).is_err());
        catalog.delete(first).unwrap();
        assert!(fixture.credentials.resolve(&reserve).is_err());
        assert_eq!(fixture.keys().len(), 1);
        assert_eq!(
            fixture.credentials.resolve(&external).unwrap(),
            "independent-key"
        );
        assert!(
            request
                .diagnostic_redaction_values()
                .iter()
                .any(|key| key == "primary-v1")
        );
        assert!(
            request
                .diagnostic_redaction_values()
                .iter()
                .any(|key| key == "reserve-v1")
        );
    }

    #[test]
    fn next_durable_catalog_mutation_reclaims_interrupted_managed_batch() {
        let fixture = CredentialFixture::new();
        let catalog = fixture.catalog();
        let id = catalog.create(example("main")).unwrap();
        catalog
            .update_connection(id, credential_edit("main", "live-key"))
            .unwrap();
        let live = primary_reference(&catalog.list()[0].1);
        let orphan = format!("preset_managed_{}", uuid::Uuid::new_v4().simple());
        fixture
            .credentials
            .store_catalog_batch(&[(orphan.clone(), super::super::SecretKey::new("orphan-key"))])
            .unwrap();
        drop(catalog);
        let reopened = fixture.catalog();
        assert_eq!(fixture.keys().len(), 2);
        let mut foreign = example("foreign");
        let PresetDefinition::Gemini(config) = &mut foreign.definition else {
            unreachable!()
        };
        config.credential = super::super::CredentialReference::Local(orphan.clone());
        assert!(reopened.create(foreign).is_err());
        assert_eq!(fixture.keys().len(), 2);
        reopened.create(example("another")).unwrap();
        assert_eq!(fixture.credentials.resolve(&live).unwrap(), "live-key");
        assert!(
            fixture
                .credentials
                .resolve(&super::super::CredentialReference::Local(orphan))
                .is_err()
        );
        assert_eq!(fixture.keys().len(), 1);
    }

    struct FaultRepository {
        inner: Arc<JsonPresetRepository>,
        fault: std::sync::atomic::AtomicU8,
    }

    impl PresetRepository for FaultRepository {
        fn load(&self) -> Result<Option<StoredPresets>, PresetCatalogError> {
            self.inner.load()
        }
        fn save(&self, value: &StoredPresets) -> Result<(), PresetCatalogError> {
            self.save_report(value).map(|_| ())
        }
        fn save_report(
            &self,
            value: &StoredPresets,
        ) -> Result<crate::portable::PublicationDurability, PresetCatalogError> {
            use std::sync::atomic::Ordering;
            let fault = self.fault.load(Ordering::SeqCst);
            if fault == 1 {
                return Err(PresetCatalogError::Storage(
                    "fixture prepublication failure".into(),
                ));
            }
            let report = self.inner.save_report(value)?;
            if fault == 2 {
                Ok(
                    crate::portable::PublicationDurability::PublishedDurabilityUnconfirmed(
                        "fixture postpublication failure".into(),
                    ),
                )
            } else {
                Ok(report)
            }
        }
    }

    #[test]
    fn credential_publication_order_survives_catalog_failure_and_unconfirmed_durability() {
        use std::sync::atomic::Ordering;
        let fixture = CredentialFixture::new();
        let repo = Arc::new(FaultRepository {
            inner: fixture.repo.clone(),
            fault: Default::default(),
        });
        let catalog = PresetCatalog::open(
            Default::default(),
            repo.clone(),
            fixture.credentials.clone(),
        )
        .unwrap();
        let id = catalog.create(example("main")).unwrap();
        catalog
            .update_connection(id, credential_edit("first", "first-key"))
            .unwrap();
        let old = primary_reference(&catalog.list()[0].1);
        let before = fixture.keys();
        let revision = catalog.observe().borrow().revision;
        repo.fault.store(1, Ordering::SeqCst);
        assert!(
            catalog
                .update_connection(id, credential_edit("failed", "rejected-key"))
                .is_err()
        );
        assert_eq!(fixture.keys(), before);
        assert_eq!(catalog.observe().borrow().revision, revision);
        repo.fault.store(2, Ordering::SeqCst);
        catalog
            .update_connection(id, credential_edit("second", "second-key"))
            .unwrap();
        assert_eq!(
            catalog.editor_key(id).unwrap().unwrap().expose(),
            "second-key"
        );
        assert_eq!(
            fixture.repo.load().unwrap().unwrap().entries[&id].name,
            "second"
        );
        assert_eq!(fixture.credentials.resolve(&old).unwrap(), "first-key");
        assert_eq!(fixture.keys().len(), 2);
        repo.fault.store(0, Ordering::SeqCst);
        catalog
            .update_connection(id, credential_edit("second", "second-key"))
            .unwrap();
        assert!(fixture.credentials.resolve(&old).is_err());
        assert_eq!(fixture.keys().len(), 1);
    }

    #[test]
    fn editor_snapshot_keeps_record_and_secret_on_the_same_revision_during_rotation() {
        let fixture = CredentialFixture::new();
        let catalog = Arc::new(fixture.catalog());
        let id = catalog.create(example("main")).unwrap();
        catalog
            .update_connection(id, credential_edit("key-0", "key-0"))
            .unwrap();
        std::thread::scope(|scope| {
            let writer = Arc::clone(&catalog);
            scope.spawn(move || {
                for i in 1..=32 {
                    let key = format!("key-{i}");
                    writer
                        .update_connection(id, credential_edit(&key, &key))
                        .unwrap();
                }
            });
            let presenter = crate::presentation::PresetsPresenter::new(catalog.clone());
            for _ in 0..128 {
                let view = presenter.snapshot();
                let row = &view.records[0];
                assert_eq!(row.name, row.api_key.as_ref().unwrap().expose());
            }
        });
        assert_eq!(fixture.keys().len(), 1);
    }

    #[test]
    fn fallback_must_be_configured_before_linking_and_remain_configured() {
        let fixture = CredentialFixture::new();
        let catalog = fixture.catalog();
        let mut blank = example("blank");
        blank.definition = PresetDefinition::Unconfigured;
        let backup = catalog.create(blank.clone()).unwrap();
        let main = catalog.create(example("main")).unwrap();
        let mut linked = example("main");
        linked
            .resilience
            .fallbacks
            .push(super::super::FallbackPreset { preset_id: backup });
        assert!(catalog.update(main, linked.clone()).is_err());
        catalog.update(backup, example("backup")).unwrap();
        catalog.update(main, linked).unwrap();
        assert!(catalog.update(backup, blank).is_err());
        assert!(catalog.configured(backup).unwrap());
    }

    #[test]
    fn fallback_is_a_unique_preset_reference_and_old_overrides_are_discarded() {
        let root = std::env::temp_dir().join(format!("fallback-schema-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("presets.json");
        let repo = Arc::new(JsonPresetRepository::new(path.clone()));
        let credentials = Arc::new(EnvironmentPresetCredentials);
        let catalog =
            PresetCatalog::open(Default::default(), repo.clone(), credentials.clone()).unwrap();
        let main = catalog.create(example("main")).unwrap();
        let backup = catalog.create(example("backup")).unwrap();
        let mut record = example("main");
        record.resilience.fallbacks = vec![super::super::FallbackPreset { preset_id: main }];
        assert!(catalog.update(main, record.clone()).is_err());
        record.resilience.fallbacks = vec![super::super::FallbackPreset { preset_id: backup }; 2];
        assert!(catalog.update(main, record.clone()).is_err());
        drop(catalog);
        let mut disk: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        disk["entries"][main.0.to_string()]["resilience"] = serde_json::json!({"reserve_keys":[],"distribute":false,"fallbacks":[
            {"preset_id":main,"model":"obsolete-self"}, {"preset_id":backup,"model":"obsolete-a"}, {"preset_id":backup,"model":"obsolete-b"}
        ]});
        std::fs::write(&path, serde_json::to_vec(&disk).unwrap()).unwrap();
        let catalog = PresetCatalog::open(Default::default(), repo, credentials).unwrap();
        let record = catalog
            .list()
            .into_iter()
            .find(|(id, _)| *id == main)
            .unwrap()
            .1;
        assert_eq!(
            record.resilience.fallbacks,
            vec![super::super::FallbackPreset { preset_id: backup }]
        );
        catalog.update(main, record).unwrap();
        let disk: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            disk["entries"][main.0.to_string()]["resilience"]["fallbacks"],
            serde_json::json!([{"preset_id":backup}])
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn editor_reads_and_replaces_real_key_without_persisting_it_in_the_catalog() {
        let directory = std::env::temp_dir().join(format!("key-editor-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&directory).unwrap();
        let credentials = Arc::new(super::super::ApplicationPresetCredentials::new(
            directory.join("keys.json"),
        ));
        let reference = credentials
            .store(&super::super::SecretKey::new("original-fixture-key"))
            .unwrap();
        let repository = Arc::new(JsonPresetRepository::new(directory.join("presets.json")));
        let catalog =
            PresetCatalog::open(Default::default(), repository.clone(), credentials.clone())
                .unwrap();
        let mut record = example("model");
        let PresetDefinition::Gemini(config) = &mut record.definition else {
            panic!()
        };
        config.credential = reference.clone();
        let id = catalog.create(record).unwrap();
        assert_eq!(
            catalog.editor_key(id).unwrap().unwrap().expose(),
            "original-fixture-key"
        );
        catalog
            .update_connection(
                id,
                PresetConnectionEdit {
                    resilience: None,
                    key: Some(super::super::SecretKey::new("replacement-fixture-key")),
                    name: "edited".into(),
                    connection: Some(PresetGenerationEdit {
                        manual: false,
                        parameters: None,
                        routing: None,
                        transforms: None,
                        advanced: Some(PresetAdvancedEdit {
                            top_p: Some(0.9),
                            top_k: Some(40),
                            thinking: Some(super::super::gemini::GeminiThinking::Budget {
                                tokens: -1,
                                include_thoughts: Some(true),
                            }),
                            ..Default::default()
                        }),
                        protocol: PresetProtocol::Gemini,
                        send_temperature: true,
                        send_max_output_tokens: true,
                        endpoint: "http://127.0.0.1:8888/v1beta/".into(),
                        model: "model".into(),
                        credential: None,
                        temperature: 0.7,
                        max_output_tokens: 128,
                        timeout_ms: 1000,
                        stream: true,
                        max_retries: 4,
                    }),
                },
            )
            .unwrap();
        let reopened =
            PresetCatalog::open(Default::default(), repository, credentials.clone()).unwrap();
        let key = reopened.editor_key(id).unwrap().unwrap();
        assert_eq!(key.expose(), "replacement-fixture-key");
        assert!(!format!("{key:?}").contains("replacement-fixture-key"));
        let saved = reopened
            .list()
            .into_iter()
            .find(|(key, _)| *key == id)
            .unwrap()
            .1;
        let PresetDefinition::Gemini(saved) = saved.definition else {
            panic!()
        };
        assert!(saved.options.stream);
        assert_eq!(saved.options.max_retries, 4);
        assert_eq!(saved.options.top_p, Some(0.9));
        assert_eq!(saved.options.top_k, Some(40));
        assert_eq!(
            saved.options.thinking,
            Some(super::super::gemini::GeminiThinking::Budget {
                tokens: -1,
                include_thoughts: Some(true)
            })
        );
        let json = std::fs::read_to_string(directory.join("presets.json")).unwrap();
        assert!(
            !json.contains("original-fixture-key") && !json.contains("replacement-fixture-key")
        );
        assert_eq!(
            credentials.resolve(&reference).unwrap(),
            "original-fixture-key"
        );
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn connection_edits_preserve_the_existing_provider_pipeline() {
        let catalog = PresetCatalog::new(BTreeMap::new());
        let mut record = example("before");
        let PresetDefinition::Gemini(config) = &mut record.definition else {
            panic!()
        };
        config.transforms = vec![super::super::MessageTransform::EnsureAlternatingRoles];
        config.options.send_temperature = false;
        let id = catalog.create(record).unwrap();
        catalog
            .update_connection(
                id,
                PresetConnectionEdit {
                    resilience: None,
                    key: None,
                    name: "renamed".into(),
                    connection: Some(PresetGenerationEdit {
                        manual: false,
                        parameters: None,
                        routing: None,
                        transforms: None,
                        advanced: None,
                        protocol: PresetProtocol::Gemini,
                        send_temperature: false,
                        send_max_output_tokens: true,
                        endpoint: "http://127.0.0.1:9999/v1beta/".into(),
                        model: "after".into(),
                        credential: Some("OTHER_KEY".into()),
                        temperature: 1.0,
                        max_output_tokens: 3000,
                        timeout_ms: 1000,
                        stream: false,
                        max_retries: 0,
                    }),
                },
            )
            .unwrap();
        let record = catalog
            .list()
            .into_iter()
            .find(|(key, _)| *key == id)
            .unwrap()
            .1;
        let PresetDefinition::Gemini(config) = record.definition else {
            panic!()
        };
        assert_eq!(config.model, "after");
        assert!(!config.options.send_temperature);
        assert!(!config.options.stream);
        assert_eq!(config.options.max_retries, 0);
        assert_eq!(
            config.transforms,
            [super::super::MessageTransform::EnsureAlternatingRoles]
        );
    }

    #[test]
    fn vision_route_cannot_be_silently_reassigned_on_deletion() {
        let catalog = PresetCatalog::new(BTreeMap::new());
        let vision = catalog.create(example("vision")).unwrap();
        let other = catalog.create(example("other")).unwrap();
        let revision = catalog.observe().borrow().revision;
        let selected = catalog.select_vision(revision, Some(vision)).unwrap();
        assert!(catalog.delete(vision).is_err());
        assert_eq!(catalog.observe().borrow().assignments.vision, Some(vision));
        assert!(catalog.select_vision(revision, Some(other)).is_err());
        catalog.select_vision(selected, None).unwrap();
        catalog.delete(vision).unwrap();
        assert!(catalog.observe().borrow().assignments.vision.is_none());
    }

    #[test]
    fn catalog_crud_reopen_and_secret_free_storage() {
        let path =
            std::env::temp_dir().join(format!("neuromita-presets-{}.json", uuid::Uuid::new_v4()));
        let credentials = Arc::new(TestCredentials(Mutex::new(BTreeMap::from([(
            "MY_TEST_API_KEY".into(),
            "private-test-key".into(),
        )]))));
        let store: Arc<dyn PresetRepository> = Arc::new(JsonPresetRepository::new(path.clone()));
        let catalog =
            PresetCatalog::open(BTreeMap::new(), Arc::clone(&store), credentials.clone()).unwrap();
        let id = catalog.create(example("alpha")).unwrap();
        assert_eq!(id, PresetId(0));
        assert_eq!(catalog.list().len(), 1);
        assert!(format!("{:?}", catalog.get(id).unwrap().unwrap()).contains("alpha"));
        let prepared = catalog.get(id).unwrap().unwrap();
        catalog.update(id, example("beta")).unwrap();
        assert!(format!("{prepared:?}").contains("alpha"));
        assert!(format!("{:?}", catalog.get(id).unwrap().unwrap()).contains("beta"));
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(!saved.contains("private-test-key"));
        assert!(saved.contains("MY_TEST_API_KEY"));
        let reopened = PresetCatalog::open(BTreeMap::new(), store, credentials).unwrap();
        assert_eq!(reopened.list().len(), 1);
        assert!(format!("{:?}", reopened.get(id).unwrap().unwrap()).contains("beta"));
        reopened.delete(id).unwrap();
        assert!(reopened.get(id).unwrap().is_none());
        let next_id = reopened.create(example("gamma")).unwrap();
        assert_ne!(next_id, id);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn missing_credentials_and_invalid_configs_are_explicit() {
        let credentials = Arc::new(TestCredentials(Mutex::new(BTreeMap::new())));
        let store: Arc<dyn PresetRepository> = Arc::new(MemoryPresetRepository::default());
        let catalog = PresetCatalog::open(BTreeMap::new(), store, credentials).unwrap();
        let id = catalog.create(example("model")).unwrap();
        assert!(matches!(
            catalog.get(id),
            Err(PresetCatalogError::MissingCredential(_))
        ));
        let mut invalid = example("bad/model");
        assert!(catalog.create(invalid.clone()).is_err());
        let PresetDefinition::Gemini(config) = &mut invalid.definition else {
            unreachable!()
        };
        config.model = "good".into();
        config.credential = "BAD-ENV".into();
        assert!(catalog.update(id, invalid).is_err());
        assert_eq!(catalog.list().len(), 1);
    }

    #[test]
    fn failed_persistence_does_not_publish_a_preset_or_notify_observers() {
        let directory = std::env::temp_dir().join(format!(
            "neuromita-no-preset-directory-{}",
            uuid::Uuid::new_v4()
        ));
        let catalog = PresetCatalog::open(
            BTreeMap::new(),
            Arc::new(JsonPresetRepository::new(directory.join("presets.json"))),
            Arc::new(TestCredentials(Mutex::new(BTreeMap::new()))),
        )
        .unwrap();
        let observer = catalog.observe();
        assert!(matches!(
            catalog.create(example("alpha")),
            Err(PresetCatalogError::Storage(_))
        ));
        assert!(catalog.list().is_empty());
        assert_eq!(observer.borrow().revision, 0);
        assert!(!observer.has_changed().unwrap());
    }

    #[derive(Default)]
    struct MemoryPresetRepository(Mutex<Option<StoredPresets>>);
    impl PresetRepository for MemoryPresetRepository {
        fn load(&self) -> Result<Option<StoredPresets>, PresetCatalogError> {
            Ok(self.0.lock().unwrap().clone())
        }
        fn save(&self, value: &StoredPresets) -> Result<(), PresetCatalogError> {
            *self.0.lock().unwrap() = Some(value.clone());
            Ok(())
        }
    }
}
