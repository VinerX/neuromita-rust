use super::super::settings_state::Tab;
use super::{Page, State, Update};
use neuromita::{
    ai_runtime::{
        AiService,
        runtime_status::{RuntimePhase, RuntimeSnapshot, ServiceRuntimeStatus},
    },
    settings::{SettingsArea, TtsBackend},
};

use super::super::model_catalog::{Choice, SpeechPickerProjection};
use neuromita::{ai_runtime::voice_set::VoiceSetReference, settings::InstalledWorkerReference};

#[derive(PartialEq, Eq)]
enum HubSettingsProjection {
    Asr(SpeechPickerProjection),
    LocalVoice {
        speech: SpeechPickerProjection,
        voices: Vec<Choice<VoiceSetReference>>,
        pending: Option<VoiceSetReference>,
        loading: bool,
        unavailable: bool,
    },
    Knowledge {
        embedding: Vec<Choice<InstalledWorkerReference>>,
        reranker: Vec<Choice<InstalledWorkerReference>>,
        loading: bool,
        unavailable: bool,
        busy: bool,
    },
    Engine(super::super::engine_state::EngineCatalogRead),
}

// A transient dependency comparison, not another owner of catalog or command state.
// High-frequency transfer progress never constructs a catalog-sized projection.
pub(super) struct HubSettingsObservation(HubSettingsBefore);
enum HubSettingsBefore {
    Projection(Option<Box<HubSettingsProjection>>),
    Busy(bool),
}
impl HubSettingsObservation {
    pub(super) fn changed(self, state: &State) -> bool {
        match self.0 {
            HubSettingsBefore::Projection(before) => {
                before.as_deref() != state.hub_settings_projection().as_ref()
            }
            HubSettingsBefore::Busy(before) => before != state.hub.busy(),
        }
    }
}

const SERVICES: [AiService; 6] = [
    AiService::Tts,
    AiService::Asr,
    AiService::Beats,
    AiService::VoiceConversion,
    AiService::Embedding,
    AiService::Reranker,
];

fn phase(status: Option<&ServiceRuntimeStatus>) -> RuntimePhase {
    status.map_or(RuntimePhase::Stopped, |status| status.phase)
}

use super::super::features::engine::WorkerDiagnostics;

fn engine_status(
    status: Option<&ServiceRuntimeStatus>,
) -> Option<(RuntimePhase, Option<&str>, WorkerDiagnostics<'_>)> {
    status.map(|s| {
        (
            s.phase,
            s.active_model.as_ref().map(|m| m.plugin_id.as_str()),
            WorkerDiagnostics::project(Some(s)),
        )
    })
}

fn speech_status_equal(
    old: Option<&ServiceRuntimeStatus>,
    next: Option<&ServiceRuntimeStatus>,
    asr: bool,
) -> bool {
    phase(old) == phase(next)
        && old.and_then(|s| s.active_model.as_ref()) == next.and_then(|s| s.active_model.as_ref())
        && WorkerDiagnostics::project(old) == WorkerDiagnostics::project(next)
        && (!asr
            || old
                .and_then(|s| s.asr_capabilities)
                .map(|c| c.streaming.is_some())
                == next
                    .and_then(|s| s.asr_capabilities)
                    .map(|c| c.streaming.is_some()))
}

fn voice_class(phase: RuntimePhase) -> u8 {
    match phase {
        RuntimePhase::Stopped => 0,
        RuntimePhase::Starting | RuntimePhase::WorkerRunning => 1,
        RuntimePhase::ModelReady => 2,
        RuntimePhase::Failed => 3,
    }
}

impl State {
    pub(super) fn settings_observe(&self, areas: &[SettingsArea]) -> bool {
        matches!(self.mount().settings(), Some(Tab::Section(area)) if areas.contains(&area))
    }

    pub(in crate::desktop) fn character_debug_mounted(&self) -> bool {
        self.settings_observe(&[SettingsArea::Characters])
            && self.settings_section_open("characters-debug", false)
    }

    pub(in crate::desktop) fn sandbox_debug_mounted(&self) -> bool {
        self.mount().page() == Some(Page::Sandbox)
            && self.sandbox_ui.inspector_open()
            && self.sandbox_ui.inspector_tab() == super::super::sandbox_state::InspectorTab::Debug
    }
    pub(in crate::desktop) fn sandbox_session_mounted(&self) -> bool {
        self.mount().page() == Some(Page::Sandbox)
            && self.sandbox_ui.inspector_open()
            && self.sandbox_ui.inspector_tab() == super::super::sandbox_state::InspectorTab::Session
    }

    pub(super) fn sandbox_guide_mounted(&self) -> bool {
        self.mount().page() == Some(Page::Sandbox)
            && self.sandbox_ui.inspector_open()
            && self.sandbox_ui.inspector_tab() == super::super::sandbox_state::InspectorTab::Actions
            && self.sandbox_live()
    }

