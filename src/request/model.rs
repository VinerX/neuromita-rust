use std::{fmt, sync::Arc};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{
    character::{AcceptedResponse, CharacterId},
    finetune::SampleId,
    game_context::GameRuntimeContext,
    generation::GenerationError,
    identity::RequestId,
    interaction::TurnIntent,
    timeline::{ContextPosition, EventId, conversation::ConversationAudience},
    voice::VoiceError,
};

pub use crate::interaction::RequestSource;
pub use crate::timeline::TimelineFence;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RegenerateProtocol {
    LegacyFork,
    SameBranch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelReason {
    User,
    Shutdown,
    SelectionChanged,
    ContextChanged,
    QueueDrain,
}

pub trait GenerationCommand: Send + Sync + fmt::Debug {
    fn character_id(&self) -> CharacterId;
    fn guidance(&self) -> &str;
    fn source(&self) -> RequestSource;
    fn intent(&self) -> TurnIntent;
    fn at(&self) -> ContextPosition;
    fn audience(&self) -> &ConversationAudience;
    fn timeline_fence(&self) -> Option<TimelineFence> {
        None
    }
    fn game_context(&self) -> Option<&GameRuntimeContext> {
        None
    }
}

#[derive(Debug, Clone)]
pub struct ReplyRequest {
    character_id: CharacterId,
    message: EventId,
    fence: Option<TimelineFence>,
    source: RequestSource,
    at: ContextPosition,
    audience: ConversationAudience,
    game_context: Option<Arc<GameRuntimeContext>>,
}

impl ReplyRequest {
    pub(crate) fn for_game_retry(mut self, session: uuid::Uuid, fence: TimelineFence) -> Self {
        self.source = RequestSource::Game(session);
        self.with_admission_fence(fence)
    }

    pub fn new(character_id: CharacterId, message: EventId, source: RequestSource) -> Self {
        Self {
            character_id,
            message,
            fence: None,
            source,
            at: ContextPosition::Latest,
            audience: ConversationAudience::private_to(character_id),
            game_context: None,
        }
    }
    pub fn at(mut self, at: ContextPosition) -> Self {
        self.at = at;
        self
    }
    pub fn expect_timeline(self, fence: TimelineFence) -> Self {
        self.at(ContextPosition::At(fence.at))
            .with_admission_fence(fence)
    }
    pub(crate) fn with_admission_fence(mut self, fence: TimelineFence) -> Self {
        self.fence = Some(fence);
        self
    }
    pub fn with_audience(mut self, audience: ConversationAudience) -> Self {
        self.audience = audience;
        self
    }
    pub fn with_game_context(mut self, context: Arc<GameRuntimeContext>) -> Self {
        self.game_context = Some(context);
        self
    }
}

impl GenerationCommand for ReplyRequest {
    fn character_id(&self) -> CharacterId {
        self.character_id
    }
    fn guidance(&self) -> &str {
        ""
    }
    fn timeline_fence(&self) -> Option<TimelineFence> {
        self.fence
    }
    fn source(&self) -> RequestSource {
        self.source
    }
    fn intent(&self) -> TurnIntent {
        TurnIntent::Reply(self.message)
    }
    fn at(&self) -> ContextPosition {
        self.at
    }
    fn audience(&self) -> &ConversationAudience {
        &self.audience
    }
    fn game_context(&self) -> Option<&GameRuntimeContext> {
        self.game_context.as_deref()
    }
}

#[derive(Debug, Clone)]
pub struct ReactRequest {
    fence: Option<TimelineFence>,
    character_id: CharacterId,
    event: EventId,
    guidance: Arc<str>,
    source: RequestSource,
    at: ContextPosition,
    audience: ConversationAudience,
    game_context: Option<Arc<GameRuntimeContext>>,
}
impl ReactRequest {
    pub(crate) fn with_admission_fence(mut self, fence: TimelineFence) -> Self {
        self.fence = Some(fence);
        self
    }

    pub fn new(
        character: CharacterId,
        event: EventId,
        instruction: impl Into<Arc<str>>,
        source: RequestSource,
    ) -> Self {
        Self {
            fence: None,
            character_id: character,
            event,
            guidance: instruction.into(),
            source,
            at: ContextPosition::Latest,
            audience: ConversationAudience::private_to(character),
            game_context: None,
        }
    }
    pub fn at(mut self, at: ContextPosition) -> Self {
        self.at = at;
        self
    }
    pub fn with_audience(mut self, audience: ConversationAudience) -> Self {
        self.audience = audience;
        self
    }
    pub fn with_game_context(mut self, context: Arc<GameRuntimeContext>) -> Self {
        self.game_context = Some(context);
        self
    }
}
impl GenerationCommand for ReactRequest {
    fn timeline_fence(&self) -> Option<TimelineFence> {
        self.fence
    }
    fn character_id(&self) -> CharacterId {
        self.character_id
    }
    fn guidance(&self) -> &str {
        &self.guidance
    }
    fn source(&self) -> RequestSource {
        self.source
    }
    fn intent(&self) -> TurnIntent {
        TurnIntent::React(self.event)
    }
    fn at(&self) -> ContextPosition {
        self.at
    }
    fn audience(&self) -> &ConversationAudience {
        &self.audience
    }
    fn game_context(&self) -> Option<&GameRuntimeContext> {
        self.game_context.as_deref()
    }
}

#[derive(Debug, Clone)]
pub struct InitiateRequest {
    fence: Option<TimelineFence>,
    character_id: CharacterId,
    guidance: Arc<str>,
    source: RequestSource,
    at: ContextPosition,
    audience: ConversationAudience,
    game_context: Option<Arc<GameRuntimeContext>>,
}
impl InitiateRequest {
    pub(crate) fn with_admission_fence(mut self, fence: TimelineFence) -> Self {
        self.fence = Some(fence);
        self
    }

    pub fn new(
        character: CharacterId,
        instruction: impl Into<Arc<str>>,
        source: RequestSource,
    ) -> Self {
        Self {
            fence: None,
            character_id: character,
            guidance: instruction.into(),
            source,
            at: ContextPosition::Latest,
            audience: ConversationAudience::private_to(character),
            game_context: None,
        }
    }
    pub fn at(mut self, at: ContextPosition) -> Self {
        self.at = at;
        self
    }
    pub fn with_audience(mut self, audience: ConversationAudience) -> Self {
        self.audience = audience;
        self
    }
    pub fn with_game_context(mut self, context: Arc<GameRuntimeContext>) -> Self {
        self.game_context = Some(context);
        self
    }
}
impl GenerationCommand for InitiateRequest {
    fn timeline_fence(&self) -> Option<TimelineFence> {
        self.fence
    }
    fn character_id(&self) -> CharacterId {
        self.character_id
    }
    fn guidance(&self) -> &str {
        &self.guidance
    }
    fn source(&self) -> RequestSource {
        self.source
    }
    fn intent(&self) -> TurnIntent {
        TurnIntent::Initiate
    }
    fn at(&self) -> ContextPosition {
        self.at
    }
    fn audience(&self) -> &ConversationAudience {
        &self.audience
    }
    fn game_context(&self) -> Option<&GameRuntimeContext> {
        self.game_context.as_deref()
    }
}

#[derive(Debug, Clone)]
pub struct RequestMetadata {
    pub id: RequestId,
    pub character_id: CharacterId,
    pub source: RequestSource,
    pub intent: TurnIntent,
}

#[derive(Debug, Clone)]
pub enum RequestOutcome {
    Success(AcceptedResponse),
    TextGenerationFailed(GenerationError),
    VoiceGenerationFailed {
        response: AcceptedResponse,
        error: VoiceError,
    },
    InternalError(InternalFailure),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InternalFailureKind {
    ContextChanged,
    Other,
}

#[derive(Debug, Clone)]
pub struct InternalFailure {
    pub kind: InternalFailureKind,
    pub message: Arc<str>,
    pub partial_text: Option<Arc<str>>,
}
impl fmt::Display for InternalFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.message.fmt(f)
    }
}
impl From<Arc<str>> for InternalFailure {
    fn from(message: Arc<str>) -> Self {
        Self {
            kind: InternalFailureKind::Other,
            message,
            partial_text: None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum ProcessingStage {
    GeneratingText,
    TextReady { text: Arc<str> },
    GeneratingVoice { text: Arc<str>, event_id: EventId },
    Accepting { text: Arc<str> },
}

#[derive(Debug, Clone)]
pub enum RequestState {
    Pending,
    Processing(ProcessingStage),
    Finished(RequestOutcome),
    Cancelled,
}

#[derive(Debug, Clone, Default)]
pub struct DatasetCapture {
    pub sample_id: Option<SampleId>,
    pub warning: Option<Arc<str>>,
}

impl RequestState {
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Finished(_) | Self::Cancelled)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolActivity {
    pub name: Arc<str>,
    pub args: Arc<str>,
    pub json: Arc<str>,
    pub executing: bool,
}

#[derive(Debug, Clone)]
pub struct RequestSnapshot {
    pub metadata: RequestMetadata,
    /// Unvalidated streamed provider JSON, for progress and diagnostics only.
    pub streamed_json: Option<Arc<str>>,
    /// Provisional spoken-only text, extracted from streamed JSON. Never accepted as an effect.
    pub streamed_text: Option<Arc<str>>,
    /// Request-local UI presentation. Not a committed Timeline event or accepted effect.
    pub tool_activity: Option<ToolActivity>,
    pub retrieval_stage: Option<crate::knowledge::history_selection::RetrievalStage>,
    pub revision: u64,
    pub state: RequestState,
    pub dataset: DatasetCapture,
    pub cancel_reason: Option<CancelReason>,
    /// Durable acceptance by another Timeline owner. This is not an AcceptedResponse.
    pub durable_resolution: Option<DurableRequestResolution>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DurableRequestResolution {
    AcceptedElsewhere(EventId),
}

impl RequestSnapshot {
    pub fn is_resolved(&self) -> bool {
        self.state.is_terminal() || self.durable_resolution.is_some()
    }

    pub fn provisional_text(&self) -> Option<&str> {
        match &self.state {
            RequestState::Processing(
                ProcessingStage::TextReady { text } | ProcessingStage::Accepting { text },
            ) => Some(text),
            _ => None,
        }
    }

    /// The committed reply is stable across synthesis, late cancellation and voice failure.
    pub fn accepted_reply(&self) -> Option<(EventId, &str)> {
        match &self.state {
            RequestState::Processing(ProcessingStage::GeneratingVoice { event_id, text }) => {
                Some((*event_id, text))
            }
            RequestState::Finished(
                RequestOutcome::Success(response)
                | RequestOutcome::VoiceGenerationFailed { response, .. },
            ) => Some((response.event_id, &response.text)),
            _ => None,
        }
    }

    pub fn can_cancel(&self) -> bool {
        self.durable_resolution.is_none()
            && matches!(
                self.state,
                RequestState::Pending
                    | RequestState::Processing(
                        ProcessingStage::GeneratingText
                            | ProcessingStage::TextReady { .. }
                            | ProcessingStage::GeneratingVoice { .. }
                    )
            )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EffectPhase {
    Working,
    Accepting,
    Applied,
    Discarded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelResult {
    Cancelled,
    Requested,
    TooLate,
    AlreadyFinished,
}

#[derive(Debug, Error)]
pub enum SubmitError {
    #[error("ChatApi is not initialized")]
    Uninitialized,
    #[error("application is stopping")]
    Stopped,
    #[error("request queue is full")]
    QueueFull,
    #[error("generation requests from the game are disabled")]
    GameRequestsDisabled,
    #[error("request queue is closed")]
    QueueClosed,
    #[error("character is unavailable")]
    CharacterUnavailable,
    #[error("timeline could not accept the request input")]
    TimelineUnavailable,
    #[error(
        "assigned generation preset is unavailable; configure or select a preset in Settings > API"
    )]
    PresetUnavailable,
    #[error("prompt set unavailable: {0}")]
    PromptUnavailable(String),
    #[error("target event is not observable or not a message when replying")]
    InvalidTargetEvent,
    #[error("timeline changed before retry could be admitted")]
    StaleTimeline,
}

#[derive(Debug, Error)]
pub enum ObserveError {
    #[error("request observation closed before completion")]
    ClosedBeforeCompletion,
    #[error("request reply was durably accepted by another Timeline owner at event {0:?}")]
    DurablyAcceptedElsewhere(EventId),
}
