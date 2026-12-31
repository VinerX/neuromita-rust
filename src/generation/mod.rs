mod conversation;
mod memory_refs;
mod turn_context;
pub(crate) use conversation::LlmConversation;
mod credentials;
mod effects;
pub mod gemini;
mod http;
mod live_multimodal;
pub mod multimodal;
mod novel;
pub mod openai;
mod opencode;
pub use neuromita_generation::{openrouter_routing, parameter_schema};
pub(crate) use opencode::ConversationId;
pub mod preset_probe;
mod presets;
mod vision;
pub use credentials::{ApplicationPresetCredentials, CredentialReference, SecretKey};
pub(crate) use presets::StoredPresets;
mod provider;
mod resilience;
pub use resilience::{
    FallbackPreset, MAX_FALLBACKS, MAX_RESERVE_KEYS, PresetResilience, PresetResilienceEdit,
    ReserveKeyEdit,
};
pub mod python_import;
mod structured;
mod text_prompt;
mod tools;
use neuromita_generation::transforms;
mod web_tools;
pub use effects::ResponseEffect;
pub use presets::{
    EnvironmentPresetCredentials, GeminiPresetDefinition, JsonPresetRepository, PresetAdvancedEdit,
    PresetAssignments, PresetCatalog, PresetCatalogError, PresetCatalogSnapshot,
    PresetConnectionEdit, PresetCredentials, PresetDefinition, PresetGenerationEdit, PresetId,
    PresetProtocol, PresetRecord, PresetRepository, PresetTemplate, PythonCatalogReview,
    PythonCatalogUndo,
};
pub use structured::{
    ModelMemoryAddPolicy, RESPONSE_PROTOCOL_VERSION, ResponseSegment, SegmentIntent,
    StructuredResponse, ToolCall, WorkingState,
};
pub use tools::ToolSettings;
pub use transforms::{MessageTransform, MessageTransformKind, apply_message_transforms};
pub use web_tools::WebToolSettings;

pub use provider::MAX_CAPTION_CHARS;
pub use provider::{
    GenerationError, GenerationInput, GenerationObserver, GenerationProvider, GenerationRequest,
    PreparedPrompt, PreparedRequest, PromptMessage, PromptRole, ProposedResponse, ProviderFuture,
    ProviderReply, ProviderUsage, ResponseGenerator, VirtualPrompt,
};

pub use crate::generation_contract::ProviderKind;

#[derive(Debug, Clone)]
pub enum ProviderTemplate {
    Gemini(gemini::GeminiTemplate),
    OpenAi(openai::OpenAiTemplate),
}

impl ProviderTemplate {
    fn diagnostic_attempt(
        &self,
        number: usize,
        secrets: &[String],
        request_id: Option<crate::identity::RequestId>,
    ) -> crate::diagnostics::attempt::Attempt {
        let mut attempt =
            crate::diagnostics::attempt::Attempt::new(self.kind(), self.model(), number, secrets);
        attempt.request_id = request_id;
        attempt
    }

    pub(crate) fn diagnostic_redaction_values(&self) -> Vec<String> {
        match self {
            Self::Gemini(t) => t.diagnostic_redaction_values(),
            Self::OpenAi(t) => t.diagnostic_redaction_values(),
        }
    }
    pub fn model(&self) -> &str {
        match self {
            Self::Gemini(t) => t.model(),
            Self::OpenAi(t) => t.model(),
        }
    }
    pub fn kind(&self) -> ProviderKind {
        match self {
            Self::Gemini(_) => ProviderKind::Gemini,
            Self::OpenAi(_) => ProviderKind::OpenAi,
        }
    }
    pub fn timeout(&self) -> std::time::Duration {
        match self {
            Self::Gemini(template) => template.settings().timeout(),
            Self::OpenAi(template) => template.timeout(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct GenerationPreset {
    groups: Vec<resilience::AttemptGroup>,
    vision: Option<vision::VisionRoute>,
}

impl GenerationPreset {
    pub fn new(template: ProviderTemplate) -> Self {
        Self {
            groups: vec![resilience::AttemptGroup::single(template)],
            vision: None,
        }
    }
    fn with_groups(groups: Vec<resilience::AttemptGroup>) -> Self {
        Self {
            groups,
            vision: None,
        }
    }
    fn attempts(&self) -> resilience::AttemptCursor {
        resilience::AttemptCursor::new(self.groups.clone())
    }
    pub fn template(&self) -> &ProviderTemplate {
        self.groups[0].primary()
    }
    pub(crate) fn diagnostic_redaction_values(&self) -> Vec<String> {
        self.groups
            .iter()
            .flat_map(|g| g.redaction_values())
            .collect()
    }
}
