//! Exhaustive transport observation plan. Domain admission and visibility remain in their owners.
use crate::desktop_common::contracts::Update;
use neuromita::{games::GameId, onboarding::GuideChange};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum GameRefresh {
    None,
    All,
    Policy,
    Single(GameId),
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) struct Follow {
    pub(super) speech: bool,
    pub(super) voice: bool,
    pub(super) camera: bool,
    pub(super) knowledge: bool,
    pub(super) transfer: bool,
}
impl Follow {
    const NONE: Self = Self {
        speech: false,
        voice: false,
        camera: false,
        knowledge: false,
        transfer: false,
    };
    const CAMERA: Self = Self {
        camera: true,
        ..Self::NONE
    };
    const KNOWLEDGE: Self = Self {
        knowledge: true,
        ..Self::NONE
    };
    const SPEECH: Self = Self {
        speech: true,
        ..Self::KNOWLEDGE
    };
    const VOICE: Self = Self {
        voice: true,
        ..Self::KNOWLEDGE
    };
    const VOICE_CAMERA: Self = Self {
        camera: true,
        ..Self::VOICE
    };
    const SPEECH_VOICE: Self = Self {
        voice: true,
        ..Self::SPEECH
    };
    const LIFECYCLE: Self = Self {
        camera: true,
        ..Self::SPEECH
    };
    const TRANSFER: Self = Self {
        transfer: true,
        ..Self::NONE
    };
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Route {
    pub(super) games: GameRefresh,
    pub(super) guide: bool,
    pub(super) follow: Follow,
    pub(super) thumbnails: bool,
}
impl Route {
    const MAIN: Self = Self {
        games: GameRefresh::None,
        guide: false,
        follow: Follow::NONE,
        thumbnails: false,
    };
    const fn follow(follow: Follow) -> Self {
        Self {
            follow,
            ..Self::MAIN
        }
    }
}

impl Update {
    pub(super) fn rune_route(&self) -> Option<Route> {
        let route = match self {
            Self::Connecting | Self::Stopped | Self::Error(_) => Route {
                games: GameRefresh::All,
                guide: true,
                follow: Follow::LIFECYCLE,
                ..Route::MAIN
            },
            Self::Connected(_) => Route {
                games: GameRefresh::All,
                guide: true,
                follow: Follow::LIFECYCLE,
                thumbnails: true,
                ..Route::MAIN
            },
            Self::InterfaceLanguage(_) => Route {
                games: GameRefresh::All,
                guide: true,
                follow: Follow::VOICE_CAMERA,
                ..Route::MAIN
            },
            Self::GuidePersisted {
                change: GuideChange::Language(_),
                ..
            } => Route {
                games: GameRefresh::All,
                guide: true,
                follow: Follow::VOICE_CAMERA,
                ..Route::MAIN
            },
            Self::Administration(_) => Route {
                games: GameRefresh::Policy,
                guide: true,
                ..Route::MAIN
            },
            Self::GameLinkSessions(_) => Route {
                games: GameRefresh::Policy,
                ..Route::MAIN
            },
            Self::Game(scope, _) => Route {
                games: GameRefresh::Single(scope.kind),
                ..Route::MAIN
            },
            Self::GuidePersisted { .. } | Self::GuideFailed { .. } | Self::GuideRejected { .. } => {
                Route {
                    guide: true,
                    follow: Follow::VOICE_CAMERA,
                    ..Route::MAIN
                }
            }
            Self::IndexedCatalog(_)
            | Self::WorkerCatalogError(_)
            | Self::WorkerBrowserAt(..)
            | Self::SpeechDevices(_) => Route::follow(Follow::SPEECH),
            Self::VoiceSetAt(..) | Self::SpeechSelectionAt(..) => {
                Route::follow(Follow::SPEECH_VOICE)
            }
            Self::VoiceSetInventory(_) => Route::follow(Follow::VOICE),
            Self::UnityRetry(_)
            | Self::UnityRetryRejected(_)
            | Self::Personal(_)
            | Self::GameGeneration(_)
            | Self::GlobalMaintenance(..) => Route::MAIN,
            Self::Profile(..) | Self::SettingsReceipt(..) | Self::InterfaceLanguageError(_) => {
                Route::follow(Follow::VOICE_CAMERA)
            }
            Self::NativeError(_) | Self::RvcSelected(..) => Route::follow(Follow::KNOWLEDGE),
            Self::NativeDownloadStatus { .. } => Route::follow(Follow::TRANSFER),
            Self::Selection(_)
            | Self::Snapshot(..)
            | Self::VideoCapture(_)
            | Self::ChatReceipt(..)
            | Self::CaptureReceipt(..)
            | Self::RosterReceipt(..)
            | Self::ChangePreviewReceipt(..)
            | Self::ChangeDecisionReceipt(..) => Route::follow(Follow::CAMERA),
            Self::MessageImage(..) | Self::ChatError(..) => Route {
                thumbnails: true,
                ..Route::MAIN
            },
            Self::PresetEditor(..)
            | Self::PresetChecked(..)
            | Self::CharacterProfileReceipt(..)
            | Self::CharacterDebug { .. }
            | Self::CharacterMemory(..)
            | Self::CharacterInspector(..)
            | Self::MemoryRecallResult(..)
            | Self::GraphCapability(_)
            | Self::CharacterHistoryAction(..)
            | Self::CharacterHistory(..)
            | Self::Mcp(_)
            | Self::Connections(..)
            | Self::BeatProgress(..)
            | Self::BeatFinished(..)
            | Self::NativeUpdateChecked(..)
            | Self::NativeUpdateDownloaded(..)
            | Self::NativeUpdatePrepared(..)
            | Self::Dataset(..)
            | Self::DatasetExported(..)
            | Self::Releases(_)
            | Self::ReleaseError(_)
            | Self::AdminSaved
            | Self::AdminError(_)
            | Self::RuntimeStatus(_)
            | Self::Hardware(_)
            | Self::NativeRuntimeCleaned(..)
            | Self::SpeechSessionStatus(_)
            | Self::ChatSpeechReceipt(..)
            | Self::MicrophoneTestStatus(_)
            | Self::TransitionTelegram(_)
            | Self::TelegramAuth { .. }
            | Self::RemoteVoiceObserved(_)
            | Self::RemoteVoiceReceipt(..)
            | Self::SpeechDraft(_)
            | Self::SpeechPartial(_)
            | Self::SpeechReview(_)
            | Self::SpeechReviewResolved(..)
            | Self::DraftEdited(..)
            | Self::ReplyText(..)
            | Self::DiagnosticView(..)
            | Self::ArchiveCopyRemoved(..)
            | Self::GroupActionError(..) => Route::MAIN,
            // Legacy-only observations never wake Rune.
            Self::McpConfiguration(..)
            | Self::CharacterCatalog(..)
            | Self::NativeModels(..)
            | Self::NativeReleaseCatalog(..)
            | Self::NativeInstallPlan(..)
            | Self::Memory(..)
            | Self::MemoryError(..)
            | Self::MemorySaved(..)
            | Self::MemoryEditError(..)
            | Self::GraphPreviewResult(..)
            | Self::GraphApplyResult(..)
            | Self::Confirmation(..)
            | Self::Diagnostics(..)
            | Self::ConversationError(..)
            | Self::PresetCreated(..)
            | Self::PresetSaved(..)
            | Self::CharacterProfileError(..)
            | Self::OlderPage(..)
            | Self::Sent(..)
            | Self::FileAttached(..) => return None,
        };
        Some(route)
    }
}
