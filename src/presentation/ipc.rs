//! Sanitized, typed projections of the already-running GUI presenters.
//! No second presenter instance, event stream, or Core mutation is created.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    ai_runtime::{AiService, runtime_status::RuntimePhase},
    character::CharacterId,
    request::{RequestHandle, RequestId, RequestState},
    settings::{AsrPreferences, GuideLevel, SpeechModelReference, TtsPreferences, Volume},
};

use super::{
    AudioInputPresenter, ChatPresenter, OnboardingSettingsPresenter, ReleasesPresenter,
    RuntimeStatePresenter, VoiceSettingsPresenter,
};

use super::ToolOption as PresenterToolOption;

/// Application-level actions are dispatched to the exact presenters used by the GUI.
/// Core-debug calls deliberately use a different command and permission boundary.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum PresenterAction {
    ChatReply {
        character: CharacterId,
        text: String,
    },
    ChatReact {
        character: CharacterId,
        event_id: uuid::Uuid,
        #[serde(default)]
        instruction: String,
    },
    ChatInitiate {
        character: CharacterId,
        #[serde(default)]
        instruction: String,
    },
    ChatCancel {
        request_id: uuid::Uuid,
    },
    Chess {
        character: CharacterId,
        command: super::ChessAction,
    },
    AudioDevices {},
    AudioStartTest {
        backend: String,
        identity: String,
    },
    AudioStopTest {},
    ReleasesRefresh {},
    RuntimeRefresh {},
    HardwareRefresh {},
    VoiceSetVolume {
        volume: Volume,
    },
    GuideSetLevel {
        level: GuideLevel,
    },
    GuideSetPage {
        page: u8,
    },
    GuideSetCompleted {
        completed: bool,
    },
    PresetSelect {
        preset_id: u32,
    },
    PresetCreateUnconfigured {},
    PresetMove {
        preset_id: u32,
        step: i32,
    },
    PresetDelete {
        preset_id: u32,
    },
    ToolSetOption {
        option: PresenterToolOption,
        enabled: bool,
    },
    ToolSetDepth {
        depth: u8,
    },
    SpeechPushToTalk {
        pressed: bool,
    },
    SpeechCapture {
        enabled: bool,
        #[serde(default)]
        character: Option<CharacterId>,
        #[serde(default)]
        selection_revision: Option<u64>,
        #[serde(default)]
        press_on_start: bool,
        #[serde(default)]
        ffmpeg: Option<std::path::PathBuf>,
        #[serde(default)]
        ffplay: Option<std::path::PathBuf>,
    },
    SpeechSelectModel {
        service: AiService,
        model: Option<SpeechModelReference>,
    },
    SpeechSelectVoiceSet {
        selection: Option<crate::ai_runtime::voice_set::VoiceSetReference>,
    },
    SpeechRefreshVoiceSets {},
    SpeechCreateVoiceSetArchive {
        draft: crate::ai_runtime::voice_set::VoiceSetDraft,
        path: std::path::PathBuf,
    },
    MigrateLegacyModels {
        request: crate::ai_runtime::legacy_models::LegacyModelsRequest,
        confirmation: String,
    },
    SpeechImportVoiceSet {
        path: std::path::PathBuf,
    },
    SpeechExportVoiceSet {
        selection: crate::ai_runtime::voice_set::VoiceSetReference,
        path: std::path::PathBuf,
    },
    SpeechInstallVoiceSet {
        selection: crate::ai_runtime::voice_set::VoiceSetReference,
        confirmation: String,
    },
    SpeechSelectRvc {
        model: Option<crate::settings::InstalledWorkerReference>,
    },
    SpeechSetVoiceConversion {
        model: crate::settings::SpeechModelReference,
        enabled: bool,
    },
    SpeechSaveTts {
        preferences: TtsPreferences,
    },
    SpeechSaveAsr {
        preferences: AsrPreferences,
        #[serde(default)]
        language: Option<String>,
    },
    SpeechSaveCharacterVoice {
        character: Option<CharacterId>,
        voice_id: String,
    },
    TelegramConnect {
        api_id: String,
        api_hash: String,
        phone: String,
    },
    TelegramCode {
        code: String,
    },
    TelegramPassword {
        password: String,
    },
    TelegramDisconnect {},
    TelegramRefreshVoice {},
    RemoteVoiceAdd {
        expected_revision: u64,
    },
    RemoteVoiceDelete {
        expected_revision: u64,
    },
    RemoteVoiceSelect {
        id: String,
        expected_revision: u64,
    },
    RemoteVoiceSave {
        preset: crate::remote_voice::RemoteVoicePresetPatch,
        expected_revision: u64,
    },
    RemoteVoiceSelectWithSave {
        id: String,
        preset: crate::remote_voice::RemoteVoicePresetPatch,
        expected_revision: u64,
    },
    RemoteVoicePreview {
        preset: crate::remote_voice::RemoteVoicePresetPatch,
        text: String,
        character: Option<CharacterId>,
        expected_revision: u64,
    },
    RemoteVoiceCancel {},
    NativeRefresh {},
    NativeSelect {
        model_id: String,
        manifest_sha256: String,
        backend: crate::ai_runtime::native_model::NativeBackend,
    },
    NativeActivate {
        model_id: String,
        service: Option<crate::ai_runtime::native_speech::NativeSpeechKind>,
        revision: String,
    },
    NativeStop {
        model_id: String,
        service: Option<crate::ai_runtime::native_speech::NativeSpeechKind>,
        revision: String,
    },
    NativeInstall {
        model_id: String,
        manifest_sha256: String,
        backend: crate::ai_runtime::native_model::NativeBackend,
    },
    NativeCancelInstall {},
    NativeWorkerWeightsInstall {
        request: crate::ai_runtime::native_worker_weights::WorkerModelRequest,
    },
    NativeWorkerExecutionSave {
        package_id: String,
        archive_sha256: String,
        model_id: String,
        backend: crate::ai_runtime::native_model::NativeBackend,
        gpu_luid: Option<String>,
    },
    NativeWorkerKnowledgeSelect {
        service: AiService,
        model: crate::settings::InstalledWorkerReference,
    },
    NativeWorkerKnowledgeSave {
        selection: Option<crate::settings::NativeKnowledgeSelection>,
    },
    NativeIndexedWorkerStart {
        request: crate::ai_runtime::native_worker_weights::WorkerModelRequest,
        backend: crate::ai_runtime::native_model::NativeBackend,
        gpu_luid: Option<String>,
    },
    NativeIndexedWorkerStop {
        session_id: uuid::Uuid,
    },
    NativeIndexedWorkerProbe {
        session_id: uuid::Uuid,
        probe: crate::ai_runtime::native_worker_package::WorkerProbe,
    },
    NativeCudaRuntimeInstall {
        revision: String,
    },
    NativeTensorRtRuntimeInstall {
        revision: String,
        license_accepted: bool,
    },
    NativeWorkerRemove {
        package_id: String,
        archive_sha256: String,
        model_id: Option<String>,
    },
    NativeWorkerPackageInstall {
        package_id: String,
        archive_sha256: String,
        backend: Option<crate::ai_runtime::native_model::NativeBackend>,
    },
    PresetUpdateConnection {
        preset_id: u32,
        expected_revision: u64,
        name: String,
        template_id: String,
        endpoint: String,
        model: String,
        temperature: f32,
        max_output_tokens: u32,
        timeout_ms: u64,
        stream: bool,
        max_retries: u8,
        send_temperature: bool,
        send_max_output_tokens: bool,
        #[serde(default)]
        api_key: Option<String>,
    },
}

