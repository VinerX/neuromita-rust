//! Shared desktop messages and their payloads. No dependency on desktop execution owners.
use neuromita::{
    ai_runtime::{
        native_model::{NativeBackend, NativeModelSnapshot},
        native_revisions::NativeRevisionOverview,
        native_trust::NativeAuthorizedRelease,
        native_worker_package::{SavedWorkerExecution, WorkerPackagePlan},
        native_worker_weights::{WorkerModelRequest, WorkerWeightsPlan},
        native_workflow::NativeWorkflowSnapshot,
        runtime_status::RuntimeSnapshot,
    },
    audio::{
        controller::SpeechSessionObservation, input_catalog::AudioInputDevice,
        monitor::MonitorSnapshot,
    },
    character::CharacterId,
    generation::PresetRecord,
    onboarding::GuideChange,
    presentation::{
        ChatSelection, ConversationChange, ConversationChangePreview, ConversationSnapshot,
        PresetSlot,
    },
    remote_voice::RemoteVoicePreset,
    request::RequestId,
    settings::{AsrPreferences, PresetId, PresetSelection, TtsPreferences},
};
use std::{collections::BTreeMap, path::PathBuf, sync::Arc};

use uuid::Uuid;

#[path = "contracts/capture.rs"]
pub mod capture;
#[path = "contracts/dataset.rs"]
pub mod dataset;
#[cfg(feature = "rune-ui")]
#[path = "contracts/game.rs"]
pub mod game;

#[cfg(feature = "rune-ui")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GenerationIssue {
    ContextChanged,
    Internal,
    Restored,
    Retrieval,
    Http(u16),
    Connection,
    Configuration,
    Response,
}

#[cfg(feature = "rune-ui")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GameGeneration {
    pub character: CharacterId,
    pub session: Uuid,
    pub request: RequestId,
    pub issue: Option<GenerationIssue>,
}

