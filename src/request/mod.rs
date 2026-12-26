mod game_actions;
pub use game_actions::{GameActions, GameOutcome};
mod admission;
mod archive;
pub use archive::ArchiveCopy;
pub(crate) use archive::RequestArchive;
mod diagnostics;
mod handler;
mod image_access;
mod model;
mod prompt_initialization;
pub(crate) mod prompt_preparation;
mod record;
mod registry;
mod stream_preview;
mod trace;
pub(crate) mod unity_service;
mod voice_delivery;
pub(crate) use voice_delivery::VoiceDestination;

pub use crate::character::AcceptedResponse;
pub use crate::identity::RequestId;
pub use crate::interaction::{InputError, TurnIntent, UserInput};
pub(crate) use admission::{ChatApiState, RegenerateCancellation, RequestIngress};
pub use diagnostics::{
    ActualUsage, BoundedText, DiagnosticErrorSummary, DiagnosticLookupError, DiagnosticOutcome,
    DiagnosticRecord, DiagnosticScope, DiagnosticSection, DiagnosticSelection, DiagnosticState,
    DiagnosticView, DiagnosticsAccess, DiagnosticsLimits, FailureStage, PromptMessageTrace,
    PromptTrace, ProviderRequestTrace, ProviderResponseTrace, RedactionSummary, RequestTrace,
    RequestTraceSummary, TraceMark, TraceTiming, UsageTrace,
};
pub(crate) use diagnostics::{DiagnosticsLookup, DiagnosticsStore};
pub(crate) use handler::{MessageHandler, ProviderDispatchFence};
pub use model::*;
pub(crate) use record::{RegenerateTerminalReconciliation, RequestRecord, ToolOpener};
pub use record::{RequestHandle, RequestObserver};
pub(crate) use registry::RequestRegistry;
pub use registry::{DiscoveryError, RequestDiscovery};
pub use trace::RequestTransition;