impl PresenterAction {
    pub(crate) fn generation(&self) -> bool {
        matches!(
            self,
            Self::ChatReply { .. } | Self::ChatReact { .. } | Self::ChatInitiate { .. }
        )
    }
}

pub(crate) enum PresenterActionResult {
    Request(RequestHandle),
    Snapshot(Value),
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PresenterSurface {
    Chat,
    AiRuntime,
    Connections,
    Speech,
    Releases,
    AudioInput,
    Voice,
    Guide,
    Presets,
    TelegramAuth,
    RemoteVoice,
}

#[derive(Clone)]
pub(crate) struct PresenterProbe {
    #[cfg(feature = "mcp")]
    pub(crate) diagnostic_key: uuid::Uuid,
    pub(super) chat: ChatPresenter,
    pub(super) selection: std::sync::Arc<super::ChatSelectionPresenter>,
    pub(super) speech_chat: super::SpeechChatPresenter,
    runtime: RuntimeStatePresenter,
    speech: super::SpeechSessionPresenter,
    releases: ReleasesPresenter,
    connections: super::ConnectionsPresenter,
    pub(super) audio_input: AudioInputPresenter,
    voice: VoiceSettingsPresenter,
    guide: OnboardingSettingsPresenter,
    pub(super) conversation: super::ConversationPresenter,
    pub(super) presets: super::PresetsPresenter,
    preset_selection: super::PresetsSettingsPresenter,
    pub(super) settings: std::sync::Arc<super::SettingsPresenter>,
    pub(super) characters: super::CharactersPresenter,
    pub(super) graph: super::GraphMaintenancePresenter,
    pub(super) guide_persistence: super::GuidePersistencePresenter,
    pub(super) prompt_folder: super::PromptFolderPresenter,
    pub(super) native: Option<super::NativeHubApi>,
    pub(super) speech_capture: super::speech_capture::SharedSpeechCapture,
    pub(super) telegram_admin: Option<super::TelegramPresenter>,
    pub(super) remote_voice_admin: Option<super::RemoteVoicePresenter>,
}

pub(super) fn request_status_json(row: &super::RequestView) -> Value {
    use crate::request::{ProcessingStage, RequestOutcome};
    let audio = match &row.snapshot.state {
        RequestState::Finished(RequestOutcome::Success(response)) => {
            response.audio.as_ref().map(|audio| {
                let format = match audio.format {
                    crate::voice::AudioFormat::Wave => "wave",
                };
                json!({"format": format, "size_bytes": audio.bytes.len()})
            })
        }
        _ => None,
    };
    let (state, stage, outcome, event_id) = match &row.snapshot.state {
        RequestState::Pending => ("pending", None, None, None),
        RequestState::Processing(stage) => {
            let stage = match stage {
                ProcessingStage::GeneratingText => "generating_text",
                ProcessingStage::TextReady { .. } => "text_ready",
                ProcessingStage::GeneratingVoice { .. } => "generating_voice",
                ProcessingStage::Accepting { .. } => "accepting",
            };
            ("processing", Some(stage), None, None)
        }
        RequestState::Cancelled => ("cancelled", None, None, None),
        RequestState::Finished(result) => {
            let (outcome, event_id) = match result {
                RequestOutcome::Success(response) => ("success", Some(response.event_id)),
                RequestOutcome::VoiceGenerationFailed { response, .. } => {
                    ("voice_error", Some(response.event_id))
                }
                RequestOutcome::TextGenerationFailed(_) => ("text_error", None),
                RequestOutcome::InternalError(_) => ("internal_error", None),
            };
            ("finished", None, Some(outcome), event_id)
        }
    };
    json!({
        "request_id": row.metadata.id.0,
        "character": row.metadata.character_id,
        "revision": row.snapshot.revision,
        "state": state,
        "stage": stage,
        "outcome": outcome,
        "event_id": event_id,
        "audio": audio,
        "terminal": row.snapshot.state.is_terminal(),
        "observation_error_present": row.observation_error.is_some(),
    })
}

impl PresenterProbe {
    pub(crate) fn new(
        presenter: &super::GuiPresenter,
        speech_capture: super::speech_capture::SharedSpeechCapture,
    ) -> Self {
        Self {
            #[cfg(feature = "mcp")]
            diagnostic_key: uuid::Uuid::new_v4(),
            chat: presenter.chat.clone(),
            selection: presenter.selection.clone(),
            speech_chat: presenter.speech_chat.clone(),
            runtime: presenter.ai_runtime.clone(),
            speech: presenter.speech.clone(),
            releases: presenter.releases.clone(),
            connections: presenter.connections.clone(),
            audio_input: presenter.audio_input.clone(),
            voice: presenter.settings.voice.clone(),
            guide: presenter.settings.onboarding.clone(),
            conversation: presenter.conversation.clone(),
            presets: presenter.presets.clone(),
            preset_selection: presenter.settings.presets.clone(),
            settings: presenter.settings.clone(),
            characters: presenter.characters.clone(),
            graph: presenter.graph.clone(),
            guide_persistence: presenter.guide_persistence.clone(),
            prompt_folder: presenter.prompt_folder.clone(),
            native: presenter.native_hub.clone(),
            speech_capture,
            telegram_admin: presenter.telegram.clone(),
            remote_voice_admin: presenter.remote_voice.clone(),
        }
    }