pub struct AdministrationSnapshot {
    pub settings: Arc<neuromita::settings::SettingsSnapshot>,
    pub presets: neuromita::presentation::PresetsView,
    pub prompt_sets: Vec<neuromita::prompts::PromptSetInfo>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DatasetOperation {
    Query(Uuid),
    Export(Uuid),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NativeUpdateOperation {
    Check(Uuid),
    Download(Uuid),
    #[cfg(feature = "rune-ui")]
    Prepare(Uuid),
}

pub use neuromita::presentation::ToolOption;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChatOrigin {
    pub character: CharacterId,
    pub selection_revision: u64,
}

impl ChatOrigin {
    pub(super) fn selection(self) -> ChatSelection {
        ChatSelection {
            character: self.character,
            revision: self.selection_revision,
        }
    }
}

impl From<ChatSelection> for ChatOrigin {
    fn from(value: ChatSelection) -> Self {
        Self {
            character: value.character,
            selection_revision: value.revision,
        }
    }
}

pub enum PresetEditorAction {
    Create,
    Save(PresetId, u64, neuromita::generation::PresetConnectionEdit),
    Delete(neuromita::settings::PresetDeletion),
    Move(PresetId, i32),
    Activate(PresetId),
    Vision(u64, Option<PresetId>),
}

pub struct PresetEditorOutcome {
    pub selected: Option<PresetId>,
    pub catalog: neuromita::presentation::PresetsView,
}

pub enum CharacterHistoryAction {
    Preview(neuromita::request::TimelineFence, ConversationChange),
    Apply(Box<ConversationChangePreview>),
    Export(neuromita::request::TimelineFence, PathBuf),
}

pub enum CharacterHistoryOutcome {
    Preview(Box<ConversationChangePreview>),
    Applied(Result<Box<neuromita::presentation::ConversationHistoryPage>, String>),
    Exported(neuromita::export_publication::ExportPublication),
}

pub enum MemoryMaintenanceRequest {
    Capacity(usize),
    Graph(
        neuromita::memory::MemoryId,
        neuromita::knowledge::maintenance::GraphMaintenanceMode,
    ),
}

pub enum MemoryMaintenancePlan {
    Capacity(neuromita::presentation::MemoryCapacityPreview),
    Graph(neuromita::knowledge::maintenance::GraphMaintenancePreview),
}

pub enum CharacterMemoryAction {
    Read,
    Edit(
        Box<neuromita::character::CharacterMemorySnapshot>,
        neuromita::memory::MemoryCommand,
    ),
    PreviewImport(PathBuf),
    ApplyImport(Box<neuromita::knowledge::memory_transfer::MemoryImportPreview>),
    PreviewMaintenance(
        Box<neuromita::character::CharacterMemorySnapshot>,
        MemoryMaintenanceRequest,
    ),
    ApplyMaintenance(Box<MemoryMaintenancePlan>),
    Export(PathBuf),
}

pub enum CharacterMemoryOutcome {
    Page(Box<neuromita::presentation::MemoryListPage>),
    ImportPreview(Box<neuromita::knowledge::memory_transfer::MemoryImportPreview>),
    MaintenancePreview(Box<MemoryMaintenancePlan>),
    Exported(neuromita::export_publication::ExportPublication),
}

#[cfg(feature = "rune-ui")]
pub enum InspectorAction {
    Read,
    Events(Option<neuromita::timeline::domain::inspection::EventTarget>),
    Caption(
        neuromita::request::TimelineFence,
        neuromita::presentation::character_inspector::ImageId,
        Option<String>,
    ),
    Image(
        neuromita::request::TimelineFence,
        neuromita::presentation::character_inspector::ImageId,
    ),
    Export(PathBuf, Vec<u8>),
}
#[cfg(feature = "rune-ui")]
pub enum InspectorOutcome {
    CaptionSaved,
    Snapshot(Box<neuromita::presentation::character_inspector::InspectorSnapshot>),
    Image(Vec<u8>),
    Exported(neuromita::export_publication::ExportPublication),
}
#[cfg(feature = "rune-ui")]
pub enum SettingsMutation {
    Standard(u64, neuromita::presentation::StandardSettingsEdit),
    Visibility(neuromita::settings::SettingsArea, bool),
    HidePrivate(bool),
    Structured(neuromita::settings::StructuredDisplayMode),
    Tts(TtsPreferences),
    VoiceInLauncher(bool),
    VoiceInGame(bool),
    Volume(u8),
    AsrEnabled(bool),
    Asr(AsrPreferences, Option<String>),
}

#[cfg(feature = "rune-ui")]
pub enum ChatSubmission {
    Text(String),
    File(String, String),
}

pub enum ProfileAction {
    FishFolder(std::path::PathBuf),
    FishApply(
        neuromita::preset_transfer::python_providers::FishReview,
        bool,
    ),
    TelegramFolder(std::path::PathBuf),
    TelegramPrepare(neuromita::preset_transfer::python_providers::TelegramReview),
    CatalogFolder(std::path::PathBuf),
    CatalogApply(Box<neuromita::generation::PythonCatalogReview>),
    CatalogUndo(Box<neuromita::generation::PythonCatalogUndo>),
    PythonFolder(std::path::PathBuf),
    PythonVoiceFolder(std::path::PathBuf),
    PythonApply(Box<neuromita::settings::PythonFolderReview>),
    PythonUndo(Box<neuromita::settings::PythonUndo>),
    Export(std::path::PathBuf, bool),
    Preview(std::path::PathBuf),
    Apply(u64, Box<neuromita::settings::SettingsTransfer>),
}

pub enum ProfileResult {
    FishReview(
        neuromita::preset_transfer::python_providers::FishReview,
        bool,
    ),
    FishApplied,
    TelegramReview(neuromita::preset_transfer::python_providers::TelegramReview),
    TelegramDraft(neuromita::preset_transfer::python_providers::TelegramCredentials),
    TelegramPrepared,
    CatalogReview(Box<neuromita::generation::PythonCatalogReview>),
    CatalogApplied(Box<neuromita::generation::PythonCatalogUndo>),
    CatalogReverted,
    PythonReview(Box<neuromita::settings::PythonFolderReview>),
    PythonApplied(Box<neuromita::settings::PythonUndo>),
    PythonReverted,
    Exported,
    Preview(
        u64,
        Box<neuromita::settings::SettingsTransfer>,
        Option<neuromita::presentation::ai_hub_catalog::ProfileReview>,
    ),
    Applied,
}

pub enum GlobalIntent {
    Preview(neuromita::timeline::GlobalAction),
    Confirm(neuromita::timeline::GlobalReview),
}
pub enum GlobalReceipt {
    Preview(neuromita::timeline::GlobalReview),
    Applied(Option<std::path::PathBuf>),
}

#[cfg(feature = "rune-ui")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PersonalTicket {
    pub id: uuid::Uuid,
    pub roster: neuromita::presentation::ChatRoster,
}

#[cfg(feature = "rune-ui")]
pub enum PersonalAction {
    Read,
    ReadHardcore,
    Reply(String, tokio_util::sync::CancellationToken),
}

#[cfg(feature = "rune-ui")]
pub struct PersonalReceipt {
    pub ticket: PersonalTicket,
    pub admitted: bool,
    pub failure: Option<String>,
    pub history: Result<Box<ConversationSnapshot>, String>,
}

#[derive(Clone, Copy)]
pub struct DiagnosticReply {
    pub request: RequestId,
    pub author: CharacterId,
    pub live_selection: Option<neuromita::timeline::selection::TimelineSelection>,
}

impl DiagnosticReply {
    pub fn from_history(
        snapshot: &ConversationSnapshot,
        request: RequestId,
        live: bool,
        visible: impl Fn(&neuromita::timeline::domain::ProjectedMessage) -> bool,
    ) -> Option<Self> {
        let reply = snapshot.messages.iter().rev().find(|m| {
            m.role == neuromita::timeline::domain::MessageRole::Assistant
                && m.diagnostic_request() == Some(request)
                && visible(m)
        })?;
        Some(Self {
            request,
            author: CharacterId::parse(reply.speaker.as_deref()?)?,
            live_selection: live.then_some(snapshot.selection),
        })
    }
}

pub enum NativeCommand {
    #[cfg(not(feature = "rune-ui"))]
    SelectRvcModel(neuromita::settings::InstalledWorkerReference),
    #[cfg(feature = "rune-ui")]
    SelectRvcModelAt(uuid::Uuid, neuromita::settings::InstalledWorkerReference),
    #[cfg(not(feature = "rune-ui"))]
    SetVoiceConversion(neuromita::settings::SpeechModelReference, bool),
    #[cfg(not(feature = "rune-ui"))]
    CleanupNativeRuntime,
    #[cfg(feature = "rune-ui")]
    CleanupNativeRuntime(uuid::Uuid),
    SelectNativeRevision {
        model_id: String,
        manifest_sha256: String,
        backend: String,
    },
    ActivateNativeModel {
        model_id: String,
        service: String,
        revision: String,
    },
    StopNativeModel {
        service: String,
        model_id: String,
        revision: String,
    },
    InstallNativePackage {
        model_id: String,
        manifest_sha256: String,
        backend: String,
    },
    PreviewNativePackage {
        model_id: String,
        manifest_sha256: String,
        backend: String,
    },
    #[cfg(not(feature = "rune-ui"))]
    CancelNativePackageInstall,
    #[cfg(feature = "rune-ui")]
    CancelNativePackageInstall(uuid::Uuid),
}

pub enum Command {
    Native(NativeCommand),
    #[cfg(feature = "rune-ui")]
    Personal(PersonalTicket, PersonalAction),
    GlobalMaintenance(uuid::Uuid, GlobalIntent),
    Profile(uuid::Uuid, ProfileAction),
    #[cfg(feature = "rune-ui")]
    CharacterInspector(uuid::Uuid, CharacterId, InspectorAction),
    CharacterMemory(uuid::Uuid, CharacterId, CharacterMemoryAction),
    CharacterHistoryAction(u64, CharacterId, CharacterHistoryAction),
    PresetEditor(u64, PresetEditorAction),
    CheckPreset(
        u64,
        PresetId,
        neuromita::generation::preset_probe::PresetProbe,
    ),
    CancelPresetCheck(u64),
    SaveMcp(neuromita::settings::McpSettings),
    SetLocalControlEnabled(bool),
    #[cfg(feature = "rune-ui")]
    SettingsEdit(uuid::Uuid, SettingsMutation),
    BeatCache(uuid::Uuid, bool),
    CancelBeatIndex(uuid::Uuid),
    #[cfg(feature = "rune-ui")]
    RetryUnityReply(GameGeneration),
    CheckNativeUpdate(uuid::Uuid),
    DownloadNativeUpdate(uuid::Uuid),
    #[cfg(feature = "rune-ui")]
    PrepareNativeUpdate(uuid::Uuid, neuromita::updater::check::NativeDownloadResult),
    Dataset(uuid::Uuid, dataset::Action, dataset::Query),
    ExportDataset(
        uuid::Uuid,
        neuromita::finetune::ExportFormat,
        PathBuf,
        PathBuf,
        neuromita::finetune::SampleFilters,
    ),
    #[cfg(not(feature = "rune-ui"))]
    SelectSpeechModel(
        neuromita::ai_runtime::AiService,
        neuromita::settings::SpeechModelReference,
    ),
    #[cfg(not(feature = "rune-ui"))]
    SelectVoiceSet(neuromita::ai_runtime::voice_set::VoiceSetReference),
    #[cfg(not(feature = "rune-ui"))]
    RefreshVoiceSets,
    #[cfg(not(feature = "rune-ui"))]
    ImportVoiceSet(PathBuf),
    #[cfg(not(feature = "rune-ui"))]
    ExportVoiceSet(neuromita::ai_runtime::voice_set::VoiceSetReference, PathBuf),
    #[cfg(not(feature = "rune-ui"))]
    PreviewVoiceSet(neuromita::ai_runtime::voice_set::VoiceSetReference),
    #[cfg(not(feature = "rune-ui"))]
    InstallVoiceSet(neuromita::ai_runtime::voice_set::VoiceSetReference, String),
    #[cfg(not(feature = "rune-ui"))]
    SelectKnowledgeModel(
        neuromita::ai_runtime::AiService,
        neuromita::settings::InstalledWorkerReference,
    ),
    #[cfg(feature = "rune-ui")]
    SpeechSelectAt(uuid::Uuid, SpeechSelector),
    #[cfg(feature = "rune-ui")]
    VoiceSetAt(uuid::Uuid, VoiceSetAction),
    #[cfg(feature = "rune-ui")]
    HubWorkerAt(uuid::Uuid, HubWorkerAction),
    RefreshReleases,
    MemorySelect(CharacterId),
    MemoryEdit(
        uuid::Uuid,
        neuromita::character::CharacterMemorySnapshot,
        Vec<neuromita::memory::MemoryCommand>,
    ),
    MemoryRecall(uuid::Uuid, CharacterId, neuromita::memory::MemoryId, String),
    GraphPreview(
        uuid::Uuid,
        CharacterId,
        neuromita::memory::MemoryId,
        neuromita::knowledge::maintenance::GraphMaintenanceMode,
    ),
    GraphApply(uuid::Uuid, CharacterId),
    GraphAbort(uuid::Uuid),
    Preview(ChatOrigin, ConversationChange),
    #[cfg(feature = "rune-ui")]
    PreviewAt(
        uuid::Uuid,
        ChatOrigin,
        neuromita::request::TimelineFence,
        ConversationChange,
    ),
    #[cfg(feature = "rune-ui")]
    DecideChangeAt(uuid::Uuid, ChatOrigin, bool),
    #[cfg(feature = "rune-ui")]
    ReadReplyText(
        uuid::Uuid,
        neuromita::timeline::selection::TimelineSelection,
        neuromita::timeline::EventId,
        RequestId,
        bool,
    ),
    #[cfg(feature = "rune-ui")]
    ReadMessageImage(
        ChatOrigin,
        neuromita::request::TimelineFence,
        neuromita::timeline::EventId,
        usize,
        uuid::Uuid,
    ),
    Confirm(ChatOrigin),
    Abort(ChatOrigin),
    Diagnostics(ChatOrigin),
    #[cfg(feature = "rune-ui")]
    RemoveArchiveCopy(uuid::Uuid, neuromita::request::ArchiveCopy),
    DiagnosticView(ChatOrigin, uuid::Uuid, Option<DiagnosticReply>),
    NewPreset,
    UpdatePreset(PresetId, neuromita::generation::PresetConnectionEdit),
    DeletePreset(PresetId),
    MovePreset(PresetId, i32),
    ActivePreset(PresetId),
    AssignPreset(CharacterId, PresetSlot, PresetSelection),
    AssignAllPresets(CharacterId, PresetSelection),
    SelectPromptSet(CharacterId, String),
    DebugSelect(CharacterId),
    SaveCharacterProfile(CharacterId, u64, neuromita::settings::CharacterSettings),
    RetryCharacterProfileSave(CharacterId),
    #[cfg(feature = "rune-ui")]
    SaveCharacterProfileAt(
        uuid::Uuid,
        CharacterId,
        u64,
        neuromita::settings::CharacterSettings,
    ),
    RefreshPromptCatalog,
    ReadCharacterHistory(
        u64,
        CharacterId,
        Option<(
            neuromita::timeline::ContextAnchor,
            neuromita::timeline::selection::TimelineSelection,
        )>,
        usize,
    ),
    OpenPromptFolder(CharacterId),
    VoiceInLauncher(bool),
    VoiceInGame(bool),
    VoiceName(String),
    SaveTts(TtsPreferences),
    StartLocalTts,
    AsrWorkerEnabled(bool),
    RestartAsrWorker,
    TelegramConnect {
        api_id: String,
        api_hash: String,
        phone: String,
    },
    TelegramCode(String),
    TelegramPassword(String),
    TelegramDisconnect,
    #[cfg(not(feature = "rune-ui"))]
    RemoteVoice(RemoteVoiceAction),
    #[cfg(feature = "rune-ui")]
    RemoteVoiceRequest(uuid::Uuid, u64, RemoteVoiceAction),
    SaveCharacterVoice(Option<CharacterId>, String),
    SaveAsr(AsrPreferences, Option<String>),
    RefreshSpeechInventory,
    RefreshNativeModels,
    CheckWorkerUpdates(Option<uuid::Uuid>),
    #[cfg(not(feature = "rune-ui"))]
    BrowseWorkers(WorkerBrowserCommand),
    CancelWorkerRecipe(uuid::Uuid),
    RefreshHardware,
    SectionVisibility(neuromita::settings::SettingsArea, bool),
    HidePrivate(bool),
    StructuredDisplay(neuromita::settings::StructuredDisplayMode),
    SetInterfaceLanguage(neuromita::settings::Language),
    #[cfg(not(feature = "rune-ui"))]
    Chess(neuromita::presentation::ChessAction),
    #[cfg(feature = "rune-ui")]
    Game(game::Request),
    ChangeGuide {
        request_id: u64,
        change: GuideChange,
    },
    RetryGuideChange {
        request_id: u64,
    },
    SetToolOption(ToolOption, bool),
    SetToolDepth(u8),
    SetMemoryDedupEnabled(bool),
    SetMemoryDedupThreshold(u16),
    Select(ChatOrigin, CharacterId),
    #[cfg(feature = "rune-ui")]
    SelectRoster(uuid::Uuid, ChatOrigin, neuromita::presentation::ChatRoster),
    #[cfg(feature = "rune-ui")]
    CancelGroup(ChatOrigin, neuromita::presentation::GroupAttemptId),
    #[cfg(feature = "rune-ui")]
    RetryGroup(ChatOrigin, neuromita::presentation::GroupAttemptId),
    Send(ChatOrigin, String),
    DraftChanged(ChatOrigin, String),
    #[cfg(feature = "rune-ui")]
    EditDraft(ChatOrigin, u64, String),
    #[cfg(feature = "rune-ui")]
    ResolveSpeechReview(ChatOrigin, u64, Option<String>),
    AttachFile(ChatOrigin, String, String),
    Capture(ChatOrigin, capture::Action),
    #[cfg(feature = "rune-ui")]
    SubmitChat(uuid::Uuid, ChatOrigin, ChatSubmission),
    #[cfg(feature = "rune-ui")]
    CaptureAt(uuid::Uuid, ChatOrigin, capture::Action),
    Cancel(ChatOrigin, RequestId),
    Retry(ChatOrigin, RequestId),
    Refresh,
    LoadOlder(
        ChatOrigin,
        u64,
        neuromita::timeline::ContextAnchor,
        neuromita::timeline::selection::TimelineSelection,
        usize,
    ),
    Volume(u8),
    #[cfg(not(feature = "rune-ui"))]
    SpeechSessionEnabled(bool),
    #[cfg(not(feature = "rune-ui"))]
    ChatSpeechToggle(ChatOrigin, bool),
    #[cfg(feature = "rune-ui")]
    ChatSpeechToggle(
        uuid::Uuid,
        ChatOrigin,
        neuromita::audio::controller::SpeechSessionStamp,
        bool,
    ),
    #[cfg(not(feature = "rune-ui"))]
    SpeechPushToTalk(bool),
    #[cfg(feature = "rune-ui")]
    SpeechPushToTalk(SpeechHold),
    MicrophoneTest(bool, String, String),
}

#[cfg(feature = "rune-ui")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpeechHold {
    Begin {
        hold: Uuid,
        origin: ChatOrigin,
        session: neuromita::audio::controller::SpeechSessionStamp,
    },
    End {
        hold: Uuid,
    },
}

