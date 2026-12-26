use std::{collections::BTreeMap, sync::Arc};

use tokio::sync::watch;

use crate::{
    character::CharacterId,
    generation::ToolSettings,
    settings::{
        AppSettings, AsrPreferences, CharacterSettings, GuideLevel, InterfaceSettings, Language,
        MemorySettings, OnboardingSettings, OperationPresets, PresetId, PresetSelection,
        SettingsArea, SettingsDomain, SettingsError, SettingsOwner, SettingsSnapshot,
        SettingsTransfer, SpeechModelReference, SpeechSettings, StructuredDisplayMode,
        TtsPreferences, VoiceSettings, Volume,
    },
};

type PropertyReader<T> = Arc<dyn Fn(&AppSettings) -> T + Send + Sync>;
type PropertyWriter<T> = Arc<dyn Fn(&SettingsOwner, T) -> Result<(), SettingsError> + Send + Sync>;

pub struct ObservedProperty<T> {
    source: watch::Receiver<Arc<SettingsSnapshot>>,
    project: PropertyReader<T>,
}

impl<T> Clone for ObservedProperty<T> {
    fn clone(&self) -> Self {
        Self {
            source: self.source.clone(),
            project: Arc::clone(&self.project),
        }
    }
}

impl<T: Clone + PartialEq> ObservedProperty<T> {
    fn new(
        owner: &SettingsOwner,
        project: impl Fn(&AppSettings) -> T + Send + Sync + 'static,
    ) -> Self {
        Self {
            source: owner.subscribe(),
            project: Arc::new(project),
        }
    }
    pub fn get(&self) -> T {
        (self.project)(&self.source.borrow().values)
    }
    pub fn observe(&self) -> PropertyObserver<T> {
        PropertyObserver {
            source: self.source.clone(),
            project: Arc::clone(&self.project),
            previous: None,
        }
    }
}

pub struct BoundProperty<T> {
    owner: Arc<SettingsOwner>,
    read: ObservedProperty<T>,
    write: PropertyWriter<T>,
}

impl<T: Clone> Clone for BoundProperty<T> {
    fn clone(&self) -> Self {
        Self {
            owner: Arc::clone(&self.owner),
            read: self.read.clone(),
            write: Arc::clone(&self.write),
        }
    }
}

impl<T: Clone + PartialEq> BoundProperty<T> {
    fn new(
        owner: Arc<SettingsOwner>,
        project: impl Fn(&AppSettings) -> T + Send + Sync + 'static,
        write: impl Fn(&SettingsOwner, T) -> Result<(), SettingsError> + Send + Sync + 'static,
    ) -> Self {
        Self {
            read: ObservedProperty::new(&owner, project),
            owner,
            write: Arc::new(write),
        }
    }
    pub fn get(&self) -> T {
        self.read.get()
    }
    pub fn set(&self, value: T) -> Result<(), SettingsError> {
        (self.write)(&self.owner, value)
    }
    pub fn observe(&self) -> PropertyObserver<T> {
        self.read.observe()
    }
}

pub struct PropertyObserver<T> {
    source: watch::Receiver<Arc<SettingsSnapshot>>,
    project: PropertyReader<T>,
    previous: Option<T>,
}

impl<T: Clone + PartialEq> PropertyObserver<T> {
    pub async fn next(&mut self) -> Result<T, SettingsError> {
        loop {
            let value = {
                let snapshot = self.source.borrow_and_update();
                if snapshot.closed {
                    return Err(SettingsError::Stopped);
                }
                (self.project)(&snapshot.values)
            };
            if self.previous.as_ref() != Some(&value) {
                self.previous = Some(value.clone());
                return Ok(value);
            }
            self.source
                .changed()
                .await
                .map_err(|_| SettingsError::Stopped)?;
        }
    }
}

#[derive(Clone)]
pub struct VoiceSettingsPresenter {
    pub volume: BoundProperty<Volume>,
    pub in_launcher: BoundProperty<bool>,
    pub in_game: BoundProperty<bool>,
    pub voice: BoundProperty<String>,
}

pub struct TtsSettingsPresenter {
    owner: Arc<SettingsOwner>,
    pub model: BoundProperty<Option<SpeechModelReference>>,
    pub preferences: BoundProperty<TtsPreferences>,
}

pub struct AsrSettingsPresenter {
    pub model: BoundProperty<Option<SpeechModelReference>>,
    pub preferences: BoundProperty<AsrPreferences>,
}

impl AsrSettingsPresenter {
    pub fn observe_device(&self) -> watch::Receiver<crate::settings::AsrDeviceSnapshot> {
        self.preferences.owner.observe_asr_device()
    }

    pub(crate) fn policy_stamp(&self) -> (AsrPreferences, u64) {
        self.preferences.owner.asr_policy()
    }

    /// A preference edit does not replace the independently selected model.
    /// The caller explicitly requests an enabled-state edit or leaves it unchanged.
    pub fn save_preferences(
        &self,
        mut value: AsrPreferences,
        language: Option<String>,
        enabled: Option<bool>,
    ) -> Result<(), SettingsError> {
        if language
            .as_ref()
            .is_some_and(|language| language.len() > 32)
        {
            return Err(SettingsError::Validation(
                "invalid ASR model language".into(),
            ));
        }
        self.preferences
            .owner
            .edit_checked::<SpeechSettings>(|settings| {
                value.enabled = enabled.unwrap_or(settings.asr.enabled);
                value.model_languages = std::mem::take(&mut settings.asr.model_languages);
                if let Some(language) = language
                    && let Some(model) = settings.model_ref(crate::ai_contract::AiService::Asr)
                {
                    value
                        .model_languages
                        .insert(model.model_id.clone(), language);
                }
                settings.asr = value;
                Ok(())
            })
            .map(|_| ())
    }
}

impl TtsSettingsPresenter {
    pub fn save_preferences(&self, mut value: TtsPreferences) -> Result<(), SettingsError> {
        self.owner
            .edit_checked::<SpeechSettings>(|settings| {
                value.default_voice_id = std::mem::take(&mut settings.tts.default_voice_id);
                value.character_voice_ids = std::mem::take(&mut settings.tts.character_voice_ids);
                settings.tts = value;
                Ok(())
            })
            .map(|_| ())
    }

    pub fn save_character_voice(
        &self,
        character: Option<CharacterId>,
        voice_id: String,
    ) -> Result<(), SettingsError> {
        if voice_id.len() > 512 {
            return Err(SettingsError::Validation("invalid voice ID".into()));
        }
        self.owner
            .edit_checked::<SpeechSettings>(|settings| {
                if let Some(character) = character {
                    settings.tts.character_voice_ids.insert(character, voice_id);
                } else {
                    settings.tts.default_voice_id = voice_id;
                }
                Ok(())
            })
            .map(|_| ())
    }
}

mod catalog;
pub(crate) use catalog::catalog_error;
pub use catalog::{CatalogProperty, PresetsSettingsPresenter};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolOption {
    Enabled,
    Calculator,
    MemorySearch,
    WebSearch,
    WebReader,
}

pub struct ToolsSettingsPresenter {
    pub state: ObservedProperty<ToolSettings>,
}

pub struct MemorySettingsPresenter {
    pub state: ObservedProperty<MemorySettings>,
}

#[derive(Debug, Clone, Copy)]
pub enum PresetSlot {
    Reply,
    React,
    Initiate,
}