    fn sandbox_voice_observes(&self, backend: TtsBackend) -> bool {
        self.sandbox_session_mounted()
            && self.settings.as_ref().is_some_and(|s| {
                let tts = &s.values.speech.tts;
                s.values.voice.in_launcher && tts.enabled && tts.backend == backend
            })
    }

    fn capture_visible_change(
        &self,
        next: &crate::desktop_common::contracts::capture::View,
    ) -> bool {
        if self.camera_settings_mounted() {
            // Camera options and callback inventory fence are the mounted dependencies.
            // Capture readiness is compared after admission by apply_rendered.
            return self.capture_view().is_none_or(|old| {
                old.cameras != next.cameras
                    || old.camera_ids != next.camera_ids
                    || old.camera_inventory != next.camera_inventory
                    || old.status != next.status
            });
        }
        if self.page != Page::Sandbox {
            return false;
        }
        let old = self.capture_view();
        let available_changed = old.is_some_and(|v| v.available) != next.available;
        let media_changed = old.is_some_and(|v| v.busy) != next.busy
            || old.and_then(|v| v.preview_id) != next.preview_id
            || old.and_then(|v| v.preview_origin) != next.preview_origin
            || old.map_or("", |v| v.status.as_str()) != next.status;
        if media_changed || (self.sandbox_ui.attach_menu_open() && available_changed) {
            return true;
        }
        if !self.sandbox_session_mounted() {
            return false;
        }
        let Some(settings) = self.settings.as_ref() else {
            return false;
        };
        let capture = &settings.values.capture;
        if available_changed && (capture.screen_allowed || capture.webcam_allowed) {
            return true;
        }
        if !capture.webcam_allowed || !next.available {
            return false;
        }
        capture.camera.device_id.as_deref().is_some_and(|id| {
            let missing = |v: &crate::desktop_common::contracts::capture::View| {
                !v.camera_ids.is_empty() && v.camera_index(id).is_none()
            };
            old.is_some_and(missing) != missing(next)
        })
    }

    pub(super) fn camera_settings_mounted(&self) -> bool {
        self.settings_observe(&[SettingsArea::Images])
            && self.settings.is_some()
            && (self
                .settings_ui
                .expanded
                .get("images-camera")
                .copied()
                .unwrap_or(true)
                || self.camera_picker_open())
    }

    fn knowledge_picker_mounted(&self) -> bool {
        self.settings_observe(&[SettingsArea::Models])
            && self.settings.is_some()
            && (self
                .settings_ui
                .expanded
                .get("models-rag")
                .copied()
                .unwrap_or(true)
                || self.knowledge_ui.picker_open())
    }

    fn local_voice_settings_mounted(&self) -> bool {
        self.settings_observe(&[SettingsArea::Voice])
            && self
                .settings
                .as_ref()
                .is_some_and(|s| s.values.speech.tts.backend == TtsBackend::Local)
    }

    fn hub_settings_projection(&self) -> Option<HubSettingsProjection> {
        if self.settings_observe(&[SettingsArea::AiEngine]) {
            return Some(HubSettingsProjection::Engine(self.engine_catalog_read()));
        }
        if self.settings_observe(&[SettingsArea::Asr]) && self.settings.is_some() {
            return Some(HubSettingsProjection::Asr(
                self.speech_model_picker(AiService::Asr),
            ));
        }
        if self.local_voice_settings_mounted() {
            return Some(HubSettingsProjection::LocalVoice {
                speech: self.speech_model_picker(AiService::Tts),
                voices: self.model_catalog().voice_choices(),
                pending: self.settings_ui.pending_voice_set().cloned(),
                loading: super::super::settings_kit::voice_choices_loading(self),
                unavailable: self
                    .model_catalog()
                    .voice_inventory()
                    .as_ref()
                    .is_some_and(Result::is_err),
            });
        }
        if self.knowledge_picker_mounted() {
            let embedding = self.model_catalog().knowledge_choices(AiService::Embedding);
            let reranker = self.model_catalog().knowledge_choices(AiService::Reranker);
            let loading = super::super::settings_kit::worker_choices_loading(self);
            let unavailable = !loading
                && (embedding.is_empty() || reranker.is_empty())
                && self.model_catalog().catalog_observation().error().is_some();
            return Some(HubSettingsProjection::Knowledge {
                embedding,
                reranker,
                loading,
                unavailable,
                busy: self.hub.busy(),
            });
        }
        None
    }