pub enum WorkerBrowserCommand {
    Plan {
        id: String,
        digest: String,
    },
    Install {
        id: String,
        digest: String,
        backend: Option<NativeBackend>,
    },
    PrepareRecipe {
        id: String,
        digest: String,
        model: Option<String>,
        update: bool,
    },
    DiscoverRecipeRvc {
        selection: neuromita::ai_runtime::native_worker_recipe::WorkerRecipeSelection,
        revision: String,
    },
    PreviewRecipe(neuromita::ai_runtime::native_worker_recipe::WorkerRecipeSelection),
    ConfirmRecipe {
        selection: neuromita::ai_runtime::native_worker_recipe::WorkerRecipeSelection,
        revision: String,
        license_accepted: bool,
    },
    InstallRecipe {
        id: String,
        digest: String,
    },
    SaveConfiguration {
        request: WorkerModelRequest,
        execution: Option<(NativeBackend, Option<String>)>,
        edits: Vec<neuromita::settings::WorkerInferenceEdit>,
        conversions: Vec<neuromita::settings::WorkerVoiceConversionEdit>,
    },
    SaveInference {
        request: WorkerModelRequest,
        edit: neuromita::settings::WorkerInferenceEdit,
    },
    InstallRuntime(neuromita::ai_runtime::native_worker_package::WorkerBackendDependency),
    PreviewWeights {
        request: WorkerModelRequest,
        paths: BTreeMap<String, PathBuf>,
    },
    InstallWeights(WorkerModelRequest),
    SaveExecution {
        request: WorkerModelRequest,
        backend: NativeBackend,
        gpu_luid: Option<String>,
    },
    Start {
        request: WorkerModelRequest,
        backend: NativeBackend,
        gpu_luid: Option<String>,
    },
    Stop(uuid::Uuid),
    StopService(
        neuromita::ai_runtime::AiService,
        neuromita::settings::InstalledWorkerReference,
        uuid::Uuid,
    ),
    RemoveWorker {
        id: String,
        digest: String,
        model: Option<String>,
    },
}