    pub(crate) async fn conversation_snapshot(
        &self,
        character: CharacterId,
        limit: usize,
        include_content: bool,
    ) -> Result<Value, String> {
        if !(1..=100).contains(&limit) {
            return Err("conversation limit must be between 1 and 100".into());
        }
        let state = self
            .conversation
            .snapshot(character)
            .await
            .map_err(|e| e.to_string())?;
        let total = state.messages.len();
        let messages = state.messages.iter().skip(total.saturating_sub(limit))
            .map(|message| {
                let role = match message.role {
                    crate::timeline::domain::MessageRole::User=>"user",
                    crate::timeline::domain::MessageRole::Assistant=>"assistant",
                    crate::timeline::domain::MessageRole::System=>"system",
                };
                let mut item = json!({"event_id":message.event_id.0,"request_id":message.request_id.map(|id|id.0),
                    "sequence":message.sequence,"role":role,"speaker":message.speaker,
                    "content_length":message.content.chars().count()});
                if include_content {
                    item["content"] = json!(message.content.chars().take(4000).collect::<String>());
                    item["content_truncated"] = json!(message.content.chars().count()>4000);
                }
                item
            }).collect::<Vec<_>>();
        Ok(
            json!({"schema_version":1,"source":"conversation_presenter_snapshot",
            "character":character,"timeline_anchor":state.at,
            "selection":{"branch_id":state.selection.branch_id.0,"generation":state.selection.generation},
            "total_visible_messages":total,"returned":messages.len(),"messages":messages,
            "preset_id":state.preset,"preset_name":state.preset_name,
            "content_included":include_content,"evidence_level":"presenter_snapshot",
            "full_stack_e2e_verified":false}),
        )
    }

