use crate::localization::{LocalizedText, i18n};
use std::{collections::BTreeMap, sync::Arc};

use tokio::sync::watch;

use crate::generation::{
    PresetCatalog, PresetCatalogError, PresetCatalogSnapshot, PresetDefinition, PresetId,
    PresetRecord,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderOption {
    pub id: &'static str,
    pub name: &'static str,
    pub icon: &'static str,
    pub schema_label: &'static str,
    pub documentation: &'static str,
    pub models_url: &'static str,
    pub credentials_url: &'static str,
    pub pricing: &'static str,
    pub badge_kind: &'static str,
    pub supported: bool,
    pub default_model: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PresetParameterOption {
    pub id: &'static str,
    pub wire_key: &'static str,
    pub title: LocalizedText,
    pub description: LocalizedText,
    pub editable: bool,
    pub sent: bool,
    pub default_value: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReserveKeyView {
    pub reference: crate::generation::CredentialReference,
    pub key: Option<crate::generation::SecretKey>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PresetView {
    pub parameters: Option<crate::generation::parameter_schema::Document>,
    pub api_key: Option<crate::generation::SecretKey>,
    pub reserve_keys: Vec<ReserveKeyView>,
    pub distribute_keys: bool,
    pub fallbacks: Vec<crate::generation::FallbackPreset>,
    pub routing: Option<crate::generation::openrouter_routing::OpenRouterRouting>,
    pub credential_error: Option<String>,
    pub output_token_wire_key: &'static str,
    pub template_id: &'static str,
    pub send_temperature: bool,
    pub send_max_output_tokens: bool,
    pub id: PresetId,
    pub configured: bool,
    pub name: String,
    pub model: String,
    pub provider: &'static str,
    pub endpoint: String,
    pub credential: String,
    pub temperature: f32,
    pub max_output_tokens: u32,
    pub timeout_ms: u64,
    pub stream: bool,
    pub max_retries: u8,
    pub transforms: Vec<crate::generation::MessageTransform>,
    pub advanced_values: BTreeMap<&'static str, String>,
}

#[derive(Debug, Clone)]
pub struct PresetsView {
    pub assignments: crate::generation::PresetAssignments,
    pub revision: u64,
    pub records: Vec<PresetView>,
    pub providers: Vec<ProviderOption>,
    pub parameters: Vec<PresetParameterOption>,
}

pub struct PresetImpact {
    pub last: bool,
    pub global: bool,
    pub direct: [Vec<crate::identity::CharacterId>; 3],
    pub inherited: [Vec<crate::identity::CharacterId>; 3],
    pub fallback_sources: Vec<String>,
}

impl PresetImpact {
    pub fn requires_consent(&self) -> bool {
        self.last || !self.fallback_sources.is_empty() || self.has_assignments()
    }

    pub fn has_assignments(&self) -> bool {
        self.global
            || self
                .direct
                .iter()
                .chain(&self.inherited)
                .any(|ids| !ids.is_empty())
    }
}

impl PresetsView {
    pub fn deletion_impact(&self, id: PresetId) -> PresetImpact {
        use crate::generation_contract::PresetSelection;
        let mut impact = PresetImpact {
            last: self.records.len() == 1 && self.records[0].id == id,
            global: self.assignments.active == Some(id),
            direct: Default::default(),
            inherited: Default::default(),
            fallback_sources: self
                .records
                .iter()
                .filter(|record| record.fallbacks.iter().any(|route| route.preset_id == id))
                .map(|record| record.name.clone())
                .collect(),
        };
        for character in crate::identity::CharacterId::ALL {
            let slots = self
                .assignments
                .characters
                .get(&character)
                .copied()
                .unwrap_or_default();
            for (index, slot) in [slots.reply, slots.react, slots.initiate]
                .into_iter()
                .enumerate()
            {
                match slot {
                    PresetSelection::Specific(target) if target == id => {
                        impact.direct[index].push(character)
                    }
                    PresetSelection::Active if impact.global => {
                        impact.inherited[index].push(character)
                    }
                    _ => {}
                }
            }
        }
        impact
    }

    pub fn deletion(&self, id: PresetId) -> Option<crate::settings::PresetDeletion> {
        self.records.iter().find(|record| record.id == id)?;
        let configured = self
            .records
            .iter()
            .filter(|record| record.configured)
            .map(|record| record.id);
        Some(crate::settings::PresetDeletion {
            id,
            replacement: PresetCatalog::replacement_for(id, configured),
            catalog_revision: self.revision,
        })
    }
}

pub trait PresetsApi: Send + Sync {
    fn observe(&self) -> watch::Receiver<Arc<PresetCatalogSnapshot>>;
    fn snapshot(&self) -> PresetsView;
    fn create(&self, record: PresetRecord) -> Result<PresetId, PresetCatalogError>;
    fn create_unconfigured(&self) -> Result<(PresetId, PresetRecord), PresetCatalogError>;
    fn update(&self, id: PresetId, record: PresetRecord) -> Result<(), PresetCatalogError>;
    fn delete(&self, id: PresetId) -> Result<(), PresetCatalogError>;
    fn require(&self, id: PresetId) -> Result<(), PresetCatalogError>;
}

#[derive(Clone)]
pub struct PresetsPresenter {
    catalog: Arc<PresetCatalog>,
}

impl PresetsPresenter {
    pub fn preview_python_presets(
        &self,
        root: std::path::PathBuf,
    ) -> Result<crate::generation::PythonCatalogReview, PresetCatalogError> {
        self.catalog.python_review(root)
    }
    pub fn apply_python_presets(
        &self,
        review: crate::generation::PythonCatalogReview,
    ) -> Result<crate::generation::PythonCatalogUndo, PresetCatalogError> {
        self.catalog.python_apply(review)
    }
    pub fn undo_python_presets(
        &self,
        undo: crate::generation::PythonCatalogUndo,
    ) -> Result<(), PresetCatalogError> {
        self.catalog.python_undo(undo)
    }
    pub fn template(id: &str) -> Result<crate::generation::PresetTemplate, PresetCatalogError> {
        crate::generation::PresetTemplate::named(id)
    }

    pub(crate) fn new(catalog: Arc<PresetCatalog>) -> Self {
        Self { catalog }
    }

    pub fn observe(&self) -> watch::Receiver<Arc<PresetCatalogSnapshot>> {
        self.catalog.observe()
    }

    pub fn list(&self) -> Vec<(PresetId, PresetRecord)> {
        self.catalog.list()
    }

    pub fn reorder(&self, order: &[PresetId]) -> Result<(), PresetCatalogError> {
        self.catalog.reorder(order)
    }

    pub fn move_one(&self, id: PresetId, step: i32) -> Result<(), PresetCatalogError> {
        self.catalog.move_one(id, step)
    }

    pub fn snapshot(&self) -> PresetsView {
        let (revision, assignments, records) = self.catalog.editor_snapshot();
        let records = records
            .into_iter()
            .map(|editor| {
                let id = editor.id;
                let record = &editor.record;
                let (
                    configured,
                    provider,
                    model,
                    endpoint,
                    credential,
                    temperature,
                    max_output_tokens,
                    timeout_ms,
                ) = match &record.definition {
                    PresetDefinition::Unconfigured => (
                        false,
                        "",
                        String::new(),
                        String::new(),
                        String::new(),
                        0.0,
                        0,
                        0,
                    ),
                    PresetDefinition::OpenAi(definition) => (
                        true,
                        match definition.protocol.template_id() {
                            "compatible" => "openai",
                            id => id,
                        },
                        definition.model.clone(),
                        definition.endpoint.clone(),
                        definition
                            .credential
                            .as_ref()
                            .map(ToString::to_string)
                            .unwrap_or_else(|| "none".into()),
                        definition.temperature,
                        definition.max_output_tokens,
                        definition.timeout_ms,
                    ),
                    PresetDefinition::Gemini(definition) => (
                        true,
                        "google",
                        definition.model.clone(),
                        definition.endpoint.clone(),
                        definition.credential.to_string(),
                        definition.temperature,
                        definition.max_output_tokens,
                        definition.timeout_ms,
                    ),
                };
                let (stream, max_retries) = match &record.definition {
                    PresetDefinition::Unconfigured => (false, 2),
                    PresetDefinition::OpenAi(definition) => {
                        (definition.options.stream, definition.options.max_retries)
                    }
                    PresetDefinition::Gemini(definition) => {
                        (definition.options.stream, definition.options.max_retries)
                    }
                };
                let key = editor.primary;
                PresetView {
                    parameters: match &record.definition {
                        PresetDefinition::OpenAi(c) => c.options.parameters.clone(),
                        PresetDefinition::Gemini(c) => c.options.parameters.clone(),
                        PresetDefinition::Unconfigured => None,
                    },
                    api_key: key.as_ref().ok().cloned().flatten(),
                    reserve_keys: record
                        .resilience
                        .reserve_keys
                        .iter()
                        .cloned()
                        .zip(editor.reserve_keys)
                        .map(|(reference, key)| ReserveKeyView { reference, key })
                        .collect(),
                    distribute_keys: record.resilience.distribute,
                    fallbacks: record.resilience.fallbacks.clone(),
                    routing: match &record.definition {
                        PresetDefinition::OpenAi(config)
                            if config.protocol
                                == crate::generation::openai::OpenAiProtocol::OpenRouter =>
                        {
                            Some(config.options.routing.clone().unwrap_or_default())
                        }
                        _ => None,
                    },
                    credential_error: key.err().map(|error| error.to_string()),
                    output_token_wire_key: match &record.definition {
                        PresetDefinition::Gemini(_) => "maxOutputTokens",
                        PresetDefinition::OpenAi(config)
                            if config.protocol
                                == crate::generation::openai::OpenAiProtocol::Responses =>
                        {
                            "max_output_tokens"
                        }
                        PresetDefinition::OpenAi(_) => "max_tokens",
                        PresetDefinition::Unconfigured => "",
                    },
                    template_id: match &record.definition {
                        PresetDefinition::Gemini(_) => "gemini",
                        PresetDefinition::OpenAi(config) => config.protocol.template_id(),
                        PresetDefinition::Unconfigured => "",
                    },
                    send_temperature: match &record.definition {
                        PresetDefinition::Gemini(config) => config.options.send_temperature,
                        PresetDefinition::OpenAi(config) => config.options.send_temperature,
                        PresetDefinition::Unconfigured => false,
                    },
                    send_max_output_tokens: match &record.definition {
                        PresetDefinition::Gemini(config) => config.options.send_max_output_tokens,
                        PresetDefinition::OpenAi(config) => config.options.send_max_output_tokens,
                        PresetDefinition::Unconfigured => false,
                    },
                    id,
                    configured,
                    name: record.name.clone(),
                    model,
                    provider,
                    endpoint,
                    credential,
                    temperature,
                    max_output_tokens,
                    timeout_ms,
                    stream,
                    max_retries,
                    transforms: match &record.definition {
                        PresetDefinition::OpenAi(config) => config.transforms.clone(),
                        PresetDefinition::Gemini(config) => config.transforms.clone(),
                        PresetDefinition::Unconfigured => Vec::new(),
                    },
                    advanced_values: Self::advanced_values(&record.definition),
                }
            })
            .collect();
        PresetsView {
            assignments,
            revision,
            records,
            providers: Self::providers(),
            parameters: Self::parameters(),
        }
    }

    fn advanced_values(definition: &PresetDefinition) -> BTreeMap<&'static str, String> {
        use crate::generation::gemini::{GeminiThinking, ThinkingLevel};
        let mut values = BTreeMap::new();
        match definition {
            PresetDefinition::OpenAi(config) => {
                if let Some(value) = config.options.reasoning_enabled {
                    values.insert("reasoning_enabled", value.to_string());
                }
                for (id, value) in [
                    ("top_p", config.options.top_p),
                    ("presence_penalty", config.options.presence_penalty),
                    ("frequency_penalty", config.options.frequency_penalty),
                ] {
                    if let Some(value) = value {
                        values.insert(id, value.to_string());
                    }
                }
            }
            PresetDefinition::Gemini(config) => {
                if let Some(value) = config.options.top_p {
                    values.insert("top_p", value.to_string());
                }
                if let Some(value) = config.options.top_k {
                    values.insert("top_k", value.to_string());
                }
                let include = match &config.options.thinking {
                    Some(GeminiThinking::Level {
                        level,
                        include_thoughts,
                    }) => {
                        values.insert(
                            "thinking_level",
                            match level {
                                ThinkingLevel::Minimal => "minimal",
                                ThinkingLevel::Low => "low",
                                ThinkingLevel::Medium => "medium",
                                ThinkingLevel::High => "high",
                            }
                            .into(),
                        );
                        *include_thoughts
                    }
                    Some(GeminiThinking::Budget {
                        tokens,
                        include_thoughts,
                    }) => {
                        values.insert("thinking_budget", tokens.to_string());
                        *include_thoughts
                    }
                    None => None,
                };
                if let Some(value) = include {
                    values.insert("include_thoughts", value.to_string());
                }
            }
            PresetDefinition::Unconfigured => {}
        }
        values
    }

    /// Python TemplateUrlEdit policy: only the local server address is editable;
    /// the request path belongs to the provider's transport, not to the draft.
    pub fn local_request_path(provider_id: &str) -> Option<&'static str> {
        matches!(provider_id, "lmstudio" | "ollama").then_some("/v1/chat/completions")
    }

    pub fn pipeline_editable(provider_id: &str) -> bool {
        matches!(provider_id, "compatible" | "lmstudio" | "ollama")
    }

    pub fn endpoint_editable(provider_id: &str) -> bool {
        matches!(
            provider_id,
            "" | "compatible" | "openai" | "lmstudio" | "ollama"
        )
    }

    pub fn local_endpoint_parts(provider_id: &str, endpoint: &str) -> Option<(bool, String)> {
        let path = Self::local_request_path(provider_id)?;
        let url = reqwest::Url::parse(endpoint).ok()?;
        if !matches!(url.scheme(), "http" | "https")
            || url.host_str().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return None;
        }
        let address = endpoint.split_once("://")?.1.trim_end_matches('/');
        Some((
            url.scheme() == "https",
            address.strip_suffix(path).unwrap_or(address).into(),
        ))
    }

    pub fn local_endpoint(provider_id: &str, secure: bool, address: &str) -> Option<String> {
        let path = Self::local_request_path(provider_id)?;
        let address = address.trim();
        if address.is_empty() || address.contains("://") {
            return None;
        }
        let input = format!(
            "http{}://{}",
            if secure { "s" } else { "" },
            address.trim_end_matches('/')
        );
        let (_, address) = Self::local_endpoint_parts(provider_id, &input)?;
        Some(format!(
            "http{}://{address}{path}",
            if secure { "s" } else { "" }
        ))
    }

    pub fn display_request_url(provider_id: &str, endpoint: &str, model: &str) -> Option<String> {
        Self::request_url_template(provider_id, endpoint).map(|url| url.replace("{model}", model))
    }

    /// Returns the display-only request URL template for a provider.
    /// The persisted endpoint remains the transport's base address, never the expanded URL.
    pub fn request_url_template(provider_id: &str, endpoint: &str) -> Option<String> {
        if endpoint.is_empty() || Self::template(provider_id).is_err() {
            return None;
        }
        if provider_id != "gemini" {
            return Some(endpoint.into());
        }
        Some(format!(
            "{}/models/{{model}}:generateContent",
            endpoint.trim_end_matches('/')
        ))
    }

    pub fn providers() -> Vec<ProviderOption> {
        const CATALOG: &[(&str, &str, &str, &str, &str, &str)] = &[
            ("compatible", "OpenAI-compatible", "openai", "", "mixed", ""),
            (
                "gemini",
                "Google AI Studio",
                "google",
                "https://ai.google.dev/gemini-api/docs",
                "mixed",
                "",
            ),
            (
                "openrouter",
                "OpenRouter",
                "openrouter",
                "https://openrouter.ai/docs/quickstart",
                "mixed",
                "",
            ),
            (
                "mistral",
                "Mistral AI",
                "mistral",
                "https://docs.mistral.ai/",
                "mixed",
                "",
            ),
            ("aiio", "Ai.iO", "aiio", "", "paid", ""),
            ("proxyapi", "ProxyAPI", "proxyapi", "", "paid", "ru"),
            (
                "groq",
                "Groq",
                "groq",
                "https://console.groq.com/docs/overview",
                "mixed",
                "",
            ),
            (
                "together",
                "Together AI",
                "together",
                "https://docs.together.ai/",
                "mixed",
                "",
            ),
            ("chutes", "Chutes", "chutes", "", "paid", ""),
            (
                "lmstudio",
                "LM Studio",
                "lmstudio",
                "https://lmstudio.ai/docs",
                "free",
                "local",
            ),
            (
                "ollama",
                "Ollama",
                "ollama",
                "https://docs.ollama.com/",
                "free",
                "local",
            ),
            (
                "kodikrouter",
                "KodikRouter",
                "kodikrouter",
                "",
                "paid",
                "ru",
            ),
            (
                "openai",
                "OpenAI Responses (API key)",
                "openai",
                "https://platform.openai.com/docs/api-reference/responses",
                "paid",
                "",
            ),
            (
                "codex",
                "ChatGPT Plan (Codex)",
                "openai",
                "",
                "paid",
                "subscription",
            ),
        ];
        let mut providers: Vec<_> = CATALOG
            .iter()
            .map(
                |&(id, name, icon, documentation, pricing, badge_kind)| ProviderOption {
                    id,
                    name,
                    icon,
                    schema_label: if id == "gemini" {
                        "Google Gemini API"
                    } else if id == "openai" {
                        "OpenAI Responses"
                    } else if id == "codex" {
                        "ChatGPT OAuth"
                    } else {
                        "Chat Completions"
                    },
                    documentation: match id {
                        "mistral" => "https://docs.mistral.ai/",
                        "openrouter" => "https://openrouter.ai/docs/quickstart",
                        "gemini" => "https://ai.google.dev/gemini-api/docs",
                        "aiio" => "https://io.net/docs/guides/inception",
                        "proxyapi" => "https://proxyapi.ru/docs/openai-compatible-api",
                        "groq" => "https://console.groq.com/docs/openai",
                        "together" => "https://docs.together.ai/docs/inference/openai-compatibility",
                        "chutes" => "https://chutes.ai/docs/examples/llm-chat",
                        "kodikrouter" => "https://kodikrouter.ru/docs/base",
                        "lmstudio" => "https://lmstudio.ai/docs/app/api/endpoints/openai",
                        "ollama" => "https://ollama.com/blog/openai-compatibility",
                        "openai" => "https://developers.openai.com/api/docs/guides/migrate-to-responses",
                        "codex" => "https://developers.openai.com/siwc/token-sharing-open-source",
                        _ => documentation,
                    },
                    models_url: match id {
                        "mistral" => "https://docs.mistral.ai/getting-started/models/",
                        "openrouter" => "https://openrouter.ai/models",
                        "gemini" => "https://ai.google.dev/gemini-api/docs/models/gemini",
                        "aiio" => "https://io.net/docs/guides/intelligence/exploring-ai-models",
                        "proxyapi" => "https://proxyapi.ru/docs/openai-models",
                        "groq" => "https://console.groq.com/docs/models",
                        "together" => "https://docs.together.ai/docs/serverless-models",
                        "chutes" => "https://chutes.ai/docs/examples/llm-chat",
                        "kodikrouter" => "https://kodikrouter.ru/models",
                        "lmstudio" => "https://lmstudio.ai/docs/app/api/endpoints/openai",
                        "ollama" => "https://ollama.com/search",
                        "openai" => "https://developers.openai.com/api/docs/models",
                        "codex" => "https://developers.openai.com/siwc/token-sharing-open-source/models-and-inference",
                        _ => "",
                    },
                    credentials_url: match id {
                        "mistral" => "https://console.mistral.ai/api-keys/",
                        "openrouter" => "https://openrouter.ai/keys",
                        "gemini" => "https://aistudio.google.com/apikey",
                        "aiio" => "https://ai.io.net/ai/api-keys",
                        "proxyapi" => "https://console.proxyapi.ru/",
                        "groq" => "https://console.groq.com/keys",
                        "together" => "https://api.together.ai/settings/api-keys",
                        "chutes" => "https://chutes.ai/docs/getting-started/authentication",
                        "kodikrouter" => "https://kodikrouter.ru/",
                        "lmstudio" => "",
                        "ollama" => "",
                        "openai" => "https://platform.openai.com/api-keys",
                        "codex" => "",
                        _ => "",
                    },
                    default_model: match id {
                        "mistral" => "mistral-large-2512",
                        "openrouter" => "nvidia/nemotron-3-super-120b-a12b:free",
                        "gemini" => "gemini-3.1-flash-lite",
                        "aiio" => "deepseek-ai/DeepSeek-V3.2",
                        "proxyapi" => "gemini/gemini-2.0-flash",
                        "groq" => "llama-3.1-8b-instant",
                        "together" => "openai/gpt-oss-20b",
                        "chutes" => "deepseek-ai/DeepSeek-V3-0324",
                        "kodikrouter" => "openai/gpt-4o",
                        "lmstudio" => "",
                        "ollama" => "llama3.1",
                        "openai" => "gpt-4o",
                        "codex" => "",
                        _ => "",
                    },
                    pricing,
                    badge_kind,
                    supported: Self::template(id).is_ok(),
                },
            )
            .collect();
        const ORDER: &[&str] = &[
            "compatible",
            "mistral",
            "openrouter",
            "gemini",
            "aiio",
            "proxyapi",
            "groq",
            "together",
            "chutes",
            "kodikrouter",
            "lmstudio",
            "ollama",
            "openai",
            "codex",
        ];
        providers.sort_by_key(|provider| {
            ORDER
                .iter()
                .position(|id| *id == provider.id)
                .unwrap_or(ORDER.len())
        });
        providers
    }

    pub fn advanced_parameter_supported(provider_id: &str, id: &str) -> bool {
        use crate::generation::{PresetProtocol, openai::OpenAiProtocol};
        match Self::template(provider_id).map(|template| template.protocol) {
            Ok(PresetProtocol::Gemini) => matches!(
                id,
                "top_p" | "top_k" | "thinking_level" | "thinking_budget" | "include_thoughts"
            ),
            Ok(PresetProtocol::OpenAi(OpenAiProtocol::Responses)) => id == "top_p",
            Ok(PresetProtocol::OpenAi(_)) => {
                matches!(id, "top_p" | "presence_penalty" | "frequency_penalty")
            }
            Err(_) => false,
        }
    }

    pub fn parameter_visible(provider_id: &str, id: &str) -> bool {
        match id {
            "thinking_level" | "thinking_budget" | "include_thoughts" => provider_id == "gemini",
            "top_k" => matches!(provider_id, "gemini" | "openrouter" | "together"),
            "presence_penalty" | "frequency_penalty" => provider_id != "openai",
            _ => true,
        }
    }

    pub fn parameter_default(provider_id: &str, option: &PresetParameterOption) -> &'static str {
        if option.id == "top_k" && matches!(provider_id, "openrouter" | "together") {
            "0"
        } else {
            option.default_value
        }
    }

    pub fn parameters() -> Vec<PresetParameterOption> {
        vec![
            PresetParameterOption {
                id: "temperature",
                default_value: "1.0",
                wire_key: "temperature",
                title: i18n("settings.parameter.temperature.title", "Температура"),
                description: i18n(
                    "settings.parameter.temperature.description",
                    "Разнообразие ответов: ниже — предсказуемее, выше — свободнее.",
                ),
                editable: true,
                sent: true,
            },
            PresetParameterOption {
                id: "max_tokens",
                default_value: "5000",
                wire_key: "maxOutputTokens",
                title: i18n("settings.parameter.max_tokens.title", "Макс. токенов"),
                description: i18n(
                    "settings.parameter.max_tokens.description",
                    "Лимит выходных токенов, включая токены размышления.",
                ),
                editable: true,
                sent: true,
            },
            PresetParameterOption {
                id: "top_p",
                default_value: "1.0",
                wire_key: "topP",
                title: i18n("settings.parameter.top_p.title", "Порог Top-P"),
                description: i18n(
                    "settings.parameter.top_p.description",
                    "Ограничивает выбор слов по суммарной вероятности.",
                ),
                editable: false,
                sent: false,
            },
            PresetParameterOption {
                id: "presence_penalty",
                default_value: "0.0",
                wire_key: "presencePenalty",
                title: i18n(
                    "settings.parameter.presence_penalty.title",
                    "Штраф присутствия",
                ),
                description: i18n(
                    "settings.parameter.presence_penalty.description",
                    "Снижает вероятность повторного использования уже встречавшихся слов.",
                ),
                editable: false,
                sent: false,
            },
            PresetParameterOption {
                id: "frequency_penalty",
                default_value: "0.0",
                wire_key: "frequencyPenalty",
                title: i18n(
                    "settings.parameter.frequency_penalty.title",
                    "Штраф частоты",
                ),
                description: i18n(
                    "settings.parameter.frequency_penalty.description",
                    "Снижает вероятность слов пропорционально числу их повторений.",
                ),
                editable: false,
                sent: false,
            },
            PresetParameterOption {
                id: "top_k",
                default_value: "40",
                wire_key: "topK",
                title: i18n("settings.parameter.top_k.title", "Лимит Top-K"),
                description: i18n(
                    "settings.parameter.top_k.description",
                    "Число кандидатов при выборе следующего токена.",
                ),
                editable: false,
                sent: false,
            },
            PresetParameterOption {
                id: "thinking_level",
                default_value: "low",
                wire_key: "thinkingLevel",
                title: i18n(
                    "settings.parameter.thinking_level.title",
                    "Глубина размышлений",
                ),
                description: i18n(
                    "settings.parameter.thinking_level.description",
                    "Низкий thinkingLevel сокращает размышления, но не отключает мышление.",
                ),
                editable: false,
                sent: false,
            },
            PresetParameterOption {
                id: "thinking_budget",
                default_value: "-1",
                wire_key: "thinkingBudget",
                title: i18n(
                    "settings.parameter.thinking_budget.title",
                    "Бюджет мышления Gemini",
                ),
                description: i18n(
                    "settings.parameter.thinking_budget.description",
                    "Лимит токенов размышления: -1 — автоматически, 0 — отключить, если модель поддерживает.",
                ),
                editable: false,
                sent: false,
            },
            PresetParameterOption {
                id: "include_thoughts",
                default_value: "true",
                wire_key: "includeThoughts",
                title: i18n(
                    "settings.parameter.include_thoughts.title",
                    "Возвращать сводки размышлений",
                ),
                description: i18n(
                    "settings.parameter.include_thoughts.description",
                    "Возвращает сводки размышлений и не управляет объёмом мышления.",
                ),
                editable: false,
                sent: false,
            },
            PresetParameterOption {
                id: "stream",
                default_value: "false",
                wire_key: "stream",
                title: i18n("settings.parameter.stream.title", "Потоковая генерация"),
                description: i18n(
                    "settings.parameter.stream.description",
                    "Показывать безопасный текст ответа по мере генерации.",
                ),
                editable: true,
                sent: false,
            },
            PresetParameterOption {
                id: "max_retries",
                default_value: "2",
                wire_key: "",
                title: i18n("settings.parameter.max_retries.title", "Повторы запросов"),
                description: i18n(
                    "settings.parameter.max_retries.description",
                    "Число HTTP retry до начала чтения тела, от 0 до 4.",
                ),
                editable: true,
                sent: false,
            },
            PresetParameterOption {
                id: "timeout",
                default_value: "60000",
                wire_key: "",
                title: i18n("settings.parameter.timeout.title", "Тайм-аут"),
                description: i18n(
                    "settings.parameter.timeout.description",
                    "Время ожидания ответа API в миллисекундах.",
                ),
                editable: true,
                sent: false,
            },
        ]
    }

    pub fn create_unconfigured(&self) -> Result<(PresetId, PresetRecord), PresetCatalogError> {
        let names: std::collections::HashSet<String> = self
            .catalog
            .list()
            .into_iter()
            .map(|(_, record)| record.name)
            .collect();
        let name = (1..)
            .map(|number| format!("Пользовательский API {number}"))
            .find(|name| !names.contains(name))
            .ok_or(PresetCatalogError::IdExhausted)?;
        let record = PresetRecord {
            resilience: Default::default(),
            name,
            definition: PresetDefinition::Unconfigured,
        };
        let id = self.catalog.create(record.clone())?;
        Ok((id, record))
    }

    pub async fn check_connection(
        &self,
        id: PresetId,
        mut probe: crate::generation::preset_probe::PresetProbe,
    ) -> Result<Vec<crate::generation::preset_probe::ProbeModel>, String> {
        self.require(id).map_err(|e| e.to_string())?;
        if probe.key.is_none() {
            probe.key = self.catalog.editor_key(id).map_err(|e| e.to_string())?;
        }
        tokio::time::timeout(
            std::time::Duration::from_secs(30),
            crate::generation::preset_probe::check(probe),
        )
        .await
        .map_err(|_| "Connection check timed out".to_owned())?
    }

    pub fn require_configured(&self, id: PresetId) -> Result<(), PresetCatalogError> {
        if self.catalog.configured(id)? {
            Ok(())
        } else {
            Err(PresetCatalogError::Invalid(
                "preset is not configured".into(),
            ))
        }
    }

    pub fn create(&self, record: PresetRecord) -> Result<PresetId, PresetCatalogError> {
        self.catalog.create(record)
    }

    pub fn update_connection(
        &self,
        id: PresetId,
        edit: crate::generation::PresetConnectionEdit,
    ) -> Result<(), PresetCatalogError> {
        self.catalog.update_connection(id, edit)
    }

    pub fn update_connection_checked(
        &self,
        id: PresetId,
        expected_revision: u64,
        edit: crate::generation::PresetConnectionEdit,
    ) -> Result<(), PresetCatalogError> {
        self.catalog
            .update_connection_checked(id, Some(expected_revision), edit)
    }

    pub fn update(&self, id: PresetId, record: PresetRecord) -> Result<(), PresetCatalogError> {
        self.catalog.update(id, record)
    }

    pub fn delete(&self, id: PresetId) -> Result<(), PresetCatalogError> {
        self.catalog.delete(id)
    }

    pub fn require(&self, id: PresetId) -> Result<(), PresetCatalogError> {
        if self.catalog.contains(id) {
            Ok(())
        } else {
            Err(PresetCatalogError::NotFound(id))
        }
    }
}