pub enum HubWorkerAction {
    Browse(WorkerBrowserCommand),
    SelectKnowledge(
        neuromita::ai_runtime::AiService,
        neuromita::settings::InstalledWorkerReference,
    ),
    ConfigureKnowledge {
        expected: neuromita::settings::NativeKnowledgeSelection,
        selection: neuromita::settings::NativeKnowledgeSelection,
    },
}

pub enum WorkerBrowserUpdate {
    UpdatesChecked,
    Plan(Box<WorkerPackagePlan>),
    RecipePrepared {
        already_installed: bool,
        package: Option<Box<WorkerPackagePlan>>,
        selection: neuromita::ai_runtime::native_worker_recipe::WorkerRecipeSelection,
        review: Result<Box<neuromita::ai_runtime::native_worker_recipe::WorkerRecipePlan>, String>,
    },
    RecipePlan(Box<neuromita::ai_runtime::native_worker_recipe::WorkerRecipePlan>),
    Installed {
        reused: bool,
        warning: Option<String>,
    },
    RuntimeInstalled(
        neuromita::ai_runtime::native_worker_package::WorkerBackendDependency,
        bool,
    ),
    WeightsPlan(WorkerWeightsPlan, Box<WorkerModelRequest>),
    WeightsRequested,
    ExecutionSaved(String, SavedWorkerExecution),
    KnowledgeSelected,
    VoiceConversionSaved,
    Started(NativeModelSnapshot),
    Stopped,
    Removed(Option<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphPreviewReport {
    pub count: usize,
    pub relations: Vec<neuromita::memory::ProvenancedRelation>,
}

pub enum RemoteVoiceAction {
    Add,
    Delete,
    SelectWithSave(String, RemoteVoicePreset),
    Save(RemoteVoicePreset),
    Preview(String, Option<CharacterId>, RemoteVoicePreset),
    Cancel,
}

pub enum VoiceSetAction {
    Refresh,
    Import(PathBuf),
    #[cfg(not(feature = "rune-ui"))]
    Export(neuromita::ai_runtime::voice_set::VoiceSetReference, PathBuf),
    Preview(neuromita::ai_runtime::voice_set::VoiceSetReference),
    Install(neuromita::ai_runtime::voice_set::VoiceSetReference, String),
}

pub enum VoiceSetUpdate {
    Exported,
    Refreshed,
    Plan(neuromita::ai_runtime::voice_set_distribution::VoiceSetInstallPlan),
    Requested,
}

pub enum Update {
    #[cfg(feature = "rune-ui")]
    Personal(PersonalReceipt),
    GlobalMaintenance(uuid::Uuid, Result<GlobalReceipt, String>),
    Profile(uuid::Uuid, Result<ProfileResult, String>),
    #[cfg(feature = "rune-ui")]
    CharacterInspector(uuid::Uuid, CharacterId, Result<InspectorOutcome, String>),
    BeatProgress(uuid::Uuid, neuromita::music::batch::BatchSummary),
    BeatFinished(
        uuid::Uuid,
        Option<Result<neuromita::music::batch::BatchSummary, String>>,
        Result<neuromita::game_link::BeatCacheView, String>,
    ),
    NativeUpdateChecked(
        uuid::Uuid,
        Result<neuromita::updater::check::NativeUpdateResult, String>,
    ),
    NativeUpdateDownloaded(
        uuid::Uuid,
        Result<neuromita::updater::check::NativeDownloadResult, String>,
    ),
    #[cfg(feature = "rune-ui")]
    NativeUpdatePrepared(
        uuid::Uuid,
        Result<neuromita::updater::application::ApplicationPreparedUpdate, String>,
    ),
    Dataset(uuid::Uuid, Result<Box<dataset::DatasetView>, String>),
    DatasetExported(
        uuid::Uuid,
        Result<neuromita::finetune::ExportReport, String>,
    ),
    Mcp(neuromita::mcp::McpStatus),
    McpConfiguration(neuromita::settings::McpSettings),
    RuntimeStatus(RuntimeSnapshot),
    #[cfg(not(feature = "rune-ui"))]
    RemoteVoices(neuromita::remote_voice::RemoteVoiceConfig),
    #[cfg(not(feature = "rune-ui"))]
    RemoteVoiceState(String, bool),
    #[cfg(feature = "rune-ui")]
    RemoteVoiceObserved(neuromita::remote_voice::RemoteVoiceConfiguration),
    #[cfg(feature = "rune-ui")]
    RemoteVoiceReceipt(uuid::Uuid, Result<(), String>),
    #[cfg(not(feature = "rune-ui"))]
    SpeechSessionStatus(neuromita::audio::controller::SpeechSessionSnapshot),
    #[cfg(feature = "rune-ui")]
    SpeechSessionStatus(SpeechSessionObservation),
    #[cfg(feature = "rune-ui")]
    ChatSpeechReceipt(uuid::Uuid, ChatOrigin, Result<(), String>),
    MicrophoneTestStatus(MonitorSnapshot),
    SpeechDraft(neuromita::presentation::SpeechDraftSnapshot),
    SpeechPartial(Option<neuromita::audio::transcript_bridge::RoutedPartial>),
    #[cfg(feature = "rune-ui")]
    SpeechReview(Option<neuromita::presentation::SpeechReview>),
    #[cfg(feature = "rune-ui")]
    SpeechReviewResolved(ChatOrigin, u64, Result<(), String>),
    #[cfg(feature = "rune-ui")]
    DraftEdited(
        ChatOrigin,
        u64,
        Result<neuromita::presentation::SpeechDraftSnapshot, String>,
    ),
    #[cfg(not(feature = "rune-ui"))]
    SpeechSelection(
        SpeechSelector,
        Result<Box<neuromita::settings::SpeechSettings>, String>,
    ),
    #[cfg(feature = "rune-ui")]
    SpeechSelectionAt(uuid::Uuid, SpeechSelector, Result<(), String>),
    Hardware(neuromita::presentation::hardware::HardwareView),
    CharacterCatalog(Vec<neuromita::character::CharacterDefinition>),
    SpeechDevices(Vec<AudioInputDevice>),
    NativeModels(Box<NativeWorkflowSnapshot>),
    #[cfg(not(feature = "rune-ui"))]
    WorkerBrowser(Result<WorkerBrowserUpdate, String>),
    #[cfg(feature = "rune-ui")]
    WorkerBrowserAt(uuid::Uuid, Result<WorkerBrowserUpdate, String>),
    #[cfg(not(feature = "rune-ui"))]
    VoiceSet(Result<VoiceSetUpdate, String>),
    #[cfg(feature = "rune-ui")]
    VoiceSetAt(uuid::Uuid, Result<VoiceSetUpdate, String>),
    NativeReleaseCatalog(Vec<NativeAuthorizedRelease>, NativeRevisionOverview),
    IndexedCatalog(Box<neuromita::ai_runtime::native_worker_package::IndexedCatalog>),
    WorkerCatalogError(String),
    #[cfg(feature = "rune-ui")]
    VoiceSetInventory(Result<Box<neuromita::ai_runtime::voice_set::VoiceSetInventory>, String>),
    NativeError(String),
    #[cfg(not(feature = "rune-ui"))]
    NativeRuntimeCleaned(Result<usize, String>),
    #[cfg(feature = "rune-ui")]
    NativeRuntimeCleaned(uuid::Uuid, Result<usize, String>),
    NativeInstallPlan(Result<neuromita::ai_runtime::native_https::NativeInstallPlan, String>),
    NativeDownloadStatus {
        summary: String,
        percent: i32,
        active: bool,
        #[cfg(feature = "rune-ui")]
        cancel_target: Option<uuid::Uuid>,
    },
    Releases(Arc<neuromita::presentation::ReleasesSnapshot>),
    ReleaseError(String),
    CharacterMemory(
        uuid::Uuid,
        CharacterId,
        Result<CharacterMemoryOutcome, String>,
    ),
    Memory(Box<neuromita::presentation::MemoryListPage>),
    MemoryError(String),
    MemorySaved(uuid::Uuid),
    MemoryEditError(uuid::Uuid, String),
    MemoryRecallResult(uuid::Uuid, Result<Option<String>, String>),
    GraphCapability(bool),
    GraphPreviewResult(uuid::Uuid, Result<GraphPreviewReport, String>),
    GraphApplyResult(uuid::Uuid, Result<(), String>),
    Confirmation(ChatOrigin, Option<(ConversationChange, usize)>),
    #[cfg(feature = "rune-ui")]
    ChangePreviewReceipt(
        uuid::Uuid,
        ChatOrigin,
        Result<(ConversationChange, usize), String>,
    ),
    #[cfg(feature = "rune-ui")]
    ChangeDecisionReceipt(uuid::Uuid, ChatOrigin, Result<(), String>),
    #[cfg(feature = "rune-ui")]
    ArchiveCopyRemoved(uuid::Uuid, bool),
    Diagnostics(ChatOrigin, String),
    DiagnosticView(
        ChatOrigin,
        uuid::Uuid,
        Option<Arc<neuromita::request::DiagnosticView>>,
    ),
    Selection(ChatSelection),
    ConversationError(ChatOrigin, String),
    Connections(std::sync::Arc<neuromita::server::ServerSnapshot>),
    #[cfg(feature = "rune-ui")]
    GameLinkSessions(Option<usize>),
    #[cfg(feature = "rune-ui")]
    GameGeneration(GameGeneration),
    #[cfg(feature = "rune-ui")]
    UnityRetry(Option<neuromita::game_link::UnityRetry>),
    #[cfg(feature = "rune-ui")]
    UnityRetryRejected(GameGeneration),
    Administration(Box<AdministrationSnapshot>),
    CharacterDebug {
        character: CharacterId,
        fields: Vec<neuromita::presentation::CharacterDebugField>,
        error: Option<String>,
    },
    PresetCreated(PresetId, PresetRecord),
    AdminSaved,
    #[cfg(feature = "rune-ui")]
    SettingsReceipt(uuid::Uuid, Result<u64, String>),
    #[cfg(feature = "rune-ui")]
    RvcSelected(uuid::Uuid, Result<(), String>),
    InterfaceLanguage(neuromita::settings::Language),
    InterfaceLanguageError(String),
    #[cfg(not(feature = "rune-ui"))]
    Chess(Result<Option<Box<neuromita::games::chess::ChessProjection>>, String>),
    #[cfg(feature = "rune-ui")]
    Game(game::Scope, game::Observation),
    GuidePersisted {
        request_id: u64,
        change: GuideChange,
    },
    GuideFailed {
        request_id: u64,
        error: String,
    },
    GuideRejected {
        request_id: u64,
        error: String,
    },
    TransitionTelegram(Option<neuromita::preset_transfer::python_providers::TelegramCredentials>),
    TelegramAuth {
        phase: i32,
        status: String,
    },
    PresetSaved(PresetId),
    PresetEditor(u64, Result<Box<PresetEditorOutcome>, String>),
    PresetChecked(
        u64,
        Result<Vec<neuromita::generation::preset_probe::ProbeModel>, String>,
    ),
    AdminError(String),
    CharacterProfileError(CharacterId, String),
    #[cfg(feature = "rune-ui")]
    CharacterProfileReceipt(uuid::Uuid, CharacterId, Result<u64, String>),
    CharacterHistory(
        u64,
        CharacterId,
        Result<Box<neuromita::presentation::ConversationHistoryPage>, String>,
    ),
    CharacterHistoryAction(u64, CharacterId, Result<CharacterHistoryOutcome, String>),
    Stopped,
    Connecting,
    Connected(String),
    Snapshot(ChatOrigin, Box<ConversationSnapshot>),
    OlderPage(
        ChatOrigin,
        u64,
        Result<neuromita::presentation::ConversationHistoryPage, String>,
    ),
    Sent(ChatOrigin, String),
    FileAttached(ChatOrigin, String, String),
    VideoCapture(capture::View),
    #[cfg(feature = "rune-ui")]
    ChatReceipt(uuid::Uuid, ChatOrigin, Result<(), String>),
    #[cfg(feature = "rune-ui")]
    CaptureReceipt(uuid::Uuid, ChatOrigin, Result<(), String>),
    #[cfg(feature = "rune-ui")]
    RosterReceipt(uuid::Uuid, ChatOrigin, Result<ChatSelection, String>),
    #[cfg(feature = "rune-ui")]
    ReplyText(uuid::Uuid, neuromita::timeline::EventId, Option<String>),
    #[cfg(feature = "rune-ui")]
    MessageImage(ChatOrigin, uuid::Uuid, Result<Vec<u8>, String>),
    Error(String),
    #[cfg(feature = "rune-ui")]
    GroupActionError(ChatOrigin, neuromita::presentation::GroupAttemptId, String),
    ChatError(ChatOrigin, String),
}

#[derive(Clone, PartialEq, Eq)]
pub enum SpeechSelector {
    Model(
        neuromita::ai_runtime::AiService,
        neuromita::settings::SpeechModelReference,
    ),
    VoiceSet(neuromita::ai_runtime::voice_set::VoiceSetReference),
}

impl SpeechSelector {
    pub fn same_picker(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Model(left, _), Self::Model(right, _)) => left == right,
            (Self::VoiceSet(_), Self::VoiceSet(_)) => true,
            _ => false,
        }
    }
}

impl Update {
    pub fn speech_session(observation: SpeechSessionObservation) -> Self {
        #[cfg(feature = "rune-ui")]
        {
            Self::SpeechSessionStatus(observation)
        }
        #[cfg(not(feature = "rune-ui"))]
        {
            Self::SpeechSessionStatus(observation.snapshot)
        }
    }
}