    pub(super) fn hub_settings_observation(
        &self,
        event: &Update,
    ) -> Option<HubSettingsObservation> {
        if self.page != Page::Settings
            || self.onboarding.requires_consent
            || self.onboarding.requires_guide
        {
            return None;
        }
        match event {
            Update::NativeDownloadStatus { .. }
                if self.settings_observe(&[SettingsArea::AiEngine])
                    || self.knowledge_picker_mounted() =>
            {
                Some(HubSettingsObservation(HubSettingsBefore::Busy(
                    self.hub.busy(),
                )))
            }
            Update::IndexedCatalog(_)
            | Update::WorkerCatalogError(_)
            | Update::VoiceSetInventory(_)
            | Update::WorkerBrowserAt(..)
            | Update::VoiceSetAt(..)
            | Update::SpeechSelectionAt(..)
            | Update::NativeError(_)
            | Update::RvcSelected(..) => Some(HubSettingsObservation(
                HubSettingsBefore::Projection(self.hub_settings_projection().map(Box::new)),
            )),
            _ => None,
        }
    }

    fn runtime_visible_change(&self, next: &RuntimeSnapshot) -> bool {
        let old = &self.engine_ui.runtime_status;
        let status = |service| (old.services.get(&service), next.services.get(&service));
        if self.settings_observe(&[SettingsArea::AiEngine]) {
            return !self.engine_ui.runtime_observed
                || SERVICES.into_iter().any(|id| {
                    let (old, next) = status(id);
                    engine_status(old) != engine_status(next)
                });
        }
        if (self.settings_observe(&[SettingsArea::Asr]) && self.settings.is_some())
            || self.local_voice_settings_mounted()
        {
            let asr = self.settings_ui.tab == Tab::Section(SettingsArea::Asr);
            let (old, next) = status(if asr { AiService::Asr } else { AiService::Tts });
            return !speech_status_equal(old, next, asr);
        }
        match self.page {
            Page::Sandbox => {
                let (old, next) = status(AiService::Tts);
                self.sandbox_voice_observes(TtsBackend::Local)
                    && self
                        .settings
                        .as_ref()
                        .is_some_and(|s| s.values.speech.tts_model.is_some())
                    && voice_class(phase(old)) != voice_class(phase(next))
            }
            Page::AiHub if self.hub.browser().selected().is_some() => {
                let before = if self.engine_ui.runtime_observed {
                    self.hub_stop_targets(old)
                } else {
                    Default::default()
                };
                before != self.hub_stop_targets(next)
            }
            _ => false,
        }
    }

