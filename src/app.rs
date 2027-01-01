pub use crate::knowledge::historical_recall;
pub mod standalone;

use std::{
    collections::{BTreeMap, HashMap},
    num::NonZeroUsize,
    path::Path,
    sync::{Arc, Mutex},
};

use thiserror::Error;
use tokio::{
    sync::{mpsc, oneshot},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub use crate::runtime::ApplicationStatus;

use crate::{
    ai_runtime::{
        installation_owner::InstallationOwner,
        live_speech::{LiveSpeechRuntime, watch_speech_settings},
        native_service::AiHubNativeService,
        native_speech::{RoutedSpeechTranscriber, RoutedSpeechVoice},
        service_workers::ServiceWorkerRegistry,
    },
    character::{CharacterHandle, CharacterId, CharacterRegistry, ReminderBridge},
    finetune::{FineTuneCollector, FineTuneError, FineTuneSettings},
    game_link::{GameBeatConfig, GameLinkConfig, GameLinkHandle, GameLinkLifecycle},
    games::GamePolicy,
    generation::{
        GenerationPreset, JsonPresetRepository, PresetCatalog, PresetCatalogError, PresetId,
        PresetRepository, ResponseGenerator,
    },
    identity::EventId,
    interaction::{TurnIntent, UserInput},
    knowledge::{KnowledgeRetrieval, embedding::EmbeddingError, runtime::KnowledgeRuntime},
    lifecycle::Lifecycle,
    migration::{MigrationError, StartupMigrationError, StartupMigrations},
    presentation::{
        CharactersPresenter, ConnectionsPresenter, ConversationPresenter, GuiPresenter,
        PresenterRunner, PresetsPresenter, ReleasesPresenter, SettingsPresenter,
        speech_capture::SharedSpeechCapture,
    },
    prompts::PromptCatalog,
    reminders::{ReminderConfig, ReminderService},
    request::{
        ChatApiState, MessageHandler, ProviderDispatchFence, RegenerateCancellation,
        RegenerateProtocol, RequestId, RequestIngress, RequestRegistry, SubmitError,
    },
    runtime::{self, ApiBindings, RuntimeLease},
    server::{ServerConfig, ServerHandle},
    settings::{
        AppSettings, LeasedJsonSettingsRepository, MemorySettingsRepository, SettingsConfig,
        SettingsError, SettingsInstanceLease, SettingsLifecycle, SettingsSource,
        SettingsStartupMigration,
    },
    timeline::{
        RegenerateConfigurationReference, RegenerateRecoveryOutcome, RegenerateSource,
        SameBranchRegenerateReceipt, SessionTimeline, TimelineConfig, TimelineEvent,
        conversation::ConversationMessage,
        domain::{BranchId, TimelineError, TimelineFact},
        ingress::SemanticBatch,
        message_actions::MessageAction,
        selection::{TimelineAdmission, TimelineSelection},
    },
    voice::{UnavailableVoiceProvider, VoiceProvider},
};

// Infrastructure lease ownership follows the persistent repository lifetime;
// the generation domain never needs to know about lock files.
struct LeasedPresetRepository {
    inner: JsonPresetRepository,
    _lease: crate::preset_transfer::PresetStorageLease,
}

impl PresetRepository for LeasedPresetRepository {
    fn load(&self) -> Result<Option<crate::generation::StoredPresets>, PresetCatalogError> {
        self.inner.load()
    }

    fn save(&self, value: &crate::generation::StoredPresets) -> Result<(), PresetCatalogError> {
        self.inner.save(value)
    }

    fn save_report(
        &self,
        value: &crate::generation::StoredPresets,
    ) -> Result<crate::portable::PublicationDurability, PresetCatalogError> {
        self.inner.save_report(value)
    }
}

pub struct RuntimeLimits {
    pub request_queue: NonZeroUsize,
    pub discovery_buffer: NonZeroUsize,
    pub character_commands: NonZeroUsize,
    pub presenter_updates: NonZeroUsize,
    pub retained_finished: NonZeroUsize,
}

pub struct ApplicationConfig {
    pub releases: Arc<dyn crate::releases::ReleaseFeed>,
    download_sources_root: Option<std::path::PathBuf>,
    request_diagnostics_root: Option<std::path::PathBuf>,
    pub migrations: StartupMigrations,
    pub presets: PresetCatalog,
    pub prompts: Option<Arc<PromptCatalog>>,
    pub generator: ResponseGenerator,
    pub knowledge: KnowledgeRetrieval,
    pub graph_extractor: Option<Arc<dyn crate::knowledge::graph::GraphExtractor>>,
    pub limits: RuntimeLimits,
    pub voice: Arc<dyn VoiceProvider>,
    /// Optional dedicated remote voice catalog; enabled only by the desktop host.
    pub remote_voice_store: Option<std::path::PathBuf>,
    pub telegram_admin: Option<Arc<crate::telegram_admin::TelegramAdmin>>,
    pub ai_hub_install_root: Option<std::path::PathBuf>,
    pub settings: SettingsConfig,
    settings_instance: Option<Arc<SettingsInstanceLease>>,
    pub timeline: TimelineConfig,
    pub timeline_assets: Option<Arc<crate::timeline::storage::assets::TimelineAssetStore>>,
    pub video_capture: Option<crate::video_capture::VideoCapture>,
    pub server: ServerConfig,
    pub game_link: Option<GameLinkConfig>,
    /// Optional, explicitly scoped game Beat Sync; disabled by default.
    pub game_beats: Option<GameBeatConfig>,
    /// Desktop profile-owned Beat Sync cache; mutually exclusive with fixed scope.
    pub profile_beat_cache: Option<std::path::PathBuf>,
    pub finetune: Option<FineTuneSettings>,
    /// Explicit gates for the character-owned mini-games.
    pub games: GamePolicy,
    pub reminders: ReminderConfig,
}

impl ApplicationConfig {
    pub fn minimal(
        preset: GenerationPreset,
        generator: ResponseGenerator,
        limits: RuntimeLimits,
        bind: std::net::SocketAddr,
    ) -> Self {
        Self::with_catalog(PresetCatalog::single(preset), generator, limits, bind)
    }

    fn with_catalog(
        presets: PresetCatalog,
        generator: ResponseGenerator,
        limits: RuntimeLimits,
        bind: std::net::SocketAddr,
    ) -> Self {
        Self {
            releases: Arc::new(crate::releases::GithubReleaseFeed::default()),
            download_sources_root: None,
            request_diagnostics_root: None,
            migrations: StartupMigrations::new(),
            server: ServerConfig::local_control(bind),
            game_link: None,
            game_beats: None,
            profile_beat_cache: None,
            timeline: TimelineConfig::Transient,
            timeline_assets: None,
            video_capture: None,
            presets,
            prompts: None,
            generator,
            knowledge: KnowledgeRetrieval::lexical(),
            graph_extractor: None,
            limits,
            voice: Arc::new(UnavailableVoiceProvider),
            remote_voice_store: None,
            telegram_admin: None,
            ai_hub_install_root: None,
            settings: SettingsConfig {
                source: SettingsSource::initial(AppSettings::initial_profile()),
                repository: Arc::new(MemorySettingsRepository::new()),
            },
            settings_instance: None,
            finetune: None,
            games: GamePolicy::default(),
            reminders: ReminderConfig::system(),
        }
    }

    /// Supply an explicitly selected, typed graph extraction backend.
    /// Without one, Graph Reindex fails closed instead of synthesizing relations.
    pub fn with_graph_extractor(
        mut self,
        extractor: Arc<dyn crate::knowledge::graph::GraphExtractor>,
    ) -> Self {
        self.graph_extractor = Some(extractor);
        self
    }

    pub fn with_prompt_catalog(mut self, catalog: PromptCatalog) -> Self {
        self.prompts = Some(Arc::new(catalog));
        self
    }

    /// Enable Core-owned installation admission for an explicitly configured data root.
    pub fn with_ai_hub_install_root(mut self, root: std::path::PathBuf) -> Self {
        self.ai_hub_install_root = Some(root);
        self
    }

    pub fn persistent(
        preset: GenerationPreset,
        generator: ResponseGenerator,
        limits: RuntimeLimits,
        bind: std::net::SocketAddr,
        data_directory: &Path,
    ) -> Result<Self, ApplicationError> {
        Self::persistent_catalog(
            BTreeMap::from([(PresetId(0), preset)]),
            generator,
            limits,
            bind,
            data_directory,
        )
    }

    /// Starts administration/history without inventing a generation preset.
    /// Submitting generation before selecting a valid preset remains an error.
    pub fn persistent_unconfigured(
        generator: ResponseGenerator,
        limits: RuntimeLimits,
        bind: std::net::SocketAddr,
        data_directory: &Path,
    ) -> Result<Self, ApplicationError> {
        Self::persistent_catalog(BTreeMap::new(), generator, limits, bind, data_directory)
    }

    fn persistent_catalog(
        runtime: BTreeMap<PresetId, GenerationPreset>,
        generator: ResponseGenerator,
        limits: RuntimeLimits,
        bind: std::net::SocketAddr,
        data_directory: &Path,
    ) -> Result<Self, ApplicationError> {
        std::fs::create_dir_all(data_directory)?;
        let instance = Arc::new(
            SettingsInstanceLease::acquire(data_directory)
                .map_err(|error| SettingsError::Storage(error.to_string()))?,
        );
        let preset_lease = crate::preset_transfer::PresetActivation::runtime_lease(data_directory)?;
        let settings_path = data_directory.join("settings.json");
        let source = match std::fs::metadata(&settings_path) {
            Ok(_) => SettingsSource::Stored,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                SettingsSource::initial(AppSettings::initial_profile())
            }
            Err(error) => return Err(error.into()),
        };
        let mut config =
            Self::with_catalog(PresetCatalog::new(BTreeMap::new()), generator, limits, bind);
        config.request_diagnostics_root = Some(data_directory.join("RequestContexts"));
        config.timeline = TimelineConfig::Persistent {
            database: data_directory.join("timeline.sqlite3"),
        };
        config.timeline_assets = Some(Arc::new(
            crate::timeline::storage::assets::TimelineAssetStore::new(
                data_directory.join("TimelineAssets"),
                crate::timeline::storage::assets::DESKTOP_ASSET_LIMIT,
            )?,
        ));
        let repository: Arc<dyn PresetRepository> = Arc::new(LeasedPresetRepository {
            inner: JsonPresetRepository::new(data_directory.join("presets.json")),
            _lease: preset_lease,
        });
        let credentials = crate::generation::ApplicationPresetCredentials::new(
            data_directory.join("preset-credentials.json"),
        );
        credentials.secure_existing()?;
        config.presets = PresetCatalog::open(runtime, repository, Arc::new(credentials))?;
        config.settings = SettingsConfig {
            source,
            repository: Arc::new(LeasedJsonSettingsRepository::new(
                settings_path,
                Arc::clone(&instance),
            )),
        };
        config.settings_instance = Some(instance);
        let finetune_path = data_directory.join("finetune.json");
        config.finetune = match std::fs::metadata(&finetune_path) {
            Ok(_) => Some(FineTuneSettings::load(&finetune_path)?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        Ok(config)
    }
}

#[derive(Debug, Error)]
pub enum ApplicationError {
    #[error("application is starting, running or stopping")]
    Busy,
    #[error("application task failed: {0}")]
    Task(String),
    #[error(transparent)]
    MigrationPlan(#[from] MigrationError),
    #[error(transparent)]
    StartupMigration(#[from] StartupMigrationError),
    #[error(transparent)]
    Settings(#[from] SettingsError),
    #[error(transparent)]
    Presets(#[from] PresetCatalogError),
    #[error(transparent)]
    PresetActivation(#[from] crate::preset_transfer::PresetActivationError),
    #[error(transparent)]
    FineTune(#[from] FineTuneError),
    #[error(transparent)]
    Timeline(#[from] TimelineError),
    #[error(transparent)]
    Assets(#[from] crate::timeline::storage::assets::TimelineAssetError),
    #[error(transparent)]
    Knowledge(#[from] EmbeddingError),
    #[error("server: {0}")]
    Server(#[from] std::io::Error),
}

pub struct ApplicationLifecycle {
    #[cfg(feature = "mcp")]
    mcp_status: tokio::sync::watch::Receiver<crate::mcp::McpStatus>,
    bindings: Arc<ApiBindings>,
    timeline: Arc<Mutex<SessionTimeline>>,
    presenter: GuiPresenter,
    personal_api: Arc<ChatApiState>,
    server: ServerHandle,
    game_link: Option<GameLinkHandle>,
    finetune: Option<FineTuneCollector>,
    speech: Option<Arc<dyn crate::audio::session::SpeechTranscriber>>,
    audio_input: Arc<crate::audio::input_owner::AudioInputOwner>,
    speech_controller: Arc<tokio::sync::Mutex<crate::audio::controller::SpeechSessionController>>,
    speech_capture: SharedSpeechCapture,
    ai_hub_native: Option<Arc<AiHubNativeService>>,
    installation: Option<Arc<InstallationOwner>>,
    id: Uuid,
    stop: CancellationToken,
    completion: Option<oneshot::Receiver<Result<(), ApplicationError>>>,
}

/// The top-level owner samples Timeline after local notifications or an
/// occasional idle poll. Notifications only schedule a read; a foreign SQLite
/// writer never has to deliver them. No provider request is made here.
fn reconcile_semantic_knowledge(
    projection: &crate::timeline::memory_expiry::SharedMemoryProjection,
    timeline: &Mutex<SessionTimeline>,
    knowledge: &KnowledgeRetrieval,
    character: CharacterId,
) -> Result<(), String> {
    if !knowledge.tracks_character(character) {
        return Ok(());
    }
    let timeline = timeline.lock().map_err(|error| error.to_string())?;
    let turn = timeline
        .current_primary_turn(character)
        .map_err(|error| error.to_string())?;
    if !knowledge.needs_authoritative_refresh(character, turn) {
        return Ok(());
    }
    let memories = projection
        .snapshot(&timeline, turn)
        .map_err(|error| error.to_string())?;
    knowledge
        .refresh_authoritative(character, turn, &memories)
        .map_err(|error| error.to_string())
}

async fn run_semantic_knowledge_reconciler(
    projection: crate::timeline::memory_expiry::SharedMemoryProjection,
    timeline: Arc<Mutex<SessionTimeline>>,
    knowledge: Arc<KnowledgeRuntime>,
    character: CharacterId,
    mut memories: tokio::sync::watch::Receiver<u64>,
    mut context: tokio::sync::watch::Receiver<u64>,
    stop: CancellationToken,
) {
    let mut interval = tokio::time::interval(std::time::Duration::from_secs(3));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            biased;
            _ = stop.cancelled() => break,
            changed = memories.changed() => if changed.is_err() { break; },
            changed = context.changed() => if changed.is_err() { break; },
            _ = interval.tick() => {},
        }
        let Some(knowledge) = knowledge.try_read() else {
            continue;
        };
        if let Err(error) =
            reconcile_semantic_knowledge(&projection, &timeline, &knowledge, character)
        {
            tracing::warn!(%character, %error, "authoritative semantic cache refresh deferred");
        }
    }
}

#[cfg(feature = "sqlite-system")]
async fn observe_persistent_timeline(
    timeline: Arc<Mutex<SessionTimeline>>,
    registry: Arc<RequestRegistry>,
    stop: CancellationToken,
) {
    let mut interval = tokio::time::interval(std::time::Duration::from_millis(150));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut observed: Option<crate::timeline::PersistentTimelineObservation> = None;
    loop {
        tokio::select! {
            biased;
            _ = stop.cancelled() => break,
            _ = interval.tick() => {},
        }
        let previous = observed
            .as_ref()
            .map(|state| (state.selection, state.revision));
        let timeline = Arc::clone(&timeline);
        match tokio::task::spawn_blocking(move || {
            timeline
                .lock()
                .expect("timeline lock poisoned")
                .refresh_persistent_timeline(previous)
        })
        .await
        {
            Ok(Ok(Some(state))) => observed = Some(state),
            Ok(Ok(None)) => {}
            Ok(Err(error)) => {
                tracing::warn!(%error, "persistent Timeline observation failed");
                continue;
            }
            Err(error) => {
                tracing::error!(%error, "persistent Timeline observation stopped");
                break;
            }
        }
        if let Some(state) = &observed {
            registry.cancel_outdated_timeline_requests(state);
        }
    }
}

struct TimelineRequestIngress {
    timeline: Arc<Mutex<SessionTimeline>>,
    isolated_history: bool,
}

impl ProviderDispatchFence for TimelineRequestIngress {
    fn validate_knowledge(
        &self,
        turn: crate::timeline::selection::TimelineTurn,
        latest: bool,
    ) -> Result<(), TimelineError> {
        self.timeline
            .lock()
            .map_err(|_| TimelineError::Storage("timeline mutex poisoned".into()))?
            .assert_knowledge_turn(turn, latest)
    }

    fn before_provider(
        &self,
        request: RequestId,
        admission: TimelineAdmission,
        protocol: Option<RegenerateProtocol>,
    ) -> Result<(), String> {
        if protocol.is_none() {
            return Ok(());
        }
        let mut timeline = self
            .timeline
            .lock()
            .map_err(|_| "timeline mutex poisoned".to_owned())?;
        let child = admission.selection.branch_id;
        if protocol == Some(RegenerateProtocol::SameBranch) {
            return timeline
                .permit_same_branch_regenerate_dispatch(child, request, admission.selection)
                .map(|_| ())
                .map_err(|error| error.to_string());
        }
        let Some(receipt) = timeline
            .regenerate_admission_receipt(child)
            .map_err(|error| error.to_string())?
        else {
            return Ok(());
        };
        if receipt.request != request {
            return Ok(());
        }
        timeline
            .permit_regenerate_dispatch(child, request, admission.selection)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
}

impl RegenerateCancellation for TimelineRequestIngress {
    fn abandon_regenerate(
        &self,
        request: RequestId,
        admission: TimelineAdmission,
    ) -> Result<(), crate::timeline::domain::TimelineError> {
        self.timeline
            .lock()
            .map_err(|_| {
                crate::timeline::domain::TimelineError::Storage(
                    "timeline mutex poisoned".to_owned(),
                )
            })?
            .abandon_regenerate_request(admission.selection.branch_id, request, admission.selection)
            .map(|_| ())
    }
    fn inspect_regenerate(
        &self,
        child: BranchId,
        request: RequestId,
    ) -> Result<crate::timeline::RegenerateRecoverySnapshot, crate::timeline::domain::TimelineError>
    {
        self.timeline
            .lock()
            .map_err(|_| TimelineError::Storage("timeline mutex poisoned".to_owned()))?
            .reconcile_regenerate(child, request)
    }

    fn abandon_same_branch_regenerate(
        &self,
        request: RequestId,
        admission: TimelineAdmission,
    ) -> Result<(), TimelineError> {
        self.timeline
            .lock()
            .map_err(|_| TimelineError::Storage("timeline mutex poisoned".to_owned()))?
            .abandon_same_branch_regenerate_request(admission.selection.branch_id, request)
            .map(|_| ())
    }

    fn inspect_same_branch_regenerate(
        &self,
        branch: BranchId,
        request: RequestId,
    ) -> Result<RegenerateRecoveryOutcome, TimelineError> {
        self.timeline
            .lock()
            .map_err(|_| TimelineError::Storage("timeline mutex poisoned".to_owned()))?
            .reconcile_same_branch_regenerate(branch, request)
            .map(|snapshot| snapshot.outcome)
    }

    fn abandon_orphaned_same_branch_regenerate(
        &self,
        branch: BranchId,
        request: RequestId,
    ) -> Result<RegenerateRecoveryOutcome, TimelineError> {
        let mut timeline = self
            .timeline
            .lock()
            .map_err(|_| TimelineError::Storage("timeline mutex poisoned".to_owned()))?;
        let current = timeline
            .reconcile_same_branch_regenerate(branch, request)?
            .outcome;
        if matches!(
            current,
            RegenerateRecoveryOutcome::AcceptedReply(_) | RegenerateRecoveryOutcome::Abandoned(_)
        ) {
            return Ok(current);
        }
        match timeline.abandon_same_branch_regenerate_request(branch, request) {
            Ok(event) => Ok(RegenerateRecoveryOutcome::Abandoned(event)),
            Err(error) => {
                if matches!(
                    error,
                    TimelineError::Conflict | TimelineError::ConcurrentWrite
                ) && let Ok(snapshot) =
                    timeline.reconcile_same_branch_regenerate(branch, request)
                    && matches!(
                        snapshot.outcome,
                        RegenerateRecoveryOutcome::AcceptedReply(_)
                            | RegenerateRecoveryOutcome::Abandoned(_)
                    )
                {
                    return Ok(snapshot.outcome);
                }
                Err(error)
            }
        }
    }
}

impl RequestIngress for TimelineRequestIngress {
    fn publish_conversation_message(
        &self,
        message: ConversationMessage,
    ) -> Result<EventId, SubmitError> {
        let mut timeline = self
            .timeline
            .lock()
            .map_err(|_| SubmitError::TimelineUnavailable)?;
        timeline
            .assert_sandbox_write()
            .map_err(|_| SubmitError::StaleTimeline)?;
        let selection = timeline.selection();
        let event_id = message.id;
        timeline
            .publish_conversation_message(selection, message)
            .map_err(|_| SubmitError::TimelineUnavailable)?;
        Ok(event_id)
    }

    fn publish_message(
        &self,
        character: CharacterId,
        input: &UserInput,
    ) -> Result<EventId, SubmitError> {
        let mut timeline = self
            .timeline
            .lock()
            .map_err(|_| SubmitError::TimelineUnavailable)?;
        timeline
            .assert_selection(timeline.selection())
            .map_err(|_| SubmitError::TimelineUnavailable)?;
        timeline
            .assert_sandbox_write()
            .map_err(|_| SubmitError::StaleTimeline)?;
        timeline
            .publish_player_message(character, input.event_id(), Arc::clone(input.text()))
            .map_err(|_| SubmitError::TimelineUnavailable)?;
        Ok(input.event_id())
    }

    fn admit(
        &self,
        character: CharacterId,
        intent: TurnIntent,
        fence: Option<crate::request::TimelineFence>,
        scope: Option<&crate::game_context::HardcoreTurnScope>,
    ) -> Result<TimelineAdmission, SubmitError> {
        let timeline = self
            .timeline
            .lock()
            .map_err(|_| SubmitError::TimelineUnavailable)?;
        let selection = timeline.selection();
        timeline
            .assert_selection(selection)
            .map_err(|_| SubmitError::TimelineUnavailable)?;
        if self.isolated_history {
            timeline
                .assert_sandbox_write()
                .map_err(|_| SubmitError::StaleTimeline)?;
        }
        let instance = timeline
            .for_game_scope(character, scope)
            .map_err(|_| SubmitError::StaleTimeline)?;
        let timeline = instance.as_ref().map_or(&*timeline, |(_, scoped)| scoped);
        // An existing Hardcore event belongs to the actor's private history.
        if fence.is_some_and(|expected| {
            expected.selection != selection || expected.at != timeline.anchor()
        }) {
            return Err(SubmitError::StaleTimeline);
        }
        if let TurnIntent::Reply(_) | TurnIntent::React(_) = intent {
            timeline
                .reaction_cause_at(character, intent, timeline.anchor())
                .map_err(|_| SubmitError::InvalidTargetEvent)?;
        }
        timeline
            .admission(character, selection)
            .map_err(|_| SubmitError::TimelineUnavailable)
    }

    fn publish_and_admit_reply(
        &self,
        character: CharacterId,
        mut message: ConversationMessage,
        fence: crate::request::TimelineFence,
        scope: Option<&crate::game_context::HardcoreTurnScope>,
        request: Option<RequestId>,
    ) -> Result<TimelineAdmission, SubmitError> {
        use crate::timeline::conversation::{ConversationAudience, ConversationSpeaker};
        let expected = ConversationAudience::player_to(character);
        let audience = &message.audience;
        let allowed_audience = if self.isolated_history && scope.is_none() {
            crate::presentation::ChatRoster::new(audience.seen_by.iter().copied()).is_ok_and(
                |roster| {
                    roster.contains(character)
                        && *audience == roster.audience(ConversationSpeaker::Player)
                },
            )
        } else if scope.is_some() {
            *audience == expected
        } else {
            audience.targets == expected.targets
                && audience.participants.is_superset(&expected.participants)
                && audience.seen_by.contains(&character)
        };
        if message.speaker != ConversationSpeaker::Player
            || !allowed_audience
            || message.request_id.is_some()
            || message.reply_to.is_some()
        {
            return Err(SubmitError::InvalidTargetEvent);
        }
        let mut timeline = self
            .timeline
            .lock()
            .map_err(|_| SubmitError::TimelineUnavailable)?;
        if timeline.selection() != fence.selection || timeline.anchor() != fence.at {
            return Err(SubmitError::StaleTimeline);
        }
        if self.isolated_history {
            timeline
                .assert_sandbox_write()
                .map_err(|_| SubmitError::StaleTimeline)?;
        }
        let mut instance = timeline
            .for_game_scope(character, scope)
            .map_err(|_| SubmitError::StaleTimeline)?;
        let timeline = instance
            .as_mut()
            .map_or(&mut *timeline, |(_, scoped)| scoped);
        let admission = timeline
            .admission(character, fence.selection)
            .map_err(|_| SubmitError::TimelineUnavailable)?;
        message.request_id = request;
        timeline
            .publish_conversation_message(fence.selection, message)
            .map_err(|error| match error {
                TimelineError::ConcurrentWrite => SubmitError::StaleTimeline,
                _ => SubmitError::TimelineUnavailable,
            })?;
        Ok(admission)
    }

    fn admit_regenerate(
        &self,
        source: RegenerateSource,
        fence: crate::request::TimelineFence,
        child: BranchId,
        receipt: &crate::timeline::RegenerateAdmissionReceipt,
    ) -> Result<TimelineAdmission, SubmitError> {
        let mut timeline = self
            .timeline
            .lock()
            .map_err(|_| SubmitError::TimelineUnavailable)?;
        timeline
            .assert_sandbox_write()
            .map_err(|_| SubmitError::StaleTimeline)?;
        if fence.at.branch_id != fence.selection.branch_id.0 {
            return Err(SubmitError::StaleTimeline);
        }
        timeline
            .fork_and_admit_regenerate_source(
                source,
                child,
                fence.selection,
                fence.at.through,
                receipt,
            )
            .map_err(|error| match error {
                TimelineError::ConcurrentWrite => SubmitError::StaleTimeline,
                TimelineError::Invalid(_) | TimelineError::NotFound | TimelineError::Conflict => {
                    SubmitError::InvalidTargetEvent
                }
                _ => SubmitError::TimelineUnavailable,
            })
    }

    fn admit_same_branch_regenerate(
        &self,
        source: RegenerateSource,
        fence: crate::request::TimelineFence,
        request: RequestId,
        configuration: RegenerateConfigurationReference,
    ) -> Result<TimelineAdmission, SubmitError> {
        let mut timeline = self
            .timeline
            .lock()
            .map_err(|_| SubmitError::TimelineUnavailable)?;
        timeline
            .assert_sandbox_write()
            .map_err(|_| SubmitError::StaleTimeline)?;
        if fence.selection.branch_id.0 != fence.at.branch_id {
            return Err(SubmitError::StaleTimeline);
        }
        let plan = timeline
            .plan_knowledge_regenerate(source, fence.selection, fence.at.through)
            .map_err(|error| match error {
                TimelineError::ConcurrentWrite => SubmitError::StaleTimeline,
                TimelineError::Invalid(_) | TimelineError::NotFound | TimelineError::Conflict => {
                    SubmitError::InvalidTargetEvent
                }
                _ => SubmitError::TimelineUnavailable,
            })?;
        let receipt = SameBranchRegenerateReceipt {
            request,
            accepted_request: source.accepted_request,
            accepted_message: source.accepted_message,
            original_input: source.original_input,
            character: source.character,
            branch: fence.selection.branch_id,
            source_head: plan.head,
            selection_generation: fence.selection.generation,
            hide_operation: EventId::new(),
            forget_operation: (!plan.forget_events.is_empty()).then(EventId::new),
            hidden_messages: plan.hide_messages.clone(),
            forgotten_events: plan.forget_events.clone(),
            configuration,
        };
        timeline
            .admit_same_branch_regenerate(&plan, &receipt, EventId::new())
            .map_err(|error| match error {
                TimelineError::ConcurrentWrite => SubmitError::StaleTimeline,
                TimelineError::Invalid(_) | TimelineError::NotFound | TimelineError::Conflict => {
                    SubmitError::InvalidTargetEvent
                }
                _ => SubmitError::TimelineUnavailable,
            })
    }
}

// Reserved for explicitly isolated chats. Ordinary Rune sessions share the game's sandbox.
#[allow(dead_code)]
fn personal_store(database: &std::path::Path) -> TimelineConfig {
    let mut path = database.as_os_str().to_owned();
    path.push(".personal.sqlite3");
    TimelineConfig::Persistent {
        database: path.into(),
    }
}

struct ApplicationOwner {
    #[cfg(feature = "mcp")]
    mcp: Option<crate::mcp::McpRuntime>,
    speech_capture: SharedSpeechCapture,
    updater: Option<crate::updater::application::ApplicationUpdater>,
    finetune: Option<FineTuneCollector>,
    releases_task: Option<JoinHandle<Result<(), std::convert::Infallible>>>,
    bindings: Arc<ApiBindings>,
    reminders_stop: CancellationToken,
    reminders_task: Option<JoinHandle<()>>,
    workers_stop: CancellationToken,
    owners_stop: CancellationToken,
    presenter_stop: CancellationToken,
    workers: Vec<JoinHandle<()>>,
    owners: Vec<JoinHandle<()>>,
    presenter_task: Option<JoinHandle<()>>,
    personal_api: Arc<ChatApiState>,
    settings_stop: CancellationToken,
    settings_task: Option<JoinHandle<Result<(), SettingsError>>>,
    server_stop: CancellationToken,
    server_task: Option<JoinHandle<std::io::Result<()>>>,
    game_link_task: Option<JoinHandle<std::io::Result<()>>>,
    lease: RuntimeLease,
    _settings_instance: Option<Arc<SettingsInstanceLease>>,
    ai_hub_native: Option<Arc<AiHubNativeService>>,
    telegram_admin: Option<Arc<crate::telegram_admin::TelegramAdmin>>,
    installation: Option<Arc<InstallationOwner>>,
    speech_watch_task: Option<JoinHandle<()>>,
}

impl ApplicationLifecycle {
    pub async fn start(config: ApplicationConfig) -> Result<Self, ApplicationError> {
        Box::pin(Self::start_inner(config)).await
    }

    async fn start_inner(config: ApplicationConfig) -> Result<Self, ApplicationError> {
        let mut timing = crate::diagnostics::StartupClock::new();
        let lease = RuntimeLease::reserve().ok_or(ApplicationError::Busy)?;
        let id = lease.id();
        let ApplicationConfig {
            releases: release_feed,
            download_sources_root,
            request_diagnostics_root,
            migrations,
            presets,
            prompts,
            generator,
            knowledge,
            graph_extractor,
            limits,
            voice,
            remote_voice_store,
            telegram_admin,
            ai_hub_install_root,
            mut settings,
            settings_instance,
            timeline,
            timeline_assets,
            video_capture,
            server,
            game_link,
            game_beats,
            profile_beat_cache,
            finetune,
            games,
            reminders: reminders_config,
        } = config;
        let settings_instance = match (settings_instance, settings.repository.lifecycle_root()) {
            (Some(instance), Some(root))
                if instance
                    .matches_root(root)
                    .map_err(|error| SettingsError::Storage(error.to_string()))? =>
            {
                Some(instance)
            }
            (Some(_), _) => {
                return Err(SettingsError::Storage(
                    "persistent settings root changed after application configuration".into(),
                )
                .into());
            }
            (None, Some(root)) => Some(Arc::new(
                SettingsInstanceLease::acquire(root)
                    .map_err(|error| SettingsError::Storage(error.to_string()))?,
            )),
            (None, None) => None,
        };
        if let Some(instance) = &settings_instance
            && let Some(path) = settings.repository.json_path_for_owned_lifecycle()
        {
            settings.repository = Arc::new(LeasedJsonSettingsRepository::new(
                path.to_path_buf(),
                Arc::clone(instance),
            ));
        }
        if let Some(root) = &ai_hub_install_root {
            if !root.is_absolute() {
                return Err(SettingsError::Storage(
                    "AI Hub must use an absolute owned data root".into(),
                )
                .into());
            }
            if let Some(instance) = &settings_instance
                && !instance
                    .matches_root(root)
                    .map_err(|error| SettingsError::Storage(error.to_string()))?
            {
                return Err(SettingsError::Storage(
                    "AI Hub must share the exclusive Core-owned profile root".into(),
                )
                .into());
            }
        }
        let audio_media_root = ai_hub_install_root
            .clone()
            .or_else(|| settings.repository.lifecycle_root().map(Path::to_owned));
        let service_workers = ServiceWorkerRegistry::new();
        let ai_data = ai_hub_install_root.as_ref().map(|root| root.join("AIData"));
        #[cfg(feature = "mcp")]
        let install_journal = ai_data.as_ref().map(|path| {
            Arc::new(crate::presentation::AiInstallOperationPresenter::new(
                path.clone(),
            ))
        });
        let installation = ai_data.map(InstallationOwner::new);
        let finetune = finetune
            .map(|settings| FineTuneCollector::from_settings(&settings))
            .transpose()?;
        let mut startup = StartupMigrations::new();
        if matches!(&settings.source, SettingsSource::Stored) {
            startup.register(SettingsStartupMigration(Arc::clone(&settings.repository)))?;
        }
        startup.append(migrations)?;
        let (lease, migrated) = tokio::task::spawn_blocking(move || {
            let result = startup.run();
            (lease, result)
        })
        .await
        .map_err(|error| ApplicationError::Task(error.to_string()))?;
        migrated?;
        timing.finished("migrations");
        let settings = SettingsLifecycle::prepare(settings).await?;
        timing.finished("settings");
        let settings_owner = settings.owner();
        let presets = Arc::new(presets);
        let updater_root = download_sources_root
            .as_deref()
            .map(|root| crate::portable::PortableDataRoot::resolve(Some(root)))
            .transpose()?;
        let (download_sources, release_feed) = if let Some(root) = download_sources_root {
            let sources = tokio::task::spawn_blocking(move || {
                crate::download_sources::DownloadSources::open(&root)
            })
            .await
            .map_err(|error| ApplicationError::Task(error.to_string()))?
            .map_err(|error| SettingsError::Storage(error.to_string()))?;
            let feed: Arc<dyn crate::releases::ReleaseFeed> =
                Arc::new(crate::releases::GithubReleaseFeed::new(
                    sources.active().application_repository.clone(),
                ));
            (sources, feed)
        } else {
            (
                crate::download_sources::DownloadSources::default(),
                release_feed,
            )
        };
        let ai_hub_native = ai_hub_install_root
            .zip(installation.as_ref())
            .map(|(root, owner)| {
                AiHubNativeService::with_sources(
                    root,
                    Arc::clone(&service_workers),
                    Arc::clone(owner),
                    Some(Arc::clone(&settings_owner)),
                    download_sources.active().clone(),
                )
            });
        timing.finished("sources");
        let local_control_settings = settings_owner.observe()?;
        let ipc_enabled = local_control_settings.borrow().values.local_control.enabled;
        let server_config = server;
        let server = ServerHandle::new(server_config.bind, ipc_enabled);
        let server_lifecycle = if ipc_enabled {
            server.bind_configured(server_config.clone()).await
        } else {
            None
        };
        let game_link = match game_link {
            Some(config) => Some(match profile_beat_cache {
                Some(cache) if game_beats.is_none() => {
                    GameLinkLifecycle::bind_profile_beats(
                        config,
                        cache,
                        Arc::clone(&settings_owner),
                        ai_hub_native.clone(),
                    )
                    .await?
                }
                Some(_) => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "conflicting Beat Sync scopes",
                    )
                    .into());
                }
                None => GameLinkLifecycle::bind_with_beats(config, game_beats).await?,
            }),
            None => None,
        };
        timing.finished("listeners");
        let timeline = Arc::new(Mutex::new(SessionTimeline::from_config(timeline)?));
        let personal_timeline;
        {
            let owner = timeline.lock().expect("new timeline lock");
            personal_timeline = Arc::new(Mutex::new(owner.sandbox_view()?));
            crate::game_link::recover_committed_deliveries(&owner)?;
        }
        timing.finished("timeline");
        let (native_knowledge, defer_knowledge) = {
            let settings = settings_owner.snapshot_all()?;
            (
                settings.values.native_knowledge.0.clone(),
                !settings.values.history_generation.requires_model_runtime(),
            )
        };
        let authority: Arc<crate::knowledge::semantic_memory::DispatchAuthority> = {
            let timeline = Arc::clone(&timeline);
            #[cfg(feature = "sqlite-system")]
            let repository = timeline
                .lock()
                .map_err(|_| EmbeddingError::StaleKnowledge)?
                .dispatch_repository();
            Arc::new(move |turn, sources| {
                let timeline = Arc::clone(&timeline);
                #[cfg(feature = "sqlite-system")]
                let repository = repository.clone();
                Box::pin(async move {
                    tokio::task::spawn_blocking(move || {
                        #[cfg(feature = "sqlite-system")]
                        if let Some(repository) = repository {
                            return repository
                                .admit_knowledge_dispatch(turn, &sources)
                                .map(crate::timeline::KnowledgeDispatchLease::from_sqlite)
                                .map_err(|_| EmbeddingError::StaleKnowledge);
                        }
                        timeline
                            .lock()
                            .map_err(|_| EmbeddingError::StaleKnowledge)?
                            .admit_knowledge_dispatch(turn, &sources)
                            .map_err(|_| EmbeddingError::StaleKnowledge)
                    })
                    .await
                    .map_err(|error| EmbeddingError::Transport(error.to_string()))?
                })
            })
        };
        let knowledge = match native_knowledge.clone() {
            Some(selection) => KnowledgeRuntime::pending(selection, authority),
            None => KnowledgeRuntime::new(Ok(knowledge), None, authority)?,
        };
        // A stable speech boundary is needed even if no worker was installed at
        // startup. The worker may appear or change after settings are edited.
        let live_speech = ai_hub_native.as_ref().map(|native| {
            Arc::new(LiveSpeechRuntime::new(
                native.clone(),
                service_workers.clone(),
            ))
        });
        let speech: Option<Arc<dyn crate::audio::session::SpeechTranscriber>> =
            ai_hub_native.as_ref().map(|native| {
                Arc::new(RoutedSpeechTranscriber::new(
                    Arc::clone(&settings_owner),
                    Some(native.clone()),
                    Arc::clone(&service_workers),
                )) as Arc<dyn crate::audio::session::SpeechTranscriber>
            });
        let voice: Arc<dyn VoiceProvider> = Arc::new(
            RoutedSpeechVoice::new(
                Arc::clone(&settings_owner),
                voice,
                ai_hub_native.clone(),
                Arc::clone(&service_workers),
            )
            .with_runtime(live_speech.as_ref()),
        );
        let remote_voice_admin = remote_voice_store
            .map(|path| {
                crate::remote_voice::RemoteVoiceAdmin::new(crate::remote_voice::RemoteVoiceStore {
                    path,
                })
                .map(Arc::new)
                .map_err(|error| ApplicationError::Task(error.to_string()))
            })
            .transpose()?;
        let voice: Arc<dyn VoiceProvider> = if let Some(admin) = &remote_voice_admin {
            Arc::new(crate::remote_voice::RemoteVoiceRouter {
                local: voice,
                settings: Arc::clone(&settings_owner),
                admin: Arc::clone(admin),
                client: crate::remote_voice::FishAudioClient::new()
                    .map_err(|error| ApplicationError::Task(error.to_string()))?,
            })
        } else {
            voice
        };
        let archive_settings = settings_owner.observe()?;
        let request_archive = request_diagnostics_root.and_then(|root| {
            let enabled = archive_settings.clone();
            crate::request::RequestArchive::open(
                root,
                move || enabled.borrow().values.request_archive.enabled,
                move || {
                    archive_settings
                        .borrow()
                        .values
                        .request_archive
                        .retention
                        .duration()
                },
            )
        });
        let registry = Arc::new(RequestRegistry::with_archive(
            limits.discovery_buffer.get(),
            crate::request::DiagnosticsLimits::default(),
            request_archive.clone(),
        ));
        let workers_stop = CancellationToken::new();
        let owners_stop = CancellationToken::new();
        let presenter_stop = CancellationToken::new();
        let (releases, release_lifecycle) = ReleasesPresenter::new(release_feed);
        let releases_task = tokio::spawn(release_lifecycle.run(presenter_stop.child_token()));
        let reminders_wake = Arc::new(tokio::sync::Notify::new());
        let (characters, mut owners) = CharacterRegistry::spawn_with_reminders(
            Arc::clone(&timeline),
            owners_stop.clone(),
            limits.character_commands.get(),
            ReminderBridge {
                settings: Arc::clone(&settings_owner),
                wake: Arc::clone(&reminders_wake),
                clock: Arc::clone(&reminders_config.clock),
            },
            games,
            crate::character::GameStartGate {
                settings: Arc::clone(&settings_owner),
                unity_presence: game_link.as_ref().map(|(_, handle)| {
                    Arc::new(handle.clone()) as Arc<dyn crate::character::UnityConnectionPresence>
                }),
            },
        );
        #[cfg(feature = "sqlite-system")]
        if timeline
            .lock()
            .expect("timeline lock poisoned")
            .dispatch_repository()
            .is_some()
        {
            owners.push(tokio::spawn(observe_persistent_timeline(
                Arc::clone(&timeline),
                Arc::clone(&registry),
                owners_stop.clone(),
            )));
        }
        timing.finished("services");
        let generator = Arc::new(generator);
        let knowledge = Arc::new(knowledge);
        if let Some(selection) = native_knowledge {
            let native = ai_hub_native.clone();
            let load = async move {
                match native {
                    Some(native) => native.knowledge_retrieval(selection).await,
                    None => Err(EmbeddingError::Configuration(
                        "Native AI Hub unavailable".into(),
                    )),
                }
            };
            if defer_knowledge {
                knowledge.defer_loading(load).await;
            } else {
                owners.push(knowledge.start_loading(load).await);
            }
        }
        timing.finished("retrieval_dispatch");
        for id in CharacterId::ALL {
            let (memory_updates, context_updates) = {
                let timeline = timeline.lock().expect("timeline lock poisoned");
                (
                    timeline.observe_memory_changes(id),
                    timeline.observe_context_epoch(id),
                )
            };
            owners.push(tokio::spawn(run_semantic_knowledge_reconciler(
                characters.memory_projection.clone(),
                Arc::clone(&timeline),
                Arc::clone(&knowledge),
                id,
                memory_updates,
                context_updates,
                owners_stop.clone(),
            )));
        }
        let games = Arc::new(games);
        let personal_policy = Arc::new(GamePolicy {
            enabled: false,
            auto_reactions: false,
        });
        let (personal_characters, personal_owners) = CharacterRegistry::spawn_personal(
            Arc::clone(&personal_timeline),
            owners_stop.clone(),
            limits.character_commands.get(),
            *personal_policy,
        );
        owners.extend(personal_owners);
        let mut workers = Vec::new();
        let mut start_chat = |timeline: &Arc<Mutex<SessionTimeline>>,
                              characters: &CharacterRegistry,
                              registry: Arc<RequestRegistry>,
                              games: &Arc<GamePolicy>,
                              isolated_history: bool| {
            let selection_updates = timeline
                .lock()
                .expect("timeline lock poisoned")
                .observe_selection();
            let shared_ingress = Arc::new(TimelineRequestIngress {
                timeline: Arc::clone(timeline),
                isolated_history,
            });
            let dispatch_fence: Arc<dyn ProviderDispatchFence> = shared_ingress.clone();
            let mut handlers = HashMap::new();
            let mut queues = Vec::new();
            for id in CharacterId::ALL {
                let (send, receive) = mpsc::channel(limits.request_queue.get());
                handlers.insert(id, send);
                queues.push((id, receive));
            }
            let ingress: Arc<dyn RequestIngress> = shared_ingress;
            let api = Arc::new(ChatApiState::new(
                registry,
                handlers,
                ingress,
                Arc::clone(&settings_owner),
                Arc::clone(&presets),
                prompts.clone(),
            ));

            for (id, receive) in queues {
                let context_updates = timeline
                    .lock()
                    .expect("timeline lock poisoned")
                    .observe_context_epoch(id);
                let worker = MessageHandler {
                    characters: characters.clone(),
                    registry: Arc::clone(&api.registry),
                    generator: Arc::clone(&generator),
                    knowledge: Arc::clone(&knowledge),
                    voice: Arc::clone(&voice),
                    admission: Arc::downgrade(&api),
                    prompt_preparation: crate::request::prompt_preparation::PromptPreparation::new(
                    ),
                    isolated_history,
                    finetune: if isolated_history {
                        None
                    } else {
                        finetune.clone()
                    },
                    selection_updates: selection_updates.clone(),
                    context_updates,
                    games: Arc::clone(games),
                    assets: if isolated_history {
                        None
                    } else {
                        timeline_assets.clone()
                    },
                    dispatch_fence: Arc::clone(&dispatch_fence),
                };
                workers.push(tokio::spawn(
                    worker.run_queue(receive, workers_stop.clone()),
                ));
            }
            api
        };
        let api = start_chat(&timeline, &characters, registry, &games, false);
        let personal_registry = Arc::new(RequestRegistry::with_archive(
            limits.discovery_buffer.get(),
            crate::request::DiagnosticsLimits::default(),
            request_archive,
        ));
        let personal_api = start_chat(
            &personal_timeline,
            &personal_characters,
            personal_registry,
            &personal_policy,
            true,
        );
        let (personal_chat, personal_runner) = PresenterRunner::new(
            Arc::clone(&personal_api),
            personal_api.registry.observe(),
            limits.presenter_updates.get(),
            limits.retained_finished.get(),
        );
        owners.push(tokio::spawn(personal_runner.run(owners_stop.clone())));
        let reminders_stop = CancellationToken::new();
        let (reminders, reminders_task) = ReminderService::start(
            Arc::clone(&timeline),
            Arc::clone(&api),
            Arc::clone(&settings_owner),
            reminders_config,
            reminders_wake,
            reminders_stop.clone(),
        );
        let discovery = api.registry.observe();
        let (chat, runner) = PresenterRunner::new(
            Arc::clone(&api),
            discovery,
            limits.presenter_updates.get(),
            limits.retained_finished.get(),
        );
        let presenter_task = Some(tokio::spawn(runner.run(presenter_stop.clone())));
        let settings_presenter = Arc::new(
            SettingsPresenter::new(
                Arc::clone(&settings_owner),
                Arc::clone(&presets),
                prompts.clone(),
            )
            .with_knowledge_runtime(Arc::clone(&knowledge)),
        );
        let settings_stop = CancellationToken::new();
        let settings_task = Some(tokio::spawn(settings.run(settings_stop.clone())));
        let server_stop = CancellationToken::new();
        let game_actions = crate::request::GameActions::new(
            characters.clone(),
            Arc::clone(&api),
            Arc::clone(&games),
        );
        let memory_actions = crate::knowledge::actions::MemoryActions::new(
            characters.clone(),
            graph_extractor.as_ref().map(Arc::downgrade),
            server_stop.clone(),
        );
        let bindings = Arc::new(ApiBindings {
            core_instance_id: id,
            chat: api,
            timeline: Arc::clone(&timeline),
            timeline_assets: timeline_assets.clone(),
            characters,
            knowledge: Arc::clone(&knowledge),
            memory: memory_actions,
            _graph_extractor: graph_extractor,
            settings: settings_owner,
            presets: Arc::clone(&presets),
            games: game_actions,
            game_link: game_link.as_ref().map(|(_, handle)| handle.clone()),
            reminders,
        });
        let ai_runtime_status = crate::presentation::RuntimeStatePresenter::new(
            live_speech.as_ref().map(Arc::downgrade).unwrap_or_default(),
        );
        let ai_runtime_status = ai_runtime_status.with_native_owner(
            ai_hub_native
                .as_ref()
                .map(Arc::downgrade)
                .unwrap_or_default(),
            Arc::downgrade(&knowledge),
        );
        let speech_controller =
            Arc::new(tokio::sync::Mutex::new(live_speech.as_ref().map_or_else(
                crate::audio::controller::SpeechSessionController::default,
                |live| {
                    crate::audio::controller::SpeechSessionController::with_sources(
                        bindings.settings.subscribe(),
                        live.observe(),
                    )
                },
            )));
        let speech_view = crate::presentation::SpeechSessionPresenter::new(
            speech_controller.lock().await.observe(),
        );
        let stop = CancellationToken::new();
        let audio_input = Arc::new(crate::audio::input_owner::AudioInputOwner::new(
            Arc::clone(&speech_controller),
            &bindings.settings,
            audio_media_root,
            stop.child_token(),
        ));
        let speech_capture = SharedSpeechCapture {
            settings: Arc::clone(&bindings.settings),
            runtime: ai_runtime_status.clone(),
            recognizer: speech.clone(),
            audio_input: Arc::clone(&audio_input),
            controller: Arc::clone(&speech_controller),
            transcripts: Arc::new(crate::audio::transcript_bridge::SpeechTranscriptHub::default()),
            stop: stop.child_token(),
        };
        let speech_watch_task = live_speech.as_ref().map(|live| {
            tokio::spawn(watch_speech_settings(
                Arc::clone(live),
                Arc::clone(&bindings.settings),
                Arc::clone(&speech_controller),
                bindings.settings.subscribe(),
                owners_stop.child_token(),
            ))
        });
        let game_link_handle = game_link.as_ref().map(|(_, handle)| handle.clone());
        let installation_view = installation.clone();
        let mut owner = ApplicationOwner {
            #[cfg(feature = "mcp")]
            mcp: None,
            speech_capture: speech_capture.clone(),
            updater: None,
            finetune: finetune.clone(),
            releases_task: Some(releases_task),
            bindings: Arc::clone(&bindings),
            reminders_stop,
            reminders_task: Some(reminders_task),
            workers_stop,
            owners_stop: owners_stop.clone(),
            presenter_stop,
            workers,
            owners,
            presenter_task,
            personal_api: Arc::clone(&personal_api),
            settings_stop,
            settings_task,
            server_stop,
            server_task: None,
            game_link_task: None,
            lease,
            _settings_instance: settings_instance,
            ai_hub_native: ai_hub_native.clone(),
            telegram_admin: telegram_admin.clone(),
            installation,
            speech_watch_task,
        };
        owner.lease.publish(Arc::clone(&bindings));
        if let Some((lifecycle, _handle)) = game_link {
            owner.game_link_task = Some(tokio::spawn(lifecycle.run_with_api(
                owner.server_stop.clone(),
                Arc::new(crate::game_link::GameLinkServices {
                    prompt_modes: crate::game_link::PromptModes::new(prompts.clone()),
                    presets: Arc::clone(&bindings.presets),
                    generator: Arc::clone(&generator),
                    desktop: crate::game_link::desktop::Hub::new(video_capture.clone()),
                    settings: Arc::clone(&bindings.settings),
                    timeline: Arc::clone(&bindings.timeline),
                    timeline_assets: bindings.timeline_assets.clone(),
                    chat: Arc::clone(&bindings.chat),
                    speech_capture: speech_capture.clone(),
                }),
            )));
        }
        let conversation_presenter = ConversationPresenter::new(
            chat.clone(),
            CharactersPresenter::new(
                bindings.characters.clone(),
                Arc::downgrade(&knowledge),
                owner.server_stop.clone(),
                settings_presenter.memory.state.clone(),
            ),
            Arc::clone(&timeline),
            Arc::clone(&bindings.settings),
            Arc::clone(&presets),
            settings_presenter.voice.volume.clone(),
            Arc::downgrade(&knowledge),
        )
        .with_attachment_store(timeline_assets.clone())
        .with_video_capture(video_capture);
        let presets_presenter = PresetsPresenter::new(Arc::clone(&presets));
        let graph_presenter = crate::presentation::GraphMaintenancePresenter::new(
            bindings.memory.clone(),
            owner.server_stop.clone(),
        );
        let guide_persistence = crate::presentation::GuidePersistencePresenter::new();
        let prompt_folder = crate::presentation::PromptFolderPresenter::new(
            prompts.clone(),
            Arc::clone(&settings_presenter),
        );
        let selection_presenter = std::sync::Arc::new(
            crate::presentation::ChatSelectionPresenter::new(speech_capture.clone()),
        );
        let remote_voice_presenter = remote_voice_admin
            .as_ref()
            .map(|owner| crate::presentation::RemoteVoicePresenter::new(Arc::clone(owner)));
        let speech_chat_presenter = crate::presentation::SpeechChatPresenter::new(
            chat.clone(),
            conversation_presenter.clone(),
            Arc::clone(&selection_presenter),
            Arc::clone(&settings_presenter),
            speech_capture.transcripts(),
            crate::presentation::PlaybackSources {
                voice: voice.clone(),
                catalog: remote_voice_presenter.as_ref().map(|voice| voice.observe()),
            },
            owners_stop.child_token(),
        );
        let telegram_presenter = telegram_admin.as_ref().map(|owner| {
            crate::presentation::TelegramPresenter::new(
                Arc::clone(owner),
                Arc::clone(&settings_presenter),
            )
        });
        if let Some(presenter) = telegram_presenter.clone() {
            let cancelled = owner.owners_stop.child_token();
            owner.owners.push(tokio::spawn(async move {
                tokio::select! {
                    _ = cancelled.cancelled() => {},
                    result = presenter.auto_connect() => {
                        if result.is_err() {
                            tracing::debug!("automatic Telegram authorization unavailable");
                        }
                    }
                }
            }));
        }
        let native_hub_presenter = ai_hub_native
            .as_ref()
            .map(|owner| crate::presentation::NativeHubApi::new(Arc::clone(owner)));
        let updater = updater_root.map(|root| {
            crate::updater::application::ApplicationUpdater::new(
                root,
                download_sources.active().application_repository.clone(),
                stop.child_token(),
            )
        });
        owner.updater = updater.clone();
        timing.finished("owners");
        let presenter = GuiPresenter {
            updater,
            games: bindings.games.clone(),
            memory: bindings.memory.clone(),
            native_hub: native_hub_presenter,
            selection: selection_presenter,
            audio_input: crate::presentation::AudioInputPresenter::new(Arc::clone(&audio_input)),
            prompts: prompts.clone(),
            speech: speech_view,
            speech_chat: speech_chat_presenter,
            ai_runtime: ai_runtime_status,
            releases,
            connections: ConnectionsPresenter::new(server.observe()),
            conversation: conversation_presenter,
            personal_sandbox: crate::presentation::PersonalSandboxPresenter::new(
                ConversationPresenter::new(
                    personal_chat,
                    CharactersPresenter::new(
                        personal_characters,
                        std::sync::Weak::new(),
                        owner.server_stop.clone(),
                        settings_presenter.memory.state.clone(),
                    ),
                    personal_timeline,
                    Arc::clone(&bindings.settings),
                    Arc::clone(&presets),
                    settings_presenter.voice.volume.clone(),
                    std::sync::Weak::new(),
                ),
            ),
            chat,
            settings: Arc::clone(&settings_presenter),
            presets: presets_presenter,
            characters: CharactersPresenter::new(
                bindings.characters.clone(),
                Arc::downgrade(&knowledge),
                owner.server_stop.clone(),
                settings_presenter.memory.state.clone(),
            ),
            graph: graph_presenter,
            guide_persistence,
            prompt_folder,
            telegram: telegram_presenter,
            remote_voice: remote_voice_presenter,
        };
        timing.finished("presenter");
        let probe = crate::presentation::PresenterProbe::new(&presenter, speech_capture.clone());
        #[cfg(feature = "mcp")]
        let diagnostic_key = probe.diagnostic_key;
        owner.server_task = Some(tokio::spawn(server.clone().serve_configured(
            server_config,
            server_lifecycle,
            local_control_settings,
            owner.server_stop.clone(),
            Arc::clone(&bindings),
            probe,
        )));
        #[cfg(feature = "mcp")]
        let mcp = crate::mcp::McpRuntime::start(
            server.observe(),
            diagnostic_key,
            install_journal,
            presenter.settings.observe()?,
            stop.clone(),
        );
        #[cfg(feature = "mcp")]
        let mcp_status = mcp.observe();
        #[cfg(feature = "mcp")]
        {
            owner.mcp = Some(mcp);
        }
        let stopped = stop.clone();
        let (completed, completion) = oneshot::channel();
        tokio::spawn(async move {
            stopped.cancelled().await;
            let result = owner.shutdown().await;
            let _ = completed.send(result);
        });
        Ok(Self {
            #[cfg(feature = "mcp")]
            mcp_status,
            presenter,
            personal_api,
            bindings,
            timeline,
            server,
            game_link: game_link_handle,
            finetune,
            speech,
            audio_input,
            speech_controller,
            speech_capture,
            ai_hub_native,
            installation: installation_view,
            id,
            stop,
            completion: Some(completion),
        })
    }

    /// An ASR-powered microphone session is available only when ASR was explicitly activated.
    /// Its cancellation token is a child of the application's lifecycle token.
    pub fn speech_session(
        &self,
        character: CharacterId,
        source: crate::request::RequestSource,
        playback: Arc<dyn crate::audio::device::AudioPlayback>,
    ) -> Option<(crate::audio::session::SpeechInputHandler, CancellationToken)> {
        let recognizer = self.speech.as_ref()?;
        let handler = crate::audio::session::SpeechInputHandler::new(
            Arc::clone(recognizer),
            Arc::new(crate::audio::session::ChatReplyTarget::bound(
                Arc::clone(&self.bindings.chat),
                character,
                source,
            )),
            playback,
        );
        Some((handler, self.stop.child_token()))
    }

    /// Starts a microphone session with a caller-owned transcript destination.
    /// Desktop routing uses this rather than implicitly submitting every transcript.
    pub async fn start_speech_capture_routed(
        &self,
        config: crate::audio::controller::SpeechCaptureConfig,
        conversation: Arc<dyn crate::audio::session::SpeechConversation>,
    ) -> Result<(), crate::audio::controller::SpeechCaptureError> {
        let config = self.audio_input.bind_capture(config)?;
        let runtime = self.presenter.ai_runtime.refresh_status().await;
        if runtime.service(crate::ai_runtime::AiService::Asr).phase
            != crate::ai_runtime::runtime_status::RuntimePhase::ModelReady
        {
            return Err(crate::audio::controller::SpeechCaptureError::Invalid(
                "ASR model must be initialized before capturing audio".into(),
            ));
        }
        let recognizer = self.speech.as_ref().ok_or_else(|| {
            crate::audio::controller::SpeechCaptureError::Invalid(
                "ASR worker has not been activated".into(),
            )
        })?;
        let handler = crate::audio::session::SpeechInputHandler::new(
            Arc::clone(recognizer),
            conversation,
            crate::audio::controller::playback(&config),
        );
        self.audio_input
            .start_capture(handler, self.stop.child_token(), config)
            .await
    }

    /// Starts capture only if an ASR worker was explicitly provided to this application.
    pub async fn start_speech_capture(
        &self,
        config: crate::audio::controller::SpeechCaptureConfig,
        character: CharacterId,
    ) -> Result<(), crate::audio::controller::SpeechCaptureError> {
        let config = self.audio_input.bind_capture(config)?;
        let runtime = self.presenter.ai_runtime.refresh_status().await;
        if runtime.service(crate::ai_runtime::AiService::Asr).phase
            != crate::ai_runtime::runtime_status::RuntimePhase::ModelReady
        {
            return Err(crate::audio::controller::SpeechCaptureError::Invalid(
                "ASR model must be initialized before capturing audio".into(),
            ));
        }
        let playback = crate::audio::controller::playback(&config);
        let (handler, stop) = self
            .speech_session(
                character,
                crate::request::RequestSource::Presenter,
                playback,
            )
            .ok_or_else(|| {
                crate::audio::controller::SpeechCaptureError::Invalid(
                    "ASR worker has not been activated".into(),
                )
            })?;
        self.audio_input.start_capture(handler, stop, config).await
    }

    pub fn observe_transcripts(
        &self,
    ) -> tokio::sync::broadcast::Receiver<crate::audio::transcript_bridge::RoutedTranscript> {
        self.speech_capture.transcripts.subscribe()
    }

    pub fn observe_partial_transcripts(
        &self,
    ) -> tokio::sync::watch::Receiver<Option<crate::audio::transcript_bridge::RoutedPartial>> {
        self.speech_capture.transcripts.observe_partial()
    }

    pub async fn stop_speech_capture(&self) {
        self.speech_capture.stop().await;
    }

    pub async fn press_speech_button(
        &self,
        pressed: bool,
    ) -> Result<(), crate::audio::controller::SpeechCaptureError> {
        self.speech_controller.lock().await.press(pressed).await
    }

    pub fn ai_hub_native(&self) -> Option<&Arc<AiHubNativeService>> {
        self.ai_hub_native.as_ref()
    }

    /// One Core-owned read/command boundary for official native installation.
    pub fn installation_owner(&self) -> Option<&Arc<InstallationOwner>> {
        self.installation.as_ref()
    }

    pub fn presenter(&self) -> &GuiPresenter {
        &self.presenter
    }

    pub fn game_link(&self) -> Option<&GameLinkHandle> {
        self.game_link.as_ref()
    }

    pub fn server(&self) -> &ServerHandle {
        &self.server
    }
    pub fn dataset_administration(&self) -> Option<crate::finetune::DatasetAdministration> {
        self.finetune
            .as_ref()
            .map(FineTuneCollector::administration)
    }

    pub fn finetune(&self) -> Option<&FineTuneCollector> {
        self.finetune.as_ref()
    }
    pub fn at(&self) -> crate::timeline::ContextAnchor {
        self.timeline
            .lock()
            .expect("timeline lock poisoned")
            .anchor()
    }
    pub fn at_event(
        &self,
        event: crate::timeline::EventId,
    ) -> Option<crate::timeline::ContextAnchor> {
        self.timeline
            .lock()
            .expect("timeline lock poisoned")
            .at_event(event)
    }
    pub fn character(&self, id: CharacterId) -> Option<CharacterHandle> {
        self.bindings.characters.get(id)
    }
    pub fn timeline_selection(&self) -> TimelineSelection {
        self.timeline
            .lock()
            .expect("timeline lock poisoned")
            .selection()
    }

    pub fn select_timeline_branch(
        &self,
        branch: BranchId,
        expected: TimelineSelection,
    ) -> Result<TimelineSelection, TimelineError> {
        self.timeline
            .lock()
            .expect("timeline lock poisoned")
            .select_branch(branch, expected)
    }

    /// Publish an explicitly identified group of semantic world events.
    /// This does not enqueue a model request or interpret Unity wire messages.
    pub fn publish_semantic_events(
        &self,
        expected: TimelineSelection,
        batch: SemanticBatch,
    ) -> Result<Vec<TimelineFact>, TimelineError> {
        self.timeline
            .lock()
            .map_err(|_| TimelineError::Storage("timeline lock poisoned".into()))?
            .ingest_semantic_events(expected, batch)
    }

    /// Publish one conversation fact shared by its witnesses, without generating a reply.
    pub fn publish_conversation_message(
        &self,
        expected: TimelineSelection,
        message: ConversationMessage,
    ) -> Result<TimelineFact, TimelineError> {
        self.timeline
            .lock()
            .map_err(|_| TimelineError::Storage("timeline lock poisoned".into()))?
            .publish_conversation_message(expected, message)
    }

    /// Publish an attachment-bearing event only after verifying all binary
    /// references, under the same Timeline selection lock as the canonical write.
    /// An unsuccessful append may leave an orphan object; it never records a
    /// receipt for an unavailable reference. The asset root is injected.
    pub fn publish_attached_conversation_message(
        &self,
        expected: TimelineSelection,
        message: ConversationMessage,
        assets: &crate::timeline::storage::assets::TimelineAssetStore,
    ) -> Result<TimelineFact, crate::timeline::storage::assets::TimelineAttachmentCommitError> {
        use crate::timeline::{
            domain::parse_message_content,
            storage::assets::{TimelineAssetError, TimelineAttachmentCommitError},
        };
        let mut timeline = self
            .timeline
            .lock()
            .map_err(|_| TimelineError::Storage("timeline lock poisoned".into()))?;
        timeline.assert_selection(expected)?;
        let parts = parse_message_content(&message.content)
            .map_err(|_| TimelineAssetError::InvalidReference)?;
        if !parts.iter().any(|part| part.asset().is_some()) {
            return Err(TimelineAttachmentCommitError::Asset(
                TimelineAssetError::InvalidReference,
            ));
        }
        for part in parts {
            if let Some(reference) = part.asset() {
                assets.verify(reference)?;
            }
        }
        Ok(timeline.publish_conversation_message(expected, message)?)
    }

    /// Change the presentation of already known conversation messages for one character.
    /// The operation EventId must be preserved when retrying an uncertain write.
    pub fn change_message(
        &self,
        expected: TimelineSelection,
        character: CharacterId,
        operation: EventId,
        action: MessageAction,
    ) -> Result<TimelineFact, TimelineError> {
        self.timeline
            .lock()
            .map_err(|_| TimelineError::Storage("timeline lock poisoned".into()))?
            .change_message(expected, character, operation, action)
    }

    /// Forget current knowledge of one character without deleting canonical events.
    /// In-flight local generation for that character is invalidated after commit.
    pub fn reset_character_context(
        &self,
        expected: TimelineSelection,
        character: CharacterId,
        id: EventId,
    ) -> Result<EventId, TimelineError> {
        self.timeline
            .lock()
            .map_err(|_| TimelineError::Storage("timeline lock poisoned".into()))?
            .reset_character_context(expected, character, id)
    }

    /// Read-only reconciliation of a request after an uncertain shutdown.
    /// Some proves the reply was committed in the selected historical prefix;
    /// None does not prove that the request was cancelled or failed.
    /// A successful lookup never replays generation or effects.
    pub fn accepted_reply_at(
        &self,
        character: CharacterId,
        request: RequestId,
        at: crate::timeline::ContextAnchor,
    ) -> Result<Option<TimelineFact>, TimelineError> {
        self.timeline
            .lock()
            .map_err(|_| TimelineError::Storage("timeline lock poisoned".into()))?
            .accepted_reply_at(character, request, at)
    }

    /// Inspect the strongest durable evidence of a request in one historical prefix.
    /// It never recreates a RequestHandle, repeats generation or infers cancellation.
    pub fn request_evidence_at(
        &self,
        character: CharacterId,
        request: RequestId,
        at: crate::timeline::ContextAnchor,
    ) -> Result<crate::timeline::domain::RequestEvidence, TimelineError> {
        self.timeline
            .lock()
            .map_err(|_| TimelineError::Storage("timeline lock poisoned".into()))?
            .request_evidence_at(character, request, at)
    }

    /// Reconcile by the input EventId retained before submitting a request.
    /// NoRecord and an absent match are not evidence of cancellation or failure.
    pub fn request_evidence_for_input_at(
        &self,
        character: CharacterId,
        input: EventId,
        at: crate::timeline::ContextAnchor,
    ) -> Result<Option<(RequestId, crate::timeline::domain::RequestEvidence)>, TimelineError> {
        self.timeline
            .lock()
            .map_err(|_| TimelineError::Storage("timeline lock poisoned".into()))?
            .request_evidence_for_input_at(character, input, at)
    }

    pub fn timeline(&self) -> Vec<TimelineEvent> {
        self.timeline
            .lock()
            .expect("timeline lock poisoned")
            .events()
    }

    pub fn active_requests(&self) -> usize {
        self.bindings.chat.registry.active_count()
    }

    pub fn status() -> ApplicationStatus {
        runtime::status()
    }

    pub async fn wait_stopped() {
        runtime::wait_stopped().await;
    }

    pub async fn restart(self, config: ApplicationConfig) -> Result<Self, ApplicationError> {
        self.shutdown().await?;
        Self::start(config).await
    }

    pub async fn shutdown(mut self) -> Result<(), ApplicationError> {
        self.request_stop();
        self.completion
            .take()
            .expect("application owns its completion")
            .await
            .map_err(|error| ApplicationError::Task(error.to_string()))?
    }

    #[cfg(feature = "mcp")]
    pub fn mcp_status(&self) -> tokio::sync::watch::Receiver<crate::mcp::McpStatus> {
        self.mcp_status.clone()
    }

    fn request_stop(&self) {
        if !self.stop.is_cancelled() {
            if let Some(remote) = self.presenter.remote_voice.as_ref() {
                remote.cancel();
            }
            if let Some(native) = &self.ai_hub_native {
                native.begin_shutdown();
            }
            if let Some(installation) = &self.installation {
                installation.shutdown();
            }
            self.bindings.chat.close();
            self.personal_api.close();
            self.bindings.settings.close();
            runtime::begin_stopping(self.id);
            self.stop.cancel();
        }
    }
}

impl ApplicationOwner {
    async fn shutdown(mut self) -> Result<(), ApplicationError> {
        let mut failure = None;
        let shutdown_started = std::time::Instant::now();
        tracing::debug!("application shutdown started");
        #[cfg(feature = "mcp")]
        if let Some(mut mcp) = self.mcp.take() {
            mcp.shutdown().await;
        }
        self.speech_capture.stop().await;
        if let Some(updater) = self.updater.take()
            && let Err(error) = updater.shutdown().await
        {
            failure = Some(ApplicationError::Task(error.to_string()));
        }
        self.server_stop.cancel();
        if let Some(task) = self.game_link_task.take() {
            match task.await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => failure = Some(ApplicationError::Server(error)),
                Err(error) => failure = Some(ApplicationError::Task(error.to_string())),
            }
        }
        if let Some(task) = self.server_task.take() {
            match task.await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => failure = Some(ApplicationError::Server(error)),
                Err(error) => failure = Some(ApplicationError::Task(error.to_string())),
            }
        }
        tracing::debug!(
            elapsed_ms = shutdown_started.elapsed().as_millis() as u64,
            "server shutdown completed"
        );
        // Stop the reminder scheduler before character workers so an in-flight
        // delivery is interrupted with the Shutdown cause and stays pending.
        self.reminders_stop.cancel();
        if let Some(task) = self.reminders_task.take()
            && let Err(error) = task.await
        {
            failure = Some(ApplicationError::Task(error.to_string()));
        }
        self.workers_stop.cancel();
        for worker in self.workers.drain(..) {
            if let Err(error) = worker.await {
                failure = Some(ApplicationError::Task(error.to_string()));
            }
        }
        tracing::debug!(
            elapsed_ms = shutdown_started.elapsed().as_millis() as u64,
            "request worker shutdown completed"
        );
        if let Some(collector) = &self.finetune {
            let status = collector.drain(crate::finetune::DELIVERY_DRAIN, true).await;
            if status.pending > 0 || status.errors > 0 || status.dropped > 0 {
                tracing::warn!(
                    pending = status.pending,
                    errors = status.errors,
                    dropped = status.dropped,
                    "dataset delivery stopped with incomplete records"
                );
            }
        }
        self.bindings.chat.registry.close();
        self.personal_api.registry.close();
        self.owners_stop.cancel();
        for owner in self.owners.drain(..) {
            if let Err(error) = owner.await {
                failure = Some(ApplicationError::Task(error.to_string()));
            }
        }
        if let Some(telegram) = self.telegram_admin.take() {
            telegram.disconnect().await;
        }
        if let Some(task) = self.speech_watch_task.take()
            && let Err(error) = task.await
        {
            failure = Some(ApplicationError::Task(error.to_string()));
        }
        self.presenter_stop.cancel();
        if let Some(task) = self.releases_task.take()
            && let Err(error) = task.await
        {
            failure = Some(ApplicationError::Task(error.to_string()));
        }
        if let Some(task) = self.presenter_task.take()
            && let Err(error) = task.await
        {
            failure = Some(ApplicationError::Task(error.to_string()));
        }
        if let Some(installation) = self.installation.take() {
            installation.shutdown();
        }
        if let Some(native) = self.ai_hub_native.take() {
            tracing::debug!(
                elapsed_ms = shutdown_started.elapsed().as_millis() as u64,
                "native worker shutdown started"
            );
            native.shutdown().await;
            tracing::debug!(
                elapsed_ms = shutdown_started.elapsed().as_millis() as u64,
                "native worker shutdown completed"
            );
        }
        self.settings_stop.cancel();
        if let Some(task) = self.settings_task.take() {
            match task.await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => failure = Some(ApplicationError::Settings(error)),
                Err(error) => failure = Some(ApplicationError::Task(error.to_string())),
            }
        }
        tracing::debug!(
            elapsed_ms = shutdown_started.elapsed().as_millis() as u64,
            "application shutdown completed"
        );
        match failure {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}

impl Drop for ApplicationLifecycle {
    fn drop(&mut self) {
        self.request_stop();
    }
}

impl Drop for ApplicationOwner {
    fn drop(&mut self) {
        if let Some(collector) = &self.finetune {
            collector.stop_delivery();
        }
        self.personal_api.close();
        self.personal_api.registry.close();
        self.bindings.chat.close();
        self.bindings.chat.registry.close();
        self.workers_stop.cancel();
        self.presenter_stop.cancel();
        if let Some(task) = &self.releases_task {
            task.abort();
        }
        self.server_stop.cancel();
        self.reminders_stop.cancel();
        self.bindings.settings.close();
        self.settings_stop.cancel();
        self.owners_stop.cancel();
        for task in self
            .workers
            .iter()
            .chain(self.owners.iter())
            .chain(self.presenter_task.iter())
        {
            task.abort();
        }
        if let Some(task) = &self.game_link_task {
            task.abort();
        }
        if let Some(task) = &self.server_task {
            task.abort();
        }
        if let Some(task) = &self.reminders_task {
            task.abort();
        }
        if let Some(task) = &self.settings_task {
            task.abort();
        }
    }
}

impl Lifecycle for ApplicationLifecycle {
    type Error = ApplicationError;
    async fn run(self, stop: CancellationToken) -> Result<(), Self::Error> {
        stop.cancelled().await;
        self.shutdown().await
    }
}

#[cfg(test)]
#[path = "app/regenerate_admission_tests.rs"]
mod regenerate_admission_tests;

#[cfg(test)]
#[path = "app/regenerate_b86_tests.rs"]
mod regenerate_b86_tests;

#[cfg(test)]
mod settings_instance_tests {
    use super::*;
    use crate::generation::GenerationProvider;
    use crate::settings::JsonSettingsRepository;

    fn config(root: &Path) -> Result<ApplicationConfig, ApplicationError> {
        ApplicationConfig::persistent_unconfigured(
            ResponseGenerator::new(Vec::<Arc<dyn GenerationProvider>>::new()).unwrap(),
            RuntimeLimits {
                request_queue: NonZeroUsize::new(2).unwrap(),
                discovery_buffer: NonZeroUsize::new(2).unwrap(),
                character_commands: NonZeroUsize::new(2).unwrap(),
                presenter_updates: NonZeroUsize::new(2).unwrap(),
                retained_finished: NonZeroUsize::new(2).unwrap(),
            },
            "127.0.0.1:0".parse().unwrap(),
            root,
        )
    }

    #[test]
    fn portable_application_configs_cannot_own_the_same_root_concurrently() {
        let root = std::env::temp_dir().join(format!("nm-app-owner-{}", Uuid::new_v4()));
        let first = config(&root).unwrap();
        assert!(matches!(
            config(&root),
            Err(ApplicationError::Settings(SettingsError::Storage(message)))
                if message.contains("lock") || message.contains("used")
        ));
        drop(first);
        assert!(config(&root).is_ok());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn subprocess_persistent_config_fixture() {
        let Ok(path) = std::env::var("NM_APP_INSTANCE_CHILD_ROOT") else {
            return;
        };
        let ready = std::env::var("NM_APP_INSTANCE_CHILD_READY").unwrap();
        let _owner = config(Path::new(&path)).unwrap();
        std::fs::write(ready, "ready").unwrap();
        std::thread::sleep(std::time::Duration::from_secs(30));
    }

    #[test]
    fn second_os_process_cannot_prepare_the_same_persisted_app_and_crash_reopens_it() {
        use std::{
            process::{Command, Stdio},
            time::{Duration, Instant},
        };
        let root = std::env::temp_dir().join(format!("nm-app-process-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let ready = root.join("ready");
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "app::settings_instance_tests::subprocess_persistent_config_fixture",
            ])
            .env("NM_APP_INSTANCE_CHILD_ROOT", &root)
            .env("NM_APP_INSTANCE_CHILD_READY", &ready)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(12);
        while !ready.exists() {
            assert!(
                Instant::now() < deadline,
                "other application did not prepare"
            );
            assert!(
                child.try_wait().unwrap().is_none(),
                "other application exited"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(matches!(
            config(&root),
            Err(ApplicationError::Settings(SettingsError::Storage(_)))
        ));
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(config(&root).is_ok());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn startup_refuses_retargeted_settings_root_without_releasing_original_owner() {
        let _serial = crate::runtime::CORE_TEST_MUTEX.lock().await;
        let root = std::env::temp_dir().join(format!("nm-app-retarget-{}", Uuid::new_v4()));
        let foreign = std::env::temp_dir().join(format!("nm-app-foreign-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&foreign).unwrap();
        let mut configured = config(&root).unwrap();
        configured.settings.repository =
            Arc::new(JsonSettingsRepository::new(foreign.join("settings.json")));
        assert!(matches!(
            ApplicationLifecycle::start(configured).await,
            Err(ApplicationError::Settings(SettingsError::Storage(_)))
        ));
        assert!(config(&root).is_ok());
        std::fs::remove_dir_all(root).unwrap();
        std::fs::remove_dir_all(foreign).unwrap();
    }
}