pub struct CharacterSettingsPresenter {
    pub prompt_set: CatalogProperty<Option<String>>,
    pub assignments: CatalogProperty<OperationPresets>,
    pub reply: CatalogProperty<PresetSelection>,
    pub react: CatalogProperty<PresetSelection>,
    pub initiate: CatalogProperty<PresetSelection>,
}

#[derive(Clone)]
struct CharacterProfileOperation {
    presets: Arc<crate::generation::PresetCatalog>,
    prompts: Option<Arc<crate::prompts::PromptCatalog>>,
}

impl CharacterProfileOperation {
    fn profile(&self, character: CharacterId) -> Result<CharacterProfileSnapshot, SettingsError> {
        let source = self.presets.observe();
        let snapshot = source.borrow();
        Ok(CharacterProfileSnapshot {
            character,
            revision: snapshot.revision,
            settings: snapshot.assignments.profile(character),
        })
    }

    fn change(
        &self,
        character: CharacterId,
        expected: Option<u64>,
        edit: impl FnOnce(&mut CharacterSettings),
    ) -> Result<CharacterProfileSnapshot, SettingsError> {
        let mut profile = self.profile(character)?;
        edit(&mut profile.settings);
        if let Some(name) = profile.settings.prompt_set.as_deref() {
            self.prompts
                .as_ref()
                .ok_or_else(|| {
                    SettingsError::Validation("Prompt catalog is not configured".into())
                })?
                .resolve_set(character, Some(name))
                .map_err(|error| SettingsError::Validation(error.to_string()))?;
        }
        profile.revision = self
            .presets
            .save_profile(
                character,
                Some(expected.unwrap_or(profile.revision)),
                profile.settings.clone(),
            )
            .map_err(catalog_error)?;
        Ok(profile)
    }

    fn property<T: Clone + PartialEq + 'static>(
        &self,
        character: CharacterId,
        read: impl Fn(&CharacterSettings) -> T + Send + Sync + 'static,
        write: impl Fn(&mut CharacterSettings, T) + Send + Sync + 'static,
    ) -> CatalogProperty<T> {
        let operation = self.clone();
        CatalogProperty::new(
            &self.presets,
            move |routes| read(&routes.profile(character)),
            move |value| {
                operation
                    .change(character, None, |profile| write(profile, value))
                    .map(|_| ())
            },
        )
    }
}

impl CharacterSettingsPresenter {
    fn new(operation: &CharacterProfileOperation, character: CharacterId) -> Self {
        Self {
            prompt_set: operation.property(
                character,
                |s| s.prompt_set.clone(),
                |s, v| s.prompt_set = v,
            ),
            assignments: operation.property(character, |s| s.presets, |s, v| s.presets = v),
            reply: operation.property(character, |s| s.presets.reply, |s, v| s.presets.reply = v),
            react: operation.property(character, |s| s.presets.react, |s, v| s.presets.react = v),
            initiate: operation.property(
                character,
                |s| s.presets.initiate,
                |s, v| s.presets.initiate = v,
            ),
        }
    }
}

/// Character profile read from one catalog snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CharacterProfileSnapshot {
    character: CharacterId,
    revision: u64,
    settings: CharacterSettings,
}

impl CharacterProfileSnapshot {
    pub fn character(&self) -> CharacterId {
        self.character
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn settings(&self) -> &CharacterSettings {
        &self.settings
    }
}

pub struct CharactersSettingsPresenter {
    operation: CharacterProfileOperation,
    characters: BTreeMap<CharacterId, CharacterSettingsPresenter>,
}

impl CharactersSettingsPresenter {
    fn new(operation: CharacterProfileOperation) -> Self {
        let characters = CharacterId::ALL
            .into_iter()
            .map(|id| (id, CharacterSettingsPresenter::new(&operation, id)))
            .collect();
        Self {
            operation,
            characters,
        }
    }

    pub fn for_character(&self, character: CharacterId) -> &CharacterSettingsPresenter {
        &self.characters[&character]
    }

    pub fn profile(
        &self,
        character: CharacterId,
    ) -> Result<CharacterProfileSnapshot, SettingsError> {
        self.operation.profile(character)
    }

    /// Validate resource assignments and commit one complete profile against its original revision.
    pub fn save_profile(
        &self,
        expected: &CharacterProfileSnapshot,
        edited: CharacterSettings,
    ) -> Result<CharacterProfileSnapshot, SettingsError> {
        self.operation
            .change(expected.character, Some(expected.revision), |profile| {
                *profile = edited
            })
    }

    /// Commit against the caller's displayed revision without constructing a second profile snapshot.
    pub fn save_profile_at(
        &self,
        character: CharacterId,
        revision: u64,
        edited: CharacterSettings,
    ) -> Result<CharacterProfileSnapshot, SettingsError> {
        self.operation
            .change(character, Some(revision), |profile| *profile = edited)
    }
}

#[derive(Clone)]
pub struct OnboardingSettingsPresenter {
    pub guide_level: BoundProperty<GuideLevel>,
    pub guide_page: BoundProperty<u8>,
    pub guide_completed: BoundProperty<bool>,
}

pub struct InterfaceSettingsPresenter {
    owner: Arc<SettingsOwner>,
    pub language: BoundProperty<Language>,
    pub hide_private: BoundProperty<bool>,
    pub structured_display: BoundProperty<StructuredDisplayMode>,
}

impl InterfaceSettingsPresenter {
    pub async fn save_language(&self, language: Language) -> Result<(), SettingsError> {
        self.language.set(language)?;
        self.owner.flush_domain(SettingsDomain::Preferences).await
    }