    pub(super) fn main_observes_update(&self, update: &Update) -> bool {
        if self.onboarding.requires_consent || self.onboarding.requires_guide {
            return true;
        }
        use SettingsArea as Area;
        let voice_backend = self.settings.as_ref().map(|v| v.values.speech.tts.backend);
        match update {
            // Administration reports admission and visible invalidation separately after reconciliation.
            Update::Administration(_) => true,
            Update::PresetChecked(..) => self.settings_observe(&[Area::Api]),
            Update::PresetEditor(..) => self.settings_observe(&[Area::Api, Area::Characters]),
            Update::CharacterProfileReceipt(..)
            | Update::CharacterMemory(..)
            | Update::CharacterInspector(..)
            | Update::MemoryRecallResult(..)
            | Update::CharacterHistoryAction(..)
            | Update::CharacterHistory(..) => self.settings_observe(&[Area::Characters]),
            Update::CharacterDebug { .. } => self.character_debug_mounted(),
            Update::GraphCapability(_) => {
                self.settings_observe(&[Area::Characters])
                    && self
                        .characters_ui
                        .data
                        .memory()
                        .is_some_and(|d| d.observes_graph_capability())
            }
            Update::RuntimeStatus(next) => self.runtime_visible_change(next),
            Update::GameLinkSessions(next) => {
                self.sandbox_session_mounted()
                    && self
                        .settings
                        .as_ref()
                        .is_some_and(|s| s.values.game_link.enabled)
                    && self.games_ui.link_sessions.map(|n| n != 0) != next.map(|n| n != 0)
            }
            Update::SpeechSessionStatus(next) => {
                self.settings_observe(&[Area::Asr])
                    || (self.page == Page::Sandbox && self.speech.session_stamp() != next.stamp())
            }
            Update::SpeechDevices(next) => {
                self.settings_observe(&[Area::Asr])
                    && self.settings.as_ref().is_some_and(|settings| {
                        use super::super::features::speech::AudioChoices;
                        let old = self.speech.devices();
                        let p = &settings.values.speech.asr;
                        old != next.as_slice()
                            && AudioChoices::project(old, p) != AudioChoices::project(next, p)
                    })
            }
            Update::TransitionTelegram(_) => true,
            Update::TelegramAuth { phase, .. } => {
                voice_backend == Some(TtsBackend::Telegram)
                    && (self.settings_observe(&[Area::Voice])
                        || (self.sandbox_voice_observes(TtsBackend::Telegram)
                            && (self.telegram().phase() == 3) != (*phase == 3)))
            }
            Update::RemoteVoiceObserved(_) | Update::RemoteVoiceReceipt(..) => {
                self.settings_observe(&[Area::Voice])
                    && voice_backend == Some(neuromita::settings::TtsBackend::Api)
            }
            // Settings consumers compare the same canonical choice projections used by view after admission.
            Update::IndexedCatalog(_)
            | Update::WorkerCatalogError(_)
            | Update::WorkerBrowserAt(..)
            | Update::VoiceSetAt(..)
            | Update::SpeechSelectionAt(..)
            | Update::NativeError(_)
            | Update::AdminSaved
            | Update::RvcSelected(..)
            | Update::VoiceSetInventory(_) => self.page == Page::AiHub,
            Update::NativeDownloadStatus { .. } => self.page == Page::AiHub,
            Update::GlobalMaintenance(..) => self.settings_observe(&[Area::Characters]),
            Update::Profile(..) | Update::SettingsReceipt(..) => {
                self.page == Page::Settings || self.sandbox_session_mounted()
            }
            Update::Hardware(_) | Update::NativeRuntimeCleaned(..) => {
                self.settings_observe(&[Area::AiEngine])
            }
            Update::BeatFinished(..) => self.beat_cache_mounted(),
            Update::Mcp(_) => self.page == Page::Settings && self.settings_ui.tab == Tab::Mcp,
            Update::Dataset(..) | Update::DatasetExported(..) => {
                self.settings_observe(&[Area::Datasets])
            }
            Update::NativeUpdateChecked(ticket, result) => {
                (self.settings_observe(&[Area::Updates])
                    && self.settings_section_open("updates-native", true))
                    || (self.mount().page() == Some(Page::Home)
                        && self.update_ui.home_notice_changed(*ticket, result))
            }
            Update::NativeUpdateDownloaded(..) => {
                self.settings_observe(&[Area::Updates])
                    && self.settings_section_open("updates-native", true)
            }
            Update::Releases(next) => self
                .release_surface()
                .is_some_and(|surface| self.release_ui.visible_change(next, surface)),
            Update::VideoCapture(next) => self.capture_visible_change(next),
            Update::CaptureReceipt(..)
            | Update::DraftEdited(..)
            | Update::ChatReceipt(..)
            | Update::RosterReceipt(..)
            | Update::ChangePreviewReceipt(..)
            | Update::ChangeDecisionReceipt(..)
            | Update::Personal(..)
            | Update::DiagnosticView(..)
            | Update::ArchiveCopyRemoved(..)
            | Update::GroupActionError(..) => self.page == Page::Sandbox,
            Update::Selection(next) => {
                self.page == Page::Sandbox
                    || (self.settings_observe(&[Area::Asr]) && self.selection != Some(*next))
                    || (self.settings_observe(&[Area::Characters, Area::Games])
                        && self.settings.is_some()
                        && self.selection.map(|s| s.character) != Some(next.character))
            }
            Update::SpeechReview(_)
            | Update::SpeechReviewResolved(..)
            | Update::ChatSpeechReceipt(..) => self.page == Page::Sandbox,
            Update::ReplyText(..) | Update::MessageImage(..) | Update::VoiceReplayFinished(..) => {
                self.page == Page::Sandbox
            }
            Update::GuidePersisted {
                request_id: _,
                change: super::GuideChange::Page(_) | super::GuideChange::Level(_),
            } => self.sandbox_guide_mounted(),
            // These have dedicated admission/live/secondary-window routing; no extra pre-filter.
            Update::Game(..)
            | Update::BeatProgress(..)
            | Update::NativeUpdatePrepared(..)
            | Update::MicrophoneTestStatus(_)
            | Update::Snapshot(..)
            | Update::SpeechPartial(_)
            | Update::SpeechDraft(_) => true,
            // Lifecycle, selection, locale, onboarding transitions and shared errors intentionally retain global scope.
            Update::UnityRetry(_)
            | Update::UnityRetryRejected(_)
            | Update::GameGeneration(_)
            | Update::Connecting
            | Update::Connected(_)
            | Update::Stopped
            | Update::Error(_)
            | Update::InterfaceLanguage(_)
            | Update::ReleaseError(_)
            | Update::InterfaceLanguageError(_)
            | Update::AdminError(_)
            | Update::ChatError(..)
            | Update::GuidePersisted {
                request_id: _,
                change:
                    super::GuideChange::Complete
                    | super::GuideChange::MarkIncomplete
                    | super::GuideChange::Language(_),
            }
            | Update::GuideFailed { .. }
            | Update::GuideRejected { .. } => true,
            _ => false,
        }
    }
}