    pub(crate) async fn execute(
        &self,
        action: PresenterAction,
    ) -> Result<PresenterActionResult, String> {
        use PresenterAction::*;
        let snapshot = match action {
            ChatReply { character, text } => {
                return self
                    .chat
                    .reply(character, text)
                    .map(PresenterActionResult::Request)
                    .map_err(|e| e.to_string());
            }
            ChatReact {
                character,
                event_id,
                instruction,
            } => {
                return self
                    .chat
                    .react(character, crate::identity::EventId(event_id), instruction)
                    .map(PresenterActionResult::Request)
                    .map_err(|e| e.to_string());
            }
            ChatInitiate {
                character,
                instruction,
            } => {
                return self
                    .chat
                    .initiate(character, instruction)
                    .map(PresenterActionResult::Request)
                    .map_err(|e| e.to_string());
            }
            ChatCancel { request_id } => {
                let result = self
                    .chat
                    .cancel(RequestId(request_id))
                    .map_err(|e| e.to_string())?;
                json!({"action":"chat_cancel","request_id":request_id,"result":format!("{result:?}")})
            }
            Chess { character, command } => {
                let game = self
                    .characters
                    .chess_action(character, command)
                    .await
                    .map_err(|error| error.to_string())?;
                let snapshot = game.map(|game| {
                    json!({
                        "session": game.session,
                        "revision": game.revision,
                        "player_white": game.player_white,
                        "player_turn": game.player_turn(),
                        "difficulty": game.difficulty,
                        "result": format!("{:?}", game.view.result),
                        "board": game.view.board,
                        "legal_uci": game.view.legal_uci,
                        "moves": game.moves,
                    })
                });
                json!({"action":"chess","character":character,"game":snapshot})
            }
            AudioDevices {} => {
                let devices = self
                    .audio_input
                    .devices()
                    .await
                    .map_err(|e| e.to_string())?;
                json!({"action":"audio_devices","devices":devices.into_iter().take(64)
                    .map(|d| json!({"id":d.id,"name":d.name,"backend":d.backend})).collect::<Vec<_>>()})
            }
            AudioStartTest { backend, identity } => {
                if backend.len() > 64
                    || identity.len() > 512
                    || backend.is_empty()
                    || identity.is_empty()
                {
                    return Err("invalid audio backend or device identity".into());
                }
                self.audio_input
                    .start_test(&backend, &identity)
                    .await
                    .map_err(|e| e.to_string())?;
                json!({"action":"audio_start_test","started":true})
            }
            AudioStopTest {} => {
                self.audio_input
                    .stop_test()
                    .await
                    .map_err(|e| e.to_string())?;
                json!({"action":"audio_stop_test","stopped":true})
            }
            ReleasesRefresh {} => {
                self.releases.refresh().map_err(|e| e.to_string())?;
                json!({"action":"releases_refresh","queued":true})
            }
            RuntimeRefresh {} => {
                self.runtime.refresh_status().await;
                json!({"action":"runtime_refresh","refreshed":true})
            }
            HardwareRefresh {} => {
                let inventory = tokio::task::spawn_blocking(
                    crate::ai_runtime::system_hardware::SystemHardware::detect,
                )
                .await
                .map_err(|_| "hardware detection task failed".to_string())?;
                let view = super::hardware::HardwarePresenter::present(inventory);
                json!({"action":"hardware_refresh","source":"hardware_presenter",
                    "devices":view.devices.into_iter().map(|device|json!({
                        "name":device.name,"vendor":device.vendor,"cuda":device.cuda,
                        "capability":device.capability,"memory":device.memory
                    })).collect::<Vec<_>>(),
                    "error_count":view.errors.len(),"refreshed":true})
            }
            VoiceSetVolume { volume } => {
                self.voice.volume.set(volume).map_err(|e| e.to_string())?;
                json!({"action":"voice_set_volume","value":volume.get()})
            }
            GuideSetLevel { level } => {
                self.guide_persistence
                    .change(crate::onboarding::GuideChange::Level(level))
                    .await
                    .map_err(|e| e.to_string())?;
                json!({"action":"guide_set_level","level":level,"persisted":true})
            }
            GuideSetPage { page } => {
                self.guide_persistence
                    .change(crate::onboarding::GuideChange::Page(page))
                    .await
                    .map_err(|e| e.to_string())?;
                json!({"action":"guide_set_page","page":page,"persisted":true})
            }
            GuideSetCompleted { completed } => {
                use crate::onboarding::GuideChange;

                let change = if completed {
                    GuideChange::Complete
                } else {
                    GuideChange::MarkIncomplete
                };
                self.guide_persistence
                    .change(change)
                    .await
                    .map_err(|e| e.to_string())?;
                json!({"action":"guide_set_completed","completed":completed,"persisted":true})
            }
            PresetSelect { preset_id } => {
                let id = crate::generation::PresetId(preset_id);
                self.presets
                    .require_configured(id)
                    .map_err(|e| e.to_string())?;
                self.preset_selection
                    .active
                    .set(Some(id))
                    .map_err(|e| e.to_string())?;
                json!({"action":"preset_select","preset_id":preset_id})
            }
            PresetCreateUnconfigured {} => {
                let (id, record) = self
                    .presets
                    .create_unconfigured()
                    .map_err(|e| e.to_string())?;
                json!({"action":"preset_create_unconfigured","preset_id":id.0,"name":record.name})
            }
            PresetMove { preset_id, step } => {
                if !matches!(step, -1 | 1) {
                    return Err("preset move must be -1 or +1".into());
                }
                self.presets
                    .move_one(crate::generation::PresetId(preset_id), step)
                    .map_err(|e| e.to_string())?;
                json!({"action":"preset_move","preset_id":preset_id,"step":step})
            }
            PresetDelete { preset_id } => {
                self.presets
                    .delete(crate::generation::PresetId(preset_id))
                    .map_err(|e| e.to_string())?;
                json!({"action":"preset_delete","preset_id":preset_id})
            }
            ToolSetOption { option, enabled } => {
                self.settings
                    .set_tool_option(option, enabled)
                    .map_err(|e| e.to_string())?;
                json!({"action":"tool_set_option","option":option,"enabled":enabled,
                    "settings_revision":self.settings.snapshot().map_err(|e|e.to_string())?.revision})
            }
            ToolSetDepth { depth } => {
                self.settings
                    .set_tool_depth(depth)
                    .map_err(|e| e.to_string())?;
                json!({"action":"tool_set_depth","depth":depth,
                    "settings_revision":self.settings.snapshot().map_err(|e|e.to_string())?.revision})
            }
            SpeechCapture {
                enabled,
                character,
                selection_revision,
                press_on_start,
                ffmpeg,
                ffplay,
            } => {
                if enabled {
                    let character = character.ok_or("start requires character")?;
                    let revision = selection_revision.ok_or("start requires selection_revision")?;
                    let checked_path =
                        |value: Option<std::path::PathBuf>| -> Result<std::path::PathBuf, String> {
                            let path = value.unwrap_or_default();
                            if !path.as_os_str().is_empty()
                                && (!path.is_absolute() || !path.is_file())
                            {
                                return Err(
                                    "speech capture executable must be an existing absolute file"
                                        .into(),
                                );
                            }
                            Ok(path)
                        };
                    let ffmpeg = checked_path(ffmpeg)?;
                    let ffplay = checked_path(ffplay)?;
                    self.selection
                        .start_capture_and_press(
                            super::ChatSelection {
                                character,
                                revision,
                            },
                            ffmpeg,
                            ffplay,
                            press_on_start,
                        )
                        .await?;
                    json!({"action":"speech_capture","enabled":true,
                        "character":character,"selection_revision":revision,
                        "phase":format!("{:?}",self.speech.snapshot().phase)})
                } else {
                    if character.is_some()
                        || selection_revision.is_some()
                        || ffmpeg.is_some()
                        || ffplay.is_some()
                        || press_on_start
                    {
                        return Err(
                            "stop does not accept a character, revision, path or press_on_start"
                                .into(),
                        );
                    }
                    self.selection.stop_capture().await;
                    json!({"action":"speech_capture","enabled":false,"phase":format!("{:?}",self.speech.snapshot().phase)})
                }
            }
            SpeechPushToTalk { pressed } => {
                self.selection.press(pressed).await?;
                json!({"action":"speech_push_to_talk","pressed":pressed,
                    "phase":format!("{:?}",self.speech.snapshot().phase)})
            }
            SpeechSelectModel { service, model } => {
                self.settings
                    .select_speech_model(self.native.as_ref(), service, model.clone())
                    .await?;
                json!({"action":"speech_select_model","service":service,
                    "model":model,"settings_revision":self.settings.snapshot().map_err(|e|e.to_string())?.revision})
            }
            SpeechSelectVoiceSet { selection } => {
                self.settings
                    .select_voice_set(
                        self.native.as_ref().ok_or("Native AI Hub unavailable")?,
                        selection.clone(),
                    )
                    .await?;
                json!({"action":"speech_select_voice_set","selection":selection})
            }
            SpeechCreateVoiceSetArchive { draft, path } => {
                let identity = self
                    .native
                    .as_ref()
                    .ok_or("Native AI Hub unavailable")?
                    .create_voice_set_archive(draft, path)
                    .await?;
                json!({"action":"speech_create_voice_set_archive","identity":identity})
            }
            MigrateLegacyModels {
                request,
                confirmation,
            } => {
                let operation = self
                    .native
                    .as_ref()
                    .ok_or("Native AI Hub unavailable")?
                    .start_legacy_models_migration(request, confirmation)
                    .await?;
                json!({"action":"migrate_legacy_models","operation_id":operation,"accepted":true})
            }
            SpeechImportVoiceSet { path } => {
                let operation = self
                    .native
                    .as_ref()
                    .ok_or("Native AI Hub unavailable")?
                    .start_voice_set_import(path)
                    .await?;
                json!({"action":"speech_import_voice_set","operation_id":operation,"accepted":true})
            }
            SpeechExportVoiceSet { selection, path } => {
                self.native
                    .as_ref()
                    .ok_or("Native AI Hub unavailable")?
                    .export_voice_set(selection, path)
                    .await?;
                json!({"action":"speech_export_voice_set"})
            }
            SpeechRefreshVoiceSets {} => {
                self.native
                    .as_ref()
                    .ok_or("Native AI Hub unavailable")?
                    .refresh_voice_sets()
                    .await?;
                json!({"action":"speech_refresh_voice_sets"})
            }
            SpeechInstallVoiceSet {
                selection,
                confirmation,
            } => {
                let operation = self
                    .native
                    .as_ref()
                    .ok_or("Native AI Hub unavailable")?
                    .start_voice_set_install(&selection, &confirmation)
                    .await?;
                json!({"action":"speech_install_voice_set","operation_id":operation,"accepted":true})
            }
            SpeechSelectRvc { model } => {
                self.settings
                    .select_rvc_model(
                        self.native.as_ref().ok_or("Native AI Hub unavailable")?,
                        model.clone(),
                    )
                    .await?;
                json!({"action":"speech_select_rvc","model":model})
            }
            SpeechSetVoiceConversion { model, enabled } => {
                self.settings
                    .set_tts_voice_conversion(
                        self.native.as_ref().ok_or("Native AI Hub unavailable")?,
                        &model,
                        enabled,
                    )
                    .await?;
                json!({"action":"speech_set_voice_conversion","model":model,"enabled":enabled})
            }
            SpeechSaveTts { preferences } => {
                self.settings
                    .tts
                    .save_preferences(preferences)
                    .map_err(|e| e.to_string())?;
                let telegram = if let Some(owner) = &self.telegram_admin {
                    json!(owner.refresh_voice().await?)
                } else {
                    Value::Null
                };
                json!({"action":"speech_save_tts","settings_revision":self.settings.snapshot().map_err(|e|e.to_string())?.revision,"telegram_auth":telegram})
            }
            SpeechSaveAsr {
                preferences,
                language,
            } => {
                let enabled = preferences.enabled;
                self.settings
                    .asr
                    .save_preferences(preferences, language, Some(enabled))
                    .map_err(|e| e.to_string())?;
                json!({"action":"speech_save_asr","settings_revision":self.settings.snapshot().map_err(|e|e.to_string())?.revision})
            }
            SpeechSaveCharacterVoice {
                character,
                voice_id,
            } => {
                self.settings
                    .tts
                    .save_character_voice(character, voice_id)
                    .map_err(|e| e.to_string())?;
                json!({"action":"speech_save_character_voice", "character":character,
                    "settings_revision":self.settings.snapshot().map_err(|e|e.to_string())?.revision})
            }
            TelegramConnect {
                api_id,
                api_hash,
                phone,
            } => {
                if std::env::var("NEUROMITA_ENABLE_LOCAL_TELEGRAM_AUTH").as_deref() != Ok("1") {
                    return Err("Telegram authentication over the loopback control channel is disabled; enable explicitly only on a trusted machine".into());
                }
                let owner = self
                    .telegram_admin
                    .as_ref()
                    .ok_or("Telegram administration is not configured")?;
                let status = owner.connect(&api_id, &api_hash, &phone).await?;
                json!({"action":"telegram_connect","status":status})
            }
            TelegramCode { code } => {
                if std::env::var("NEUROMITA_ENABLE_LOCAL_TELEGRAM_AUTH").as_deref() != Ok("1") {
                    return Err(
                        "Telegram authentication over the loopback control channel is disabled"
                            .into(),
                    );
                }
                let owner = self
                    .telegram_admin
                    .as_ref()
                    .ok_or("Telegram administration is not configured")?;
                let status = owner.submit_code(&code).await?;
                json!({"action":"telegram_code","status":status})
            }
            TelegramPassword { password } => {
                if std::env::var("NEUROMITA_ENABLE_LOCAL_TELEGRAM_AUTH").as_deref() != Ok("1") {
                    return Err(
                        "Telegram authentication over the loopback control channel is disabled"
                            .into(),
                    );
                }
                let owner = self
                    .telegram_admin
                    .as_ref()
                    .ok_or("Telegram administration is not configured")?;
                let status = owner.submit_password(&password).await?;
                json!({"action":"telegram_password","status":status})
            }
            TelegramDisconnect {} => {
                let owner = self
                    .telegram_admin
                    .as_ref()
                    .ok_or("Telegram administration is not configured")?;
                json!({"action":"telegram_disconnect","status":owner.disconnect().await})
            }
            TelegramRefreshVoice {} => {
                let owner = self
                    .telegram_admin
                    .as_ref()
                    .ok_or("Telegram administration is not configured")?;
                json!({"action":"telegram_refresh_voice","status":owner.refresh_voice().await?})
            }
            RemoteVoiceAdd { expected_revision } => {
                let owner = self
                    .remote_voice_admin
                    .as_ref()
                    .ok_or("Remote Voice is not configured")?;
                let result = owner
                    .change(
                        crate::remote_voice::RemoteVoiceCatalogAction::Add,
                        Some(expected_revision),
                    )
                    .map_err(|_| "remote voice catalog edit rejected")?;
                json!({"action":"remote_voice_add","status":result})
            }
            RemoteVoiceDelete { expected_revision } => {
                let owner = self
                    .remote_voice_admin
                    .as_ref()
                    .ok_or("Remote Voice is not configured")?;
                let result = owner
                    .change(
                        crate::remote_voice::RemoteVoiceCatalogAction::Delete,
                        Some(expected_revision),
                    )
                    .map_err(|_| "remote voice catalog edit rejected")?;
                json!({"action":"remote_voice_delete","status":result})
            }
            RemoteVoiceSelect {
                id,
                expected_revision,
            } => {
                let owner = self
                    .remote_voice_admin
                    .as_ref()
                    .ok_or("Remote Voice is not configured")?;
                let result = owner
                    .change(
                        crate::remote_voice::RemoteVoiceCatalogAction::Select(id),
                        Some(expected_revision),
                    )
                    .map_err(|_| "remote voice catalog edit rejected")?;
                json!({"action":"remote_voice_select","status":result})
            }
            RemoteVoiceSave {
                preset,
                expected_revision,
            } => {
                if preset.has_secret()
                    && std::env::var("NEUROMITA_ENABLE_LOCAL_REMOTE_VOICE_SECRETS").as_deref()
                        != Ok("1")
                {
                    return Err("remote voice credentials over loopback require explicit trusted-machine opt-in".into());
                }
                let owner = self
                    .remote_voice_admin
                    .as_ref()
                    .ok_or("Remote Voice is not configured")?;
                let result = owner
                    .change(
                        crate::remote_voice::RemoteVoiceCatalogAction::Patch(preset),
                        Some(expected_revision),
                    )
                    .map_err(|_| "remote voice catalog edit rejected")?;
                json!({"action":"remote_voice_save","status":result})
            }
            RemoteVoiceSelectWithSave {
                id,
                preset,
                expected_revision,
            } => {
                if preset.has_secret()
                    && std::env::var("NEUROMITA_ENABLE_LOCAL_REMOTE_VOICE_SECRETS").as_deref()
                        != Ok("1")
                {
                    return Err("remote voice credentials over loopback require explicit trusted-machine opt-in".into());
                }
                let owner = self
                    .remote_voice_admin
                    .as_ref()
                    .ok_or("Remote Voice is not configured")?;
                let status = owner
                    .change(
                        crate::remote_voice::RemoteVoiceCatalogAction::SelectWithPatch(id, preset),
                        Some(expected_revision),
                    )
                    .map_err(|_| "remote voice catalog edit rejected")?;
                json!({"action":"remote_voice_select_with_save","status":status})
            }
            RemoteVoicePreview {
                preset,
                text,
                character,
                expected_revision,
            } => {
                if preset.has_secret()
                    && std::env::var("NEUROMITA_ENABLE_LOCAL_REMOTE_VOICE_SECRETS").as_deref()
                        != Ok("1")
                {
                    return Err("remote voice credentials over loopback require explicit trusted-machine opt-in".into());
                }
                let owner = self
                    .remote_voice_admin
                    .as_ref()
                    .ok_or("Remote Voice is not configured")?;
                let result = owner
                    .preview_patch(text, character, preset, expected_revision)
                    .map_err(|_| "remote voice preview rejected")?;
                json!({"action":"remote_voice_preview","status":result})
            }
            RemoteVoiceCancel {} => {
                let owner = self
                    .remote_voice_admin
                    .as_ref()
                    .ok_or("Remote Voice is not configured")?;
                json!({"action":"remote_voice_cancel","status":owner.cancel()})
            }
            NativeRefresh {} => {
                let native = self
                    .native
                    .as_ref()
                    .ok_or("native AI Hub is not configured")?;
                native.refresh_releases().await?;
                let snapshot = native.refresh().await?;
                json!({"action":"native_refresh","revision_count":snapshot.inventory.revisions.len(),
                    "selection_count":snapshot.inventory.selections.len()})
            }
            NativeSelect {
                model_id,
                manifest_sha256,
                backend,
            } => {
                let native = self
                    .native
                    .as_ref()
                    .ok_or("native AI Hub is not configured")?;
                native.select(&model_id, &manifest_sha256, backend).await?;
                json!({"action":"native_select","model_id":model_id,"backend":backend.as_str(),
                    "manifest_sha256":manifest_sha256})
            }
            NativeActivate {
                model_id,
                service,
                revision,
            } => {
                let native = self
                    .native
                    .as_ref()
                    .ok_or("native AI Hub is not configured")?;
                let worker = match service {
                    Some(service) => {
                        native
                            .activate_exact_for_service(service, &model_id, &revision)
                            .await?
                    }
                    None => native.activate_generic_exact(&model_id, &revision).await?,
                };
                json!({"action":"native_activate","model_id":worker.model_id,
                    "session_id":worker.session_id,"phase":format!("{:?}",worker.phase),
                    "service":service})
            }
            NativeStop {
                model_id,
                service,
                revision,
            } => {
                let native = self
                    .native
                    .as_ref()
                    .ok_or("native AI Hub is not configured")?;
                match service {
                    Some(service) => {
                        native
                            .deactivate_exact_for_service(service, &model_id, &revision)
                            .await?
                    }
                    None => {
                        native
                            .deactivate_generic_exact(&model_id, &revision)
                            .await?
                    }
                }
                json!({"action":"native_stop","model_id":model_id,"service":service})
            }
            NativeWorkerWeightsInstall { request } => {
                let native = self
                    .native
                    .as_ref()
                    .ok_or("native AI Hub is not configured")?;
                let operation = native.start_worker_weights(&request).await?;
                json!({"action":"native_worker_weights_install","operation_id":operation,
                    "model_id":request.model_id,"accepted":true})
            }
            NativeWorkerExecutionSave {
                package_id,
                archive_sha256,
                model_id,
                backend,
                gpu_luid,
            } => {
                let native = self
                    .native
                    .as_ref()
                    .ok_or("native AI Hub is not configured")?;
                let saved = native
                    .save_worker_execution(
                        &package_id,
                        &archive_sha256,
                        &model_id,
                        backend,
                        gpu_luid.as_deref(),
                    )
                    .await?;
                json!({"action":"native_worker_execution_save","model_id":model_id,"saved":saved})
            }
            NativeWorkerKnowledgeSelect { service, model } => {
                let native = self
                    .native
                    .as_ref()
                    .ok_or("native AI Hub is not configured")?;
                self.settings
                    .select_indexed_knowledge_model(native, service, model)
                    .await?;
                json!({"action":"native_worker_knowledge_select","restart_required":false})
            }
            NativeWorkerKnowledgeSave { selection } => {
                self.settings
                    .save_native_knowledge(self.native.as_ref(), selection)
                    .await?;
                json!({"action":"native_worker_knowledge_save","restart_required":false})
            }
            NativeIndexedWorkerStart {
                request,
                backend,
                gpu_luid,
            } => {
                let native = self
                    .native
                    .as_ref()
                    .ok_or("native AI Hub is not configured")?;
                let worker = native
                    .start_indexed_worker(&request, backend, gpu_luid.as_deref())
                    .await?;
                json!({"action":"native_indexed_worker_start","model_id":worker.model_id,
                    "session_id":worker.session_id,"phase":format!("{:?}",worker.phase),"backend":worker.backend})
            }
            NativeIndexedWorkerStop { session_id } => {
                let native = self
                    .native
                    .as_ref()
                    .ok_or("native AI Hub is not configured")?;
                native.stop_indexed_worker(session_id).await?;
                json!({"action":"native_indexed_worker_stop","session_id":session_id})
            }
            NativeIndexedWorkerProbe { session_id, probe } => {
                let native = self
                    .native
                    .as_ref()
                    .ok_or("native AI Hub is not configured")?;
                let result = native.infer_worker_probe(session_id, probe).await?;
                json!({"action":"native_indexed_worker_probe","session_id":session_id,"probe":result})
            }
            NativeCudaRuntimeInstall { revision } => {
                let native = self
                    .native
                    .as_ref()
                    .ok_or("native AI Hub is not configured")?;
                let operation_id = native.start_cuda_runtime_install(&revision).await?;
                json!({"action":"native_cuda_runtime_install","revision":revision,"operation_id":operation_id})
            }
            NativeTensorRtRuntimeInstall {
                revision,
                license_accepted,
            } => {
                let native = self
                    .native
                    .as_ref()
                    .ok_or("native AI Hub is not configured")?;
                let operation_id = native
                    .start_tensorrt_runtime_install(&revision, license_accepted)
                    .await?;
                json!({"action":"native_tensor_rt_runtime_install","revision":revision,"operation_id":operation_id})
            }
            NativeWorkerRemove {
                package_id,
                archive_sha256,
                model_id,
            } => {
                let native = self
                    .native
                    .as_ref()
                    .ok_or("native AI Hub is not configured")?;
                let warning = native
                    .remove_worker(&package_id, &archive_sha256, model_id.as_deref())
                    .await?;
                json!({"action":"native_worker_remove","package_id":package_id,
                    "model_id":model_id,"warning":warning})
            }
            NativeWorkerPackageInstall {
                package_id,
                archive_sha256,
                backend,
            } => {
                let native = self
                    .native
                    .as_ref()
                    .ok_or("native AI Hub is not configured")?;
                let reused = native
                    .install_worker_package(&package_id, &archive_sha256, backend)
                    .await?;
                json!({"action":"native_worker_package_install","package_id":package_id,
                    "archive_sha256":archive_sha256,"backend":backend,"reused":reused})
            }
            NativeInstall {
                model_id,
                manifest_sha256,
                backend,
            } => {
                let native = self
                    .native
                    .as_ref()
                    .ok_or("native AI Hub is not configured")?;
                let operation_id = native
                    .start_download(
                        crate::ai_runtime::native_download_operation::NativeDownloadSelection {
                            model_id: model_id.clone(),
                            manifest_sha256: manifest_sha256.clone(),
                            backend,
                        },
                    )
                    .await?;
                json!({"action":"native_install","operation_id":operation_id,
                    "model_id":model_id,"manifest_sha256":manifest_sha256,"backend":backend.as_str(),
                    "accepted":true})
            }
            NativeCancelInstall {} => {
                let native = self
                    .native
                    .as_ref()
                    .ok_or("native AI Hub is not configured")?;
                let requested = native.cancel_download().await;
                json!({"action":"native_cancel_install","cancel_requested":requested})
            }
            PresetUpdateConnection {
                preset_id,
                expected_revision,
                name,
                template_id,
                endpoint,
                model,
                temperature,
                max_output_tokens,
                timeout_ms,
                stream,
                max_retries,
                send_temperature,
                send_max_output_tokens,
                api_key,
            } => {
                use crate::generation::{
                    PresetConnectionEdit, PresetDefinition, PresetGenerationEdit, PresetId,
                    PresetProtocol, SecretKey,
                };
                if name.trim().is_empty()
                    || name.len() > 256
                    || endpoint.len() > 2048
                    || model.len() > 256
                    || template_id.len() > 64
                    || max_retries > 4
                    || api_key
                        .as_ref()
                        .is_some_and(|key| key.len() > 16384 || key.is_empty())
                {
                    return Err("invalid API preset connection parameters".into());
                }
                let connection = if template_id.is_empty() {
                    if api_key.is_some() {
                        return Err("unconfigured preset cannot accept API key".into());
                    }
                    None
                } else {
                    let template = super::PresetsPresenter::template(&template_id)
                        .map_err(|e| e.to_string())?;
                    let existing_credential = self
                        .presets
                        .list()
                        .into_iter()
                        .find(|(id, _)| id.0 == preset_id)
                        .and_then(|(_, record)| match record.definition {
                            PresetDefinition::Gemini(config)
                                if template.protocol == PresetProtocol::Gemini =>
                            {
                                Some(config.credential)
                            }
                            PresetDefinition::OpenAi(config)
                                if template.protocol == PresetProtocol::OpenAi(config.protocol) =>
                            {
                                config.credential
                            }
                            _ => None,
                        });
                    Some(PresetGenerationEdit {
                        parameters: None,
                        routing: None,
                        transforms: None,
                        advanced: None,
                        protocol: template.protocol,
                        send_temperature,
                        send_max_output_tokens,
                        stream,
                        max_retries,
                        endpoint,
                        model,
                        credential: existing_credential.or(Some(template.credential)),
                        temperature,
                        max_output_tokens,
                        timeout_ms,
                    })
                };
                self.presets
                    .update_connection_checked(
                        PresetId(preset_id),
                        expected_revision,
                        PresetConnectionEdit {
                            resilience: None,
                            name,
                            connection,
                            key: api_key.map(SecretKey::new),
                        },
                    )
                    .map_err(|e| e.to_string())?;
                let revision = self.presets.snapshot().revision;
                json!({"action":"preset_update_connection","preset_id":preset_id,
                    "revision":revision,"credential_secret_returned":false})
            }
        };
        Ok(PresenterActionResult::Snapshot(json!({
            "source":"gui_presenter", "evidence_level":"presenter_command",
            "full_stack_e2e_verified":false,"result":snapshot
        })))
    }