    pub fn set_font_size(&self, size: u16) -> Result<(), SettingsError> {
        self.owner
            .edit::<InterfaceSettings>(|settings| settings.font_size = size)
            .map(|_| ())
    }
    pub fn set_visible(&self, area: SettingsArea, visible: bool) -> Result<(), SettingsError> {
        self.owner
            .edit::<InterfaceSettings>(|settings| settings.visibility.set_visible(area, visible))
            .map(|_| ())
    }
}

/// Revision-checked edits of the native settings sections exposed by desktop forms.
#[derive(Debug, Clone)]
pub enum StandardSettingsEdit {
    RequestArchive(crate::settings::RequestArchiveSettings),
    InterfaceFontSize(u16),
    ChatPresentation(crate::settings::ChatPresentationSettings),
    Capture(crate::settings::CaptureSettings),
    History(crate::settings::HistoryGenerationSettings),
    RetrievalProfiles(crate::settings::RetrievalProfiles),
    Tools(ToolSettings),
    Memory(MemorySettings),
    MemoryProfile(crate::settings::MemoryProfile),
    Mcp(crate::settings::McpSettings),
    GameLink(crate::settings::GameLinkSettings),
    Minigames(crate::settings::MinigameSettings),
    Dialogue(crate::settings::DialogueSettings),
    Beats(crate::settings::BeatSettings),
    Reminders(crate::settings::RemindersSettings),
}
impl StandardSettingsEdit {
    pub fn project(&self, values: &mut AppSettings) {
        match self {
            Self::InterfaceFontSize(v) => values.interface.font_size = *v,
            Self::ChatPresentation(v) => values.interface.chat_presentation = *v,
            Self::RequestArchive(v) => values.request_archive = *v,
            Self::Capture(v) => values.capture = v.clone(),
            Self::History(v) => values.history_generation = *v,
            Self::RetrievalProfiles(v) => values.retrieval_profiles = v.clone(),
            Self::Tools(v) => values.tools = v.clone(),
            Self::Memory(v) => values.memory = *v,
            Self::MemoryProfile(profile) => profile.apply(values),
            Self::Mcp(v) => values.mcp = v.clone(),
            Self::GameLink(v) => values.game_link = *v,
            Self::Minigames(v) => values.minigames = *v,
            Self::Dialogue(v) => values.dialogue = *v,
            Self::Beats(v) => values.beats = v.clone(),
            Self::Reminders(v) => values.reminders = v.clone(),
        }
    }
}

pub struct SettingsPresenter {
    owner: Arc<SettingsOwner>,
    knowledge_runtime: Option<Arc<crate::knowledge::runtime::KnowledgeRuntime>>,
    pub onboarding: OnboardingSettingsPresenter,
    pub interface: InterfaceSettingsPresenter,
    pub voice: VoiceSettingsPresenter,
    pub tts: TtsSettingsPresenter,
    pub asr: AsrSettingsPresenter,
    pub presets: PresetsSettingsPresenter,
    pub tools: ToolsSettingsPresenter,
    pub memory: MemorySettingsPresenter,
    pub characters: CharactersSettingsPresenter,
}
impl SettingsPresenter {
    pub async fn install_reviewed_worker_recipe(
        &self,
        native: &super::NativeHubApi,
        selection: crate::ai_runtime::native_worker_recipe::WorkerRecipeSelection,
        revision: &str,
        license_accepted: bool,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<crate::ai_runtime::native_worker_recipe::WorkerRecipeInstallOutcome, String> {
        native
            .install_reviewed_worker_recipe(
                selection,
                revision,
                license_accepted,
                cancel,
                self.knowledge_runtime.as_deref(),
            )
            .await
    }

    pub fn set_tool_option(&self, option: ToolOption, enabled: bool) -> Result<(), SettingsError> {
        self.owner
            .edit::<ToolSettings>(|settings| {
                match option {
                    ToolOption::Enabled => settings.enabled = enabled,
                    ToolOption::Calculator => settings.calculator = enabled,
                    ToolOption::MemorySearch => settings.memory_search = enabled,
                    ToolOption::WebSearch => settings.web.search_enabled = enabled,
                    ToolOption::WebReader => settings.web.reader_enabled = enabled,
                }
                if matches!(option, ToolOption::WebSearch | ToolOption::WebReader) {
                    settings.web.enabled =
                        settings.web.search_enabled || settings.web.reader_enabled;
                }
            })
            .map(|_| ())
    }

    pub fn set_tool_depth(&self, depth: u8) -> Result<(), SettingsError> {
        if !(1..=5).contains(&depth) {
            return Err(SettingsError::Validation(
                "Tool chain depth must be between 1 and 5".into(),
            ));
        }
        self.owner
            .edit::<ToolSettings>(|settings| settings.max_depth = depth)
            .map(|_| ())
    }

    pub fn set_memory_dedup_enabled(&self, enabled: bool) -> Result<(), SettingsError> {
        self.owner
            .edit::<MemorySettings>(|settings| settings.model_add_dedup_enabled = enabled)
            .map(|_| ())
    }

    pub fn set_memory_dedup_threshold(&self, threshold: u16) -> Result<(), SettingsError> {
        self.owner
            .edit::<MemorySettings>(|settings| settings.threshold_per_mille = threshold)
            .map(|_| ())
    }

    pub fn set_asr_enabled(&self, enabled: bool) -> Result<(), SettingsError> {
        self.owner
            .edit_checked::<SpeechSettings>(|speech| {
                speech.asr.enabled = enabled;
                Ok(())
            })
            .map(|_| ())
    }

    pub fn enable_local_tts(&self) -> Result<SpeechModelReference, SettingsError> {
        let snapshot = self.owner.edit_checked::<SpeechSettings>(|speech| {
            if speech.tts.backend != crate::settings::TtsBackend::Local
                || speech.tts_model.as_ref().is_none_or(|model| {
                    model.implementation != crate::settings::WorkerImplementation::Rust
                        || model.source.is_none()
                })
            {
                return Err(SettingsError::Validation(
                    "Выберите установленную модель локальной озвучки".into(),
                ));
            }
            speech.tts.enabled = true;
            Ok(())
        })?;
        Ok(snapshot.value.tts_model.expect("validated local model"))
    }

    pub async fn select_voice_set(
        &self,
        native: &super::NativeHubApi,
        selection: Option<crate::ai_runtime::voice_set::VoiceSetReference>,
    ) -> Result<(), String> {
        let before = self.snapshot().map_err(|e| e.to_string())?;
        if let Some(selection) = &selection {
            native.validate_voice_set(selection).await?;
        }
        self.owner
            .commit_voice_set(before.revision, selection)
            .map_err(|e| e.to_string())
    }
    pub async fn select_rvc_model(
        &self,
        native: &super::NativeHubApi,
        model: Option<crate::settings::InstalledWorkerReference>,
    ) -> Result<(), String> {
        if let Some(model) = &model {
            return native.select_rvc_engine(model).await;
        }
        self.owner
            .edit_checked::<SpeechSettings>(|speech| {
                speech.rvc_model = model;
                Ok(())
            })
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    pub async fn set_tts_voice_conversion(
        &self,
        native: &super::NativeHubApi,
        model: &SpeechModelReference,
        enabled: bool,
    ) -> Result<(), String> {
        let revision = self.snapshot().map_err(|e| e.to_string())?.revision;
        native.validate_tts_conversion(model, enabled).await?;
        self.owner
            .commit_tts_conversion(revision, model, enabled)
            .map_err(|e| e.to_string())?;
        self.owner
            .flush_domain(SettingsDomain::Machine)
            .await
            .map_err(|e| e.to_string())
    }

    pub async fn select_speech_model(
        &self,
        native: Option<&super::NativeHubApi>,
        service: crate::ai_runtime::AiService,
        model: Option<SpeechModelReference>,
    ) -> Result<(), String> {
        let revision = self.snapshot().map_err(|error| error.to_string())?.revision;
        let suggestion = if let Some(model) = &model {
            if model.implementation != crate::settings::WorkerImplementation::Rust {
                return Err("Local speech selection requires an official native model".into());
            }
            let native = native.ok_or("Native AI Hub is not configured")?;
            let suggestion = native.speech_selection_suggestion(service, model).await?;
            if service == crate::ai_runtime::AiService::Tts {
                native.prepare_tts_dependencies(model).await?;
            }
            suggestion
        } else {
            None
        };
        self.owner
            .commit_speech_selection_since(revision, service, model, suggestion)
            .map_err(|error| error.to_string())?;
        self.owner
            .flush_domain(SettingsDomain::Machine)
            .await
            .map_err(|error| error.to_string())
    }

    pub async fn select_indexed_knowledge_model(
        &self,
        native: &super::NativeHubApi,
        service: crate::ai_runtime::AiService,
        model: crate::settings::InstalledWorkerReference,
    ) -> Result<(), String> {
        use crate::{
            ai_runtime::AiService,
            knowledge::retrieval_fusion::FusionMode,
            settings::{NativeKnowledgeSelection, NativeRerankerSelection},
        };
        let before = self
            .snapshot()
            .map_err(|error| error.to_string())?
            .values
            .native_knowledge
            .0
            .clone();
        let mut selection = match (service, before.clone()) {
            (AiService::Embedding, None) => NativeKnowledgeSelection {
                embedding: model.clone(),
                cache_entries: 1024,
                fusion: FusionMode::VectorOnly,
                reranker: None,
            },
            (AiService::Embedding | AiService::Reranker, Some(selection)) => selection,
            (AiService::Reranker, None) => {
                return Err(
                    "Select an installed embedding model before selecting a reranker".into(),
                );
            }
            _ => return Err("Not a semantic service".into()),
        };
        match service {
            AiService::Embedding => selection.embedding = model,
            AiService::Reranker => {
                if let Some(reranker) = &mut selection.reranker {
                    reranker.model = model;
                } else {
                    selection.reranker = Some(NativeRerankerSelection {
                        model,
                        weight_per_mille: 500,
                        limit: 8,
                    });
                }
            }
            _ => unreachable!(),
        }
        self.apply_native_knowledge(native, before, Some(selection))
            .await
    }

    pub async fn apply_native_knowledge(
        &self,
        native: &super::NativeHubApi,
        expected: Option<crate::settings::NativeKnowledgeSelection>,
        value: Option<crate::settings::NativeKnowledgeSelection>,
    ) -> Result<(), String> {
        let runtime = self
            .knowledge_runtime
            .clone()
            .ok_or("Knowledge runtime unavailable")?;
        native
            .apply_knowledge_selection(runtime, expected, value)
            .await
    }

    pub(crate) async fn save_native_knowledge(
        &self,
        native: Option<&super::NativeHubApi>,
        value: Option<crate::settings::NativeKnowledgeSelection>,
    ) -> Result<(), String> {
        let expected = self
            .snapshot()
            .map_err(|error| error.to_string())?
            .values
            .native_knowledge
            .0
            .clone();
        if native.is_none() && expected.is_none() && value.is_none() {
            return Ok(());
        }
        self.apply_native_knowledge(
            native.ok_or("Native AI Hub is not configured")?,
            expected,
            value,
        )
        .await
    }

    pub(crate) fn with_knowledge_runtime(
        mut self,
        runtime: Arc<crate::knowledge::runtime::KnowledgeRuntime>,
    ) -> Self {
        self.knowledge_runtime = Some(runtime);
        self
    }

    pub async fn save_standard(
        &self,
        revision: u64,
        edit: StandardSettingsEdit,
    ) -> Result<(), SettingsError> {
        match edit {
            StandardSettingsEdit::InterfaceFontSize(v) => {
                self.owner.apply_font_size(revision, v)?;
            }
            StandardSettingsEdit::ChatPresentation(v) => {
                self.owner.apply_chat_presentation(revision, v)?;
            }
            StandardSettingsEdit::RequestArchive(v) => {
                return self.owner.replace_and_flush(revision, v).await;
            }
            StandardSettingsEdit::Capture(v) => {
                return self.owner.replace_and_flush(revision, v).await;
            }
            StandardSettingsEdit::RetrievalProfiles(v) => {
                return self.owner.replace_and_flush(revision, v).await;
            }
            StandardSettingsEdit::History(v) => {
                return self.owner.replace_and_flush(revision, v).await;
            }
            StandardSettingsEdit::Tools(v) => {
                return self.owner.replace_and_flush(revision, v).await;
            }
            StandardSettingsEdit::Memory(v) => {
                return self.owner.replace_and_flush(revision, v).await;
            }
            StandardSettingsEdit::MemoryProfile(profile) => {
                self.owner.apply_memory_profile(revision, profile)?
            }
            StandardSettingsEdit::Mcp(v) => {
                return self.owner.replace_and_flush(revision, v).await;
            }
            StandardSettingsEdit::GameLink(v) => {
                return self.owner.replace_and_flush(revision, v).await;
            }
            StandardSettingsEdit::Minigames(v) => {
                return self.owner.replace_and_flush(revision, v).await;
            }
            StandardSettingsEdit::Dialogue(v) => {
                return self.owner.replace_and_flush(revision, v).await;
            }
            StandardSettingsEdit::Beats(v) => {
                return self.owner.replace_and_flush(revision, v).await;
            }
            StandardSettingsEdit::Reminders(v) => {
                return self.owner.replace_and_flush(revision, v).await;
            }
        }
        self.owner.flush_domain(SettingsDomain::Preferences).await
    }

    pub async fn set_local_control_enabled(&self, enabled: bool) -> Result<(), SettingsError> {
        self.owner
            .edit::<crate::settings::LocalControlSettings>(|settings| settings.enabled = enabled)?;
        self.owner.flush_domain(SettingsDomain::Access).await
    }

    pub fn set_mcp(&self, value: crate::settings::McpSettings) -> Result<(), SettingsError> {
        value.validate()?;
        self.owner
            .edit::<crate::settings::McpSettings>(|settings| *settings = value)?;
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn for_test(owner: Arc<SettingsOwner>) -> Self {
        Self::new(owner, Self::test_presets(), None)
    }

    #[cfg(test)]
    fn test_presets() -> Arc<crate::generation::PresetCatalog> {
        use crate::generation::{
            GenerationPreset, PresetCatalog, ProviderTemplate,
            gemini::{GeminiTemplate, GenerationSettings},
        };
        let preset = GenerationPreset::new(ProviderTemplate::Gemini(
            GeminiTemplate::google(
                "settings-fixture",
                "fixture-key",
                GenerationSettings::new(0.0, 100, std::time::Duration::from_secs(5)).unwrap(),
            )
            .unwrap(),
        ));
        Arc::new(PresetCatalog::new(
            [0, 5, 7, 9, 42]
                .into_iter()
                .map(|id| (PresetId(id), preset.clone()))
                .collect(),
        ))
    }

    pub(crate) fn new(
        owner: Arc<SettingsOwner>,
        presets: Arc<crate::generation::PresetCatalog>,
        prompts: Option<Arc<crate::prompts::PromptCatalog>>,
    ) -> Self {
        Self {
            owner: Arc::clone(&owner),
            knowledge_runtime: None,
            onboarding: OnboardingSettingsPresenter {
                guide_level: BoundProperty::new(
                    Arc::clone(&owner),
                    |settings| settings.onboarding.guide_level,
                    |owner, level| {
                        owner
                            .edit::<OnboardingSettings>(|settings| {
                                let page = crate::onboarding::guide::remap_index(
                                    settings.guide_level,
                                    usize::from(settings.guide_page),
                                    level,
                                );
                                settings.guide_level = level;
                                settings.guide_page = page as u8;
                            })
                            .map(|_| ())
                    },
                ),
                guide_page: BoundProperty::new(
                    Arc::clone(&owner),
                    |settings| settings.onboarding.guide_page,
                    |owner, page| {
                        owner
                            .edit::<OnboardingSettings>(|settings| settings.guide_page = page)
                            .map(|_| ())
                    },
                ),
                guide_completed: BoundProperty::new(
                    Arc::clone(&owner),
                    |settings| settings.onboarding.guide_completed,
                    |owner, completed| {
                        owner
                            .edit::<OnboardingSettings>(|settings| {
                                settings.guide_completed = completed
                            })
                            .map(|_| ())
                    },
                ),
            },
            interface: InterfaceSettingsPresenter {
                owner: Arc::clone(&owner),
                language: BoundProperty::new(
                    Arc::clone(&owner),
                    |settings| settings.interface.language.clone(),
                    |owner, language| {
                        owner
                            .edit::<InterfaceSettings>(|settings| settings.language = language)
                            .map(|_| ())
                    },
                ),
                hide_private: BoundProperty::new(
                    Arc::clone(&owner),
                    |settings| settings.interface.hide_private,
                    |owner, value| {
                        owner
                            .edit::<InterfaceSettings>(|s| s.hide_private = value)
                            .map(|_| ())
                    },
                ),
                structured_display: BoundProperty::new(
                    Arc::clone(&owner),
                    |settings| settings.interface.structured_display,
                    |owner, value| {
                        owner
                            .edit::<InterfaceSettings>(|s| s.structured_display = value)
                            .map(|_| ())
                    },
                ),
            },
            presets: PresetsSettingsPresenter::new(presets.clone()),
            tools: ToolsSettingsPresenter {
                state: ObservedProperty::new(&owner, |settings| settings.tools.clone()),
            },
            memory: MemorySettingsPresenter {
                state: ObservedProperty::new(&owner, |settings| settings.memory),
            },
            characters: CharactersSettingsPresenter::new(CharacterProfileOperation {
                presets,
                prompts,
            }),
            tts: TtsSettingsPresenter {
                owner: Arc::clone(&owner),
                model: BoundProperty::new(
                    Arc::clone(&owner),
                    |settings| settings.speech.model_for(crate::ai_runtime::AiService::Tts),
                    move |owner, model: Option<SpeechModelReference>| {
                        if model.as_ref().is_some_and(|model| {
                            model.implementation == crate::settings::WorkerImplementation::Python
                        }) {
                            return Err(SettingsError::Validation(
                                "Legacy Python model is no longer supported".into(),
                            ));
                        }
                        owner
                            .edit_checked::<SpeechSettings>(|settings| {
                                settings.select_model(crate::ai_runtime::AiService::Tts, model)
                            })
                            .map(|_| ())
                    },
                ),
                preferences: BoundProperty::new(
                    Arc::clone(&owner),
                    |settings| settings.speech.tts.clone(),
                    |owner, value| {
                        owner
                            .edit::<SpeechSettings>(|settings| settings.tts = value)
                            .map(|_| ())
                    },
                ),
            },
            asr: AsrSettingsPresenter {
                model: BoundProperty::new(
                    Arc::clone(&owner),
                    |settings| settings.speech.model_for(crate::ai_runtime::AiService::Asr),
                    move |owner, model: Option<SpeechModelReference>| {
                        if model.as_ref().is_some_and(|model| {
                            model.implementation == crate::settings::WorkerImplementation::Python
                        }) {
                            return Err(SettingsError::Validation(
                                "Legacy Python model is no longer supported".into(),
                            ));
                        }
                        owner
                            .edit_checked::<SpeechSettings>(|settings| {
                                settings.select_model(crate::ai_runtime::AiService::Asr, model)
                            })
                            .map(|_| ())
                    },
                ),
                preferences: BoundProperty::new(
                    Arc::clone(&owner),
                    |settings| settings.speech.asr.clone(),
                    |owner, value| {
                        owner
                            .edit::<SpeechSettings>(|settings| settings.asr = value)
                            .map(|_| ())
                    },
                ),
            },
            voice: VoiceSettingsPresenter {
                volume: BoundProperty::new(
                    Arc::clone(&owner),
                    |settings| settings.voice.volume,
                    |owner, value| {
                        owner
                            .edit::<VoiceSettings>(|section| section.volume = value)
                            .map(|_| ())
                    },
                ),
                in_launcher: BoundProperty::new(
                    Arc::clone(&owner),
                    |settings| settings.voice.in_launcher,
                    |owner, value| {
                        owner
                            .edit::<VoiceSettings>(|section| section.in_launcher = value)
                            .map(|_| ())
                    },
                ),
                in_game: BoundProperty::new(
                    Arc::clone(&owner),
                    |settings| settings.voice.in_game,
                    |owner, value| {
                        owner
                            .edit::<VoiceSettings>(|section| section.in_game = value)
                            .map(|_| ())
                    },
                ),
                voice: BoundProperty::new(
                    Arc::clone(&owner),
                    |settings| settings.voice.voice.clone(),
                    |owner, value| {
                        owner
                            .edit::<VoiceSettings>(|section| section.voice = value)
                            .map(|_| ())
                    },
                ),
            },
        }
    }
    pub fn retry_failed_save(&self) -> Result<(), SettingsError> {
        let snapshot = self.owner.snapshot_all()?;
        if !matches!(
            snapshot.persistence,
            crate::settings::PersistenceState::Failed { .. }
        ) {
            return Err(SettingsError::Validation(
                "there is no failed settings write to retry".into(),
            ));
        }
        self.owner.request_save()
    }

    pub fn snapshot(&self) -> Result<Arc<SettingsSnapshot>, SettingsError> {
        self.owner.snapshot_all()
    }
    pub fn observe(&self) -> Result<watch::Receiver<Arc<SettingsSnapshot>>, SettingsError> {
        self.owner.observe()
    }
    pub fn persistence_for(
        &self,
        domain: crate::settings::SettingsDomain,
    ) -> Result<crate::settings::PersistenceState, SettingsError> {
        self.owner.persistence_for(domain)
    }
    pub fn export_profile(
        &self,
        include_requirements: bool,
    ) -> Result<SettingsTransfer, SettingsError> {
        if !include_requirements {
            return self.export();
        }
        let snapshot = self.snapshot()?;
        Ok(SettingsTransfer::with_requirements(
            crate::settings::StoredSettings {
                revision: snapshot.revision,
                settings: snapshot.values.clone(),
            },
        )?)
    }

    pub async fn review_profile(
        &self,
        profile: &SettingsTransfer,
        native: Option<&super::NativeHubApi>,
    ) -> Result<Option<super::ai_hub_catalog::ProfileReview>, String> {
        let Some(list) = profile.requirements() else {
            return Ok(None);
        };
        let catalog = native
            .ok_or("AI Hub unavailable")?
            .indexed_catalog()
            .await?;
        Ok(Some(super::ai_hub_catalog::ProfileReview::inspect(
            list, &catalog,
        )))
    }

    pub async fn apply_python_folder(
        &self,
        review: crate::settings::PythonFolderReview,
    ) -> Result<crate::settings::PythonUndo, SettingsError> {
        self.owner.apply_python_folder(review).await
    }

    pub async fn undo_python_folder(
        &self,
        undo: crate::settings::PythonUndo,
    ) -> Result<(), SettingsError> {
        self.owner.undo_python_folder(undo).await
    }

    pub async fn apply_profile(
        &self,
        expected: u64,
        profile: SettingsTransfer,
    ) -> Result<u64, SettingsError> {
        let applied = self.import(expected, profile)?;
        self.owner.flush().await?;
        Ok(applied.revision)
    }

    pub fn export(&self) -> Result<SettingsTransfer, SettingsError> {
        self.owner.export()
    }
    pub fn import(
        &self,
        expected_revision: u64,
        transfer: SettingsTransfer,
    ) -> Result<Arc<SettingsSnapshot>, SettingsError> {
        self.owner.import(expected_revision, transfer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{
        MemorySettingsRepository, SettingsConfig, SettingsLifecycle, SettingsSource,
    };

    #[tokio::test]
    async fn guide_level_changes_through_onboarding_owner_without_extra_settings_store() {
        let lifecycle = SettingsLifecycle::prepare(SettingsConfig {
            source: SettingsSource::initial(AppSettings::initial_profile()),
            repository: Arc::new(MemorySettingsRepository::new()),
        })
        .await
        .unwrap();
        let owner = lifecycle.owner();
        let presenter = SettingsPresenter::for_test(Arc::clone(&owner));
        let mut observed = presenter.onboarding.guide_level.observe();
        assert_eq!(observed.next().await.unwrap(), GuideLevel::Basic);
        presenter
            .onboarding
            .guide_level
            .set(GuideLevel::Full)
            .unwrap();
        assert_eq!(observed.next().await.unwrap(), GuideLevel::Full);
        assert_eq!(owner.snapshot_all().unwrap().revision, 1);
        presenter
            .onboarding
            .guide_level
            .set(GuideLevel::Full)
            .unwrap();
        assert_eq!(owner.snapshot_all().unwrap().revision, 1);
        assert!(
            !owner
                .snapshot_all()
                .unwrap()
                .values
                .onboarding
                .eula_accepted
        );
    }

    #[tokio::test]
    async fn guide_page_and_completion_share_the_settings_owner() {
        let lifecycle = SettingsLifecycle::prepare(SettingsConfig {
            source: SettingsSource::initial(AppSettings::initial_profile()),
            repository: Arc::new(MemorySettingsRepository::new()),
        })
        .await
        .unwrap();
        let owner = lifecycle.owner();
        let presenter = SettingsPresenter::for_test(Arc::clone(&owner));
        assert!(!presenter.onboarding.guide_completed.get());
        assert_eq!(presenter.onboarding.guide_page.get(), 0);
        presenter
            .onboarding
            .guide_level
            .set(GuideLevel::Full)
            .unwrap();
        presenter.onboarding.guide_page.set(7).unwrap();
        let snapshot = owner.snapshot_all().unwrap();
        assert_eq!(snapshot.values.onboarding.guide_page, 7);
        assert!(!snapshot.values.onboarding.guide_completed);
        presenter.onboarding.guide_completed.set(true).unwrap();
        assert!(presenter.onboarding.guide_completed.get());
        assert_eq!(owner.snapshot_all().unwrap().revision, 3);
        presenter.onboarding.guide_completed.set(true).unwrap();
        assert_eq!(owner.snapshot_all().unwrap().revision, 3);
    }

    #[tokio::test]
    async fn persisted_guide_completion_survives_real_settings_lifecycle_restart() {
        use crate::{lifecycle::Lifecycle, onboarding, settings::JsonSettingsRepository};
        use tokio_util::sync::CancellationToken;

        let directory =
            std::env::temp_dir().join(format!("neuromita-guide-progress-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();
        let mut initial = AppSettings::initial_profile();
        initial.onboarding.eula_accepted = true;
        let lifecycle = SettingsLifecycle::prepare(SettingsConfig {
            source: SettingsSource::initial(initial),
            repository: Arc::new(JsonSettingsRepository::new(directory.join("settings.json"))),
        })
        .await
        .unwrap();
        let owner = lifecycle.owner();
        let stop = CancellationToken::new();
        let cancelled = stop.clone();
        let task = tokio::spawn(async move { lifecycle.run(cancelled).await });
        let presenter = SettingsPresenter::for_test(Arc::clone(&owner));
        presenter
            .onboarding
            .guide_level
            .set(GuideLevel::Full)
            .unwrap();
        presenter.onboarding.guide_page.set(8).unwrap();
        owner.flush().await.unwrap();
        let resumed = onboarding::startup_state(&directory).unwrap();
        assert!(resumed.requires_guide);
        assert_eq!(resumed.guide_page, 8);
        assert_eq!(resumed.guide_level, GuideLevel::Full);
        presenter.onboarding.guide_completed.set(true).unwrap();
        owner.flush().await.unwrap();
        let completed = onboarding::startup_state(&directory).unwrap();
        assert!(!completed.requires_guide);
        assert!(!completed.requires_consent);
        assert_eq!(completed.guide_page, 8);
        stop.cancel();
        task.await.unwrap().unwrap();
        assert_eq!(onboarding::startup_state(&directory).unwrap(), completed);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn guide_level_switch_remaps_page_in_one_revision_and_survives_restart() {
        use crate::{lifecycle::Lifecycle, onboarding, settings::JsonSettingsRepository};
        use tokio_util::sync::CancellationToken;

        let directory = std::env::temp_dir().join(format!(
            "neuromita-guide-level-switch-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let mut initial = AppSettings::initial_profile();
        initial.onboarding.eula_accepted = true;
        let lifecycle = SettingsLifecycle::prepare(SettingsConfig {
            source: SettingsSource::initial(initial),
            repository: Arc::new(JsonSettingsRepository::new(directory.join("settings.json"))),
        })
        .await
        .unwrap();
        let owner = lifecycle.owner();
        let stop = CancellationToken::new();
        let cancelled = stop.clone();
        let task = tokio::spawn(async move { lifecycle.run(cancelled).await });
        let presenter = SettingsPresenter::for_test(Arc::clone(&owner));
        presenter
            .onboarding
            .guide_level
            .set(GuideLevel::Full)
            .unwrap();
        presenter.onboarding.guide_page.set(12).unwrap();
        owner.flush().await.unwrap();
        let before = owner.snapshot_all().unwrap().revision;

        presenter
            .onboarding
            .guide_level
            .set(GuideLevel::Basic)
            .unwrap();
        let snapshot = owner.snapshot_all().unwrap();
        assert_eq!(snapshot.revision, before + 1);
        assert_eq!(snapshot.values.onboarding.guide_level, GuideLevel::Basic);
        assert_eq!(snapshot.values.onboarding.guide_page, 2);
        owner.flush().await.unwrap();
        let resumed = onboarding::startup_state(&directory).unwrap();
        assert!(resumed.requires_guide);
        assert_eq!(resumed.guide_level, GuideLevel::Basic);
        assert_eq!(resumed.guide_page, 2);

        let before = snapshot.revision;
        presenter
            .onboarding
            .guide_level
            .set(GuideLevel::Basic)
            .unwrap();
        assert_eq!(owner.snapshot_all().unwrap().revision, before);
        stop.cancel();
        task.await.unwrap().unwrap();
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn guide_language_persists_through_settings_owner_and_restart() {
        use crate::{lifecycle::Lifecycle, settings::JsonSettingsRepository};
        use tokio_util::sync::CancellationToken;

        let directory =
            std::env::temp_dir().join(format!("neuromita-guide-language-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();
        let mut initial = AppSettings::initial_profile();
        initial.onboarding.eula_accepted = true;
        initial.onboarding.guide_completed = false;
        let lifecycle = SettingsLifecycle::prepare(SettingsConfig {
            source: SettingsSource::initial(initial),
            repository: Arc::new(JsonSettingsRepository::new(directory.join("settings.json"))),
        })
        .await
        .unwrap();
        let owner = lifecycle.owner();
        let stop = CancellationToken::new();
        let cancelled = stop.clone();
        let task = tokio::spawn(async move { lifecycle.run(cancelled).await });
        let presenter = SettingsPresenter::for_test(Arc::clone(&owner));
        let mut observed = presenter.interface.language.observe();
        assert_eq!(observed.next().await.unwrap(), Language::Russian);
        let revision = owner.snapshot_all().unwrap().revision;
        presenter.interface.language.set(Language::English).unwrap();
        assert_eq!(observed.next().await.unwrap(), Language::English);
        assert_eq!(owner.snapshot_all().unwrap().revision, revision + 1);
        owner.flush().await.unwrap();
        let stored = JsonSettingsRepository::new(directory.join("settings.json"));
        use crate::settings::SettingsRepository;
        assert_eq!(
            stored.load().unwrap().settings.interface.language,
            Language::English
        );
        presenter.interface.language.set(Language::English).unwrap();
        assert_eq!(owner.snapshot_all().unwrap().revision, revision + 1);
        stop.cancel();
        task.await.unwrap().unwrap();
        assert_eq!(
            stored.load().unwrap().settings.interface.language,
            Language::English
        );
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn tts_asr_preferences_round_trip_through_settings_owner() {
        let lifecycle = SettingsLifecycle::prepare(SettingsConfig {
            source: SettingsSource::initial(AppSettings::initial_profile()),
            repository: Arc::new(MemorySettingsRepository::new()),
        })
        .await
        .unwrap();
        let owner = lifecycle.owner();
        let presenter = SettingsPresenter::for_test(Arc::clone(&owner));
        let mut tts_updates = presenter.tts.preferences.observe();
        let mut asr_updates = presenter.asr.preferences.observe();
        assert_eq!(tts_updates.next().await.unwrap(), TtsPreferences::default());
        assert_eq!(asr_updates.next().await.unwrap(), AsrPreferences::default());

        let mut tts = presenter.tts.preferences.get();
        tts.backend = crate::settings::TtsBackend::Local;
        tts.character_voice_ids
            .insert(CharacterId::ShortHair, "voice3".into());
        presenter.tts.preferences.set(tts.clone()).unwrap();
        assert_eq!(tts_updates.next().await.unwrap(), tts);

        let mut asr = presenter.asr.preferences.get();
        asr.model_languages.insert("whisper".into(), "en".into());
        asr.model_languages.insert("gigaam".into(), "ru".into());
        presenter.asr.preferences.set(asr.clone()).unwrap();
        assert_eq!(asr_updates.next().await.unwrap(), asr);
        assert_eq!(presenter.tts.preferences.get(), tts);
        assert_eq!(presenter.asr.preferences.get(), asr);
        assert_eq!(owner.snapshot_all().unwrap().values.speech.tts, tts);
        assert_eq!(owner.snapshot_all().unwrap().values.speech.asr, asr);
    }

    #[tokio::test]
    async fn character_profile_edit_is_atomic_isolated_and_persistent() {
        use crate::lifecycle::Lifecycle;
        use tokio_util::sync::CancellationToken;

        let repository = Arc::new(MemorySettingsRepository::new());
        let lifecycle = SettingsLifecycle::prepare(SettingsConfig {
            source: SettingsSource::initial(AppSettings::initial_profile()),
            repository: repository.clone(),
        })
        .await
        .unwrap();
        let owner = lifecycle.owner();
        let root = std::env::temp_dir().join(format!("profile-test-{}", uuid::Uuid::new_v4()));
        let prompt_path = root.join("Crazy/Default");
        std::fs::create_dir_all(&prompt_path).unwrap();
        std::fs::write(prompt_path.join("main_template.txt"), "fixture").unwrap();
        let catalog = Arc::new(crate::prompts::PromptCatalog::new(&root));
        let presets = SettingsPresenter::test_presets();
        let presenter = SettingsPresenter::new(Arc::clone(&owner), presets.clone(), Some(catalog));
        let original = presenter.characters.profile(CharacterId::Crazy).unwrap();

        let mut edited = original.settings().clone();
        edited.prompt_set = Some("Default".into());
        edited.presets.react = PresetSelection::Specific(PresetId(42));
        let accepted = presenter
            .characters
            .save_profile(&original, edited.clone())
            .unwrap();
        assert_eq!(accepted.revision(), original.revision() + 1);
        assert_eq!(accepted.character(), CharacterId::Crazy);
        assert_eq!(accepted.settings(), &edited);
        assert_eq!(
            presenter
                .characters
                .profile(CharacterId::Kind)
                .unwrap()
                .settings(),
            &CharacterSettings::default()
        );

        let error = presenter
            .characters
            .save_profile(&original, CharacterSettings::default())
            .unwrap_err();
        assert!(matches!(error, SettingsError::Conflict { .. }));

        let bindings = presenter.characters.for_character(CharacterId::Crazy);
        assert!(matches!(
            bindings.reply.set(PresetSelection::Specific(PresetId(24))),
            Err(SettingsError::Validation(_))
        ));
        assert!(matches!(
            bindings.prompt_set.set(Some("Missing".into())),
            Err(SettingsError::Validation(_))
        ));
        let mut missing_preset = accepted.settings().clone();
        missing_preset.presets.reply = PresetSelection::Specific(PresetId(24));
        assert!(matches!(
            presenter.characters.save_profile_at(
                CharacterId::Crazy,
                accepted.revision(),
                missing_preset
            ),
            Err(SettingsError::Validation(_))
        ));
        assert_eq!(
            presenter.characters.profile(CharacterId::Crazy).unwrap(),
            accepted
        );

        let mut invalid = accepted.settings().clone();
        invalid.prompt_set = Some("../invalid".into());
        invalid.presets.reply = PresetSelection::Specific(PresetId(24));
        assert!(matches!(
            presenter.characters.save_profile(&accepted, invalid),
            Err(SettingsError::Validation(_))
        ));
        assert_eq!(
            presenter
                .characters
                .profile(CharacterId::Crazy)
                .unwrap()
                .settings(),
            &edited
        );

        let stop = CancellationToken::new();
        let task = tokio::spawn(lifecycle.run(stop.clone()));
        owner.flush().await.unwrap();
        stop.cancel();
        task.await.unwrap().unwrap();

        let restored = SettingsLifecycle::prepare(SettingsConfig {
            source: SettingsSource::Stored,
            repository,
        })
        .await
        .unwrap();
        let restored = SettingsPresenter::new(restored.owner(), presets, None);
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(
            restored
                .characters
                .profile(CharacterId::Crazy)
                .unwrap()
                .settings(),
            &edited
        );
        assert_eq!(
            restored
                .characters
                .profile(CharacterId::Kind)
                .unwrap()
                .settings(),
            &CharacterSettings::default()
        );
    }

    #[tokio::test]
    async fn memory_settings_binding_is_observable_and_rejects_invalid_threshold() {
        let lifecycle = SettingsLifecycle::prepare(SettingsConfig {
            source: SettingsSource::initial(AppSettings::initial_profile()),
            repository: Arc::new(MemorySettingsRepository::new()),
        })
        .await
        .unwrap();
        let owner = lifecycle.owner();
        let presenter = SettingsPresenter::for_test(Arc::clone(&owner));
        let mut observer = presenter.memory.state.observe();
        assert_eq!(observer.next().await.unwrap(), MemorySettings::default());

        presenter.set_memory_dedup_enabled(true).unwrap();
        presenter.set_memory_dedup_threshold(920).unwrap();
        let enabled = MemorySettings {
            model_add_dedup_enabled: true,
            threshold_per_mille: 920,
            ..Default::default()
        };
        assert_eq!(observer.next().await.unwrap(), enabled);
        assert_eq!(owner.snapshot_all().unwrap().values.memory, enabled);

        assert!(presenter.set_memory_dedup_threshold(1001).is_err());
        assert_eq!(owner.snapshot_all().unwrap().values.memory, enabled);
    }

    #[tokio::test]
    async fn standard_interface_drafts_merge_with_language_but_fence_same_field_aba() {
        use crate::lifecycle::Lifecycle;
        use tokio_util::sync::CancellationToken;
        let repository = Arc::new(MemorySettingsRepository::new());
        let lifecycle = SettingsLifecycle::prepare(SettingsConfig {
            source: SettingsSource::initial(AppSettings::initial_profile()),
            repository: repository.clone(),
        })
        .await
        .unwrap();
        let presenter = SettingsPresenter::for_test(lifecycle.owner());
        let stop = CancellationToken::new();
        let cancelled = stop.clone();
        let task = tokio::spawn(async move { lifecycle.run(cancelled).await });
        let base = presenter.snapshot().unwrap();
        let font = base.values.interface.font_size;
        let mut chat = base.values.interface.chat_presentation;
        chat.show_timestamps = !chat.show_timestamps;
        presenter
            .interface
            .save_language(Language::English)
            .await
            .unwrap();
        presenter
            .save_standard(
                base.revision,
                StandardSettingsEdit::InterfaceFontSize(font + 1),
            )
            .await
            .unwrap();
        presenter
            .save_standard(base.revision, StandardSettingsEdit::ChatPresentation(chat))
            .await
            .unwrap();
        let current = presenter.snapshot().unwrap();
        assert_eq!(current.values.interface.language, Language::English);
        assert_eq!(current.values.interface.font_size, font + 1);
        assert_eq!(current.values.interface.chat_presentation, chat);
        assert_eq!(current.revision, base.revision + 3);
        presenter.interface.set_font_size(font).unwrap();
        presenter
            .save_standard(
                current.revision,
                StandardSettingsEdit::ChatPresentation(base.values.interface.chat_presentation),
            )
            .await
            .unwrap();
        for edit in [
            StandardSettingsEdit::InterfaceFontSize(font + 2),
            StandardSettingsEdit::ChatPresentation(chat),
        ] {
            assert!(matches!(
                presenter.save_standard(base.revision, edit).await,
                Err(SettingsError::Conflict { .. })
            ));
        }
        let final_state = presenter.snapshot().unwrap();
        assert_eq!(final_state.revision, current.revision + 2);
        stop.cancel();
        task.await.unwrap().unwrap();
        assert_eq!(
            crate::settings::SettingsRepository::load(&*repository)
                .unwrap()
                .settings,
            final_state.values
        );
    }

    #[tokio::test]
    async fn concurrent_field_edits_preserve_unrelated_values_and_fence_section_drafts() {
        let lifecycle = SettingsLifecycle::prepare(SettingsConfig {
            source: SettingsSource::initial(AppSettings::initial_profile()),
            repository: Arc::new(MemorySettingsRepository::new()),
        })
        .await
        .unwrap();
        let owner = lifecycle.owner();
        let presenter = SettingsPresenter::for_test(Arc::clone(&owner));
        let second = SettingsPresenter::for_test(Arc::clone(&owner));
        for _ in 0..12 {
            presenter.set_memory_dedup_enabled(false).unwrap();
            presenter.set_memory_dedup_threshold(800).unwrap();
            presenter
                .set_tool_option(ToolOption::Calculator, false)
                .unwrap();
            presenter.set_tool_depth(2).unwrap();
            let base = presenter.snapshot().unwrap();
            let barrier = std::sync::Barrier::new(2);
            std::thread::scope(|scope| {
                let left = scope.spawn(|| {
                    barrier.wait();
                    presenter.set_memory_dedup_enabled(true).unwrap();
                    presenter
                        .set_tool_option(ToolOption::Calculator, true)
                        .unwrap();
                });
                let right = scope.spawn(|| {
                    barrier.wait();
                    second.set_memory_dedup_threshold(920).unwrap();
                    second.set_tool_depth(4).unwrap();
                });
                left.join().unwrap();
                right.join().unwrap();
            });
            let actual = presenter.snapshot().unwrap();
            assert!(actual.values.memory.model_add_dedup_enabled);
            assert_eq!(actual.values.memory.threshold_per_mille, 920);
            assert!(actual.values.tools.calculator);
            assert_eq!(actual.values.tools.max_depth, 4);
            assert!(matches!(
                presenter
                    .save_standard(
                        base.revision,
                        StandardSettingsEdit::Memory(base.values.memory)
                    )
                    .await,
                Err(SettingsError::Conflict { .. })
            ));
            assert!(presenter.set_tool_depth(0).is_err());
            assert!(
                presenter
                    .set_tool_option(ToolOption::WebSearch, true)
                    .is_err()
            );
            assert_eq!(presenter.snapshot().unwrap().values, actual.values);
        }
    }

    #[tokio::test]
    async fn character_preset_bindings_are_independent_and_observable() {
        let lifecycle = SettingsLifecycle::prepare(SettingsConfig {
            source: SettingsSource::initial(AppSettings::initial_profile()),
            repository: Arc::new(MemorySettingsRepository::new()),
        })
        .await
        .unwrap();
        let owner = lifecycle.owner();
        let catalog = SettingsPresenter::test_presets();
        let presenter = SettingsPresenter::new(Arc::clone(&owner), catalog.clone(), None);

        let react = &presenter.characters.for_character(CharacterId::Crazy).react;
        let mut updates = react.observe();
        assert_eq!(updates.next().await.unwrap(), PresetSelection::Active);
        react.set(PresetSelection::Specific(PresetId(7))).unwrap();
        assert_eq!(
            updates.next().await.unwrap(),
            PresetSelection::Specific(PresetId(7))
        );
        assert_eq!(react.get(), PresetSelection::Specific(PresetId(7)));
        assert_eq!(
            presenter
                .characters
                .for_character(CharacterId::Kind)
                .react
                .get(),
            PresetSelection::Active
        );
        assert_eq!(
            presenter
                .characters
                .for_character(CharacterId::Crazy)
                .reply
                .get(),
            PresetSelection::Active
        );

        react.set(PresetSelection::Specific(PresetId(9))).unwrap();
        assert_eq!(
            updates.next().await.unwrap(),
            PresetSelection::Specific(PresetId(9))
        );

        let mut active = presenter.presets.active.observe();
        assert_eq!(active.next().await.unwrap(), Some(PresetId(0)));
        presenter.presets.active.set(Some(PresetId(5))).unwrap();
        assert_eq!(active.next().await.unwrap(), Some(PresetId(5)));
        assert_eq!(
            catalog.observe().borrow().assignments.resolve(
                CharacterId::Crazy,
                Some(crate::interaction::TurnIntent::Initiate)
            ),
            Some(PresetId(5))
        );
        assert_eq!(
            catalog.observe().borrow().assignments.resolve(
                CharacterId::Crazy,
                Some(crate::interaction::TurnIntent::React(
                    crate::identity::EventId::new()
                ))
            ),
            Some(PresetId(9))
        );
    }
}