impl PresetsApi for PresetsPresenter {
    fn observe(&self) -> watch::Receiver<Arc<PresetCatalogSnapshot>> {
        self.observe()
    }
    fn snapshot(&self) -> PresetsView {
        self.snapshot()
    }
    fn create(&self, record: PresetRecord) -> Result<PresetId, PresetCatalogError> {
        self.create(record)
    }
    fn create_unconfigured(&self) -> Result<(PresetId, PresetRecord), PresetCatalogError> {
        self.create_unconfigured()
    }
    fn update(&self, id: PresetId, record: PresetRecord) -> Result<(), PresetCatalogError> {
        self.update(id, record)
    }
    fn delete(&self, id: PresetId) -> Result<(), PresetCatalogError> {
        self.delete(id)
    }
    fn require(&self, id: PresetId) -> Result<(), PresetCatalogError> {
        self.require(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presenter_update_connection_revision_fence_is_atomic() {
        let presenter = PresetsPresenter::new(Arc::new(PresetCatalog::new(Default::default())));
        let (id, _) = presenter.create_unconfigured().unwrap();
        let revision = presenter.snapshot().revision;
        presenter
            .update_connection_checked(
                id,
                revision,
                crate::generation::PresetConnectionEdit {
                    resilience: None,
                    key: None,
                    name: "First".into(),
                    connection: None,
                },
            )
            .unwrap();
        let changed = presenter.snapshot();
        assert_eq!(changed.revision, revision + 1);
        assert_eq!(
            changed.records.iter().find(|v| v.id == id).unwrap().name,
            "First"
        );
        let rejected = presenter.update_connection_checked(
            id,
            revision,
            crate::generation::PresetConnectionEdit {
                resilience: None,
                key: None,
                name: "Stale".into(),
                connection: None,
            },
        );
        assert!(rejected.is_err());
        assert_eq!(presenter.snapshot().revision, changed.revision);
        assert_eq!(
            presenter
                .snapshot()
                .records
                .iter()
                .find(|v| v.id == id)
                .unwrap()
                .name,
            "First"
        );
    }

    #[test]
    fn presenter_snapshot_preserves_catalog_values() {
        let presenter = PresetsPresenter::new(Arc::new(PresetCatalog::new(Default::default())));
        let mut draft = PresetRecord {
            resilience: Default::default(),
            name: "test-preset".into(),
            definition: PresetDefinition::Gemini(crate::generation::GeminiPresetDefinition {
                options: Default::default(),
                transforms: Vec::new(),
                endpoint: crate::generation::gemini::GeminiTemplate::GOOGLE_ENDPOINT.into(),
                model: "test-model".into(),
                credential: "TEST_KEY_ENV".into(),
                temperature: 0.7,
                max_output_tokens: 3000,
                timeout_ms: 60000,
            }),
        };
        let PresetDefinition::Gemini(definition) = &mut draft.definition else {
            unreachable!()
        };
        definition.model = "test-model".into();
        definition.credential = "TEST_KEY_ENV".into();
        definition.temperature = 1.3;
        definition.max_output_tokens = 2500;
        let created = (&presenter as &dyn PresetsApi).create(draft).unwrap();
        let snapshot = (&presenter as &dyn PresetsApi).snapshot();
        let record = snapshot
            .records
            .iter()
            .find(|record| record.id == created)
            .unwrap();
        assert_eq!(record.name, "test-preset");
        assert_eq!(record.model, "test-model");
        assert_eq!(record.credential, "env:TEST_KEY_ENV");
        assert_eq!(record.temperature, 1.3);
        assert_eq!(record.max_output_tokens, 2500);
        assert!(
            snapshot
                .parameters
                .iter()
                .any(|option| option.id == "temperature" && option.editable)
        );
        assert!(
            snapshot
                .parameters
                .iter()
                .any(|option| option.id == "top_p" && !option.editable)
        );
        (&presenter as &dyn PresetsApi).require(created).unwrap();
        (&presenter as &dyn PresetsApi).delete(created).unwrap();
        assert!(
            (&presenter as &dyn PresetsApi)
                .snapshot()
                .records
                .is_empty()
        );
    }

    #[test]
    fn new_preset_is_immediately_persisted_and_unconfigured() {
        let catalog = Arc::new(PresetCatalog::new(Default::default()));
        let presenter = PresetsPresenter::new(Arc::clone(&catalog));
        let (first, record) = presenter.create_unconfigured().unwrap();
        assert_eq!(record.name, "Пользовательский API 1");
        assert!(matches!(record.definition, PresetDefinition::Unconfigured));
        assert!(catalog.contains(first));
        assert!(presenter.require_configured(first).is_err());
        assert!(
            presenter
                .snapshot()
                .records
                .iter()
                .any(|row| row.id == first && !row.configured)
        );
        let (second, _) = presenter.create_unconfigured().unwrap();
        assert_ne!(first, second);
        assert_eq!(presenter.snapshot().records.len(), 2);
        presenter.delete(first).unwrap();
        let (third, _) = presenter.create_unconfigured().unwrap();
        assert_eq!(
            presenter
                .snapshot()
                .records
                .iter()
                .find(|row| row.id == third)
                .unwrap()
                .name,
            "Пользовательский API 1"
        );
    }

    #[test]
    fn request_url_template_uses_saved_endpoint_without_embedding_a_key() {
        let template =
            PresetsPresenter::request_url_template("gemini", "http://127.0.0.1:12345/v1beta/")
                .unwrap();
        assert_eq!(
            template.replace("{model}", "gemini-2.5-flash"),
            "http://127.0.0.1:12345/v1beta/models/gemini-2.5-flash:generateContent"
        );
        assert_eq!(
            PresetsPresenter::request_url_template(
                "gemini",
                crate::generation::gemini::GeminiTemplate::GOOGLE_ENDPOINT,
            )
            .unwrap()
            .replace("{model}", "gemini-3.6-flash"),
            "https://generativelanguage.googleapis.com/v1beta/models/gemini-3.6-flash:generateContent"
        );
        assert_eq!(PresetsPresenter::request_url_template("gemini", ""), None);
        assert_eq!(
            PresetsPresenter::request_url_template("openrouter", "https://openrouter.ai/"),
            Some("https://openrouter.ai/".into())
        );
    }

    #[test]
    fn endpoint_editor_keeps_model_and_local_address_separate() {
        assert_eq!(
            PresetsPresenter::display_request_url(
                "gemini",
                "https://example.com/v1beta/",
                "new-model"
            )
            .as_deref(),
            Some("https://example.com/v1beta/models/new-model:generateContent")
        );
        for (provider, port) in [("ollama", 11434), ("lmstudio", 1234)] {
            let endpoint = format!("https://localhost:{port}/proxy/v1/chat/completions");
            let (secure, address) =
                PresetsPresenter::local_endpoint_parts(provider, &endpoint).unwrap();
            assert!(secure);
            assert_eq!(address, format!("localhost:{port}/proxy"));
            assert_eq!(
                PresetsPresenter::local_endpoint(provider, secure, &address),
                Some(endpoint.clone())
            );
            assert_eq!(
                PresetsPresenter::local_endpoint(
                    provider,
                    secure,
                    &format!("{address}/v1/chat/completions")
                ),
                Some(endpoint)
            );
            assert!(PresetsPresenter::local_endpoint(provider, false, "host?key=secret").is_none());
        }
    }

    #[test]
    fn provider_templates_keep_explicit_identity() {
        for provider in [
            "proxyapi",
            "groq",
            "together",
            "chutes",
            "kodikrouter",
            "ollama",
        ] {
            let template = PresetsPresenter::template(provider).unwrap();
            let crate::generation::PresetProtocol::OpenAi(protocol) = template.protocol else {
                panic!("expected OpenAI-compatible transport")
            };
            assert_eq!(protocol.template_id(), provider);
            assert_eq!(protocol.id(), "openai_compatible_default");
        }
    }

    #[test]
    fn provider_pricing_and_badges_match_python_templates() {
        let providers = PresetsPresenter::providers();
        for (id, pricing, kind) in [
            ("gemini", "mixed", ""),
            ("openrouter", "mixed", ""),
            ("mistral", "mixed", ""),
            ("aiio", "paid", ""),
            ("proxyapi", "paid", "ru"),
            ("groq", "mixed", ""),
            ("together", "mixed", ""),
            ("chutes", "paid", ""),
            ("lmstudio", "free", "local"),
            ("ollama", "free", "local"),
            ("kodikrouter", "paid", "ru"),
            ("openai", "paid", ""),
            ("codex", "paid", "subscription"),
        ] {
            let option = providers.iter().find(|option| option.id == id).unwrap();
            assert_eq!((option.pricing, option.badge_kind), (pricing, kind));
        }
    }

    #[test]
    fn empty_catalog_does_not_invent_preset_values() {
        let presenter = PresetsPresenter::new(Arc::new(PresetCatalog::new(Default::default())));
        let snapshot = (&presenter as &dyn PresetsApi).snapshot();
        assert!(snapshot.records.is_empty());
        assert!(
            snapshot
                .providers
                .iter()
                .any(|item| item.id == "gemini" && item.supported)
        );
        assert!(
            snapshot
                .providers
                .iter()
                .any(|item| item.id == "compatible" && item.supported)
        );
        assert!(
            snapshot
                .providers
                .iter()
                .any(|item| item.id == "codex" && !item.supported)
        );
        let (id, record) = presenter.create_unconfigured().unwrap();
        assert_eq!(record.name, "Пользовательский API 1");
        assert!(matches!(record.definition, PresetDefinition::Unconfigured));
        assert!(!presenter.catalog.configured(id).unwrap());
        assert_eq!(presenter.snapshot().records.len(), 1);
    }
}

#[cfg(test)]
mod move_one_tests {
    use super::*;

    #[test]
    fn presenter_move_reorders_snapshot_using_same_catalog() {
        let catalog = Arc::new(PresetCatalog::new(Default::default()));
        let presenter = PresetsPresenter::new(Arc::clone(&catalog));
        let a = presenter.create_unconfigured().unwrap().0;
        let b = presenter.create_unconfigured().unwrap().0;
        let c = presenter.create_unconfigured().unwrap().0;
        let previous = presenter.snapshot().revision;
        presenter.move_one(c, -1).unwrap();
        assert_eq!(
            presenter
                .snapshot()
                .records
                .iter()
                .map(|row| row.id)
                .collect::<Vec<_>>(),
            [a, c, b]
        );
        assert_eq!(
            catalog.list().iter().map(|(id, _)| *id).collect::<Vec<_>>(),
            [a, c, b]
        );
        assert_eq!(presenter.snapshot().revision, previous + 1);
        assert_eq!(presenter.observe().borrow().order, [a, c, b]);
    }
}