    pub(crate) fn request_inspect(&self, request_id: uuid::Uuid) -> Value {
        let model = self.chat.snapshot();
        let row = model
            .requests
            .iter()
            .find(|row| row.metadata.id.0 == request_id);
        let request = row.map(request_status_json);
        json!({
            "schema_version": 1,
            "source": "chat_presenter_snapshot",
            "request_id": request_id,
            "presenter_revision": model.revision,
            "observed": request.is_some(),
            "request": request,
            "note": "not observed means absent from this bounded presenter view, not absent from Core",
            "evidence_level": "core_ipc_only",
            "full_stack_e2e_verified": false,
        })
    }

    pub(crate) fn inspect(
        &self,
        surface: PresenterSurface,
        character: Option<CharacterId>,
    ) -> Result<Value, &'static str> {
        match surface {
            PresenterSurface::Chat => {
                let character = character.ok_or("chat inspection requires a character")?;
                let model = self.chat.snapshot();
                let mut pending = 0;
                let mut processing = 0;
                let mut terminal = 0;
                for row in model
                    .requests
                    .iter()
                    .filter(|r| r.metadata.character_id == character)
                {
                    match &row.snapshot.state {
                        RequestState::Pending => pending += 1,
                        RequestState::Processing(_) => processing += 1,
                        RequestState::Finished(_) | RequestState::Cancelled => terminal += 1,
                    }
                }
                Ok(json!({
                    "schema_version": 1,
                    "surface": "chat",
                    "source": "chat_presenter_snapshot",
                    "revision": model.revision,
                    "closed": model.closed,
                    "character": character,
                    "requests": {"pending":pending,"processing":processing,"terminal":terminal,
                        "total":pending + processing + terminal},
                    "discovery_error_present": model.discovery_error.is_some(),
                    "privacy": "per-character structural counts only, no message bodies or request IDs",
                }))
            }
            PresenterSurface::AiRuntime => {
                if character.is_some() {
                    return Err("ai_runtime does not accept character");
                }
                let snapshot = self.runtime.snapshot();
                let services = [
                    AiService::Tts,
                    AiService::Asr,
                    AiService::Embedding,
                    AiService::Reranker,
                    AiService::Beats,
                ]
                .into_iter()
                .map(|service| {
                    let state = snapshot.service(service);
                    let phase = match state.phase {
                        RuntimePhase::Stopped => "stopped",
                        RuntimePhase::Starting => "starting",
                        RuntimePhase::WorkerRunning => "worker_running",
                        RuntimePhase::ModelReady => "model_ready",
                        RuntimePhase::Failed => "failed",
                    };
                    json!({"service":service,"phase":phase,
                        "generation":state.generation,
                        "model_ready":state.phase == RuntimePhase::ModelReady,
                        "has_error":state.last_error.is_some(),
                        "recovery_exhausted":state.recovery.as_ref().is_some_and(|r| r.exhausted)})
                })
                .collect::<Vec<_>>();
                Ok(json!({"schema_version":1,"surface":"ai_runtime",
                    "source":"runtime_state_presenter_snapshot", "services":services,
                    "privacy":"no model identifiers, secrets or provider error text"}))
            }
            PresenterSurface::Speech => {
                if character.is_some() {
                    return Err("speech inspection does not accept character");
                }
                use crate::audio::controller::SpeechSessionPhase;
                let snapshot = self.speech.snapshot();
                let phase = match snapshot.phase {
                    SpeechSessionPhase::Stopped => "stopped",
                    SpeechSessionPhase::Starting => "starting",
                    SpeechSessionPhase::Listening => "listening",
                    SpeechSessionPhase::Stopping => "stopping",
                    SpeechSessionPhase::Failed => "failed",
                };
                Ok(json!({"schema_version":1,"surface":"speech",
                    "source":"speech_session_presenter_snapshot","phase":phase,
                    "has_error":snapshot.last_error.is_some(),"privacy":"no audio or transcript"}))
            }
            PresenterSurface::Releases => {
                if character.is_some() {
                    return Err("releases inspection does not accept character");
                }
                use super::ReleaseLoadState;
                let snapshot = self.releases.snapshot();
                let phase = match snapshot.state {
                    ReleaseLoadState::Idle => "idle",
                    ReleaseLoadState::Loading => "loading",
                    ReleaseLoadState::Ready => "ready",
                    ReleaseLoadState::Failed(_) => "failed",
                };
                Ok(json!({"schema_version":1,"surface":"releases",
                    "source":"releases_presenter_snapshot","phase":phase,
                    "closed":snapshot.closed,"record_count":snapshot.records.len(),
                    "privacy":"no release body or errors"}))
            }
            PresenterSurface::AudioInput => {
                if character.is_some() {
                    return Err("audio_input does not accept character");
                }
                let monitor = self.audio_input.observe_test();
                let status = monitor.borrow().clone();
                Ok(
                    json!({"schema_version":1,"surface":"audio_input", "source":"audio_input_presenter",
                    "running":status.running,"level":status.level,"peak":status.peak,"level_scale":"dbfs_-60_to_0",
                    "device":status.device,"has_error":status.error.is_some(),
                    "privacy":"no audio samples or error text"}),
                )
            }
            PresenterSurface::Presets => {
                if character.is_some() {
                    return Err("presets does not accept character");
                }
                let view = self.presets.snapshot();
                let revision = view.revision;
                let records = view.records.iter().take(256)
                    .map(|record| json!({"id":record.id.0,"name":record.name,
                        "configured":record.configured,"template_id":record.template_id,
                        "model":record.model,"endpoint":record.endpoint,
                        "temperature":record.temperature,"max_output_tokens":record.max_output_tokens,
                        "timeout_ms":record.timeout_ms,"stream":record.stream,
                        "max_retries":record.max_retries,"send_temperature":record.send_temperature,
                        "send_max_output_tokens":record.send_max_output_tokens,
                        "credential_present":record.api_key.as_ref().is_some_and(|key| !key.expose().is_empty()),
                        "credential_error_present":record.credential_error.is_some()}))
                    .collect::<Vec<_>>();
                Ok(
                    json!({"schema_version":1,"surface":"presets","source":"presets_presenter",
                    "active_preset_id":self.preset_selection.active.get(),"revision":revision,"records":records,
                    "privacy":"no provider credentials or prompt templates"}),
                )
            }
            PresenterSurface::Voice => {
                if character.is_some() {
                    return Err("voice does not accept character");
                }
                Ok(
                    json!({"schema_version":1,"surface":"voice","source":"voice_settings_presenter",
                    "volume":self.voice.volume.get().get(),
                    "in_game":self.voice.in_game.get(),"in_launcher":self.voice.in_launcher.get(),
                    "privacy":"voice configuration, no provider secrets"}),
                )
            }
            PresenterSurface::Guide => {
                if character.is_some() {
                    return Err("guide does not accept character");
                }
                Ok(
                    json!({"schema_version":1,"surface":"guide","source":"onboarding_settings_presenter",
                    "level":self.guide.guide_level.get(),"page":self.guide.guide_page.get(),
                    "completed":self.guide.guide_completed.get()}),
                )
            }
            PresenterSurface::RemoteVoice => {
                if character.is_some() {
                    return Err("remote_voice does not accept character");
                }
                let owner = self
                    .remote_voice_admin
                    .as_ref()
                    .ok_or("Remote Voice is not configured")?;
                Ok(
                    json!({"schema_version":1,"surface":"remote_voice", "source":"remote_voice_admin",
                    "state":owner.snapshot(), "privacy":"no API credentials, preview text or audio"}),
                )
            }
            PresenterSurface::TelegramAuth => {
                if character.is_some() {
                    return Err("telegram_auth does not accept character");
                }
                let owner = self
                    .telegram_admin
                    .as_ref()
                    .ok_or("Telegram administration is not configured")?;
                Ok(
                    json!({"schema_version":1,"surface":"telegram_auth","source":"telegram_admin", "state":owner.snapshot(),
                    "privacy":"no account identifier, API ID/hash, phone, login code, password or session token"}),
                )
            }
            PresenterSurface::Connections => {
                if character.is_some() {
                    return Err("connections does not accept character");
                }
                let state = self.connections.snapshot();
                Ok(json!({"schema_version":1,"surface":"connections",
                    "source":"connections_presenter_server_handle",
                    "running":state.running,"connected_clients":state.connected_clients,
                    "accepted_connections":state.accepted_connections,
                    "has_error":state.last_error.is_some(),
                    "privacy":"no client addresses or error text"}))
            }
        }
    }
}
