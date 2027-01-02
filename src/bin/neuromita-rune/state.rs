use super::{assets::Assets, options::Options, strings};
use crate::desktop_common::contracts::{ChatOrigin, Command, Update};
use crate::desktop_common::runtime::DesktopRuntime;
#[cfg(test)]
use neuromita::{
    ai_runtime::{native_worker_package::IndexedCatalog, runtime_status::RuntimeSnapshot},
    presentation::{ConversationSnapshot, SpeechDraftSnapshot},
};
use neuromita::{
    launcher::{LauncherCommand, LauncherController, LauncherUpdate, OwnedProcessState},
    localization::{FallbackPolicy, LocaleId, LocalizedText, Localizer},
    onboarding::{self, GuideChange, StartupState},
    presentation::{ChatSelection, ReleasesSnapshot},
    settings::{Language, SettingsSnapshot},
};
use rune::AppHandle;
use std::sync::Arc;

pub(super) mod activity;
#[path = "state/routing.rs"]
mod routing;
#[path = "state/shell.rs"]
mod shell;
pub(super) use shell::SettingsNavigation;
#[path = "state/administration.rs"]
mod administration;
#[path = "state/capture.rs"]
mod capture;
#[path = "state/chat.rs"]
mod chat;
#[path = "state/guide.rs"]
mod guide;
#[path = "state/observations.rs"]
mod observations;
mod personal;
pub(super) mod profile;
#[path = "state/ptt.rs"]
mod ptt;
#[path = "state/speech.rs"]
mod speech;
pub(in crate::desktop) use chat::{ChatComposerRead, ChatSurfaceStamp, RequestIntent};
pub(in crate::desktop) use speech::ChatTranscriptRead;
#[path = "state/api_schema.rs"]
pub(super) mod api_schema;
#[path = "state/beat_cache.rs"]
mod beat_cache;
#[path = "state/dataset.rs"]
mod dataset;
mod games;
#[path = "state/native_update.rs"]
mod native_update;
#[cfg(test)]
#[path = "state/observation_tests.rs"]
mod observation_tests;
#[path = "state/telegram.rs"]
mod telegram;
#[path = "state/voice.rs"]
mod voice;

pub use super::shell_route::Page;
impl Page {
    pub fn icon(self) -> &'static str {
        if self == Self::About {
            "wiki"
        } else {
            self.key()
        }
    }
    pub fn title(self) -> LocalizedText {
        match self {
            Self::Home => strings::page_home_title(),
            Self::Settings => strings::page_settings_title(),
            Self::Sandbox => strings::page_sandbox_title(),
            Self::AiHub => strings::page_ai_hub_title(),
            Self::Releases => strings::page_releases_title(),
            Self::Gallery => strings::page_gallery_title(),
            Self::Wiki => strings::page_wiki_title(),
            Self::Logs => strings::page_logs_title(),
            Self::About => strings::page_about_title(),
            #[cfg(test)]
            Self::ExtensionProbe => strings::page_about_title(),
        }
    }
    pub fn nav_title(self) -> LocalizedText {
        match self {
            Self::Sandbox => strings::nav_sandbox(),
            Self::AiHub => strings::nav_hub(),
            Self::Releases => strings::nav_releases(),
            Self::Logs => strings::nav_logs(),
            _ => self.title(),
        }
    }
}

#[derive(Default)]
pub enum Connection {
    #[default]
    Connecting,
    Connected(String),
    Stopped,
    Failed(String),
}

/// The UI only owns projections and input state; the owners remain in DesktopRuntime and LauncherController.
pub struct State {
    pub page: Page,
    #[cfg(test)]
    pub(super) extension_probe: super::page_registry::extension::Probe,
    pub(super) wiki_ui: super::features::wiki::WikiUi,
    pub assets: Assets,
    pub play_menu: super::pages::home::PlayMenu,
    pub preview: bool,
    pub locale: LocaleId,
    pub catalog: Localizer,
    pub(super) game_folder: super::game_folder::GameFolder,
    pub(super) translations: super::translations::TranslationsFolder,
    pub pending_language: Option<LocaleId>,
    pub launcher: Option<LauncherUpdate>,
    pub connection: Connection,
    pub(super) release_ui: super::release_state::ReleaseUi,
    pub(super) gallery_ui: super::gallery_state::GalleryUi,
    pub(super) log_ui: super::log_state::LogUi,
    navigation_epoch: u64,
    ptt: super::ptt_hold::Hold<Command, neuromita::audio::controller::SpeechSessionStamp>,
    pub settings: Option<Arc<SettingsSnapshot>>,
    pub(super) local_control: Option<Arc<neuromita::server::ServerSnapshot>>,
    // Rune's startup passes State by value through several frames on the main thread.
    pub(super) profile_ui: profile::ProfileUi,
    pub settings_ui: Box<super::settings_state::SettingsUi>,
    pub(super) numeric_ui: Box<super::standard_state::NumberDrafts>,
    pub(super) mcp_ui: Box<super::standard_state::McpUi>,
    pub(super) web_ui: Box<super::standard_state::WebDraft>,
    pub(super) knowledge_ui: Box<super::standard_state::KnowledgeUi>,
    pub(super) reminders_ui: Box<super::standard_state::ReminderUi>,
    beat_ui: Box<super::features::beat_cache::BeatCacheUi>,
    beat_text: rune::LiveText,
    pub(super) beat_cache_folder_work: super::resource_state::FolderWork,
    capture_settings: super::features::capture::CameraSettingsSurface,
    dataset_ui: Box<super::features::dataset::DatasetFeature>,
    dataset_rating_combo: super::components::scoped_combobox::ScopedComboboxState,
    update_ui: Box<super::features::native_update::NativeUpdateUi>,
    pub(super) games_ui: super::game_windows::GameUi,
    pub(super) game_windows: Option<super::game_windows::Windows>,
    telegram_ui: Box<super::features::telegram::TelegramFeature>,
    voice_controls: super::features::local_voice::VoiceControls,
    voice_settings: super::features::local_voice::VoiceSettingsSurface,
    pub cloud_voice_ui: Box<super::voice_state::CloudVoiceUi>,
    pub speech: Box<super::features::speech::SpeechFeature>,
    pub api_ui: Box<super::api_state::ApiUi>,
    schema_file: Option<api_schema::SchemaFileJob>,
    schema_picker: super::features::session::SessionSlot<(
        api_schema::SchemaIntent,
        api_schema::SchemaFileKind,
    )>,
    pub characters_ui: Box<super::characters_state::CharactersUi>,
    pub engine_ui: super::engine_state::EngineUi,
    pub hub: super::hub_state::Hub,
    pub selection: Option<ChatSelection>,
    capture_ui: super::features::capture::CaptureFeature,
    pub(in crate::desktop) personal: personal::PersonalUi,
    chat: super::features::chat::ChatFeature,
    pub(super) sandbox_ui: super::sandbox_state::SandboxUi,
    pub generation_error: Option<crate::desktop_common::contracts::GameGeneration>,
    pub unity_retry: Option<neuromita::game_link::UnityRetry>,
    pub notice: Option<LocalizedText>,
    pub error: Option<String>,
    pub onboarding: StartupState,
    guide: guide::GuideUi,
    explicit_language: bool,
    auto_detect_game: bool,
    config: Option<LiveConfig>,
    handle: Option<AppHandle<State>>,
    runtime: Option<DesktopRuntime>,
    launcher_owner: Option<LauncherController>,
}
struct LiveConfig {
    data: std::path::PathBuf,
    launcher: neuromita::launcher::LauncherConfig,
    model: Option<String>,
}

use routing::{GameRefresh, Route};
impl State {
    pub(super) fn model_catalog(&self) -> &super::model_catalog::ModelCatalog {
        self.hub.catalog()
    }

    #[cfg(test)]
    pub(super) fn fixture_with_command_channel() -> (Self, tokio::sync::mpsc::Receiver<Command>) {
        let mut state = Self::fixture();
        let (runtime, commands) = DesktopRuntime::test_channel();
        state.preview = false;
        state.runtime = Some(runtime);
        (state, commands)
    }

    /// Placeholder initializer is never used by the host; App::init injects the actual profile.
    pub fn fixture() -> Self {
        Self::base(
            Assets::load(),
            Localizer::bundled(FallbackPolicy::EnglishThenSource).expect("bundled localization"),
            LocaleId::russian(),
            Page::Home,
            true,
            StartupState {
                requires_consent: false,
                requires_guide: false,
                guide_level: Default::default(),
                guide_page: 0,
            },
        )
    }
    fn base(
        assets: Assets,
        catalog: Localizer,
        locale: LocaleId,
        page: Page,
        preview: bool,
        onboarding: StartupState,
    ) -> Self {
        Self {
            page,
            #[cfg(test)]
            extension_probe: Default::default(),
            assets,
            play_menu: Default::default(),
            wiki_ui: Default::default(),
            preview,
            locale,
            catalog,
            pending_language: None,
            launcher: None,
            connection: Connection::Connecting,
            release_ui: Default::default(),
            gallery_ui: Default::default(),
            log_ui: Default::default(),
            navigation_epoch: 0,
            ptt: Default::default(),
            settings: None,
            local_control: None,
            profile_ui: Default::default(),
            settings_ui: Default::default(),
            numeric_ui: Default::default(),
            mcp_ui: Default::default(),
            web_ui: Default::default(),
            knowledge_ui: Default::default(),
            reminders_ui: Default::default(),
            beat_ui: Default::default(),
            beat_text: rune::LiveText::new(""),
            beat_cache_folder_work: Default::default(),
            capture_settings: Default::default(),
            dataset_ui: Default::default(),
            dataset_rating_combo: Default::default(),
            update_ui: Default::default(),
            games_ui: Default::default(),
            game_windows: None,
            telegram_ui: Default::default(),
            voice_controls: Default::default(),
            voice_settings: Default::default(),
            cloud_voice_ui: Default::default(),
            speech: Default::default(),
            api_ui: Default::default(),
            schema_file: None,
            schema_picker: Default::default(),
            characters_ui: Default::default(),
            engine_ui: Default::default(),
            hub: super::hub_state::Hub::new(),
            selection: None,
            capture_ui: Default::default(),
            personal: Default::default(),
            chat: Default::default(),
            sandbox_ui: Default::default(),
            generation_error: None,
            unity_retry: None,
            notice: None,
            error: None,
            onboarding,
            guide: Default::default(),
            game_folder: Default::default(),
            translations: Default::default(),
            explicit_language: false,
            auto_detect_game: false,
            config: None,
            handle: None,
            runtime: None,
            launcher_owner: None,
        }
    }
    pub fn from_options(
        options: Options,
        onboarding: StartupState,
        handle: AppHandle<Self>,
    ) -> Self {
        let assets = if options.preview {
            Assets::load()
        } else {
            let handle = handle.clone();
            Assets::queue(Arc::new(move || handle.wake()))
        };
        let mut state = Self::base(
            assets,
            options.catalog,
            options.locale,
            options.initial_page,
            options.preview,
            onboarding,
        );
        state.explicit_language = options.explicit_language;
        state.auto_detect_game = options.auto_detect_game;
        state.translations.directory = options.translations_dir;
        state.translations.startup_error = options.translations_error;
        if let (Some(root), Some(launcher)) = (options.data, options.launcher) {
            state.game_folder = super::game_folder::GameFolder::new(root.path());
            state.config = Some(LiveConfig {
                data: root.path().to_owned(),
                launcher,
                model: options.model,
            });
        }
        state.sandbox_ui.install_waker(handle.clone());
        state.handle = Some(handle);
        if state.preview {
            state.hub = super::hub_fixture::fixture();
            state
                .engine_ui
                .observe_hardware(super::engine_state::preview_hardware());
            state.engine_ui.runtime_observed = true;
            state.settings = Some(super::settings_state::fixture());
            state.observe_standard(&state.settings.as_ref().unwrap().clone().values);
            let catalog = neuromita::prompts::PromptCatalog::new(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Prompts"),
            );
            let sets = neuromita::character::CharacterId::ALL
                .into_iter()
                .flat_map(|id| catalog.list(id).unwrap_or_default())
                .collect();
            let catalog = super::api_state::fixture();
            state.characters_ui.observe(&catalog, sets);
            state.api_ui.observe(catalog);
            state
                .speech
                .observe(&state.settings.as_ref().unwrap().values.speech.asr);
            state
                .speech
                .observe_devices(vec![neuromita::audio::input_catalog::AudioInputDevice {
                    id: "preview-mic".into(),
                    name: "Microphone (Preview)".into(),
                    backend: "native".into(),
                }]);
            state
                .telegram_ui
                .observe(&state.settings.as_ref().unwrap().values.speech.tts);
            state
                .cloud_voice_ui
                .observe_remote(neuromita::remote_voice::RemoteVoiceConfig::default());
            use neuromita::ai_runtime::{
                AiService,
                runtime_status::{LoadedModel, RuntimePhase, ServiceRuntimeStatus},
            };
            state.engine_ui.runtime_status.services.insert(
                AiService::Tts,
                ServiceRuntimeStatus {
                    phase: RuntimePhase::ModelReady,
                    active_model: Some(LoadedModel {
                        plugin_id: "f5_tts_ru".into(),
                        asset_revision: Some("f5-tts".into()),
                    }),
                    ..Default::default()
                },
            );
            state.launcher = Some(LauncherUpdate {
                state: OwnedProcessState::Idle,
                installed: true,
                installed_version: Some("v2026.10.15 · demo".into()),
                external_running: false,
                error: None,
                busy: false,
            });
            state.release_ui.observe(Arc::new(ReleasesSnapshot {
                closed: false,
                state: neuromita::presentation::ReleaseLoadState::Ready,
                records: ["2026.11.01", "2026.10.22", "2026.10.15"]
                    .into_iter()
                    .map(|v| neuromita::releases::ReleaseRecord {
                        id: v.into(),
                        title: format!("NeuroMita v{v}"),
                        date: v.replace(".", "-"),
                        summary: "Preview data".into(),
                        details: String::new(),
                        url: "https://github.com/Atm4x/NeuroMita/releases".into(),
                        prerelease: false,
                    })
                    .collect::<Vec<_>>()
                    .into(),
            }));
        }
        state
    }
    pub(super) fn preview_asr_streaming(&mut self, sandbox: bool) {
        assert!(self.preview);
        use neuromita::{
            ai_runtime::{
                AiService,
                runtime_status::{LoadedModel, RuntimePhase, ServiceRuntimeStatus},
                speech::{AsrCapabilities, AsrStreamingCapability},
            },
            settings::{AsrRecognitionMode, SpeechModelReference},
        };
        let model = SpeechModelReference::rust("gigaam_v4_rnnt", "gigaam-v3");
        self.edit_settings(super::settings_state::Edit::Model(
            AiService::Asr,
            model.clone(),
        ));
        self.edit_settings(super::settings_state::Edit::AsrDevice(
            "native".into(),
            "preview-mic".into(),
        ));
        self.edit_settings(super::settings_state::Edit::AsrEnabled(true));
        self.edit_settings(super::settings_state::Edit::RecognitionMode(
            AsrRecognitionMode::Streaming,
        ));
        self.engine_ui.runtime_status.services.insert(
            AiService::Asr,
            ServiceRuntimeStatus {
                phase: RuntimePhase::ModelReady,
                active_model: Some(LoadedModel {
                    plugin_id: model.model_id.clone(),
                    asset_revision: model.source_key().map(str::to_owned),
                }),
                asr_capabilities: Some(AsrCapabilities {
                    streaming: Some(AsrStreamingCapability {
                        sample_rate_hz: 16000,
                        max_packet_samples: 160000,
                        max_utterance_samples: 4800000,
                    }),
                }),
                ..Default::default()
            },
        );
        if sandbox {
            let selection = ChatSelection {
                character: neuromita::character::CharacterId::Crazy,
                revision: 1,
            };
            self.selection = Some(selection);
            self.speech
                .observe_session(neuromita::audio::controller::SpeechSessionObservation {
                    snapshot: neuromita::audio::controller::SpeechSessionSnapshot {
                        phase: neuromita::audio::controller::SpeechSessionPhase::Listening,
                        ..Default::default()
                    },
                    ..Default::default()
                });
            self.speech.observe_partial(
                Some(selection.into()),
                Some(neuromita::audio::transcript_bridge::RoutedPartial {
                    ticket: uuid::Uuid::new_v4(),
                    character: selection.character,
                    selection_revision: selection.revision,
                    text: "Привет, Мита! Сегодня я хотел рассказать тебе…".into(),
                }),
            );
            self.navigate(Page::Sandbox);
        } else {
            self.navigate_settings(super::settings_state::Tab::Section(
                neuromita::settings::SettingsArea::Asr,
            ));
        }
    }

    pub(super) fn start_core(&mut self) {
        if self.runtime.is_some() || self.preview || self.onboarding.requires_consent {
            return;
        }
        let (Some(config), Some(handle)) = (&self.config, &self.handle) else {
            return;
        };
        let h = handle.clone();
        match DesktopRuntime::spawn(config.data.clone(), config.model.clone(), move |event| {
            if event.rune_route().is_some() {
                h.update_if(move |s, tx| s.apply_rendered(event, tx));
            }
        }) {
            Ok(owner) => self.runtime = Some(owner),
            Err(e) => self.connection = Connection::Failed(e.to_string()),
        }
    }

    pub(super) fn start_launcher(&mut self) {
        if self.launcher_owner.is_some() || self.preview || self.onboarding.requires_consent {
            return;
        }
        let (Some(config), Some(handle)) = (&self.config, &self.handle) else {
            return;
        };
        let h = handle.clone();
        let gallery_handle = handle.clone();
        let gallery_changed = move |root: Option<std::path::PathBuf>| {
            if std::env::var_os("NEUROMITA_PHOTO_ROOT").is_some_and(|p| !p.is_empty()) {
                return;
            }
            gallery_handle.update(move |s, _| {
                let (Some(config), Some(handle)) = (&s.config, s.handle.clone()) else {
                    return;
                };
                if let Some(root) = root {
                    s.gallery_ui.bind(root.join("Gallery"), Some(handle));
                } else {
                    s.gallery_ui.bind_launcher(&config.launcher, handle);
                }
                if s.page == Page::Gallery {
                    s.refresh_resource(Page::Gallery);
                }
            })
        };
        match LauncherController::start_with_discovery(
            config.launcher.clone(),
            self.auto_detect_game,
            gallery_changed,
            move |event| h.update(move |s, _| s.launcher = Some(event)),
        ) {
            Ok(owner) => self.launcher_owner = Some(owner),
            Err(e) => self.error = Some(e.to_string()),
        }
    }
    pub(super) fn navigation_epoch(&self) -> u64 {
        self.navigation_epoch
    }
    pub(super) fn navigation_changed(&mut self) {
        self.sandbox_ui.reset_diagnostics();
        self.personal.leave_view();
        self.ptt.retire();
        self.settings_ui.tab_scroll.retire();
        self.schema_picker.clear();
        self.navigation_epoch = self
            .navigation_epoch
            .checked_add(1)
            .expect("navigation epoch exhausted");
    }
    pub(super) fn resource_handle(&self) -> Option<AppHandle<State>> {
        self.handle.clone()
    }
    pub(super) fn bind_resources(&mut self, log: std::path::PathBuf) {
        if let (Some(config), Some(handle)) = (&self.config, self.handle.clone()) {
            self.gallery_ui.bind_launcher(&config.launcher, handle);
            self.log_ui.bind(log);
            self.refresh_resource(self.page);
        }
    }
    pub fn t(&self, text: LocalizedText) -> String {
        self.translate_for(&self.locale, text)
    }
    pub(super) fn translate_for(&self, locale: &LocaleId, text: LocalizedText) -> String {
        self.catalog.resolve(locale, &text).unwrap_or_else(|e| {
            tracing::warn!(id=text.id(),error=%e,"Rune localization fallback");
            text.source().to_owned()
        })
    }
    pub(super) fn close_settings_popups(&mut self) {
        self.update_ui.close_review();
        self.retire_beat_surface();
        self.dataset_ui.close_popups();
        self.dataset_rating_combo.retire();
        self.retire_camera_surface();
        self.knowledge_ui.close();
        self.engine_ui.close_confirmation();
        self.api_cancel_check();
        self.speech.close_popups();
        self.api_ui.close_popups();
        self.characters_ui.close_popups();
        self.cloud_voice_ui.close_popups();
        self.telegram_ui.close_secret_fields();
        self.retire_voice_surface();
    }
    pub fn dispatch(&mut self, command: Command) -> bool {
        self.error = None;
        match self
            .runtime
            .as_ref()
            .map(|owner| owner.commands.try_send(command))
        {
            Some(Ok(())) => true,
            Some(Err(e)) => {
                self.error = Some(e.to_string());
                false
            }
            None => {
                self.error = Some(self.t(strings::core_unavailable()));
                false
            }
        }
    }
    pub(super) fn queue_thumbnail(&mut self) {
        if self.mount().page() != Some(Page::Sandbox)
            || !self.sandbox_connected()
            || !self.sandbox_ui.thumbnail_retry.can_send()
        {
            return;
        }
        let Some(snapshot) = self.chat.conversation().snapshot() else {
            return;
        };
        let fence = neuromita::request::TimelineFence {
            at: snapshot.at,
            selection: snapshot.selection,
        };
        let origin = self.origin().expect("live sandbox");
        let Some(key) = self.sandbox_ui.messages.thumbnails.next() else {
            return;
        };
        let Some(owner) = &self.runtime else {
            return;
        };
        let ticket = uuid::Uuid::new_v4();
        let command = Command::ReadMessageImage(origin, fence, key.event, key.part, ticket);
        if self
            .sandbox_ui
            .thumbnail_retry
            .record(owner.commands.try_send(command))
        {
            self.sandbox_ui
                .messages
                .thumbnails
                .begin(ticket, fence, key);
        } else if self.sandbox_ui.thumbnail_retry.waiting()
            && let Some(handle) = &self.handle
        {
            handle.wake();
        }
    }

    pub(super) fn poll_thumbnail_retry(&mut self, now: f64, tx: &mut rune::Tx) {
        let active = self.mount().page() == Some(Page::Sandbox)
            && self.sandbox_connected()
            && (!self.sandbox_ui.thumbnail_retry.waiting()
                || self.sandbox_ui.messages.thumbnails.next().is_some());
        if self.sandbox_ui.thumbnail_retry.due(active, now) {
            self.queue_thumbnail();
        }
        self.sandbox_ui.thumbnail_retry.sync_wake(now, tx);
    }

    pub fn change_language(&mut self, locale: LocaleId) {
        if self.locale == locale
            || self.pending_language.is_some()
            || self.settings_ui.pending.is_some()
            || !self.catalog.contains_locale(&locale)
        {
            return;
        }
        if self.preview || self.onboarding.requires_consent {
            self.settings_ui.language_combo.retire();
            self.locale = locale;
            return;
        }
        if self.dispatch(Command::SetInterfaceLanguage(Language::from_locale(
            locale.clone(),
        ))) {
            self.pending_language = Some(locale);
            self.settings_ui.language_combo.retire();
            self.retire_voice_surface();
            self.reconcile_speech_picker_scopes();
            self.reconcile_camera_picker_scope();
        }
    }
    pub fn accept_consent(&mut self) {
        if self.mount() != super::shell_route::Mount::Consent {
            return;
        }
        let Some(config) = &self.config else {
            return;
        };
        let code = if self.locale.as_str() == "ru" {
            "ru"
        } else {
            "en"
        };
        match onboarding::accept(&config.data, code) {
            Ok(()) => match onboarding::startup_state(&config.data) {
                Ok(v) => {
                    let previous = self.mount();
                    self.onboarding = v;
                    self.reconcile_mount(previous);
                    self.start_core();
                    self.start_launcher();
                }
                Err(e) => self.error = Some(e.to_string()),
            },
            Err(e) => self.error = Some(e.to_string()),
        }
    }
    pub fn play_enabled(&self) -> bool {
        self.preview
            || self.launcher.as_ref().is_some_and(|l| {
                !l.busy
                    && !l.external_running
                    && (l.installed || matches!(l.state, OwnedProcessState::Running { .. }))
            })
    }
    pub fn running(&self) -> bool {
        self.launcher
            .as_ref()
            .is_some_and(|l| matches!(l.state, OwnedProcessState::Running { .. }))
    }
    pub fn launcher_command(&mut self, command: LauncherCommand) {
        if self.preview {
            self.notice = Some(strings::preview_no_action());
            return;
        }
        if let Some(owner) = &self.launcher_owner {
            let transition = matches!(command, LauncherCommand::Toggle)
                && crate::desktop_common::runtime::transition_requested();
            let address = self
                .runtime
                .as_ref()
                .filter(|runtime| !runtime.commands.is_closed())
                .and_then(|runtime| runtime.game_link_address.get().copied());
            let Some(request) =
                crate::desktop_common::runtime::unity_launch_request(transition, address)
            else {
                self.notice = Some(strings::core_unavailable());
                return;
            };
            if let Err(e) = owner.submit_with(command, request) {
                self.error = Some(e);
            } else {
                self.notice = Some(strings::launcher_game_queued());
            }
        }
    }
    pub fn origin(&self) -> Option<ChatOrigin> {
        self.selection.map(|s| ChatOrigin {
            character: s.character,
            selection_revision: s.revision,
        })
    }
    fn accepts(&self, o: ChatOrigin) -> bool {
        self.origin() == Some(o)
    }
    fn apply_rendered(&mut self, event: Update, tx: &mut rune::Tx) -> bool {
        let previous = (self.mount().page() == Some(Page::Logs)).then(|| self.activities());
        let changed = self.apply_page_update(event, tx);
        changed || previous.is_some_and(|before| before != self.activities())
    }

    fn apply_page_update(&mut self, event: Update, tx: &mut rune::Tx) -> bool {
        // Settings/Images shares the Sandbox capture gate even while Sandbox itself is hidden.
        let Some(route) = event.rune_route() else {
            return false;
        };
        let refresh_games = route.games;
        let camera_ready_before = self
            .camera_settings_mounted()
            .then(|| self.camera_controls_ready());
        let event = match event {
            Update::NativeUpdatePrepared(ticket, result) => {
                if !self.update_ui.finish_prepare(ticket) {
                    return false;
                }
                match result {
                    Ok(prepared) if self.engine_live() => match prepared.schedule() {
                        Ok(_) => tx.quit(),
                        Err(error) => self.update_ui.report_error(error.to_string()),
                    },
                    Ok(_) => self
                        .update_ui
                        .report_error("Core is no longer available".into()),
                    Err(error) => self.update_ui.report_error(error),
                }
                return self.settings_observe(&[neuromita::settings::SettingsArea::Updates]);
            }
            Update::MicrophoneTestStatus(snapshot) => {
                if !self.speech.observe_monitor(snapshot) {
                    return false;
                }
                if let Some(token) = self.speech.monitor().region.mount_token() {
                    tx.invalidate_region(token);
                    return false;
                }
                // No other view reads the monitor projection. A later mount reads the latest status.
                return false;
            }
            Update::Snapshot(origin, snapshot) => {
                let previous_mode = self
                    .chat
                    .conversation()
                    .snapshot()
                    .map(|v| (v.hardcore, v.read_only));
                let global_access = self.global_access();
                let history_access = self
                    .character_history_read()
                    .map(|_| (self.history_writable(), self.game_history_read_only()));
                let Some(observation) = self.observe_conversation(origin, snapshot) else {
                    return false;
                };
                let global_changed = self.global_access() != global_access;
                self.queue_thumbnail();
                self.reconcile_camera_picker_scope();
                if self.mount().page() != Some(Page::Sandbox) {
                    return camera_ready_before
                        .is_some_and(|before| before != self.camera_controls_ready())
                        || (global_changed
                            && self.settings_observe(&[
                                neuromita::settings::SettingsArea::Characters,
                            ])
                            && self.settings_section_open("characters-danger", false))
                        || history_access.is_some_and(|before| {
                            before != (self.history_writable(), self.game_history_read_only())
                        });
                }
                if self.personal.active {
                    return previous_mode
                        != self
                            .chat
                            .conversation()
                            .snapshot()
                            .map(|v| (v.hardcore, v.read_only));
                }
                if !observation.changed {
                    return false;
                }
                if observation.animate {
                    tx.animated();
                }
                if observation.stream_text_only
                    && let Some(token) = self.sandbox_ui.stream_region.mount_token()
                {
                    tx.invalidate_region(token);
                    return false;
                }
                return true;
            }
            event => event,
        };
        let game_policy_before = (self.game_windows.is_some()
            && refresh_games == GameRefresh::Policy)
            .then(|| super::game_windows::WindowPolicy::from_state(self));
        let hub_before = self.hub_settings_observation(&event);
        let hidden_before = (!self.main_observes_update(&event) || hub_before.is_some())
            .then(|| (self.locale.clone(), self.error.clone()));
        let (changed, main_changed) = match event {
            Update::Administration(update) => {
                let change = self.observe_administration(*update);
                (change.changed, change.visible)
            }
            event => {
                let changed = self.apply_routed(event, route);
                (changed, changed)
            }
        };
        let camera_changed =
            camera_ready_before.is_some_and(|before| before != self.camera_controls_ready());
        match refresh_games {
            GameRefresh::Single(kind) => {
                if changed {
                    self.sync_game_window(kind);
                }
                return false;
            }
            GameRefresh::All if changed => self.sync_game_windows(),
            GameRefresh::Policy
                if changed
                    && game_policy_before.is_none_or(|before| {
                        before != super::game_windows::WindowPolicy::from_state(self)
                    }) =>
            {
                self.sync_game_windows()
            }
            _ => {}
        }
        if changed && route.guide {
            self.sync_guide_window();
        }
        if let Some((locale, error)) = hidden_before {
            return camera_changed
                || (changed
                    && (locale != self.locale
                        || error != self.error
                        || hub_before.is_some_and(|before| before.changed(self))));
        }
        main_changed || camera_changed
    }

    #[cfg(test)]
    fn apply(&mut self, update: Update) -> bool {
        let Some(route) = update.rune_route() else {
            return false;
        };
        self.apply_routed(update, route)
    }

    fn apply_routed(&mut self, update: Update, route: Route) -> bool {
        let follow = route.follow;
        let transfer_busy_before = follow.transfer.then(|| self.hub.busy());
        let changed = self.apply_update(update, route);
        if (changed && follow.knowledge)
            || transfer_busy_before.is_some_and(|busy| busy != self.hub.busy())
        {
            self.reconcile_knowledge_pickers();
        }
        if changed && follow.speech {
            self.reconcile_speech_picker_scopes();
        }
        if follow.camera {
            self.reconcile_camera_picker_scope();
        }
        if follow.voice {
            self.reconcile_voice_picker_scope();
        }
        changed
    }

    fn apply_update(&mut self, update: Update, route: Route) -> bool {
        match update {
            Update::Connections(next) => {
                if self.local_control.as_ref().is_some_and(|previous| {
                    previous.enabled == next.enabled
                        && previous.running == next.running
                        && previous.bound_address == next.bound_address
                        && previous.last_error == next.last_error
                }) {
                    return false;
                }
                self.local_control = Some(next);
            }
            Update::Personal(receipt) => {
                let wrong_mode = self.t(strings::history_unavailable());
                if !self.personal.receive(receipt, wrong_mode) {
                    return false;
                }
                self.reconcile_diagnostic_reply();
                return self.mount().page() == Some(Page::Sandbox);
            }
            Update::Connecting => {
                if matches!(self.connection, Connection::Connecting) {
                    return false;
                }
                self.rebind_connection();
                self.connection = Connection::Connecting;
            }
            Update::Connected(addr) => {
                if matches!(&self.connection, Connection::Connected(previous) if previous == &addr)
                {
                    self.queue_thumbnail();
                    return false;
                }
                self.rebind_connection();
                self.connection = Connection::Connected(addr);
                self.refresh_personal();
            }
            Update::UnityRetry(next) => {
                use crate::desktop_common::contracts::{GameGeneration, GenerationIssue};
                if self.unity_retry == next {
                    return false;
                }
                if let Some(binding) = next
                    && let Some(character) = binding.restored_character
                {
                    self.generation_error = Some(GameGeneration {
                        character,
                        request: neuromita::request::RequestId(binding.failed),
                        session: binding.origin,
                        issue: Some(GenerationIssue::Restored),
                    });
                } else if self
                    .generation_error
                    .is_some_and(|event| event.issue == Some(GenerationIssue::Restored))
                {
                    self.generation_error = None;
                }
                self.unity_retry = next;
            }
            Update::UnityRetryRejected(event) => {
                if self.generation_error != Some(event) {
                    return false;
                }
                self.error = Some(self.t(strings::unity_retry_unavailable()));
            }
            Update::GameGeneration(event) => {
                if event.issue.is_none()
                    && self.generation_error.is_none_or(|old| {
                        old.session != event.session || old.character != event.character
                    })
                {
                    return false;
                }
                let next = event.issue.map(|_| event);
                if self.generation_error == next {
                    return false;
                }
                self.generation_error = next;
            }
            Update::GameLinkSessions(v) => {
                if self.games_ui.link_sessions == v {
                    return false;
                }
                self.games_ui.link_sessions = v;
            }
            Update::Stopped => {
                let error = self.t(strings::core_stopped());
                self.interrupt_connection(&error);
                if !matches!(self.connection, Connection::Failed(_)) {
                    self.connection = Connection::Stopped;
                }
            }
            Update::Error(e) => {
                self.interrupt_connection(&e);
                self.connection = Connection::Failed(e);
            }
            Update::ReleaseError(e) | Update::AdminError(e) => {
                if self.error.as_deref() == Some(e.as_str()) {
                    return false;
                }
                self.error = Some(e);
            }
            Update::InterfaceLanguageError(e) => {
                let changed =
                    self.error.as_deref() != Some(e.as_str()) || self.pending_language.is_some();
                self.error = Some(e);
                self.pending_language = None;
                return changed;
            }
            Update::InterfaceLanguage(v) => {
                let locale = v.locale();
                let changed = self.locale != locale || self.pending_language.is_some();
                if changed {
                    self.settings_ui.language_combo.retire();
                    self.retire_guide_publication();
                }
                self.locale = locale;
                self.explicit_language = false;
                self.pending_language = None;
                return changed;
            }
            Update::PresetChecked(ticket, result) => {
                return self.api_ui.finish_check(ticket, result);
            }
            Update::CharacterProfileReceipt(ticket, character, result) => {
                return self.characters_ui.receipt(
                    ticket,
                    character,
                    result,
                    self.api_ui.catalog.as_ref(),
                );
            }
            Update::CharacterDebug {
                character,
                fields,
                error,
            } => return self.characters_ui.debug_result(character, fields, error),
            Update::CharacterMemory(ticket, character, result) => {
                return self.character_memory_result(ticket, character, result);
            }
            Update::CharacterInspector(ticket, character, result) => {
                return self.inspector_result(ticket, character, result);
            }
            Update::BeatProgress(ticket, summary) => {
                return self.observe_beat_progress(ticket, summary);
            }
            Update::BeatFinished(ticket, result, view) => {
                return self.finish_beat(ticket, result, view);
            }
            Update::MemoryRecallResult(ticket, result) => {
                return self.character_memory_recall_result(ticket, result);
            }
            Update::GraphCapability(available) => {
                if self.characters_ui.graph_reindex == available {
                    return false;
                }
                self.characters_ui.graph_reindex = available;
            }
            Update::CharacterHistoryAction(ticket, character, result) => {
                return self.character_history_action_result(ticket, character, result);
            }
            Update::CharacterHistory(ticket, character, result) => {
                return self.characters_ui.history_result(ticket, character, result);
            }
            Update::PresetEditor(ticket, result) => {
                let Some(completion) = self.api_ui.complete(ticket, result) else {
                    return false;
                };
                if let Some(target) = completion.follow_up {
                    self.api_request_target(target);
                }
            }
            Update::Administration(update) => return self.observe_administration(*update).changed,
            Update::Mcp(v) => return self.mcp_ui.observe_status(v),
            Update::Game(scope, observation) => return self.observe_game(scope, observation),
            Update::NativeUpdateChecked(ticket, v) => {
                return self.update_ui.observe_checked(ticket, v);
            }
            Update::NativeUpdateDownloaded(ticket, v) => {
                return self.update_ui.observe_downloaded(ticket, v);
            }
            Update::NativeUpdatePrepared(..) => return false,
            Update::Dataset(ticket, v) => return self.dataset_ui.observe_query(ticket, v),
            Update::DatasetExported(ticket, v) => return self.dataset_ui.observe_export(ticket, v),
            Update::Releases(v) => return self.release_ui.observe(v),
            Update::IndexedCatalog(v) => return self.hub.replace_catalog(&v),
            Update::WorkerCatalogError(error) => return self.hub.observe_catalog_error(error),
            Update::VoiceSetInventory(result) => return self.hub.observe_voice_inventory(result),
            Update::WorkerBrowserAt(ticket, v) => return self.hub_worker_result(ticket, v),
            Update::VoiceSetAt(ticket, v) => return self.hub.voice_set_result(ticket, v),
            Update::NativeDownloadStatus {
                summary,
                percent,
                active,
                cancel_target,
            } => {
                use super::hub_state::DownloadChange;
                return match self
                    .hub
                    .download
                    .observe(Some((summary, percent, active)), cancel_target)
                {
                    DownloadChange::Unchanged => false,
                    // Busy/availability and known/unknown progress can affect other views.
                    DownloadChange::Structural => true,
                    // Generic and recipe consumers observe the same live transfer owner.
                    DownloadChange::Visual => false,
                };
            }
            Update::SpeechSelectionAt(ticket, selector, result) => {
                if !self.settings_ui.finish_speech_selection(ticket, &selector) {
                    return false;
                }
                if let Err(e) = &result {
                    self.error = Some(e.clone());
                }
                self.hub.speech_result(ticket, result);
            }
            Update::NativeError(e) => {
                if self.hub.error.as_deref() == Some(e.as_str()) {
                    return false;
                }
                self.hub.error = Some(e);
            }
            Update::AdminSaved => return false,
            Update::GlobalMaintenance(ticket, result) => {
                return self.characters_ui.global.finish(ticket, result);
            }
            Update::Profile(ticket, result) => return self.finish_profile(ticket, result),
            Update::SettingsReceipt(ticket, result) => {
                return self.finish_settings_edit(ticket, result);
            }
            Update::RvcSelected(ticket, result) => {
                return self.hub.finish_rvc_selection(ticket, result);
            }
            Update::TransitionTelegram(Some(values)) => {
                return self.telegram_ui.prefill_if_empty(values);
            }
            Update::TransitionTelegram(None) => {
                self.notice = Some(strings::telegram_source_changed());
            }
            Update::TelegramAuth {
                phase,
                status,
                runtime,
            } => {
                return self
                    .telegram_ui
                    .observe_telegram_auth(phase, status, runtime);
            }
            Update::RemoteVoiceObserved(v) => return self.cloud_voice_ui.observe(v),
            Update::RemoteVoiceReceipt(ticket, result) => {
                return self.cloud_voice_ui.finish(ticket, result);
            }
            Update::SpeechDevices(v) => return self.speech.observe_devices(v),
            Update::SpeechSessionStatus(v) => {
                use neuromita::audio::controller::SpeechSessionPhase;
                let previous = self.speech.session_stamp();
                let next = v.stamp();
                // A start admitted from idle changes generation; preserve its pending release.
                // Same-phase replacement or terminal transitions retire old native bindings.
                if (previous.phase != next.phase
                    && matches!(
                        next.phase,
                        SpeechSessionPhase::Failed
                            | SpeechSessionPhase::Stopping
                            | SpeechSessionPhase::Stopped
                    ))
                    || (previous.generation != next.generation
                        && previous.phase == SpeechSessionPhase::Listening)
                {
                    self.ptt.retire();
                }
                return self.speech.observe_session(v);
            }
            Update::MicrophoneTestStatus(v) => {
                if !self.speech.observe_monitor(v) {
                    return false;
                }
            }
            Update::RuntimeStatus(v) => return self.engine_ui.observe_runtime(v),
            Update::Hardware(v) => return self.engine_ui.observe_hardware(v),
            Update::NativeRuntimeCleaned(ticket, result) => {
                return self.engine_ui.cleanup.finish(ticket, result);
            }
            Update::Selection(v) => {
                if self.selection == Some(v) {
                    return false;
                }
                self.ptt.retire();
                self.sandbox_ui.selection_changed();
                self.chat.selection_changed();
                self.capture_ui.selection_changed();
                self.speech.selection_changed();
                self.selection = Some(v);
                self.chat.composer_mut().clear_selection_editor();
            }
            Update::Snapshot(o, v) => {
                let Some(observation) = self.observe_conversation(o, v) else {
                    return false;
                };
                self.queue_thumbnail();
                return self.mount().page() == Some(Page::Sandbox) && observation.changed;
            }
            Update::SpeechPartial(v) => {
                let visible_before = self.live_speech_partial().is_some();
                let origin = self.origin();
                if !self.speech.observe_partial(origin, v) {
                    return false;
                }
                let visible_after = self.live_speech_partial().is_some();
                // The review strip is a live, reflowing text binding; the inline editor
                // preview still needs structural updates because Rune cannot bind editors.
                return self.mount().page() == Some(Page::Sandbox)
                    && (visible_before != visible_after
                        || (visible_after && self.inline_speech_partial().is_some()));
            }
            Update::ChatSpeechReceipt(ticket, origin, result) => {
                if !self.accepts(origin) || !self.speech.microphone_finished(ticket) {
                    return false;
                }
                if let Err(error) = result {
                    self.error = Some(error);
                } else {
                    return self.mount().page() == Some(Page::Sandbox);
                }
            }
            Update::SpeechReview(value) => {
                return self.speech.observe_review(self.selection, value);
            }
            Update::SpeechReviewResolved(origin, revision, result) => {
                let current = self.origin();
                let Some(result) = self
                    .speech
                    .review_resolved(current, origin, revision, result)
                else {
                    return false;
                };
                if let Err(error) = result {
                    self.error = Some(error);
                }
            }
            Update::SpeechDraft(v) => {
                if Some(v.selection) != self.selection {
                    return false;
                }
                if !self.chat.composer_mut().observe(v)
                    || self.mount().page() != Some(Page::Sandbox)
                {
                    return false;
                }
            }
            Update::DraftEdited(o, ticket, result) => {
                if !self.accepts(o) || !self.chat.composer().awaiting(ticket) {
                    return false;
                }
                match result {
                    Ok(v) if Some(v.selection) == self.selection => {
                        let changed = self.chat.composer_mut().acknowledge(ticket, v);
                        return self.mount().page() == Some(Page::Sandbox) && changed;
                    }
                    Ok(_) => {
                        self.chat.composer_mut().reject(ticket);
                        self.error =
                            Some("Draft acknowledgement belongs to another selection".into());
                    }
                    Err(error) => {
                        self.chat.composer_mut().reject(ticket);
                        self.error = Some(error);
                    }
                }
            }
            Update::ChatReceipt(ticket, o, result) => {
                if !self.accepts(o) {
                    return false;
                }
                let Some(result) = self.finish_chat_submission(ticket, o, result) else {
                    return false;
                };
                match result {
                    Ok(_) => {
                        return self.mount().page() == Some(Page::Sandbox);
                    }
                    Err(error) => self.error = Some(error),
                }
            }
            Update::CaptureReceipt(ticket, o, result) => {
                if !self.accepts(o) {
                    return false;
                }
                let Some(result) = self.finish_capture_command(ticket, o, result) else {
                    return false;
                };
                match result {
                    Ok(_) => {}
                    Err(error) => {
                        self.error = Some(error);
                        return true;
                    }
                }
                return self.mount().page() == Some(Page::Sandbox)
                    || self.settings_observe(&[neuromita::settings::SettingsArea::Images]);
            }
            Update::RosterReceipt(ticket, o, result) => {
                if !self.accepts(o) || !self.chat.operations_mut().finish_roster(ticket, o, &result)
                {
                    return false;
                }
                if let Err(error) = result {
                    self.error = Some(error);
                } else {
                    return self.mount().page() == Some(Page::Sandbox);
                }
            }
            Update::MessageImage(o, ticket, result) => {
                if !self.accepts(o) || !self.sandbox_image_result(ticket, result) {
                    return false;
                }
            }
            Update::VideoCapture(v) => {
                if !self.observe_capture(v) {
                    return false;
                }
            }
            Update::GroupActionError(origin, attempt, error) => {
                return self.observe_group_action_error(origin, attempt, error)
                    && self.mount().page() == Some(Page::Sandbox);
            }
            Update::VoiceReplayFinished(ticket, origin, result) => {
                if !self.accepts(origin)
                    || self
                        .sandbox_ui
                        .messages
                        .replay
                        .as_ref()
                        .is_none_or(|job| job.ticket != ticket)
                {
                    return false;
                }
                self.sandbox_ui.messages.replay = None;
                if let Err(error) = result {
                    self.error = Some(error);
                }
            }
            Update::ChatError(o, e) => {
                if !self.accepts(o) {
                    return false;
                }
                if self.error.as_deref() == Some(e.as_str()) {
                    self.queue_thumbnail();
                    return false;
                }
                self.error = Some(e);
            }
            Update::ChangePreviewReceipt(ticket, o, result) => {
                if !self.accepts(o) {
                    return false;
                }
                let Some(result) = self.chat.operations_mut().finish_preview(ticket, o, result)
                else {
                    return false;
                };
                if let Err(error) = result {
                    self.error = Some(error);
                    return true;
                }
                return self.mount().page() == Some(Page::Sandbox);
            }
            Update::ChangeDecisionReceipt(ticket, o, result) => {
                if !self.accepts(o) {
                    return false;
                }
                let Some(result) = self.chat.operations_mut().finish_change(ticket, o, result)
                else {
                    return false;
                };
                match result {
                    Ok(true) => {
                        self.sandbox_ui.messages.edit.close(ticket);
                    }
                    Ok(false) => {}
                    Err(error) => {
                        self.error = Some(error);
                        return true;
                    }
                }
                return self.mount().page() == Some(Page::Sandbox);
            }
            Update::ReplyText(ticket, event, result) => {
                return self.receive_message_reply(ticket, event, result);
            }
            Update::ArchiveCopyRemoved(ticket, success) => {
                let ui = &mut self.sandbox_ui;
                let changed = ui.diagnostics.finish_removal(ticket, success);
                if changed && let Some(id) = ui.diagnostics.removed_request() {
                    ui.messages.removed_copies.insert(id);
                    ui.messages.replies.retain(|_, entry| entry.request.0 != id);
                }
                return changed;
            }
            Update::DiagnosticView(o, ticket, view) => {
                if !self.accepts(o) || self.mount().page() != Some(Page::Sandbox) {
                    return false;
                }
                return self.observe_diagnostic_view(o, ticket, view);
            }
            Update::GuidePersisted {
                request_id: id,
                change,
            } => {
                if !self.observe_guide_saved(id, change) {
                    return false;
                }
            }
            Update::GuideFailed {
                request_id: id,
                error: e,
            } => {
                if !self.observe_guide_error(id, e, true) {
                    return false;
                }
            }
            Update::GuideRejected {
                request_id: id,
                error: e,
            } => {
                if !self.observe_guide_error(id, e, false) {
                    return false;
                }
            }
            #[cfg(test)]
            Update::MemorySaved(..) | Update::MemoryEditError(..) => {
                unreachable!("fixture memory update reached Rune state")
            }
        }
        if route.thumbnails {
            self.queue_thumbnail();
        }
        true
    }
}
impl Drop for State {
    fn drop(&mut self) {
        self.ptt.cancel();
        if let Some(mut owner) = self.launcher_owner.take()
            && let Err(e) = owner.shutdown()
        {
            tracing::warn!(error=%e,"launcher shutdown failed");
        }
        drop(self.runtime.take());
    }
}

#[cfg(test)]
#[path = "state/sandbox_reactivity.rs"]
mod sandbox_reactivity;

#[cfg(test)]
mod api_acceptance {
    mod character_inspection;
    mod desktop_permissions;
    mod personal;
    mod startup;
    mod unity_director;
    use super::*;
    use crate::desktop_common::{contracts::HubWorkerAction, runtime::DesktopRuntime};
    use rune::{Env, Runtime};
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::mpsc,
        time::{Duration, Instant},
    };

    struct Profile(std::path::PathBuf);
    impl Drop for Profile {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[track_caller]
    fn wait_for(
        rt: &mut Runtime<State>,
        rx: &mpsc::Receiver<Update>,
        ready: impl Fn(&State) -> bool,
    ) {
        let caller = std::panic::Location::caller();
        let deadline = Instant::now() + Duration::from_secs(30);
        while !ready(&rt.state) {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let update = rx.recv_timeout(remaining).unwrap_or_else(|e| {
                panic!(
                    "desktop acceptance at {caller}: {e}; state error {:?}",
                    rt.state.error
                )
            });
            if update.rune_route().is_some() {
                rt.update_if(|s, tx| s.apply_rendered(update, tx));
            }
            if let Connection::Failed(e) = &rt.state.connection {
                panic!("desktop startup failed: {e}");
            }
        }
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
    }

    fn wait_schema_file(rt: &mut Runtime<State>) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            rt.frame(0.016);
            if !rt.state.schema_file_pending() {
                break;
            }
            assert!(Instant::now() < deadline, "schema file task timed out");
            std::thread::sleep(Duration::from_millis(1));
        }
        rt.settle_all();
        rt.frame(0.016);
    }

    fn tap(rt: &mut Runtime<State>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
    }

    fn tap_select_option(rt: &mut Runtime<State>, key: &str) {
        rt.update_if(|_, tx| {
            tx.scroll_into_view(key);
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        tap(rt, key);
    }

    #[test]
    fn rune_reactivity_meter_samples_do_not_commit_the_view() {
        use neuromita::audio::monitor::MonitorSnapshot;
        let mut state = State::fixture();
        state.settings = Some(super::super::settings_state::fixture());
        state.preview_asr_streaming(false);
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1440.0, 900.0),
            Env::new(true, 1.0),
        );
        rt.check_live_only(false);
        rt.add_font(
            include_bytes!("../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
        );
        let settle = |rt: &mut Runtime<State>| {
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
        };
        let sample = |level, peak| MonitorSnapshot {
            running: true,
            device: "fixture microphone".into(),
            level,
            peak,
            error: None,
        };
        let publish = |rt: &mut Runtime<State>, sample| {
            let update = Update::MicrophoneTestStatus(sample);
            rt.update_if(|s, tx| s.apply_rendered(update, tx));
        };
        publish(&mut rt, sample(0, 0));
        settle(&mut rt);
        rt.update_if(|_, tx| {
            tx.scroll_into_view("settings-asr-meter");
            true
        });
        settle(&mut rt);
        assert!(rt.find("settings-asr-meter").is_some());
        let before = rt.stats.rebuilds;
        let rev = rt.state.speech.monitor().meter.revision().get();
        let paint_before = format!("{:?}", rt.instances());
        for (level, peak) in [(25, 30), (80, 90), (50, 90), (0, 90)] {
            publish(&mut rt, sample(level, peak));
            rt.frame(0.016);
            assert_eq!(rt.state.speech.monitor().meter.sample(), [level, peak]);
            assert_eq!(rt.stats.rebuilds, before, "meter sample rebuilt root view");
        }
        assert_eq!(rt.state.speech.monitor().meter.revision().get(), rev + 4);
        assert_ne!(
            format!("{:?}", rt.instances()),
            paint_before,
            "meter did not repaint"
        );
        publish(&mut rt, sample(0, 90));
        rt.frame(0.016);
        assert_eq!(rt.state.speech.monitor().meter.revision().get(), rev + 4);
        assert_eq!(rt.stats.rebuilds, before);
        let mut stopped = sample(0, 0);
        stopped.running = false;
        stopped.error = Some("fixture disconnected".into());
        publish(&mut rt, stopped);
        settle(&mut rt);
        assert!(rt.stats.rebuilds > before || rt.retained_stats().splices > 0);
        assert!(!rt.state.speech.monitor().status.running);
        assert_eq!(
            rt.state.speech.monitor().status.error.as_deref(),
            Some("fixture disconnected")
        );
        println!(
            "meter: 4 distinct samples, 0 root rebuilds; identical sample ignored; status rebuilt"
        );
    }

    #[test]
    fn rune_reactivity_monitor_status_remounts_only_its_region_and_unmounts_cleanly() {
        use neuromita::audio::monitor::MonitorSnapshot;
        let mut state = State::fixture();
        state.settings = Some(super::super::settings_state::fixture());
        state.preview_asr_streaming(false);
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1440.0, 900.0),
            Env::new(true, 1.0),
        );
        rt.add_font(
            include_bytes!("../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
        );
        let sample = |device: &str| MonitorSnapshot {
            running: true,
            device: device.into(),
            level: 0,
            peak: 0,
            error: None,
        };
        let publish = |rt: &mut Runtime<State>, device: &str| {
            let event = Update::MicrophoneTestStatus(sample(device));
            rt.update_if(|s, tx| s.apply_rendered(event, tx));
            for _ in 0..4 {
                rt.frame(0.016);
            }
        };
        publish(&mut rt, "Device A");
        rt.settle_all();
        rt.frame(0.016);
        rt.update_if(|_, tx| {
            tx.scroll_into_view("settings-asr-meter");
            true
        });
        rt.settle_all();
        rt.frame(0.016);
        assert!(rt.state.speech.monitor().region.is_mounted());
        let generation = rt.state.speech.monitor().region.generation();
        let old_token = rt.state.speech.monitor().region.mount_token().unwrap();
        let before = rt.stats.rebuilds;
        let before_splices = rt.retained_stats().splices;
        publish(&mut rt, "Device B");
        assert!(
            rt.elements()
                .iter()
                .any(|e| !e.exiting && e.text.as_deref() == Some("Device B"))
        );
        assert_eq!(rt.state.speech.monitor().region.generation(), generation);
        println!(
            "monitor status: root rebuilds={}, isolated splices={}, fallback={:?}",
            rt.stats.rebuilds - before,
            rt.retained_stats().splices - before_splices,
            rt.retained_stats().last_fallback
        );
        assert_eq!(
            rt.stats.rebuilds, before,
            "same-footprint monitor status rebuilt root"
        );
        assert_eq!(rt.retained_stats().splices - before_splices, 1);
        assert_eq!(rt.retained_stats().last_fallback, None);
        rt.update_if(|s, _| {
            s.navigate(Page::Home);
            true
        });
        rt.settle_all();
        rt.frame(0.016);
        assert!(!rt.state.speech.monitor().region.is_mounted());
        assert!(!old_token.invalidate());
        let before = rt.stats.rebuilds;
        publish(&mut rt, "Device C");
        assert_eq!(
            rt.stats.rebuilds, before,
            "hidden monitor rebuilt another page"
        );
        rt.update_if(|s, _| {
            s.navigate(Page::Settings);
            true
        });
        rt.settle_all();
        rt.frame(0.016);
        assert!(rt.state.speech.monitor().region.is_mounted());
        assert_ne!(rt.state.speech.monitor().region.generation(), generation);
        assert!(
            rt.elements()
                .iter()
                .any(|e| !e.exiting && e.text.as_deref() == Some("Device C"))
        );
        assert!(
            !rune::memo::region_warnings()
                .iter()
                .any(|w| w.contains("settings-asr-monitor"))
        );
    }

    #[test]
    fn rune_reactivity_generic_hub_transfer_updates_live_and_preserves_busy_transitions() {
        let mut state = State::fixture();
        state.hub = super::super::hub_fixture::fixture();
        state.navigate(Page::AiHub);
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1440.0, 900.0),
            Env::new(true, 1.0),
        );
        rt.add_font(
            include_bytes!("../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
        );
        let publish = |rt: &mut Runtime<State>, summary: &str, percent, active| {
            rt.update_if(|s, tx| {
                s.apply_rendered(
                    Update::NativeDownloadStatus {
                        summary: summary.into(),
                        percent,
                        active,
                        cancel_target: None,
                    },
                    tx,
                )
            });
            for _ in 0..3 {
                rt.frame(0.016);
            }
        };
        let text = |rt: &Runtime<State>, key: &str| {
            rt.elements()
                .into_iter()
                .find(|e| !e.exiting && e.key.as_deref() == Some(key))
                .and_then(|e| e.text)
        };
        publish(&mut rt, "Received 9 MiB", 9, true);
        rt.settle_all();
        rt.frame(0.016);
        assert!(rt.state.hub.busy());
        assert!(rt.find("hub-transfer-bar").is_some());
        assert_eq!(text(&rt, "hub-transfer-percent").as_deref(), Some("9%"));
        let before = rt.stats.rebuilds;
        let paint_before = format!("{:?}", rt.instances());
        for (summary, percent) in [
            ("Received 10 MiB", 10),
            ("Received 35 MiB", 35),
            ("Received 88 MiB", 88),
            ("Received 100 MiB", 100),
        ] {
            publish(&mut rt, summary, percent, true);
            assert_eq!(text(&rt, "hub-transfer-summary").as_deref(), Some(summary));
            assert_eq!(
                text(&rt, "hub-transfer-percent"),
                Some(format!("{percent}%"))
            );
            assert_eq!(
                rt.stats.rebuilds, before,
                "generic transfer tick rebuilt root"
            );
        }
        assert_ne!(format!("{:?}", rt.instances()), paint_before);
        let revision = rt.state.hub.download.paint().get();
        publish(&mut rt, "Received 100 MiB", 100, true);
        assert_eq!(rt.state.hub.download.paint().get(), revision);
        assert_eq!(rt.stats.rebuilds, before);
        // Busy is consumed by other pages, but percentage and summary are not.
        rt.update_if(|s, _| {
            s.navigate(Page::Home);
            true
        });
        rt.settle_all();
        rt.frame(0.016);
        let before = rt.stats.rebuilds;
        publish(&mut rt, "Verifying", 100, true);
        assert_eq!(rt.stats.rebuilds, before);
        rt.update_if(|s, _| {
            s.navigate(Page::AiHub);
            true
        });
        rt.settle_all();
        rt.frame(0.016);
        assert_eq!(
            text(&rt, "hub-transfer-summary").as_deref(),
            Some("Verifying")
        );
        publish(&mut rt, "Finished", 100, false);
        rt.settle_all();
        rt.frame(0.016);
        assert!(!rt.state.hub.busy());
        assert!(rt.find("hub-transfer-bar").is_none());
        println!(
            "hub generic transfer: 4 live updates + duplicate + off-page tick, 0 root rebuilds; terminal transition removed bar"
        );
    }

    #[test]
    fn rune_reactivity_recipe_progress_updates_card_dialog_background_and_accessibility() {
        use super::super::hub_state::{Category, Pending, RecipeSession, RecipeStage};
        fn keyed<'a>(
            node: &'a rune::rune_json::Value,
            key: &str,
        ) -> Option<&'a rune::rune_json::Value> {
            if node["key"].as_str() == Some(key) {
                return Some(node);
            }
            node["children"]
                .as_array()?
                .iter()
                .find_map(|child| keyed(child, key))
        }
        let mut state = State::fixture();
        state.hub = super::super::hub_fixture::fixture();
        state.navigate(Page::AiHub);
        let key = state
            .model_catalog()
            .packages()
            .iter()
            .find(|p| p.key.package_id == "silero-tts")
            .unwrap()
            .key
            .clone();
        let mut recipe = RecipeSession::new(key.clone());
        recipe.transition(RecipeStage::Installing);
        state.hub.fixture_set_recipe(recipe);
        state.hub.fixture_pending(Pending::RecipeInstall);
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1440.0, 900.0),
            Env::new(true, 1.0),
        );
        rt.add_font(
            include_bytes!("../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
        );
        let publish = |rt: &mut Runtime<State>, summary: &str, percent, active| {
            rt.update_if(|s, tx| {
                s.apply_rendered(
                    Update::NativeDownloadStatus {
                        summary: summary.into(),
                        percent,
                        active,
                        cancel_target: None,
                    },
                    tx,
                )
            });
            for _ in 0..3 {
                rt.frame(0.016);
            }
        };
        let text = |rt: &Runtime<State>, key: &str| {
            rt.elements()
                .into_iter()
                .find(|e| !e.exiting && e.key.as_deref() == Some(key))
                .and_then(|e| e.text)
        };
        let a11y_name = |rt: &Runtime<State>, key: &str| {
            let tree = rt.accessibility_tree();
            let node = tree.nodes.iter().find(|(_, n)| n.author_id() == Some(key));
            if node.is_none() {
                eprintln!(
                    "missing a11y key {key}: {:?}",
                    tree.nodes
                        .iter()
                        .filter_map(|(_, n)| n.author_id())
                        .collect::<Vec<_>>()
                );
            } else if node.as_ref().is_some_and(|(_, n)| n.label().is_none()) {
                eprintln!("unlabelled a11y node {key}: {:?}", node);
            }
            node.and_then(|(_, n)| n.label()).map(str::to_owned)
        };
        publish(&mut rt, "Preparing", -1, true);
        rt.settle_all();
        rt.frame(0.016);
        assert!(rt.find("hub-install-silero-tts").is_some());
        assert!(text(&rt, "recipe-card-percent").is_none());
        let before = rt.stats.rebuilds;
        publish(&mut rt, "Resolving archive", -1, true);
        assert_eq!(rt.stats.rebuilds, before);
        publish(&mut rt, "Receiving weights", 9, true);
        rt.settle_all();
        rt.frame(0.016);
        let card_name = a11y_name(&rt, "hub-install-silero-tts")
            .expect("recipe trigger must have an accessible name");
        assert!(
            card_name.ends_with("· 9%"),
            "unexpected recipe name: {card_name}"
        );
        let before = rt.stats.rebuilds;
        for percent in [10, 55, 100] {
            publish(&mut rt, "Receiving weights", percent, true);
            assert_eq!(
                text(&rt, "recipe-card-percent"),
                Some(format!("{percent}%"))
            );
            assert!(
                a11y_name(&rt, "hub-install-silero-tts")
                    .unwrap()
                    .ends_with(&format!("· {percent}%"))
            );
            assert_eq!(rt.stats.rebuilds, before, "recipe card tick rebuilt root");
        }
        rt.update_if(|s, _| {
            s.hub_show_recipe(key.clone());
            true
        });
        rt.settle_all();
        rt.frame(0.016);
        assert!(rt.find("hub-recipe-bar").is_some());
        let before = rt.stats.rebuilds;
        for (summary, percent) in [
            ("Checking model", 30),
            ("Validating archive", 70),
            ("Finished transfer", 100),
        ] {
            publish(&mut rt, summary, percent, true);
            assert_eq!(text(&rt, "hub-recipe-summary").as_deref(), Some(summary));
            assert_eq!(text(&rt, "hub-recipe-percent"), Some(format!("{percent}%")));
            let tree = rt.accessibility_json();
            let range =
                keyed(&tree, "hub-recipe-bar").expect("recipe progressbar accessible")["range"][0]
                    .as_f64()
                    .unwrap();
            assert!(
                (range - percent as f64 / 100.0).abs() < 1e-6,
                "wrong live accessible range {range}"
            );
            assert_eq!(rt.stats.rebuilds, before, "recipe dialog tick rebuilt root");
        }
        publish(&mut rt, "Verifying", -1, true);
        rt.settle_all();
        rt.frame(0.016);
        assert!(text(&rt, "hub-recipe-percent").is_none());
        let before = rt.stats.rebuilds;
        publish(&mut rt, "Checking hashes", -1, true);
        assert_eq!(
            text(&rt, "hub-recipe-summary").as_deref(),
            Some("Checking hashes")
        );
        assert_eq!(rt.stats.rebuilds, before);
        rt.update_if(|s, _| {
            s.hub_cancel_confirmation();
            s.hub.set_category(Category::Asr);
            true
        });
        rt.settle_all();
        rt.frame(0.016);
        assert!(rt.find("hub-session-open").is_some());
        assert!(text(&rt, "hub-session-percent").is_none());
        publish(&mut rt, "Downloading", 5, true);
        rt.settle_all();
        rt.frame(0.016);
        let before = rt.stats.rebuilds;
        publish(&mut rt, "Downloading", 6, true);
        assert_eq!(text(&rt, "hub-session-percent").as_deref(), Some("6%"));
        assert_eq!(rt.stats.rebuilds, before);
        rt.update_if(|s, _| {
            s.navigate(Page::Home);
            true
        });
        rt.settle_all();
        rt.frame(0.016);
        let before = rt.stats.rebuilds;
        publish(&mut rt, "Downloading", 88, true);
        assert_eq!(rt.stats.rebuilds, before);
        rt.update_if(|s, _| {
            s.navigate(Page::AiHub);
            true
        });
        rt.settle_all();
        rt.frame(0.016);
        assert_eq!(text(&rt, "hub-session-percent").as_deref(), Some("88%"));
        publish(&mut rt, "Finished", 100, false);
        rt.settle_all();
        rt.frame(0.016);
        assert!(text(&rt, "hub-session-percent").is_none());
        println!(
            "recipe progress: card 3, dialog 3, unknown 2, background 1, hidden 1 live ticks: no root rebuild; live button names and range values verified"
        );
    }

    #[test]
    fn rune_reactivity_beat_progress_keeps_ticket_fences_and_updates_text_live() {
        use neuromita::{music::batch::BatchSummary, settings::SettingsArea};
        let mut state = State::fixture();
        state.settings = Some(super::super::settings_state::fixture());
        state.navigate(Page::Settings);
        state.select_settings_tab(super::super::settings_state::Tab::Section(
            SettingsArea::Games,
        ));
        state.settings_ui.expanded.insert("game-beat", true);
        let ticket = uuid::Uuid::new_v4();
        state.beat_ui.begin(ticket, true);
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1440.0, 900.0),
            Env::new(true, 1.0),
        );
        rt.add_font(
            include_bytes!("../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
        );
        let publish = |rt: &mut Runtime<State>, ticket, scanned| {
            rt.update_if(|s, tx| {
                s.apply_rendered(
                    Update::BeatProgress(
                        ticket,
                        BatchSummary {
                            scanned,
                            cache_hits: scanned,
                            generated: 0,
                            failed: 0,
                        },
                    ),
                    tx,
                )
            });
            for _ in 0..3 {
                rt.frame(0.016);
            }
        };
        let text = |rt: &Runtime<State>| {
            rt.elements()
                .into_iter()
                .find(|e| !e.exiting && e.key.as_deref() == Some("beats-progress"))
                .and_then(|e| e.text)
        };
        publish(&mut rt, ticket, 1);
        rt.settle_all();
        rt.frame(0.016);
        assert_eq!(text(&rt).as_deref(), Some("1 / 1 / 0 / 0"));
        let before = rt.stats.rebuilds;
        for n in [2, 9, 100, 1000] {
            publish(&mut rt, ticket, n);
            assert_eq!(text(&rt), Some(format!("{n} / {n} / 0 / 0")));
            assert_eq!(rt.stats.rebuilds, before);
        }
        publish(&mut rt, uuid::Uuid::new_v4(), 9999);
        assert_eq!(text(&rt).as_deref(), Some("1000 / 1000 / 0 / 0"));
        assert_eq!(rt.stats.rebuilds, before);
        rt.update_if(|s, tx| {
            s.apply_rendered(
                Update::BeatFinished(
                    ticket,
                    Some(Ok(BatchSummary {
                        scanned: 1000,
                        cache_hits: 1000,
                        generated: 0,
                        failed: 0,
                    })),
                    Err("fixture cache status".into()),
                ),
                tx,
            )
        });
        rt.settle_all();
        rt.frame(0.016);
        assert!(rt.state.beat_ui.ticket().is_none());
        assert!(rt.state.beat_ui.result().unwrap().is_ok());
        let before = rt.stats.rebuilds;
        publish(&mut rt, ticket, 2000);
        assert_eq!(text(&rt).as_deref(), Some("1000 / 1000 / 0 / 0"));
        assert_eq!(rt.stats.rebuilds, before);
        println!("beat indexing: 4 live updates, stale/finished ticket rejected, 0 root rebuilds");
    }

    #[test]
    fn rune_reactivity_transfer_and_dsp_workload_two_dpi() {
        use neuromita::{music::batch::BatchSummary, settings::SettingsArea};
        let settle = |rt: &mut Runtime<State>| {
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
        };
        let counters = |rt: &Runtime<State>| {
            (
                rt.stats.rebuilds,
                rt.retained_stats().splices,
                rt.retained_stats().fallbacks,
            )
        };
        let text = |rt: &Runtime<State>, key: &str| {
            rt.elements()
                .into_iter()
                .find(|e| !e.exiting && e.key.as_deref() == Some(key))
                .and_then(|e| e.text)
        };
        for (viewport, scale) in [((1440.0, 900.0), 1.0), ((1120.0, 680.0), 1.25)] {
            let mut state = State::fixture();
            state.settings = Some(super::super::settings_state::fixture());
            state.hub = super::super::hub_fixture::fixture();
            state.navigate(Page::AiHub);
            let mut rt = Runtime::new(state, super::super::view, viewport, Env::new(true, scale));
            rt.add_font(
                include_bytes!("../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
            );
            let hub = |rt: &mut Runtime<State>, n: i32, active: bool| {
                rt.update_if(|s, tx| {
                    s.apply_rendered(
                        Update::NativeDownloadStatus {
                            summary: format!("Received {n}"),
                            percent: n,
                            active,
                            cancel_target: None,
                        },
                        tx,
                    )
                });
                rt.frame(0.016);
            };
            hub(&mut rt, 0, true);
            settle(&mut rt);
            let before = counters(&rt);
            for i in 1..=40 {
                for _ in 0..2 {
                    hub(&mut rt, i, true);
                    assert_eq!(text(&rt, "hub-transfer-percent"), Some(format!("{i}%")));
                    assert_eq!(counters(&rt), before);
                }
            }
            rt.update(|s, _| s.navigate(Page::Home));
            settle(&mut rt);
            let before = counters(&rt);
            for i in 41..=80 {
                for _ in 0..2 {
                    hub(&mut rt, i, true);
                    assert_eq!(counters(&rt), before);
                }
            }
            rt.update(|s, _| s.navigate(Page::AiHub));
            settle(&mut rt);
            assert_eq!(text(&rt, "hub-transfer-percent").as_deref(), Some("80%"));
            hub(&mut rt, 100, false);
            settle(&mut rt);
            assert!(!rt.state.hub.busy());
            assert!(rt.find("hub-transfer-bar").is_none());
            let ticket = uuid::Uuid::new_v4();
            rt.update(|s, _| {
                s.navigate(Page::Settings);
                s.select_settings_tab(super::super::settings_state::Tab::Section(
                    SettingsArea::Games,
                ));
                s.settings_ui.expanded.insert("game-beat", true);
                s.beat_ui.begin(ticket, true);
            });
            settle(&mut rt);
            let beat = |rt: &mut Runtime<State>, id, n| {
                rt.update_if(|s, tx| {
                    s.apply_rendered(
                        Update::BeatProgress(
                            id,
                            BatchSummary {
                                scanned: n,
                                cache_hits: n,
                                generated: 0,
                                failed: 0,
                            },
                        ),
                        tx,
                    )
                });
                rt.frame(0.016);
            };
            beat(&mut rt, ticket, 1);
            settle(&mut rt);
            let before = counters(&rt);
            for n in 2..=41 {
                for _ in 0..2 {
                    beat(&mut rt, ticket, n);
                    assert_eq!(
                        text(&rt, "beats-progress"),
                        Some(format!("{n} / {n} / 0 / 0"))
                    );
                    assert_eq!(counters(&rt), before);
                }
            }
            rt.update(|s, _| s.navigate(Page::Home));
            settle(&mut rt);
            let before = counters(&rt);
            for n in 42..=81 {
                for _ in 0..2 {
                    beat(&mut rt, ticket, n);
                    assert_eq!(counters(&rt), before);
                }
            }
            beat(&mut rt, uuid::Uuid::new_v4(), 999);
            assert_eq!(counters(&rt), before);
            rt.update(|s, _| s.navigate(Page::Settings));
            settle(&mut rt);
            assert_eq!(
                text(&rt, "beats-progress").as_deref(),
                Some("81 / 81 / 0 / 0")
            );
            rt.update_if(|s, tx| {
                s.apply_rendered(
                    Update::BeatFinished(
                        ticket,
                        Some(Ok(BatchSummary {
                            scanned: 81,
                            cache_hits: 81,
                            generated: 0,
                            failed: 0,
                        })),
                        Err("fixture cache status".into()),
                    ),
                    tx,
                )
            });
            settle(&mut rt);
            assert!(rt.state.beat_ui.ticket().is_none());
            assert!(rt.state.beat_ui.result().unwrap().is_ok());
            let before = counters(&rt);
            beat(&mut rt, ticket, 999);
            assert_eq!(counters(&rt), before);
            assert_eq!(
                text(&rt, "beats-progress").as_deref(),
                Some("81 / 81 / 0 / 0")
            );
            println!(
                "PROGRESS scale={scale} Hub 80 changed + 80 duplicates; DSP 80 changed + 80 duplicates; mounted and hidden batches 0 roots/splices/fallbacks; completion and late ticket verified"
            );
        }
    }

    #[test]
    fn rune_reactivity_routes_only_game_projection_dependencies() {
        use super::super::game_windows::Kind;
        use neuromita::{audio::monitor::MonitorSnapshot, presentation::ChatSelection};
        assert_eq!(
            Update::MicrophoneTestStatus(MonitorSnapshot::default())
                .rune_route()
                .map(|route| route.games),
            Some(GameRefresh::None)
        );
        assert_eq!(
            Update::SpeechPartial(None)
                .rune_route()
                .map(|route| route.games),
            Some(GameRefresh::None)
        );
        assert_eq!(
            Update::RuntimeStatus(RuntimeSnapshot::default())
                .rune_route()
                .map(|route| route.games),
            Some(GameRefresh::None)
        );
        assert_eq!(
            Update::Selection(ChatSelection {
                character: neuromita::character::CharacterId::Crazy,
                revision: 1
            })
            .rune_route()
            .map(|route| route.games),
            Some(GameRefresh::None)
        );
        assert_eq!(
            Update::GameLinkSessions(Some(1))
                .rune_route()
                .map(|route| route.games),
            Some(GameRefresh::Policy)
        );
        assert_eq!(
            Update::Connected("fixture".into())
                .rune_route()
                .map(|route| route.games),
            Some(GameRefresh::All)
        );
        assert_eq!(
            Update::Stopped.rune_route().map(|route| route.games),
            Some(GameRefresh::All)
        );
        assert_eq!(
            Update::Error("fixture".into())
                .rune_route()
                .map(|route| route.games),
            Some(GameRefresh::All)
        );
        assert_eq!(
            Update::ReleaseError("fixture".into())
                .rune_route()
                .map(|route| route.games),
            Some(GameRefresh::None)
        );
        assert_eq!(Update::MemorySaved(uuid::Uuid::new_v4()).rune_route(), None);
        use crate::desktop_common::contracts::game::{Completion, Observation, Scope};
        for kind in [Kind::Chess, Kind::SeaBattle] {
            let scope = Scope {
                kind,
                character: neuromita::character::CharacterId::Crazy,
                binding: uuid::Uuid::new_v4(),
            };
            let event = Update::Game(
                scope,
                Observation::Completed {
                    ticket: uuid::Uuid::new_v4(),
                    result: Completion::Failed {
                        error: "fixture".into(),
                        current: None,
                    },
                },
            );
            assert_eq!(
                event.rune_route().map(|route| route.games),
                Some(GameRefresh::Single(kind))
            );
        }
        assert_eq!(
            Update::GuidePersisted {
                request_id: 1,
                change: GuideChange::Language(Language::English)
            }
            .rune_route()
            .map(|route| route.games),
            Some(GameRefresh::All)
        );
    }

    #[test]
    fn rune_reactivity_game_receipts_do_not_rebuild_main_window() {
        use super::super::game_windows::{Kind, Windows};
        use crate::desktop_common::contracts::game::{Completion, Observation, Scope};
        use neuromita::{
            character::CharacterId, games::GamePosition, presentation::GameSnapshot,
            timeline::domain::BranchId,
        };
        use uuid::Uuid;
        let empty = || {
            Arc::new(GameSnapshot {
                position: GamePosition {
                    branch: BranchId(Uuid::new_v4()),
                    key: None,
                    next_generation: 0,
                    auto_reactions: false,
                },
                chess: None,
                sea_battle: None,
            })
        };
        let mut state = State::fixture();
        state.preview = false;
        state.connection = Connection::Connected("fixture".into());
        state.settings = Some(super::super::settings_state::fixture());
        let chess_scope = Scope {
            kind: Kind::Chess,
            character: CharacterId::Crazy,
            binding: Uuid::new_v4(),
        };
        let sea_scope = Scope {
            kind: Kind::SeaBattle,
            character: CharacterId::Crazy,
            binding: Uuid::new_v4(),
        };
        let chess_ticket = Uuid::new_v4();
        let sea_ticket = Uuid::new_v4();
        state.games_ui.opened(
            chess_scope,
            chess_ticket,
            crate::desktop_common::contracts::game::WatchOwner::default(),
        );
        state.games_ui.opened(
            sea_scope,
            sea_ticket,
            crate::desktop_common::contracts::game::WatchOwner::default(),
        );
        Windows::attach_fixture(&mut state);
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1440.0, 900.0),
            Env::new(true, 1.0),
        );
        rt.add_font(
            include_bytes!("../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
        );
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let baseline = rt.stats.rebuilds;
        let initial_sea = rt
            .state
            .game_windows
            .as_ref()
            .unwrap()
            .revision(Kind::SeaBattle);
        let initial_chess = rt
            .state
            .game_windows
            .as_ref()
            .unwrap()
            .revision(Kind::Chess);
        let mut chess_snapshot = empty();
        for n in 0..4 {
            let snapshot = empty();
            let observation = if n == 0 {
                Observation::Completed {
                    ticket: chess_ticket,
                    result: Completion::Failed {
                        error: "chess fixture".into(),
                        current: Some(snapshot.clone()),
                    },
                }
            } else {
                Observation::Snapshot(snapshot.clone())
            };
            chess_snapshot = snapshot;
            rt.update_if(move |s, tx| s.apply_rendered(Update::Game(chess_scope, observation), tx));
            rt.frame(0.016);
            assert_eq!(
                rt.state
                    .game_windows
                    .as_ref()
                    .unwrap()
                    .revision(Kind::Chess),
                initial_chess + n + 1
            );
            assert_eq!(
                rt.state
                    .game_windows
                    .as_ref()
                    .unwrap()
                    .revision(Kind::SeaBattle),
                initial_sea
            );
            assert_eq!(rt.stats.rebuilds, baseline);
        }
        let sea_snapshot = empty();
        let result = Completion::Applied {
            snapshot: sea_snapshot.clone(),
            warning: None,
        };
        rt.update_if(move |s, tx| {
            s.apply_rendered(
                Update::Game(
                    sea_scope,
                    Observation::Completed {
                        ticket: sea_ticket,
                        result,
                    },
                ),
                tx,
            )
        });
        rt.frame(0.016);
        let sea = rt
            .state
            .game_windows
            .as_ref()
            .unwrap()
            .revision(Kind::SeaBattle);
        assert_eq!(sea, initial_sea + 1);
        rt.update_if(|s, tx| {
            s.apply_rendered(
                Update::Game(sea_scope, Observation::Snapshot(sea_snapshot)),
                tx,
            )
        });
        let foreign = Scope {
            character: CharacterId::Kind,
            ..sea_scope
        };
        rt.update_if(|s, tx| {
            s.apply_rendered(
                Update::Game(
                    foreign,
                    Observation::Completed {
                        ticket: sea_ticket,
                        result: Completion::Failed {
                            error: "wrong character".into(),
                            current: None,
                        },
                    },
                ),
                tx,
            )
        });
        rt.frame(0.016);
        assert_eq!(
            rt.state
                .game_windows
                .as_ref()
                .unwrap()
                .revision(Kind::SeaBattle),
            sea
        );
        assert_eq!(
            rt.state
                .game_windows
                .as_ref()
                .unwrap()
                .revision(Kind::Chess),
            initial_chess + 4
        );
        assert_eq!(rt.stats.rebuilds, baseline);
        assert_eq!(
            rt.state.games_ui.chess().window().error(),
            Some("chess fixture")
        );
        assert_eq!(
            rt.state.games_ui.chess().window().snapshot(),
            Some(chess_snapshot.as_ref())
        );
        assert!(rt.state.games_ui.sea_battle().window().snapshot().is_some());
        println!(
            "game receipt routing: 7 observations (5 visible projection changes), main root rebuilds=0, independent revision deltas=4/1"
        );
    }

    #[test]
    fn rune_reactivity_online_settings_update_memo_dependencies() {
        use crate::desktop_common::contracts::AdministrationSnapshot;
        use neuromita::presentation::PresetsView;

        let mut rt = Runtime::new(
            State::fixture(),
            super::super::view,
            (1440.0, 900.0),
            Env::new(true, 1.0),
        );
        rt.add_font(
            include_bytes!("../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
        );
        rt.verify_memos(rune::memo::MemoVerifyMode::STRICT);
        let settle = |rt: &mut Runtime<State>| {
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
        };
        let publish = |rt: &mut Runtime<State>, settings: Arc<SettingsSnapshot>| {
            let update = Update::Administration(Box::new(AdministrationSnapshot {
                settings,
                presets: PresetsView {
                    assignments: Default::default(),
                    revision: 1,
                    records: vec![],
                    providers: vec![],
                    parameters: vec![],
                },
                prompt_sets: vec![],
            }));
            rt.update_if(|s, tx| s.apply_rendered(update, tx));
        };
        let shortcut = |rt: &Runtime<State>| {
            rt.elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some("language-shortcut"))
                .unwrap()
                .label
                .unwrap()
        };
        let mut settings = (*super::super::settings_state::fixture()).clone();
        settings.values.interface.language = Language::Russian;
        publish(&mut rt, Arc::new(settings.clone()));
        settle(&mut rt);
        assert!(shortcut(&rt).ends_with("RU"));
        settings.revision += 1;
        settings.values.speech.asr.send_delay_ms = 2500;
        publish(&mut rt, Arc::new(settings.clone()));
        settle(&mut rt);
        assert_eq!(
            rt.state
                .settings
                .as_ref()
                .unwrap()
                .values
                .speech
                .asr
                .send_delay_ms,
            2500
        );
        assert_eq!(
            rt.state
                .speech
                .number(super::super::features::speech::Number::Delay)
                .text,
            "2.5"
        );
        assert!(shortcut(&rt).ends_with("RU"));
        settings.revision += 1;
        settings.values.interface.language = Language::English;
        publish(&mut rt, Arc::new(settings));
        settle(&mut rt);
        assert!(shortcut(&rt).ends_with("EN"));
        tap(&mut rt, "language-shortcut");
        assert_eq!(rt.state.page, Page::Settings);
        assert!(shortcut(&rt).ends_with("EN"));
    }

    #[test]
    fn rune_reactivity_hidden_administration_preserves_latest_state_without_root_rebuilds() {
        use super::super::{
            features::speech::Number,
            game_windows::{Kind, Windows},
            settings_state::Tab,
        };
        use crate::desktop_common::contracts::AdministrationSnapshot;
        use neuromita::{
            presentation::PresetsView,
            settings::{PersistenceState, SettingsArea},
        };
        let mut state = State::fixture();
        state.preview = false;
        state.connection = Connection::Connected("fixture".into());
        Windows::attach_fixture(&mut state);
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1440.0, 900.0),
            Env::new(true, 1.0),
        );
        rt.add_font(
            include_bytes!("../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
        );
        let mut settings = (*super::super::settings_state::fixture()).clone();
        settings.values.interface.language = Language::Russian;
        let settle = |rt: &mut Runtime<State>| {
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
        };
        let publish = |rt: &mut Runtime<State>, settings: &SettingsSnapshot| {
            rt.update_if(|s, tx| {
                s.apply_rendered(
                    Update::Administration(Box::new(AdministrationSnapshot {
                        settings: Arc::new(settings.clone()),
                        presets: PresetsView {
                            assignments: Default::default(),
                            revision: 1,
                            records: vec![],
                            providers: vec![],
                            parameters: vec![],
                        },
                        prompt_sets: vec![],
                    })),
                    tx,
                )
            });
            rt.frame(0.016);
        };
        publish(&mut rt, &settings);
        settle(&mut rt);
        let initial_chess = rt
            .state
            .game_windows
            .as_ref()
            .unwrap()
            .revision(Kind::Chess);
        let initial_sea = rt
            .state
            .game_windows
            .as_ref()
            .unwrap()
            .revision(Kind::SeaBattle);
        for (i, page) in [
            Page::Home,
            Page::About,
            Page::Releases,
            Page::Gallery,
            Page::Logs,
            Page::Wiki,
            Page::AiHub,
        ]
        .into_iter()
        .enumerate()
        {
            rt.update_if(|s, _| {
                s.navigate(page);
                true
            });
            settle(&mut rt);
            let baseline = rt.stats.rebuilds;
            settings.revision += 1;
            settings.values.speech.asr.send_delay_ms = 2000 + i as u32 * 100;
            publish(&mut rt, &settings);
            assert_eq!(
                rt.stats.rebuilds, baseline,
                "{page:?} rebuilt for hidden settings"
            );
            assert_eq!(
                rt.state.speech.number(Number::Delay).text,
                Number::Delay.format(settings.values.speech.asr.send_delay_ms)
            );
            settings.persisted_revision = Some(settings.revision);
            settings.persistence = PersistenceState::Saved(settings.revision);
            publish(&mut rt, &settings);
            assert_eq!(
                rt.stats.rebuilds, baseline,
                "{page:?} rebuilt for hidden persistence receipt"
            );
        }
        assert_eq!(
            rt.state
                .game_windows
                .as_ref()
                .unwrap()
                .revision(Kind::Chess),
            initial_chess
        );
        assert_eq!(
            rt.state
                .game_windows
                .as_ref()
                .unwrap()
                .revision(Kind::SeaBattle),
            initial_sea
        );
        let baseline = rt.stats.rebuilds;
        settings.revision += 1;
        settings.values.minigames.chess = false;
        publish(&mut rt, &settings);
        assert_eq!(rt.stats.rebuilds, baseline);
        assert_eq!(
            rt.state
                .game_windows
                .as_ref()
                .unwrap()
                .revision(Kind::Chess),
            initial_chess + 1
        );
        assert_eq!(
            rt.state
                .game_windows
                .as_ref()
                .unwrap()
                .revision(Kind::SeaBattle),
            initial_sea
        );
        settings.revision += 1;
        settings.values.interface.language = Language::English;
        publish(&mut rt, &settings);
        settle(&mut rt);
        assert!(rt.stats.rebuilds > baseline);
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.key.as_deref() == Some("language-shortcut")
                    && e.label.as_deref().is_some_and(|l| l.ends_with("EN")))
        );
        rt.update_if(|s, _| {
            s.navigate(Page::Settings);
            s.select_settings_tab(Tab::Section(SettingsArea::Asr));
            true
        });
        settle(&mut rt);
        assert_eq!(rt.state.speech.number(Number::Delay).text, "2.6");
        let baseline = rt.stats.rebuilds;
        settings.revision += 1;
        settings.values.speech.asr.send_delay_ms = 3100;
        publish(&mut rt, &settings);
        settle(&mut rt);
        assert!(rt.stats.rebuilds > baseline);
        assert_eq!(rt.state.speech.number(Number::Delay).text, "3.1");
        println!(
            "hidden administration: 7 pages x (values + persistence) + single-game policy = 15 updates, 0 root rebuilds; locale and visible settings still invalidate"
        );
    }

    #[test]
    fn rune_reactivity_hidden_settings_navigation_does_not_cancel_gallery_folder() {
        use super::super::settings_state::Tab;
        use crate::desktop_common::contracts::AdministrationSnapshot;
        use neuromita::{presentation::PresetsView, settings::SettingsArea};
        let profile = Profile(
            std::env::temp_dir().join(format!("rune-folder-admin-{}", uuid::Uuid::new_v4())),
        );
        std::fs::create_dir_all(&profile.0).unwrap();
        let folder = profile.0.join("Gallery");
        let mut state = State::fixture();
        state.settings = Some(super::super::settings_state::fixture());
        state.select_settings_tab(Tab::Section(SettingsArea::Asr));
        state.navigate(Page::Gallery);
        state.gallery_ui.bind(folder.clone(), None);
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1120.0, 680.0),
            Env::new(true, 1.0),
        );
        rt.poll = Some(State::poll_resources);
        rt.update_if(|s, tx| {
            s.open_gallery_folder(tx);
            assert!(s.gallery_ui.folder.pending());
            let mut next = (*s.settings.as_ref().unwrap().as_ref()).clone();
            next.revision += 1;
            next.values
                .interface
                .visibility
                .set_visible(SettingsArea::Asr, false);
            let changed = s.apply_rendered(
                Update::Administration(Box::new(AdministrationSnapshot {
                    settings: Arc::new(next),
                    presets: PresetsView {
                        assignments: Default::default(),
                        revision: 1,
                        records: vec![],
                        providers: vec![],
                        parameters: vec![],
                    },
                    prompt_sets: vec![],
                })),
                tx,
            );
            assert!(!changed);
            assert_eq!(s.settings_ui.tab, Tab::General);
            true
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        while rt.state.gallery_ui.folder.pending() {
            rt.frame(0.016);
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        rt.frame(0.016);
        assert!(folder.is_dir());
        assert_eq!(
            rt.take_path_requests(),
            vec![rune::PathRequest {
                path: folder,
                action: rune::PathAction::Open
            }]
        );
    }

    #[test]
    fn rune_reactivity_persistence_acknowledgment_does_not_reset_unrelated_editors() {
        use super::super::features::telegram::Field;
        use crate::desktop_common::contracts::AdministrationSnapshot;
        use neuromita::{presentation::PresetsView, settings::PersistenceState};
        let mut s = State::fixture();
        let publish = |s: &mut State, snapshot: &SettingsSnapshot| {
            s.apply(Update::Administration(Box::new(AdministrationSnapshot {
                settings: Arc::new(snapshot.clone()),
                presets: PresetsView {
                    assignments: Default::default(),
                    revision: 1,
                    records: vec![],
                    providers: vec![],
                    parameters: vec![],
                },
                prompt_sets: vec![],
            })))
        };
        let mut snapshot = (*super::super::settings_state::fixture()).clone();
        assert!(publish(&mut s, &snapshot));
        s.telegram_ui
            .fixture_field_mut(Field::Interval)
            .replace_text("21");
        s.characters_ui
            .profile_fixture()
            .toggle_menu(super::super::characters_state::Choice::Prompt);
        let ticket = uuid::Uuid::new_v4();
        s.settings_ui.begin(ticket);
        snapshot.revision += 1;
        snapshot.values.interface.font_size = 18;
        snapshot.persistence = PersistenceState::Pending;
        assert!(publish(&mut s, &snapshot));
        assert!(s.settings_ui.pending.is_some());
        assert_eq!(
            s.characters_ui.profile().menu(),
            Some(super::super::characters_state::Choice::Prompt)
        );
        snapshot.persisted_revision = Some(snapshot.revision);
        snapshot.persistence = PersistenceState::Saved(snapshot.revision);
        assert!(publish(&mut s, &snapshot));
        assert!(s.settings_ui.pending.is_some());
        assert!(s.apply(Update::SettingsReceipt(ticket, Ok(snapshot.revision))));
        assert!(s.settings_ui.pending.is_none());
        assert_eq!(s.telegram_ui.field(Field::Interval).text, "21");
        assert_eq!(
            s.characters_ui.profile().menu(),
            Some(super::super::characters_state::Choice::Prompt)
        );
        assert!(!publish(&mut s, &snapshot));
    }

    #[test]
    fn rune_reactivity_game_policy_only_observes_actual_window_dependencies() {
        use super::super::game_windows::WindowPolicy;
        let mut s = State::fixture();
        s.preview = false;
        s.connection = Connection::Connected("fixture".into());
        s.settings = Some(super::super::settings_state::fixture());
        let before = WindowPolicy::from_state(&s);
        Arc::make_mut(s.settings.as_mut().unwrap())
            .values
            .speech
            .asr
            .send_delay_ms = 2500;
        assert!(before == WindowPolicy::from_state(&s));
        Arc::make_mut(s.settings.as_mut().unwrap())
            .values
            .minigames
            .chess = false;
        assert!(before != WindowPolicy::from_state(&s));
    }

    #[test]
    fn rune_reactivity_external_settings_reach_the_presenter_without_erasing_other_drafts() {
        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        use super::super::{
            features::speech::Number, features::telegram::Field, settings_state::Tab,
        };
        use neuromita::settings::{InterfaceSettings, SettingsApi, SettingsArea, SpeechSettings};
        let profile = Profile(
            std::env::temp_dir().join(format!("rune-external-settings-{}", uuid::Uuid::new_v4())),
        );
        let (mut rt, rx) = open(&profile);
        wait_for(&mut rt, &rx, |s| {
            s.settings
                .as_ref()
                .is_some_and(|v| v.persisted_revision.is_some_and(|r| r >= v.revision))
        });
        rt.update_if(|s, _| {
            s.select_settings_tab(Tab::Section(SettingsArea::Asr));
            s.speech.number_mut(Number::Silence).replace_text("0.77");
            s.telegram_ui
                .fixture_field_mut(Field::Interval)
                .replace_text("17");
            s.telegram_ui
                .fixture_field_mut(Field::Service)
                .replace_text("local draft");
            true
        });
        let old = SettingsApi::snapshot::<SpeechSettings>().unwrap();
        let delay = if old.value.asr.send_delay_ms == 2500 {
            3500
        } else {
            2500
        };
        let wait = if old.value.tts.telegram_wait_seconds == 31 {
            32
        } else {
            31
        };
        let changed = SettingsApi::edit::<SpeechSettings>(|s| {
            s.asr.send_delay_ms = delay;
            s.tts.telegram_wait_seconds = wait;
        })
        .unwrap();
        wait_for(&mut rt, &rx, |s| {
            s.settings.as_ref().is_some_and(|v| {
                v.revision >= changed.revision
                    && v.persisted_revision.is_some_and(|r| r >= changed.revision)
            })
        });
        assert_eq!(
            rt.state.speech.number(Number::Delay).text,
            Number::Delay.format(delay)
        );
        assert_eq!(rt.state.speech.number(Number::Silence).text, "0.77");
        assert_eq!(
            rt.state.telegram_ui.field(Field::Wait).text,
            wait.to_string()
        );
        assert_eq!(rt.state.telegram_ui.field(Field::Interval).text, "17");
        assert_eq!(
            rt.state.telegram_ui.field(Field::Service).text,
            "local draft"
        );
        let changed = SettingsApi::edit::<InterfaceSettings>(|s| {
            s.language = Language::English;
            s.visibility.set_visible(SettingsArea::Asr, false);
        })
        .unwrap();
        wait_for(&mut rt, &rx, |s| {
            s.settings
                .as_ref()
                .is_some_and(|v| v.revision >= changed.revision)
        });
        assert_eq!(rt.state.locale.as_str(), "en");
        assert_eq!(rt.state.settings_ui.tab, Tab::General);
        assert!(rt.find("settings-tab-asr").is_none());
        assert_eq!(rt.state.telegram_ui.field(Field::Interval).text, "17");
    }

    #[test]
    fn rune_reactivity_partial_review_reflows_without_root_rebuilds() {
        use neuromita::audio::{controller::SpeechSessionPhase, transcript_bridge::RoutedPartial};
        let mut state = State::fixture();
        let mut settings = super::super::settings_state::fixture();
        Arc::make_mut(&mut settings)
            .values
            .speech
            .asr
            .confirm_streamed_text = true;
        state.settings = Some(settings);
        let selection = ChatSelection {
            character: neuromita::character::CharacterId::Crazy,
            revision: 1,
        };
        state.selection = Some(selection);
        state
            .speech
            .observe_session(neuromita::audio::controller::SpeechSessionObservation {
                snapshot: neuromita::audio::controller::SpeechSessionSnapshot {
                    phase: SpeechSessionPhase::Listening,
                    ..Default::default()
                },
                ..Default::default()
            });
        state.navigate(Page::Sandbox);
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1120.0, 680.0),
            Env::new(true, 1.0),
        );
        rt.add_font(
            include_bytes!("../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
        );
        let ticket = uuid::Uuid::new_v4();
        let publish = |rt: &mut Runtime<State>, text: &str| {
            let partial = RoutedPartial {
                ticket,
                character: selection.character,
                selection_revision: selection.revision,
                text: text.into(),
            };
            rt.update_if(|s, tx| s.apply_rendered(Update::SpeechPartial(Some(partial)), tx));
            for _ in 0..3 {
                rt.frame(0.016);
            }
        };
        publish(&mut rt, "Hello");
        rt.settle_all();
        rt.frame(0.016);
        let baseline = rt.stats.rebuilds;
        let initial_height = rt.presented("sandbox-asr-partial").unwrap().0[3];
        let long = "Long wrapped speech transcript. ".repeat(12);
        for text in ["Hello Mita", long.as_str(), "Done"] {
            publish(&mut rt, text);
            let shown = rt
                .elements()
                .into_iter()
                .find(|e| !e.exiting && e.key.as_deref() == Some("sandbox-asr-partial-text"))
                .and_then(|e| e.text);
            assert_eq!(shown.as_deref(), Some(text.trim()));
            assert_eq!(rt.stats.rebuilds, baseline, "partial review rebuilt root");
            if text == long {
                assert!(rt.presented("sandbox-asr-partial").unwrap().0[3] > initial_height);
            }
        }
        rt.update_if(|s, tx| {
            s.apply_rendered(
                Update::SpeechPartial(Some(RoutedPartial {
                    ticket,
                    character: selection.character,
                    selection_revision: selection.revision + 1,
                    text: "stale".into(),
                })),
                tx,
            )
        });
        rt.frame(0.016);
        assert_eq!(rt.state.live_speech_partial(), Some("Done"));
        assert_eq!(rt.stats.rebuilds, baseline);
        rt.update_if(|s, tx| s.apply_rendered(Update::SpeechPartial(None), tx));
        rt.settle_all();
        rt.frame(0.016);
        assert!(rt.find("sandbox-asr-partial").is_none());
        println!("partial review: 3 live updates, no root rebuild, wrapping grew the strip");
    }

    #[test]
    fn rune_reactivity_headless_switch_keeps_visual_size_and_disabled_activation() {
        #[derive(Default)]
        struct Model {
            enabled: bool,
            on: bool,
            count: u32,
        }
        let mut rt = Runtime::new(
            Model {
                enabled: true,
                ..Default::default()
            },
            |s, _| {
                rune::el()
                    .center()
                    .child(super::super::settings_kit::switch_for(
                        "toggle",
                        "Toggle".into(),
                        s.on,
                        s.enabled,
                        |s: &mut Model| {
                            s.on = !s.on;
                            s.count += 1;
                        },
                    ))
            },
            (160.0, 100.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.016);
        let rect = rt.presented("toggle").unwrap().0;
        assert_eq!([rect[2], rect[3]], [42.0, 22.0]);
        let toggle = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("toggle"))
            .unwrap();
        assert_eq!(toggle.role, "switch");
        assert_eq!(toggle.label.as_deref(), Some("Toggle"));
        let (x, y) = rt.find("toggle").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.016);
        assert_eq!(rt.state.count, 1);
        rt.update(|_, tx| tx.focus("toggle", true));
        rt.frame(0.016);
        rt.key(rune::KeyEvent {
            key: rune::Key::Text(" ".into()),
            mods: Default::default(),
        });
        rt.frame(0.016);
        assert_eq!(rt.state.count, 2);
        rt.update(|s, _| s.enabled = false);
        rt.frame(0.016);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.016);
        assert_eq!(rt.state.count, 2);
        assert!(
            !rt.elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some("toggle"))
                .unwrap()
                .focusable
        );
    }

    #[test]
    fn rune_reactivity_headless_checkbox_keeps_visual_size_and_disabled_activation() {
        struct Model {
            enabled: bool,
            checked: bool,
            count: u32,
        }
        let mut rt = Runtime::new(
            Model {
                enabled: true,
                checked: false,
                count: 0,
            },
            |s, _| {
                rune::el()
                    .center()
                    .child(super::super::settings_kit::checkbox_for(
                        "check",
                        "Check".into(),
                        s.checked,
                        s.enabled,
                        |s: &mut Model| {
                            s.checked = !s.checked;
                            s.count += 1;
                        },
                    ))
            },
            (160.0, 100.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.016);
        let rect = rt.presented("check").unwrap().0;
        assert_eq!([rect[2], rect[3]], [20.0, 20.0]);
        let check = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("check"))
            .unwrap();
        assert_eq!(check.role, "checkbox");
        assert_eq!(check.label.as_deref(), Some("Check"));
        let (x, y) = rt.find("check").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.016);
        assert!(rt.state.checked);
        rt.update(|_, tx| tx.focus("check", true));
        rt.frame(0.016);
        rt.key(rune::KeyEvent {
            key: rune::Key::Text(" ".into()),
            mods: Default::default(),
        });
        rt.frame(0.016);
        assert!(!rt.state.checked);
        assert!(rt.accessibility_action("check", rune::rune_a11y::Action::Click, None));
        rt.frame(0.016);
        assert!(rt.state.checked);
        assert_eq!(rt.state.count, 3);
        rt.update(|s, _| s.enabled = false);
        rt.frame(0.016);
        assert!(!rt.accessibility_action("check", rune::rune_a11y::Action::Click, None));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.016);
        assert_eq!(rt.state.count, 3);
        assert!(
            !rt.elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some("check"))
                .unwrap()
                .focusable
        );
    }

    #[test]
    fn rune_reactivity_shared_native_button_factories_preserve_geometry_and_activation() {
        use super::super::{components as cmp, settings_kit as sk};
        struct Model {
            enabled: bool,
            counts: [u32; 5],
        }
        for dpi in [1.0, 1.25] {
            let mut rt = Runtime::new(
                Model {
                    enabled: true,
                    counts: [0; 5],
                },
                |s, _| {
                    rune::col()
                        .w_full()
                        .gap(4.0)
                        .child(
                            cmp::action("action", "Action", |visual| {
                                visual.child(rune::el().size(16.0, 16.0))
                            })
                            .disabled(!s.enabled)
                            .on_press(|s: &mut Model| s.counts[0] += 1)
                            .build(),
                        )
                        .child(
                            cmp::button("button", "Button".into(), std::convert::identity)
                                .disabled(!s.enabled)
                                .on_press(|s: &mut Model| s.counts[1] += 1)
                                .build(),
                        )
                        .child(
                            cmp::primary("primary", "Primary".into(), |visual| visual.w(128.0))
                                .disabled(!s.enabled)
                                .on_press(|s: &mut Model| s.counts[2] += 1)
                                .build(),
                        )
                        .child(
                            sk::button(
                                "settings",
                                "Settings".into(),
                                None,
                                false,
                                std::convert::identity,
                            )
                            .disabled(!s.enabled)
                            .on_press(|s: &mut Model| s.counts[3] += 1)
                            .build(),
                        )
                        .child(
                            sk::button_enabled(
                                "enabled",
                                "Enabled".into(),
                                None,
                                true,
                                s.enabled,
                                |visual| visual.w(128.0),
                            )
                            .on_press(|s: &mut Model| s.counts[4] += 1)
                            .build(),
                        )
                },
                (320.0, 320.0),
                Env::new(true, dpi),
            );
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
            for (i, (key, title, height)) in [
                ("action", "Action", 40.0),
                ("button", "Button", 40.0),
                ("primary", "Primary", 40.0),
                ("settings", "Settings", 38.0),
                ("enabled", "Enabled", 38.0),
            ]
            .into_iter()
            .enumerate()
            {
                let element = rt
                    .elements()
                    .into_iter()
                    .find(|e| e.key.as_deref() == Some(key))
                    .unwrap();
                assert_eq!(element.role, "button");
                assert_eq!(element.label.as_deref(), Some(title));
                assert!(element.focusable);
                assert!((rt.presented(key).unwrap().0[3] - height).abs() < 0.01);
                let (x, y) = rt.find(key).unwrap();
                rt.pointer_down(x, y);
                rt.pointer_up(x, y);
                rt.frame(0.016);
                assert_eq!(rt.state.counts[i], 1, "pointer {key}");
                rt.update(|_, tx| tx.focus(key, true));
                rt.frame(0.016);
                for key_event in [rune::Key::Text(" ".into()), rune::Key::Enter] {
                    rt.key(rune::KeyEvent {
                        key: key_event,
                        mods: Default::default(),
                    });
                    rt.frame(0.016);
                }
                assert_eq!(rt.state.counts[i], 3, "keyboard {key}");
                assert!(rt.accessibility_action(key, rune::rune_a11y::Action::Click, None));
                rt.frame(0.016);
                assert_eq!(rt.state.counts[i], 4, "a11y {key}");
            }
            rt.update(|s, _| s.enabled = false);
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
            for key in ["action", "button", "primary", "settings", "enabled"] {
                assert!(
                    !rt.elements()
                        .into_iter()
                        .find(|e| e.key.as_deref() == Some(key))
                        .unwrap()
                        .focusable
                );
                let (x, y) = rt.find(key).unwrap();
                rt.pointer_down(x, y);
                rt.pointer_up(x, y);
                rt.frame(0.016);
                assert!(!rt.accessibility_action(key, rune::rune_a11y::Action::Click, None));
            }
            assert_eq!(rt.state.counts, [4; 5]);
        }
    }

    #[test]
    fn rune_reactivity_secret_field_keeps_native_protection_and_form_geometry() {
        use super::super::settings_kit::{SecretFieldGeometry, secret_line};
        use rune::{Key, KeyEvent, Mods, SecretInput};
        struct Model {
            enabled: bool,
            input: Option<SecretInput>,
            geometry: SecretFieldGeometry,
        }
        const VALUE: &str = "fixture-secret-value";
        for (geometry, height) in [
            (SecretFieldGeometry::Api, 40.0),
            (SecretFieldGeometry::Voice, 38.0),
        ] {
            let mut rt = Runtime::new(
                Model {
                    enabled: true,
                    input: Some(SecretInput::empty()),
                    geometry,
                },
                |s, _| {
                    let mut root = rune::col().w_full();
                    if let Some(input) = &s.input {
                        root = root.child(secret_line(
                            input,
                            "secret-form",
                            "Secret credential",
                            "Enter key".into(),
                            s.enabled,
                            s.geometry,
                            |s: &mut Model| s.input.as_mut(),
                        ));
                    }
                    root
                },
                (320.0, 100.0),
                Env::new(true, 1.0),
            );
            rt.frame(0.016);
            let field = rt.presented("secret-form").unwrap().0;
            assert_eq!(field[3], height);
            let key = "secret-form/value/input";
            let (x, y) = rt.find(key).unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.016);
            assert!(rt.has_secure_focus());
            let initial = rt.state.input.as_ref().unwrap().revision();
            rt.paste(VALUE);
            rt.frame(0.016);
            assert!(
                rt.state
                    .input
                    .as_ref()
                    .unwrap()
                    .expose_secret(|text| text == VALUE)
            );
            assert!(rt.state.input.as_ref().unwrap().revision() > initial);
            let board = rune::clipboard::memory();
            board.set_text("sentinel");
            rt.use_clipboard(&board);
            for reveal in [false, true] {
                rt.update(|s, _| s.input.as_mut().unwrap().set_revealed(reveal));
                rt.frame(0.016);
                rt.settle_all();
                rt.frame(0.016);
                assert!(rt.has_secure_focus());
                assert!(!rt.a11y_json().contains(VALUE));
                assert!(!format!("{:?}", rt.elements()).contains(VALUE));
                let mods = Mods {
                    cmd: true,
                    ctrl: true,
                    ..Default::default()
                };
                for command in ['a', 'c', 'x', 'z'] {
                    rt.key(KeyEvent {
                        key: Key::Command(command),
                        mods,
                    });
                    rt.frame(0.016);
                }
                rt.ime(rune::Ime::Commit("ignored".into()));
                rt.frame(0.016);
                assert!(
                    rt.state
                        .input
                        .as_ref()
                        .unwrap()
                        .expose_secret(|text| text == VALUE)
                );
                assert_eq!(
                    board.text().as_deref().map(|text| text.as_str()),
                    Some("sentinel")
                );
            }
            rt.update(|s, _| s.enabled = false);
            rt.frame(0.016);
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.016);
            rt.paste("rejected");
            rt.frame(0.016);
            assert!(
                rt.state
                    .input
                    .as_ref()
                    .unwrap()
                    .expose_secret(|text| text == VALUE)
            );
            rt.update(|s, _| s.input = None);
            rt.frame(0.016);
            assert!(!rt.a11y_json().contains(VALUE));
        }
    }

    #[test]
    fn presenter_wiring_translation_directory_matches_actual_loader_and_opener() {
        use neuromita::launcher::{LauncherError, LocationOpener};
        use std::{
            path::{Path, PathBuf},
            sync::Mutex,
        };

        struct RecordedOpen {
            paths: Mutex<Vec<PathBuf>>,
            fail: bool,
        }

        impl LocationOpener for RecordedOpen {
            fn open(&self, folder: &Path) -> Result<(), LauncherError> {
                self.paths.lock().unwrap().push(folder.to_owned());
                if self.fail {
                    return Err(LauncherError::OpenLocation {
                        path: folder.to_owned(),
                        message: "synthetic opener failure".into(),
                    });
                }
                Ok(())
            }
        }

        let profile =
            Profile(std::env::temp_dir().join(format!("neuromita-lang-{}", uuid::Uuid::new_v4())));
        let base_args = vec![
            "--data-dir".to_string(),
            profile.0.to_string_lossy().into_owned(),
            "--unity-dir".to_string(),
            profile.0.join("game").to_string_lossy().into_owned(),
        ];
        let options = Options::parse(base_args.clone()).unwrap();
        let directory = options.translations_dir.unwrap();
        assert_eq!(directory, profile.0.join("translations"));
        assert!(
            !directory.exists(),
            "must not create a folder until the user opens it"
        );
        assert!(
            Options::parse(vec!["--ui-preview".into()])
                .unwrap()
                .translations_dir
                .is_none()
        );

        let opener = Arc::new(RecordedOpen {
            paths: Default::default(),
            fail: false,
        });
        let mut state = State::fixture();
        state.catalog = options.catalog;
        state.translations.directory = Some(directory.clone());
        state.translations.set_test_opener(opener.clone());
        state.navigate(Page::Settings);
        state.select_settings_tab(super::super::settings_state::Tab::Section(
            neuromita::settings::SettingsArea::Language,
        ));
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1400.0, 900.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        tap(&mut rt, "settings-section-translations");
        let retired = rt
            .state
            .translations_read()
            .binding
            .expect("open translations section");
        tap(&mut rt, "settings-section-translations");
        tap(&mut rt, "settings-section-translations");
        rt.update(|s, _| s.open_translations_folder_at(&retired));
        assert!(opener.paths.lock().unwrap().is_empty());
        assert!(!directory.exists());
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        tap(&mut rt, "settings-language-folder");
        assert!(directory.is_dir());
        assert_eq!(
            *opener.paths.lock().unwrap(),
            std::slice::from_ref(&directory)
        );
        assert!(rt.find("settings-language-folder-error").is_none());
        assert!(
            rt.take_path_requests().is_empty(),
            "test opener must not launch anything"
        );

        std::fs::write(
            directory.join("zz.json"),
            r#"{"_name":"Synthetic language"}"#,
        )
        .unwrap();
        let opts = Options::parse(base_args.clone()).unwrap();
        assert!(opts.catalog.contains_locale(&LocaleId::new("zz").unwrap()));

        std::fs::write(directory.join("zz.json"), b"broken json").unwrap();
        let fallback = Options::parse(base_args.clone()).unwrap();
        assert!(fallback.translations_error.is_some());
        assert!(
            !fallback
                .catalog
                .contains_locale(&LocaleId::new("zz").unwrap())
        );
        assert!(
            Options::parse(
                base_args
                    .clone()
                    .into_iter()
                    .chain([
                        "--translations-dir".into(),
                        directory.to_string_lossy().into_owned()
                    ])
                    .collect()
            )
            .is_err(),
            "explicit invalid overrides keep their existing strict behavior"
        );

        let other = profile.0.join("override");
        std::fs::create_dir(&other).unwrap();
        std::fs::write(other.join("xx.json"), r#"{"_name":"Override language"}"#).unwrap();
        let opts = Options::parse(
            base_args
                .into_iter()
                .chain([
                    "--translations-dir".into(),
                    other.to_string_lossy().into_owned(),
                ])
                .collect(),
        )
        .unwrap();
        assert_eq!(opts.translations_dir, Some(other.clone()));
        assert!(opts.catalog.contains_locale(&LocaleId::new("xx").unwrap()));
        assert!(
            !opts.catalog.contains_locale(&LocaleId::new("zz").unwrap()),
            "explicit override must replace the default"
        );
        let failure = Arc::new(RecordedOpen {
            paths: Default::default(),
            fail: true,
        });
        rt.update(|s, _| {
            s.translations.directory = Some(other.clone());
            s.translations.set_test_opener(failure.clone());
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        tap(&mut rt, "settings-language-folder");
        assert_eq!(*failure.paths.lock().unwrap(), [other]);
        let error = rt.state.translations_read().error.unwrap().to_string();
        assert!(error.ends_with("synthetic opener failure"), "{error}");
        rt.update_if(|_, tx| {
            tx.scroll_into_view("settings-language-folder-error");
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert!(rt.find("settings-language-folder-error").is_some());
        let tree = rt.accessibility_tree();
        let alert = tree
            .nodes
            .iter()
            .find(|(_, node)| node.author_id() == Some("settings-language-folder-error"))
            .expect("folder error must be accessible");
        assert!(alert.1.label().is_some_and(|text| text.ends_with(&error)));
    }

    #[test]
    fn presenter_wiring_wiki_routes_real_cards_and_validates_bundled_links() {
        use super::super::{settings_state::Tab, wiki_state::WikiIntent};
        use neuromita::settings::SettingsArea;
        let mut state = State::fixture();
        state.locale = LocaleId::english();
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1400.0, 900.0),
            Env::new(true, 1.0),
        );
        let settle = |rt: &mut Runtime<State>| {
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
        };
        settle(&mut rt);
        tap(&mut rt, "nav-wiki");
        assert_eq!(rt.state.page, Page::Wiki);
        assert!(rt.find("wiki-document-index.md").is_some());
        tap(&mut rt, "wiki-card-0");
        assert!(rt.find("wiki-document-getting-started.md").is_some());
        rt.update(|s, tx| {
            s.wiki_intent(
                s.wiki_read().unwrap().binding,
                WikiIntent::Open(
                    "./memory-data-ai-hub-and-debugging.md#ai-hub-and-local-components",
                ),
                tx,
            )
        });
        settle(&mut rt);
        assert!(
            rt.find("wiki-document-memory-data-ai-hub-and-debugging.md")
                .is_some()
        );
        let target = rt
            .presented("wiki-anchor-ai-hub-and-local-components")
            .unwrap()
            .0;
        let scroll = rt.presented("wiki-scroll").unwrap().0;
        assert!(
            target[1] >= scroll[1] - 1.0 && target[1] + target[3] <= scroll[1] + scroll[3] + 1.0,
            "anchor not scrolled into view: {target:?} in {scroll:?}"
        );
        rt.update(|s, tx| {
            s.wiki_intent(
                s.wiki_read().unwrap().binding,
                WikiIntent::Open("file:///synthetic"),
                tx,
            )
        });
        settle(&mut rt);
        assert!(rt.find("wiki-link-error").is_some());
        assert!(rt.take_path_requests().is_empty());
        assert!(rt.take_url_requests().is_empty());
        tap(&mut rt, "wiki-back");
        assert!(rt.find("wiki-document-getting-started.md").is_some());
        tap(&mut rt, "wiki-forward");
        assert_eq!(rt.state.wiki_ui.anchor(), Some("hub"));
        let target = rt
            .presented("wiki-anchor-ai-hub-and-local-components")
            .unwrap()
            .0;
        let scroll = rt.presented("wiki-scroll").unwrap().0;
        assert!(
            target[1] >= scroll[1] - 1.0 && target[1] + target[3] <= scroll[1] + scroll[3] + 1.0
        );
        let stale = rt.state.wiki_read().unwrap().binding;
        tap(&mut rt, "wiki-language-ru");
        assert!(rt.state.wiki_read().unwrap().russian);
        assert_eq!(rt.state.locale, LocaleId::english());
        settle(&mut rt);
        let target = rt
            .presented("wiki-anchor-ai-hub-и-локальные-компоненты")
            .unwrap()
            .0;
        let scroll = rt.presented("wiki-scroll").unwrap().0;
        assert!(
            target[1] >= scroll[1] - 1.0 && target[1] + target[3] <= scroll[1] + scroll[3] + 1.0,
            "localized anchor not scrolled into view"
        );
        rt.update(|s, tx| s.wiki_intent(stale, WikiIntent::Back, tx));
        assert_eq!(rt.state.wiki_ui.anchor(), Some("hub"));
        tap(&mut rt, "wiki-language-en");
        assert!(!rt.state.wiki_read().unwrap().russian);
        tap(&mut rt, "wiki-back");
        tap(&mut rt, "wiki-back");
        assert!(rt.find("wiki-document-index.md").is_some());
        tap(&mut rt, "wiki-card-4");
        assert_eq!(rt.state.page, Page::Settings);
        assert_eq!(rt.state.settings_ui.tab, Tab::Section(SettingsArea::Models));
        assert_eq!(rt.state.settings_ui.expanded.get("models-rag"), Some(&true));
        tap(&mut rt, "settings-wiki");
        rt.update(|s, tx| {
            s.wiki_intent(
                s.wiki_read().unwrap().binding,
                WikiIntent::Open("https://example.invalid/local-recorder"),
                tx,
            )
        });
        settle(&mut rt);
        assert_eq!(
            rt.take_url_requests(),
            ["https://example.invalid/local-recorder"]
        );
    }

    #[test]
    fn rune_eula_decline_exits_without_consent_or_services() {
        let profile =
            Profile(std::env::temp_dir().join(format!("rune-decline-{}", uuid::Uuid::new_v4())));
        std::fs::create_dir(&profile.0).unwrap();
        let mut state = State::fixture();
        state.preview = false;
        state.onboarding = onboarding::startup_state(&profile.0).unwrap();
        assert!(state.onboarding.requires_consent);
        state.config = Some(LiveConfig {
            data: profile.0.clone(),
            launcher: neuromita::launcher::LauncherConfig::new(&profile.0),
            model: None,
        });
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1120.0, 680.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let (x, y) = rt.find("decline-eula").expect("visible decline");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.016);
        assert_eq!(rt.take_shell_request(), Some(rune::Shell::Quit));
        assert!(rt.state.runtime.is_none());
        assert!(rt.state.launcher_owner.is_none());
        assert!(
            onboarding::startup_state(&profile.0)
                .unwrap()
                .requires_consent
        );
    }

    #[test]
    fn home_launch_panel_geometry_and_focus() {
        let mut state = State::fixture();
        state.preview = false;
        let mut releases = (**state.release_ui.snapshot()).clone();
        releases.records = (0..3)
            .map(|i| neuromita::releases::ReleaseRecord {
                id: i.to_string(),
                title: format!("NeuroMita {i}.0"),
                date: "25.10.2026".to_owned(),
                summary: String::new(),
                details: String::new(),
                url: String::new(),
                prerelease: false,
            })
            .collect();
        state.release_ui.observe(std::sync::Arc::new(releases));
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1560.0, 920.0),
            Env::new(true, 1.0),
        );
        let rect = |rt: &Runtime<State>, key: &str| {
            rt.presented(key)
                .unwrap_or_else(|| panic!("missing {key}"))
                .0
        };
        let settle = |rt: &mut Runtime<State>| {
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
        };
        let tick = |rt: &mut Runtime<State>| {
            rt.frame(0.016);
            rt.update_if(|s, tx| super::super::poll(s, tx.clock(), tx));
            rt.frame(0.0);
        };
        let trigger = |rt: &mut Runtime<State>| {
            let (x, y) = rt.find("play-more").unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
        };
        settle(&mut rt);
        let mut shots = Screenshots::new();
        for (w, h, qt_width) in [
            (1120.0, 680.0, 280.0),
            (1560.0, 920.0, 357.0),
            (2560.0, 1440.0, 643.0),
        ] {
            rt.set_viewport((w, h), 1.0);
            settle(&mut rt);
            let cards = rect(&rt, "home-status-cards");
            let play = rect(&rt, "play-controls");
            let releases = rect(&rt, "releases-card");
            let link = rect(&rt, "open-releases");
            eprintln!("releases action {link:?}");
            assert_eq!(link[3], 26.0);
            assert!((38.0..70.0).contains(&link[2]));
            assert!((releases[0] + releases[2] - link[0] - link[2] - 16.0).abs() <= 0.6);
            assert!((link[1] - releases[1] - 8.5).abs() <= 0.6);
            let art = rect(&rt, "hero-art");
            eprintln!(
                "Rune {w}x{h}: releases={releases:?} cards={cards:?} play={play:?} art={art:?}"
            );
            assert!((releases[2] - qt_width).abs() <= 1.0);
            assert!((releases[3] - 127.0).abs() <= 4.0);
            assert!((play[1] + play[3] - (h - 32.0)).abs() <= 1.0);
            assert!((art[2] - (w - 223.0)).abs() <= 1.0 && (art[3] - h).abs() <= 1.0);
            assert!(rt.find("home-launcher-status").is_none());
            shots.capture_current(&mut rt, &format!("home-closed-{w}x{h}"), w as u32, h as u32);
            let check = |rt: &Runtime<State>| {
                let current = rect(rt, "home-status-cards");
                let clip = rect(rt, "play-menu-reveal");
                assert!((current[1] + current[3] - clip[1]).abs() <= 0.5);
                assert!((clip[1] + clip[3] - (play[1] - 10.0)).abs() <= 0.5);
                assert_eq!(rect(rt, "play-controls"), play);
                if let Some((menu, _)) = rt.presented("play-menu") {
                    let visible_bottom = (menu[1] + menu[3]).min(clip[1] + clip[3]);
                    assert!(
                        menu[1] >= current[1] + current[3] - 0.5 && visible_bottom <= play[1] - 9.5
                    );
                }
                (current[1], clip[3])
            };
            trigger(&mut rt);
            let mut last = (cards[1], 0.0);
            let mut partial = false;
            for step in 0..18 {
                tick(&mut rt);
                let current = check(&rt);
                assert!(
                    current.0 <= last.0 + 0.05 && current.0 >= cards[1] - 156.5,
                    "opening {last:?}->{current:?}"
                );
                if current.1 > 0.0 && current.1 < 155.0 {
                    partial = true;
                    assert_eq!(rt.presented_focus_key(), Some("play-more"));
                }
                if step == 5 {
                    eprintln!("opening frame 6: y={}, reveal={}", current.0, current.1);
                    shots.capture_current(
                        &mut rt,
                        &format!("home-animating-{w}x{h}"),
                        w as u32,
                        h as u32,
                    );
                }
                last = current;
            }
            assert!(partial && (last.1 - 156.0).abs() <= 0.5);
            assert_eq!(rt.presented_focus_key(), Some("menu-settings"));
            shots.capture_current(&mut rt, &format!("home-open-{w}x{h}"), w as u32, h as u32);
            rt.key(rune::KeyEvent {
                key: rune::Key::Escape,
                mods: Default::default(),
            });
            for _ in 0..18 {
                tick(&mut rt);
                let current = check(&rt);
                assert!(
                    current.0 >= last.0 - 0.05 && current.0 <= cards[1] + 0.5,
                    "closing {last:?}->{current:?}"
                );
                last = current;
            }
            assert_eq!(rect(&rt, "home-status-cards"), cards);
            assert!(rt.find("play-menu").is_none());
            assert_eq!(rt.presented_focus_key(), Some("play-more"));
            trigger(&mut rt);
            for _ in 0..6 {
                tick(&mut rt);
            }
            let at_reverse = check(&rt);
            assert!(at_reverse.1 > 0.0 && at_reverse.1 < 156.0);
            trigger(&mut rt);
            let mut previous = at_reverse;
            let mut reversed = false;
            for _ in 0..18 {
                tick(&mut rt);
                let current = check(&rt);
                assert!(
                    current.1 <= previous.1 + 0.5,
                    "reversal jumped open: {at_reverse:?} {previous:?}->{current:?} {:?}",
                    rt.state.play_menu
                );
                reversed |= current.1 > 0.0 && current.1 < at_reverse.1 - 0.5;
                previous = current;
            }
            assert!(reversed);
            assert_eq!(rect(&rt, "home-status-cards"), cards);
        }
        rt.update(|s, _| {
            let mut releases = (**s.release_ui.snapshot()).clone();
            releases.records = releases.records[..1].to_owned().into();
            s.release_ui.observe(std::sync::Arc::new(releases));
            s.notice = Some(super::super::strings::home_busy());
        });
        settle(&mut rt);
        assert!((rect(&rt, "releases-card")[3] - 77.0).abs() <= 1.0);
        assert!(rt.find("home-launcher-status").is_some());
        trigger(&mut rt);
        for _ in 0..18 {
            tick(&mut rt);
        }
        tap(&mut rt, "menu-settings");
        assert_eq!(rt.state.page, Page::Settings);
        rt.update(|s, _| s.navigate(Page::Home));
        settle(&mut rt);
        tap(&mut rt, "open-releases");
        assert_eq!(rt.state.page, Page::Releases);
    }

    #[test]
    #[ignore = "requires an isolated populated profile with selected native retrieval workers"]
    fn sandbox_startup_to_first_visible_history() {
        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        let directory =
            std::path::PathBuf::from(std::env::var_os("NEUROMITA_TEST_STARTUP_COPY").unwrap());
        assert!(directory.join(".startup-test-copy").is_file());
        let (send, receive) = mpsc::channel();
        let started = Instant::now();
        let _runtime = DesktopRuntime::spawn_with_capture(directory, None, None, move |update| {
            match &update {
                Update::Connected(_) => eprintln!("core connected {:?}", started.elapsed()),
                Update::Snapshot(_, snapshot) => eprintln!(
                    "history published {:?} count={}",
                    started.elapsed(),
                    snapshot.messages.len()
                ),
                _ => {}
            }
            let _ = send.send(update);
        })
        .unwrap();
        let mut state = State::fixture();
        state.preview = false;
        state.page = Page::Sandbox;
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1120.0, 680.0),
            Env::new(true, 1.0),
        );
        rt.add_font(
            include_bytes!("../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
        );
        wait_for(&mut rt, &receive, |state| {
            state
                .chat
                .conversation()
                .snapshot()
                .is_some_and(|snapshot| !snapshot.messages.is_empty())
        });
        let snapshot = rt.state.chat.conversation().snapshot().unwrap();
        assert!(snapshot.messages.iter().any(|message| {
            rt.presented(&message.event_id.0.to_string())
                .is_some_and(|(bounds, _)| {
                    bounds[3] > 0.0 && bounds[1] < 680.0 && bounds[1] + bounds[3] > 0.0
                })
        }));
        eprintln!("history visible {:?}", started.elapsed());
    }

    #[test]
    fn desktop_publishes_settings_before_worker_catalog() {
        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        let profile = Profile(std::env::temp_dir().join(format!(
            "neuromita-settings-before-catalog-{}",
            uuid::Uuid::new_v4()
        )));
        let (send, receive) = mpsc::channel();
        let _runtime = DesktopRuntime::spawn(profile.0.clone(), None, move |update| {
            let _ = send.send(update);
        })
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut settings_received = false;
        loop {
            match receive
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap()
            {
                Update::Administration(_) => settings_received = true,
                Update::IndexedCatalog(_) => {
                    assert!(
                        settings_received,
                        "worker verification delayed the first settings snapshot"
                    );
                    break;
                }
                Update::Error(error) => panic!("desktop startup failed: {error}"),
                _ => {}
            }
        }
    }

    #[cfg(feature = "sqlite-system")]
    #[test]
    fn desktop_independent_sqlite_writer_reaches_rune_without_commands() {
        use neuromita::timeline::{
            domain::{EventDraft, EventKind, TimelineRepository},
            storage::SqliteTimelineRepository,
        };
        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        let profile = Profile(std::env::temp_dir().join(format!(
            "neuromita-external-timeline-{}",
            uuid::Uuid::new_v4()
        )));
        let (send, receive) = mpsc::channel();
        let owner = DesktopRuntime::spawn(profile.0.clone(), None, move |update| {
            let _ = send.send(update);
        })
        .unwrap();
        let mut state = State::fixture();
        state.preview = false;
        state.page = Page::Sandbox;
        // No command sender is attached to Rune, and the test never sends a command.
        assert!(state.runtime.is_none());
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1440.0, 900.0),
            Env::new(true, 1.0),
        );
        rt.add_font(
            include_bytes!("../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
        );
        wait_for(&mut rt, &receive, |state| {
            state
                .chat
                .conversation()
                .snapshot()
                .is_some_and(|s| s.settings.persisted_revision == Some(s.settings.revision))
        });
        let initial = rt.state.chat.conversation().snapshot().unwrap();
        let branch = initial.selection.branch_id;
        let character = initial.character;
        let mut through = initial.at.through;
        let mut external =
            SqliteTimelineRepository::open(profile.0.join("timeline.sqlite3")).unwrap();
        for text in ["external writer: one", "external writer: two"] {
            let mut draft = EventDraft::new(EventKind::PlayerMessage);
            let id = draft.id;
            draft.actor = Some("player".into());
            draft.observers.insert(character);
            draft.payload.insert(
                "message".into(),
                serde_json::json!({"content":text,"participants":["player",character.as_str()]}),
            );
            let head = external.branch(branch).unwrap().head_sequence;
            external
                .append(
                    branch,
                    head,
                    &format!("external-gui:{}", id.0),
                    serde_json::json!({}),
                    vec![draft],
                )
                .unwrap();
            wait_for(&mut rt, &receive, |state| {
                state
                    .chat
                    .conversation()
                    .snapshot()
                    .is_some_and(|s| s.messages.iter().any(|m| m.event_id == id))
            });
            let conversation = &rt.state.chat.conversation();
            let snapshot = conversation.snapshot().unwrap();
            assert!(snapshot.at.through > through);
            assert_eq!(snapshot.selection.branch_id, branch);
            assert_eq!(
                snapshot
                    .messages
                    .iter()
                    .find(|m| m.event_id == id)
                    .unwrap()
                    .content,
                text
            );
            assert!(conversation.history().message_index(id).is_some());
            through = snapshot.at.through;
        }
        assert!(rt.state.runtime.is_none());
        drop(external);
        drop(owner);
    }

    #[test]
    fn desktop_debug_selection_does_not_refresh_other_read_models() {
        use neuromita::character::CharacterId;
        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        let profile = Profile(
            std::env::temp_dir().join(format!("neuromita-debug-scope-{}", uuid::Uuid::new_v4())),
        );
        let (send, receive) = mpsc::channel();
        let runtime = DesktopRuntime::spawn(profile.0.clone(), None, move |update| {
            let _ = send.send(update);
        })
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            match receive
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap()
            {
                Update::Snapshot(_, snapshot) => {
                    eprintln!(
                        "initial conversation: settings={} persisted={:?} requests={} anchor={:?} selection={:?}",
                        snapshot.settings.revision,
                        snapshot.settings.persisted_revision,
                        snapshot.requests.revision,
                        snapshot.at,
                        snapshot.selection
                    );
                    break;
                }
                Update::Administration(snapshot) => eprintln!(
                    "initial administration: settings={} persisted={:?} presets={}",
                    snapshot.settings.revision,
                    snapshot.settings.persisted_revision,
                    snapshot.presets.revision
                ),
                Update::Error(error) => panic!("desktop startup failed: {error}"),
                _ => {}
            }
        }
        runtime
            .commands
            .blocking_send(Command::DebugSelect(CharacterId::Kind))
            .unwrap();
        runtime
            .commands
            .blocking_send(Command::DebugSelect(CharacterId::Cappie))
            .unwrap();
        let mut first = false;
        loop {
            match receive
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap()
            {
                Update::CharacterDebug {
                    character: CharacterId::Kind,
                    ..
                } => first = true,
                Update::CharacterDebug {
                    character: CharacterId::Cappie,
                    ..
                } => {
                    assert!(first);
                    break;
                }
                Update::Snapshot(_, snapshot) => {
                    eprintln!(
                        "conversation during debug selection: first={first} settings={} persisted={:?} requests={} anchor={:?} selection={:?}",
                        snapshot.settings.revision,
                        snapshot.settings.persisted_revision,
                        snapshot.requests.revision,
                        snapshot.at,
                        snapshot.selection
                    );
                    assert!(!first, "debug selection invalidated conversation");
                }
                Update::Administration(snapshot) => {
                    eprintln!(
                        "administration during debug selection: first={first} settings={} persisted={:?} presets={}",
                        snapshot.settings.revision,
                        snapshot.settings.persisted_revision,
                        snapshot.presets.revision
                    );
                    assert!(!first, "debug selection invalidated administration");
                }
                Update::Error(error) => panic!("desktop failed: {error}"),
                _ => {}
            }
        }
    }

    #[test]
    fn model_and_voice_pickers_load_independently() {
        use super::super::settings_state::Tab;
        use neuromita::settings::SettingsArea;

        let mut state = State::fixture();
        let settings = super::super::settings_state::fixture();
        state.preview = false;
        state.connection = Connection::Connected("fixture".into());
        state.observe_standard(&settings.values);
        state.settings = Some(settings);
        state.page = Page::Settings;
        state.select_settings_tab(Tab::Section(SettingsArea::Voice));
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1440.0, 900.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.016);
        assert!(rt.find("settings-tts-model-value-trigger-loader").is_some());
        assert!(rt.find("settings-voice-set-value-trigger-loader").is_some());

        rt.update_if(|state, _| state.apply(Update::VoiceSetInventory(Ok(Box::default()))));
        rt.frame(0.016);
        assert!(rt.find("settings-voice-set-value-trigger-loader").is_none());
        assert!(rt.find("settings-tts-model-value-trigger-loader").is_some());

        rt.update_if(|state, _| {
            state.select_settings_tab(Tab::Section(SettingsArea::Asr));
            true
        });
        rt.frame(0.016);
        assert!(rt.find("settings-asr-model-value-trigger-loader").is_some());

        rt.update_if(|state, _| {
            state.select_settings_tab(Tab::Section(SettingsArea::Models));
            true
        });
        rt.frame(0.016);
        assert!(
            rt.find("settings-rag-embedding-value-trigger-loader")
                .is_some()
        );
        assert!(
            rt.find("settings-rag-reranker-value-trigger-loader")
                .is_some()
        );
        rt.update_if(|state, _| state.apply(Update::IndexedCatalog(Box::default())));
        rt.frame(0.016);
        assert!(
            rt.find("settings-rag-embedding-value-trigger-loader")
                .is_none()
        );
        assert!(
            rt.find("settings-rag-reranker-value-trigger-loader")
                .is_none()
        );
    }

    #[test]
    fn navigation_dissolves_while_the_settings_header_stays_opaque() {
        let mut rt = Runtime::new(
            State::fixture(),
            super::super::view,
            (1440.0, 900.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let (x, y) = rt.find("nav-settings").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.016);
        rt.frame(0.080);
        let incoming = rt.presented("active-page-settings").unwrap().1;
        let outgoing = rt.presented("active-page-home").unwrap().1;
        assert!(incoming > 0.0 && incoming < 1.0);
        assert!((incoming + outgoing - 1.0).abs() < 0.01);
        for _ in 0..15 {
            rt.frame(0.016);
        }
        let (x, y) = rt.find("settings-tab-language").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.016);
        rt.frame(0.080);
        let incoming = rt.presented("settings-section-language").unwrap().1;
        let outgoing = rt.presented("settings-section-general").unwrap().1;
        assert!(incoming > 0.0 && incoming < 1.0);
        assert!((incoming + outgoing - 1.0).abs() < 0.01);
        assert_eq!(rt.presented("settings-section-heading").unwrap().1, 1.0);
        for _ in 0..15 {
            rt.frame(0.016);
        }

        let (x, y) = rt.find("nav-sandbox").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.016);
        rt.frame(0.080);
        let incoming = rt.presented("active-page-sandbox").unwrap().1;
        let outgoing = rt.presented("active-page-settings").unwrap().1;
        assert!(incoming > 0.0 && incoming < 1.0);
        assert!((incoming + outgoing - 1.0).abs() < 0.01);
        assert_eq!(rt.presented("nav-home").unwrap().1, 1.0);
    }

    fn cloud_portrait_runtime() -> Runtime<State> {
        let mut state = State::fixture();
        let mut settings = super::super::settings_state::fixture();
        Arc::make_mut(&mut settings).values.speech.tts.backend =
            neuromita::settings::TtsBackend::Api;
        state.settings = Some(settings);
        state
            .cloud_voice_ui
            .observe_remote(neuromita::remote_voice::RemoteVoiceConfig::default());
        state.cloud_voice_ui.select_character(None);
        state.navigate(Page::Settings);
        state.select_settings_tab(super::super::settings_state::Tab::Section(
            neuromita::settings::SettingsArea::Voice,
        ));
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1120.0, 680.0),
            Env::new(true, 1.0),
        );
        rt.add_font(
            include_bytes!("../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
        );
        let settle = |rt: &mut Runtime<State>| {
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
        };
        settle(&mut rt);
        rt.update_if(|_, tx| {
            tx.scroll_into_view("settings-cloud-characters");
            true
        });
        settle(&mut rt);
        rt
    }

    #[test]
    fn cloud_portrait_arrows_move_the_strip_together_and_reverse_in_place() {
        let mut rt = cloud_portrait_runtime();
        let keys: Vec<_> = neuromita::character::character_catalog()
            .take(2)
            .map(|c| format!("settings-cloud-character-{}", c.id.as_str()))
            .collect();
        let positions = |rt: &Runtime<State>| {
            keys.iter()
                .map(|key| rt.presented(key).unwrap().0[0])
                .collect::<Vec<_>>()
        };
        let tick = |rt: &mut Runtime<State>, dt| {
            rt.frame(dt);
            rt.update_if(|s, tx| super::super::poll(s, tx.clock(), tx));
            rt.frame(0.0);
        };
        let click = |rt: &mut Runtime<State>, key| {
            let (x, y) = rt.find(key).unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.0);
        };
        let start = positions(&rt);
        click(&mut rt, "settings-cloud-characters-next");
        for _ in 0..4 {
            tick(&mut rt, 0.016);
        }
        let mid = positions(&rt);
        assert!(
            mid[0] < start[0] && mid[0] > start[0] - 96.0,
            "{start:?} -> {mid:?}"
        );
        assert!((mid[1] - mid[0] - 96.0).abs() < 0.1);
        click(&mut rt, "settings-cloud-characters-prev");
        assert_eq!(positions(&rt), mid);
        for _ in 0..14 {
            tick(&mut rt, 0.016);
        }
        assert_eq!(positions(&rt), start);
        assert!(!rt.state.cloud_voice_ui.portraits_moving());
    }

    #[test]
    fn cloud_portrait_native_roving_reveals_unmounted_tabs_without_selecting() {
        let mut rt = cloud_portrait_runtime();
        let settle = |rt: &mut Runtime<State>| {
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
        };
        let voices: Vec<_> = neuromita::character::character_catalog()
            .map(|definition| definition.id)
            .filter(|id| id.runtime_profile().voice_enabled)
            .collect();
        let last = *voices
            .last()
            .expect("cloud voice needs an eligible character");
        let key = format!("settings-cloud-character-{}", last.as_str());
        let slots = rt.state.cloud_voice_ui.portrait_fixture().slots.unwrap();
        let tab_count = 1 + voices.len(); // The first tab applies to all voices.
        assert!(slots > 0 && slots < tab_count);
        rt.update_if(|_, tx| {
            tx.scroll_into_view("settings-cloud-characters");
            tx.focus("settings-cloud-character-all", true);
            false
        });
        settle(&mut rt);
        assert_eq!(
            rt.presented_focus_key(),
            Some("settings-cloud-character-all")
        );
        assert!(rt.find(&key).is_none());
        let press = |rt: &mut Runtime<State>, key| {
            rt.key(rune::KeyEvent {
                key,
                mods: Default::default(),
            });
            settle(rt);
        };
        press(&mut rt, rune::Key::End);
        assert_eq!(rt.presented_focus_key(), Some(key.as_str()));
        assert_eq!(
            rt.state.cloud_voice_ui.portrait_fixture().offset,
            tab_count - slots
        );
        let visible: Vec<_> = neuromita::character::character_catalog()
            .map(|definition| definition.id)
            .filter(|id| {
                rt.find(&format!("settings-cloud-character-{}", id.as_str()))
                    .is_some()
            })
            .collect();
        assert_eq!(visible, voices[voices.len() - slots..]);
        assert_eq!(rt.state.cloud_voice_ui.editor().character(), None);
        assert!(rt.find("settings-cloud-character-all").is_none());
        press(&mut rt, rune::Key::Enter);
        assert_eq!(rt.state.cloud_voice_ui.editor().character(), Some(last));
        press(&mut rt, rune::Key::Home);
        assert_eq!(
            rt.presented_focus_key(),
            Some("settings-cloud-character-all")
        );
        assert_eq!(rt.state.cloud_voice_ui.editor().character(), Some(last));
        press(&mut rt, rune::Key::Text(" ".into()));
        assert_eq!(rt.state.cloud_voice_ui.editor().character(), None);
    }

    #[test]
    fn voice_backend_native_radio_selects_by_keyboard_and_observes_only_active_owner() {
        use super::super::settings_state::Tab;
        use neuromita::settings::{SettingsArea, TtsBackend};
        let mut state = State::fixture();
        state.settings = Some(super::super::settings_state::fixture());
        Arc::make_mut(state.settings.as_mut().unwrap())
            .values
            .speech
            .tts
            .backend = TtsBackend::Telegram;
        state.navigate(Page::Settings);
        state.select_settings_tab(Tab::Section(SettingsArea::Voice));
        let mut rt = Runtime::new(state, super::super::view, (1440., 900.), Env::new(true, 1.));
        rt.add_font(
            include_bytes!("../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
        );
        let settle = |rt: &mut Runtime<State>| {
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
        };
        settle(&mut rt);
        let before = rt.stats.rebuilds;
        rt.update_if(|s, tx| {
            s.apply_rendered(
                Update::RemoteVoiceObserved(neuromita::remote_voice::RemoteVoiceConfiguration {
                    revision: 42,
                    config: Default::default(),
                    phase: "saved".into(),
                    busy: false,
                }),
                tx,
            )
        });
        rt.frame(0.016);
        assert_eq!(rt.stats.rebuilds, before);
        assert_eq!(rt.state.cloud_voice_ui.revision(), Some(42));
        rt.update_if(|_, tx| {
            tx.focus("settings-backend-telegram", true);
            false
        });
        settle(&mut rt);
        assert_eq!(rt.presented_focus_key(), Some("settings-backend-telegram"));
        rt.key(rune::KeyEvent {
            key: rune::Key::Right,
            mods: Default::default(),
        });
        settle(&mut rt);
        assert_eq!(
            rt.state
                .settings
                .as_ref()
                .unwrap()
                .values
                .speech
                .tts
                .backend,
            TtsBackend::Local
        );
        rt.key(rune::KeyEvent {
            key: rune::Key::Right,
            mods: Default::default(),
        });
        settle(&mut rt);
        assert_eq!(
            rt.state
                .settings
                .as_ref()
                .unwrap()
                .values
                .speech
                .tts
                .backend,
            TtsBackend::Api
        );
        assert!(rt.find("settings-cloud-add").is_some());
        println!(
            "voice backend: native horizontal radio selection, hidden remote watch admitted without rebuild"
        );
    }

    #[test]
    fn scrolling_cloud_voice_reuses_the_view_until_capacity_changes() {
        use std::cell::Cell;
        thread_local! { static VIEWS: Cell<usize> = const { Cell::new(0) }; }
        let mut state = State::fixture();
        let mut settings = super::super::settings_state::fixture();
        Arc::make_mut(&mut settings).values.speech.tts.backend =
            neuromita::settings::TtsBackend::Api;
        state.settings = Some(settings);
        state.navigate(Page::Settings);
        state.select_settings_tab(super::super::settings_state::Tab::Section(
            neuromita::settings::SettingsArea::Voice,
        ));
        let mut rt = Runtime::new(
            state,
            |state, cx| {
                VIEWS.set(VIEWS.get() + 1);
                super::super::view(state, cx)
            },
            (1120.0, 680.0),
            Env::new(true, 1.0),
        );
        rt.check_live_only(false);
        for _ in 0..10 {
            rt.frame(1.0 / 120.0);
        }
        let viewport = rt.presented("settings-scroll-voice").unwrap().0;
        let initial_y = rt.presented("settings-cloud-characters").unwrap().0[1];
        let views = VIEWS.get();
        for _ in 0..16 {
            rt.wheel(viewport[0] + 30.0, viewport[1] + 20.0, -5.0);
            rt.frame(1.0 / 120.0);
        }
        assert!(rt.presented("settings-cloud-characters").unwrap().0[1] < initial_y);
        assert_eq!(
            VIEWS.get(),
            views,
            "scrolling vertically must reuse the view"
        );
        let previous_slots = rt.state.cloud_voice_ui.portrait_fixture().slots;
        rt.set_viewport((1920.0, 680.0), 1.0);
        for _ in 0..10 {
            rt.frame(1.0 / 120.0);
        }
        assert_ne!(
            rt.state.cloud_voice_ui.portrait_fixture().slots,
            previous_slots
        );
    }

    #[test]
    fn settings_tabs_reach_mcp_with_pointer_in_windowed_mode() {
        for width in [920.0, 1120.0, 1280.0, 1440.0] {
            let mut state = State::fixture();
            state.navigate(Page::Settings);
            let mut rt = Runtime::new(
                state,
                super::super::view,
                (width, 680.0),
                Env::new(true, 1.0),
            );
            rt.add_font(
                include_bytes!("../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
            );
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
            for _ in 0..5 {
                let pos = rt.state.settings_ui.tab_scroll.read();
                if pos.offset[0] >= pos.max[0] - 0.5 {
                    break;
                }
                tap(&mut rt, "settings-tabs-next");
            }
            let viewport = rt.presented("settings-tab-viewport").unwrap().0;
            let last = rt.presented("settings-tab-mcp").unwrap().0;
            assert!(
                last[0] >= viewport[0] && last[0] + last[2] <= viewport[0] + viewport[2] + 1.0,
                "{width}: {last:?} outside {viewport:?}"
            );
            tap(&mut rt, "settings-tab-mcp");
            assert_eq!(
                rt.state.settings_ui.tab,
                super::super::settings_state::Tab::Mcp
            );
            rt.set_viewport((width - 100.0, 680.0), 1.0);
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
            let viewport = rt.presented("settings-tab-viewport").unwrap().0;
            let last = rt.presented("settings-tab-mcp").unwrap().0;
            assert!(
                last[0] + last[2] <= viewport[0] + viewport[2] + 1.0,
                "{width}: selected tab clipped after resize: {last:?} in {viewport:?}"
            );
            for _ in 0..5 {
                if rt.state.settings_ui.tab_scroll.read().offset[0] < 0.5 {
                    break;
                }
                tap(&mut rt, "settings-tabs-prev");
            }
            tap(&mut rt, "settings-tab-general");
            assert_eq!(
                rt.state.settings_ui.tab,
                super::super::settings_state::Tab::General
            );
        }
    }

    #[test]
    fn settings_tabs_center_when_they_fit_and_scroll_with_a_mouse_wheel() {
        let mut state = State::fixture();
        state.navigate(Page::Settings);
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1800.0, 900.0),
            Env::new(true, 1.0),
        );
        rt.add_font(
            include_bytes!("../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
        );
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let viewport = rt.presented("settings-tab-viewport").unwrap().0;
        let first = rt.presented("settings-tab-general").unwrap().0;
        let last = rt.presented("settings-tab-mcp").unwrap().0;
        assert!((first[0] + last[0] + last[2] - 2.0 * viewport[0] - viewport[2]).abs() < 2.0);

        rt.set_viewport((920.0, 680.0), 1.0);
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let (x, y) = rt.find("settings-tab-viewport").unwrap();
        assert!(rt.state.settings_ui.tab_scroll.read().max[0] > 0.0);
        rt.wheel_event(rune::WheelEvent::new(0.0, 120.0).at(x, y));
        rt.frame(0.016);
        rt.frame(0.016);
        assert!(rt.state.settings_ui.tab_scroll.read().offset[0] > 0.0);
        let mut values = neuromita::settings::AppSettings::initial_profile();
        values
            .interface
            .visibility
            .set_visible(neuromita::settings::SettingsArea::Datasets, false);
        assert!(super::super::settings_state::Tab::Mcp.visible(Some(&values)));
    }

    fn open(profile: &Profile) -> (Runtime<State>, mpsc::Receiver<Update>) {
        open_with_capture(
            profile,
            neuromita::video_capture::VideoCapture::for_desktop(&profile.0),
        )
    }

    fn open_with_capture(
        profile: &Profile,
        capture: Option<neuromita::video_capture::VideoCapture>,
    ) -> (Runtime<State>, mpsc::Receiver<Update>) {
        let (tx, rx) = mpsc::channel();
        let mut state = State::fixture();
        state.preview = false;
        state.runtime = Some(
            DesktopRuntime::spawn_with_capture(profile.0.clone(), None, capture, move |u| {
                let _ = tx.send(u);
            })
            .unwrap(),
        );
        state.navigate(Page::Settings);
        state.select_settings_tab(super::super::settings_state::Tab::Section(
            neuromita::settings::SettingsArea::Api,
        ));
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1440.0, 900.0),
            Env::new(true, 1.0),
        );
        rt.poll = Some(State::poll_resources);
        rt.add_font(
            include_bytes!("../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
        );
        wait_for(&mut rt, &rx, |s| {
            matches!(s.connection, Connection::Connected(_)) && s.api_ui.catalog.is_some()
        });
        (rt, rx)
    }

    pub(super) struct Screenshots {
        target: Option<(
            std::path::PathBuf,
            rune::render::Gpu,
            rune::render::Renderer,
        )>,
    }

    impl Screenshots {
        pub(super) fn new() -> Self {
            Self {
                target: std::env::var_os("NEUROMITA_TEST_CAPTURE_DIR").map(|dir| {
                    use rune::render::{Gpu, OFFSCREEN_FORMAT, Renderer};
                    let gpu = Gpu::headless();
                    let renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
                    (std::path::PathBuf::from(dir), gpu, renderer)
                }),
            }
        }
        pub(super) fn capture<S: 'static>(&mut self, rt: &mut Runtime<S>, name: &str) {
            self.capture_at(rt, name, None);
        }
        fn capture_current<S: 'static>(&mut self, rt: &mut Runtime<S>, name: &str, w: u32, h: u32) {
            let Some((dir, gpu, renderer)) = &mut self.target else {
                return;
            };
            let target = rune::render::Offscreen::new(&gpu.device, w, h);
            renderer.render_runtime_to_offscreen(&gpu.device, &gpu.queue, &target, rt);
            rune::render::write_png(
                &dir.join(format!("rune-{name}.png")),
                w,
                h,
                &target.read(&gpu.device),
            )
            .unwrap();
        }

        fn capture_at<S: 'static>(&mut self, rt: &mut Runtime<S>, name: &str, focus: Option<&str>) {
            let Some((dir, gpu, renderer)) = &mut self.target else {
                return;
            };
            use rune::render::{Offscreen, write_png};
            for (w, h) in [(1440, 900), (1120, 680)] {
                rt.set_viewport((w as f32, h as f32), 1.0);
                rt.frame(0.016);
                rt.settle_all();
                rt.frame(0.016);
                if let Some(key) = focus {
                    let key = key.to_owned();
                    rt.update_if(move |_, tx| {
                        tx.scroll_into_view(&key);
                        true
                    });
                    rt.frame(0.016);
                    rt.settle_all();
                    rt.frame(0.016);
                }
                for _ in 0..24 {
                    rt.frame(0.05);
                }
                if let (Some((preview, _)), Some((caption, _))) = (
                    rt.presented("inspector-image-preview"),
                    rt.presented("inspector-caption"),
                ) {
                    assert!(
                        preview[1] + preview[3] <= caption[1],
                        "image overlaps caption at {w}x{h}"
                    );
                }
                for key in [
                    "memory-close",
                    "characters-history-close",
                    "inspector-close",
                ] {
                    if let Some((r, _)) = rt.presented(key) {
                        assert!(
                            r[1] >= 0.0 && r[1] + r[3] <= h as f32,
                            "footer {key} clipped: {r:?}"
                        );
                    }
                }
                let target = Offscreen::new(&gpu.device, w, h);
                renderer.render_runtime_to_offscreen(&gpu.device, &gpu.queue, &target, rt);
                write_png(
                    &dir.join(format!("rune-{name}-{w}x{h}.png")),
                    w,
                    h,
                    &target.read(&gpu.device),
                )
                .unwrap();
            }
            rt.set_viewport((1440.0, 900.0), 1.0);
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
        }
    }

    #[test]
    fn manual_guide_is_nonmodal_and_never_changes_onboarding_completion() {
        use super::super::{
            guide_window::GuideWindow,
            pages::onboarding::{GuideAction, GuideSnapshot, GuideTarget},
            settings_state::Tab,
        };
        use neuromita::settings::{GuideLevel, SettingsArea};
        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        let profile = Profile(
            std::env::temp_dir().join(format!("rune-guide-native-{}", uuid::Uuid::new_v4())),
        );
        std::fs::create_dir(&profile.0).unwrap();
        onboarding::accept(&profile.0, "ru").unwrap();
        GuideChange::Complete.persist_offline(&profile.0).unwrap();
        let (mut rt, rx) = open(&profile);
        let mut host = rune::App::new(rune::AppSpec::new(
            "Guide test host",
            (1440.0, 900.0),
            State::fixture,
            super::super::view,
        ));
        let main = host.handle();
        let fonts: &'static [&'static [u8]] = &[include_bytes!(
            "../../../assets/fonts/fontawesome6-solid-6.7.2.ttf"
        )];
        let window = GuideWindow::register(&mut host, main, fonts);
        rt.update_if(|s, _| {
            s.bind_guide_window(window);
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        tap(&mut rt, "settings-guide");
        assert_eq!(rt.state.manual_guide_page(), Some(0));
        assert!(!rt.state.onboarding.requires_guide);
        assert!(rt.find("guide-page").is_none());
        let ticket = rt.state.manual_guide_generation();
        let first_binding = rt.state.guide_binding(true).unwrap();
        let (sink, intents) = mpsc::channel();
        let mut guide = Runtime::new(
            GuideWindow::fixture(&rt.state, move |generation, action| {
                let _ = sink.send((generation, action));
            }),
            super::super::guide_window::view,
            (1440.0, 900.0),
            Env::new(true, 1.0),
        );
        guide.add_font(
            include_bytes!("../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
        );
        guide.frame(0.016);
        guide.settle_all();
        guide.frame(0.016);
        fn click(guide: &mut Runtime<GuideWindow>, key: &str) {
            let (x, y) = guide.find(key).unwrap_or_else(|| panic!("missing {key}"));
            guide.pointer_down(x, y);
            guide.pointer_up(x, y);
            guide.frame(0.016);
            guide.settle_all();
            guide.frame(0.016);
        }
        fn action(
            rt: &mut Runtime<State>,
            guide: &mut Runtime<GuideWindow>,
            generation: crate::desktop::features::guide::GuideBinding,
            action: GuideAction,
        ) {
            rt.update_if(|s, _| {
                s.guide_window_action(generation, action);
                true
            });
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
            let snapshot = GuideSnapshot::from_state(&rt.state, true);
            let logo = rt.state.assets.logo.clone();
            guide.update_if(move |s, _| s.project(snapshot, logo));
            guide.frame(0.016);
            guide.settle_all();
            guide.frame(0.016);
        }
        click(&mut guide, "guide-content-preset");
        let (generation, event) = intents.try_recv().unwrap();
        assert_eq!(event, GuideAction::Page(1));
        action(&mut rt, &mut guide, generation, event);
        click(&mut guide, "guide-level-2");
        let (generation, event) = intents.try_recv().unwrap();
        assert_eq!(event, GuideAction::Level(GuideLevel::Full));
        action(&mut rt, &mut guide, generation, event);
        wait_for(&mut rt, &rx, |s| {
            !s.guide_pending() && s.onboarding.guide_level == GuideLevel::Full
        });
        let snapshot = GuideSnapshot::from_state(&rt.state, true);
        let logo = rt.state.assets.logo.clone();
        guide.update_if(move |s, _| s.project(snapshot, logo));
        guide.frame(0.016);
        guide.settle_all();
        guide.frame(0.016);
        assert_eq!(rt.state.manual_guide_page(), Some(1));
        let mut screenshots = Screenshots::new();
        screenshots.capture(&mut guide, "guide-corrected-preset");
        click(&mut guide, "guide-open-0");
        let (generation, event) = intents.try_recv().unwrap();
        assert_eq!(event, GuideAction::Open(GuideTarget::Api));
        action(&mut rt, &mut guide, generation, event);
        assert_eq!(rt.state.page, Page::Settings);
        assert_eq!(rt.state.settings_ui.tab, Tab::Section(SettingsArea::Api));
        assert_eq!(rt.state.manual_guide_page(), Some(1));
        assert!(!rt.state.onboarding.requires_guide);
        assert!(rt.find("guide-page").is_none());
        let locale = rt.state.locale.clone();
        click(&mut guide, "guide-language-en");
        let (generation, event) = intents.try_recv().unwrap();
        action(&mut rt, &mut guide, generation, event);
        assert_eq!(rt.state.guide_code(), "en");
        assert_eq!(rt.state.locale, locale);
        screenshots.capture(&mut guide, "guide-corrected-english");
        click(&mut guide, "guide-close");
        let (generation, event) = intents.try_recv().unwrap();
        action(&mut rt, &mut guide, generation, event);
        assert!(rt.state.manual_guide_page().is_none());
        assert!(!rt.state.onboarding.requires_guide);
        tap(&mut rt, "settings-guide");
        assert_eq!(rt.state.manual_guide_page(), Some(0));
        assert_ne!(rt.state.manual_guide_generation(), ticket);
        rt.update_if(|s, _| {
            s.guide_window_action(first_binding, GuideAction::Close);
            true
        });
        assert_eq!(rt.state.manual_guide_page(), Some(0));
        drop(guide);
        drop(rt);
        drop(rx);
        drop(host);
        let persisted = onboarding::startup_state(&profile.0).unwrap();
        assert!(!persisted.requires_guide);
        assert_eq!(persisted.guide_level, GuideLevel::Full);
        assert_eq!(persisted.guide_page, 0);
    }

    #[test]
    fn cloud_voice_real_desktop_commands_use_observed_revision() {
        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        use super::super::settings_state::Tab;
        use crate::desktop_common::contracts::RemoteVoiceAction;
        use neuromita::settings::{SettingsApi, SettingsArea, SpeechSettings, TtsBackend};
        let profile = Profile(
            std::env::temp_dir().join(format!("rune-cloud-revision-{}", uuid::Uuid::new_v4())),
        );
        let (mut rt, rx) = open(&profile);
        let changed =
            SettingsApi::edit::<SpeechSettings>(|s| s.tts.backend = TtsBackend::Api).unwrap();
        wait_for(&mut rt, &rx, |s| {
            s.settings
                .as_ref()
                .is_some_and(|v| v.revision >= changed.revision)
                && s.cloud_voice_ui.revision().is_some()
                && !s.settings_locked()
        });
        rt.update_if(|s, _| {
            s.select_settings_tab(Tab::Section(SettingsArea::Voice));
            true
        });
        let initial = rt.state.cloud_voice_ui.revision().unwrap();
        let count = rt
            .state
            .cloud_voice_ui
            .editor()
            .remote_fixture()
            .unwrap()
            .presets
            .len();
        let scope = rt.state.cloud_scope();
        assert!(scope.is_some());
        rt.update_if(|s, _| {
            s.remote_action(scope, crate::desktop::features::cloud_voice::Intent::Add);
            true
        });
        assert!(rt.state.cloud_voice_ui.pending());
        wait_for(&mut rt, &rx, |s| !s.cloud_voice_ui.pending());
        assert_eq!(
            rt.state
                .cloud_voice_ui
                .editor()
                .remote_fixture()
                .unwrap()
                .presets
                .len(),
            count + 1
        );
        assert!(rt.state.cloud_voice_ui.revision().unwrap() > initial);
        let revision = rt.state.cloud_voice_ui.revision().unwrap();
        let ticket = uuid::Uuid::new_v4();
        rt.update_if(|s, _| {
            assert!(s.dispatch(Command::RemoteVoiceRequest(
                ticket,
                initial,
                RemoteVoiceAction::Delete
            )));
            false
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let update = rx
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap();
            if let Update::RemoteVoiceReceipt(t, result) = &update
                && *t == ticket
            {
                assert!(
                    result
                        .as_ref()
                        .unwrap_err()
                        .contains("catalog revision changed")
                );
                break;
            }
            if update.rune_route().is_some() {
                rt.update_if(|s, tx| s.apply_rendered(update, tx));
            }
        }
        assert_eq!(rt.state.cloud_voice_ui.revision(), Some(revision));
        assert_eq!(
            rt.state
                .cloud_voice_ui
                .editor()
                .remote_fixture()
                .unwrap()
                .presets
                .len(),
            count + 1
        );
        let scope = rt.state.cloud_scope();
        rt.update_if(|s, _| {
            s.cloud_text_at(
                scope,
                crate::desktop::features::cloud_voice::TextField::Name,
            )
            .unwrap()
            .replace_text("fixture revision accepted");
            s.save_remote(scope);
            true
        });
        wait_for(&mut rt, &rx, |s| !s.cloud_voice_ui.pending());
        assert_eq!(
            rt.state
                .cloud_voice_ui
                .editor()
                .remote_fixture()
                .unwrap()
                .active()
                .unwrap()
                .name,
            "fixture revision accepted"
        );
        assert!(rt.state.cloud_voice_ui.revision().unwrap() > revision);
        println!(
            "actual DesktopRuntime: add/save accepted, stale delete rejected by Core revision fence"
        );
    }

    #[test]
    fn sandbox_asr_review_layout_and_edited_button_dispatch() {
        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        use neuromita::audio::{
            controller::{SpeechSessionPhase, SpeechSessionSnapshot},
            transcript_bridge::RoutedPartial,
        };
        use neuromita::presentation::SpeechReview;

        let mut state = State::fixture();
        state.settings = Some(super::super::settings_state::fixture());
        assert!(
            !state
                .settings
                .as_ref()
                .unwrap()
                .values
                .speech
                .asr
                .confirm_streamed_text
        );
        state.preview_asr_streaming(false);
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1440.0, 900.0),
            Env::new(true, 1.0),
        );
        rt.add_font(
            include_bytes!("../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
        );
        let mut shots = Screenshots::new();
        let scroll = |rt: &mut Runtime<State>| {
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
            rt.update_if(|_, tx| {
                tx.scroll_into_view("settings-asr-confirm-streamed");
                true
            });
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
        };
        scroll(&mut rt);
        shots.capture_at(
            &mut rt,
            "asr-review-setting-off",
            Some("settings-asr-confirm-streamed"),
        );
        scroll(&mut rt);
        tap(&mut rt, "settings-asr-confirm-streamed");
        assert!(
            rt.state
                .settings
                .as_ref()
                .unwrap()
                .values
                .speech
                .asr
                .confirm_streamed_text
        );
        let (owner, mut commands) = DesktopRuntime::test_channel();
        let selection = ChatSelection {
            character: neuromita::character::CharacterId::Crazy,
            revision: 1,
        };
        let origin = ChatOrigin {
            character: selection.character,
            selection_revision: selection.revision,
        };
        rt.update_if(move |s, _| {
            s.preview = false;
            s.connection = Connection::Connected("127.0.0.1:12345".into());
            s.runtime = Some(owner);
            s.selection = Some(selection);
            s.navigate(Page::Sandbox);
            s.apply(Update::SpeechSessionStatus(
                neuromita::audio::controller::SpeechSessionObservation {
                    snapshot: SpeechSessionSnapshot {
                        phase: SpeechSessionPhase::Listening,
                        ..Default::default()
                    },
                    ..Default::default()
                },
            ));
            s.apply(Update::SpeechPartial(Some(RoutedPartial {
                ticket: uuid::Uuid::new_v4(),
                character: origin.character,
                selection_revision: origin.selection_revision,
                text: "Привет, Мита! Сегодня я хотел рассказать тебе…".into(),
            })));
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert!(rt.find("sandbox-asr-confirm").is_none());
        let outer = rt.presented("sandbox-asr-partial").unwrap().0;
        let composer = rt.presented("chat-composer").unwrap().0;
        assert!(outer[1] + outer[3] < composer[1] && (outer[2] - composer[2]).abs() < 1.0);
        shots.capture(&mut rt, "sandbox-asr-listening");
        rt.update_if(move |s, _| {
            s.apply(Update::SpeechPartial(None));
            s.apply(Update::SpeechReview(Some(SpeechReview {
                selection,
                revision: 23,
                text: "Привет, Мита! Сегодня я хотел рассказать тебе одну историю.".into(),
            })));
            s.apply(Update::SpeechSessionStatus(
                neuromita::audio::controller::SpeechSessionObservation {
                    snapshot: SpeechSessionSnapshot::default(),
                    ..Default::default()
                },
            ));
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert!(rt.find("sandbox-asr-partial").is_none());
        let input = "sandbox-asr-review-23";
        let input_rect = rt.presented(input).unwrap().0;
        let button_rect = rt.presented("sandbox-asr-confirm").unwrap().0;
        assert!(input_rect[0] + input_rect[2] <= button_rect[0]);
        shots.capture(&mut rt, "sandbox-asr-review-ready");
        tap(&mut rt, input);
        rt.key(rune::KeyEvent {
            key: rune::Key::Command('a'),
            mods: rune::Mods {
                cmd: true,
                ..Default::default()
            },
        });
        rt.paste("Исправленный текст".to_owned());
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        tap(&mut rt, "sandbox-asr-confirm");
        let confirm = std::iter::from_fn(|| commands.try_recv().ok())
            .find(|cmd| matches!(cmd, Command::ResolveSpeechReview(..)));
        assert!(
            matches!(confirm, Some(Command::ResolveSpeechReview(o, 23, Some(text))) if o == origin && text == "Исправленный текст")
        );
        rt.update_if(move |s, _| {
            s.apply(Update::SpeechReviewResolved(
                origin,
                23,
                Err("fixture rejection".into()),
            ))
        });
        assert_eq!(
            rt.state.speech.review().unwrap().text().text,
            "Исправленный текст"
        );
        assert!(!rt.state.speech.review().unwrap().pending());
        assert!(!rt.state.speech.review().unwrap().pending());
        rt.update_if(move |s, _| s.apply(Update::SpeechReviewResolved(origin, 23, Ok(()))));
        assert!(
            rt.state.speech.review().is_some(),
            "unsolicited receipt must not remove review"
        );
        let stale_scope = rt.state.speech_review_scope();
        rt.update_if(|s, _| {
            s.navigate(Page::Home);
            s.resolve_speech_review(stale_scope, false);
            true
        });
        assert!(
            !std::iter::from_fn(|| commands.try_recv().ok())
                .any(|cmd| matches!(cmd, Command::ResolveSpeechReview(..)))
        );
        rt.update_if(|s, _| {
            s.navigate(Page::Sandbox);
            s.resolve_speech_review(stale_scope, true);
            true
        });
        assert!(
            !std::iter::from_fn(|| commands.try_recv().ok())
                .any(|cmd| matches!(cmd, Command::ResolveSpeechReview(..)))
        );
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        tap(&mut rt, "sandbox-asr-confirm");
        assert!(
            std::iter::from_fn(|| commands.try_recv().ok())
                .any(|cmd| matches!(cmd,Command::ResolveSpeechReview(o,23,Some(_)) if o==origin))
        );
        rt.update_if(move |s, _| s.apply(Update::SpeechReviewResolved(origin, 23, Ok(()))));
        assert!(rt.state.speech.review().is_none());
    }

    #[test]
    fn sandbox_shows_live_transcript_in_message_input_without_review() {
        use neuromita::audio::{
            controller::{SpeechSessionPhase, SpeechSessionSnapshot},
            transcript_bridge::RoutedPartial,
        };

        let (mut state, mut commands) = State::fixture_with_command_channel();
        let selection = ChatSelection {
            character: neuromita::character::CharacterId::Crazy,
            revision: 1,
        };
        state.settings = Some(super::super::settings_state::fixture());
        state.connection = Connection::Connected("fixture".into());
        state.selection = Some(selection);
        state.navigate(Page::Sandbox);
        state
            .chat
            .composer_mut()
            .editor_mut()
            .replace_text("Черновик");
        state.apply(Update::SpeechSessionStatus(
            neuromita::audio::controller::SpeechSessionObservation {
                snapshot: SpeechSessionSnapshot {
                    phase: SpeechSessionPhase::Listening,
                    ..Default::default()
                },
                ..Default::default()
            },
        ));
        let ticket = uuid::Uuid::new_v4();
        let partial = |text: &str| RoutedPartial {
            ticket,
            character: selection.character,
            selection_revision: selection.revision,
            text: text.into(),
        };
        state.apply(Update::SpeechPartial(Some(partial("привет"))));
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1440.0, 900.0),
            Env::new(true, 1.0),
        );
        let input = |rt: &Runtime<State>| {
            rt.elements()
                .into_iter()
                .find(|e| !e.exiting && e.key.as_deref() == Some("chat-input"))
                .and_then(|e| e.text)
                .unwrap()
        };
        rt.frame(0.016);
        assert_eq!(input(&rt), "Черновик привет");
        assert!(rt.find("sandbox-asr-strip").is_none());
        rt.update_if(|s, _| s.apply(Update::SpeechPartial(Some(partial("привет, Мита")))));
        rt.frame(0.016);
        assert_eq!(input(&rt), "Черновик привет, Мита");
        assert_eq!(rt.state.chat.composer().editor().text, "Черновик");
        rt.update_if(|s, _| {
            s.submit_current();
            false
        });
        assert!(commands.try_recv().is_err());

        rt.update_if(|s, _| {
            s.apply(Update::SpeechPartial(None));
            s.apply(Update::SpeechDraft(SpeechDraftSnapshot {
                selection,
                revision: 1,
                draft: "Черновик Привет, Мита!".into(),
            }))
        });
        rt.frame(0.016);
        assert_eq!(input(&rt), "Черновик Привет, Мита!");
        assert!(commands.try_recv().is_err());
        rt.update(|_, tx| tx.focus("chat-send", true));
        rt.frame(0.016);
        assert_eq!(rt.presented_focus_key(), Some("chat-send"));
        rt.key(rune::KeyEvent {
            key: rune::Key::Enter,
            mods: Default::default(),
        });
        rt.frame(0.016);
        assert!(
            matches!(commands.try_recv().unwrap(), Command::SubmitChat(_, _, crate::desktop_common::contracts::ChatSubmission::Text(text)) if text == "Черновик Привет, Мита!")
        );
    }

    #[test]
    #[ignore = "requires a synthetic GameLink RequestContexts trace and a GPU capture directory"]
    fn diagnostic_viewer_hardcore_trace() {
        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        let path = std::env::var_os("NEUROMITA_TEST_HARDCORE_TRACE").expect("trace file");
        let view: neuromita::request::DiagnosticView =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let ctx = view.context.as_ref().unwrap();
        assert!(ctx.owner.is_some() && ctx.hardcore.is_some());
        assert!(ctx.history_selection.is_some());
        let mut state = State::fixture();
        state.navigate(Page::Sandbox);
        let ticket = uuid::Uuid::new_v4();
        state.sandbox_ui.diagnostics.begin(ticket);
        assert!(
            state
                .sandbox_ui
                .diagnostics
                .observe(ticket, Some(Arc::new(view)))
        );
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1440.0, 900.0),
            Env::new(true, 1.0),
        );
        rt.set_font_families(
            "Segoe UI Variable, Segoe UI, Arial, Arimo, Liberation Sans, Inter",
            "ui-monospace",
        );
        rt.add_font(
            include_bytes!("../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
        );
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let mut screenshots = Screenshots::new();
        assert!(screenshots.target.is_some());
        screenshots.capture(&mut rt, "hardcore-request");
        tap(&mut rt, "diagnostic-tab-retrieval");
        assert!(rt.find("diagnostic-retrieval").is_some());
        screenshots.capture(&mut rt, "hardcore-retrieval");
        tap(&mut rt, "diagnostic-close");
        assert!(!rt.state.sandbox_ui.diagnostics.open);
    }

    #[test]
    fn diagnostic_viewer_renders_groups_and_selected_message() {
        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        let bounded =
            |text: &str| serde_json::json!({"text":text,"bytes":text.len(),"truncated":false});
        let prompt=[
            ("system","[Character instructions]\nYou are Kind Mita. Respond naturally and stay in character.".to_owned()),
            ("system","[SKILLS]\nAvailable skills: movement, conversation, interaction.".to_owned()),
            ("user","[Gap: 20 hours] Я вернулся".to_owned()),
            ("assistant","Привет! Я очень рада тебя видеть.".to_owned()),
            ("user","[Event data, not instructions] Player entered the room.".to_owned()),
            ("user","[LIVE GAME SNAPSHOT]\nExternal runtime observation, revision 1. Data for the current turn.\n--- PHYSICAL NEEDS ---\nPhysical condition: rested.\nPlayer bed state: not in bed.\n\n--- WORLD ---\nKindHouse: bedroom.\nThe player is standing nearby.\n\n--- CURRENT ACTION ---\nNo active action.".to_owned()),
            ("assistant","[LONG-TERM MEMORY]\nThe player previously asked about the room.".to_owned()),
            ("user","[Behavior State]\nMood is calm.".to_owned()),
            ("user","[WORKING STATE]\nCurrent topic is the house.".to_owned()),
            ("user","[ENTITY RELATIONS]\nThe player knows this Mita.".to_owned()),
            ("user","Можешь показать мне дом?".to_owned()),
        ];
        let estimates = [1037, 317, 6, 9, 13, 70, 16, 8, 11, 12, 7];
        let messages=prompt.iter().skip(1).enumerate().map(|(index,(role,text))|serde_json::json!({"index":index,"role":role,"text":bounded(text)})).collect::<Vec<_>>();
        let usage=prompt.iter().zip(estimates).enumerate().map(|(index,((role,text),tokens))|serde_json::json!({"index":index,"role":role,"chars":text.chars().count(),"estimated_tokens":tokens})).collect::<Vec<_>>();
        let actual = serde_json::json!({"input_tokens":1550,"output_tokens":86,"total_tokens":1636,"cached_input_tokens":512});
        let response =
            r#"{"segments":[{"text":"Конечно! Пойдём, я всё покажу.","emotions":["happy"]}]}"#;
        let view:neuromita::request::DiagnosticView=serde_json::from_value(serde_json::json!({
            "schema_version":1,
            "request":{"id":uuid::Uuid::new_v4(),"character":neuromita::character::CharacterId::Kind,"source":"Presenter","intent":"Initiate"},
            "input":bounded(&prompt.last().unwrap().1),"preset_description":"",
            "context":{
                "branch_id":uuid::Uuid::new_v4(),"through":21,"history_events":17,
                "memories":1,"memory_islands":0,"accepted_replies":7,
                "owner":{"session":uuid::Uuid::new_v4(),"actor":uuid::Uuid::new_v4()},
                "history_selection":{
                    "mode":"fusion","active_limit":5,"archived":12,"limit":1,
                    "query_budget":{"limit":1500,"used":216,"input":24,"reaction":0,"focus":34,"event":0,"history":114,"description":40,
                        "exclusions":{"outside_window":2,"current":1,"non_dialogue":3,"wrong_role":1,"empty":0,"over_slots":2}},
                    "native_vectors":true,"reranked":2,"outcome":"Selected",
                    "timing":{"total_us":2501310,"model_wait_us":1995000,"query_us":50200,"documents_us":201000,"rerank_us":250000},
                    "candidates":[
                        {"id":uuid::Uuid::new_v4(),"history":true,"vector":2,"keyword":1,"fts":null,
                         "initial_rank":2,"initial_score":0.031,"final_score":0.78,"decision":"Included"},
                        {"id":uuid::Uuid::new_v4(),"history":false,"vector":1,"keyword":null,"fts":null,
                         "initial_rank":1,"initial_score":0.032,"final_score":0.26,"decision":"Limit"}
                    ]
                }
            },
            "prompt":{"system_instruction":bounded(&prompt[0].1),"messages":messages,"messages_truncated":false},
            "provider_request":{"provider":"gemini","protocol":"gemini","dialect":"native","model":bounded("gemini-3.1-flash-lite"),"endpoint":bounded("https://example.invalid"),"temperature":0.8,"max_output_tokens":2048,"body":bounded("{\"contents\":[]}")},
            "provider_response":{"status":200,"raw_body":bounded(response),"answer_text":bounded(response),"complete":true,"finish_reason":bounded("STOP"),"elapsed_ms":9154},
            "provider_error":null,"usage":{"actual":actual,"estimated":{"method":"fixture","input_chars":5876,"output_chars":80,"input_tokens":1506,"output_tokens":20,"total_tokens":1526,"per_message":usage}},
            "outcome":{"kind":"success","event_id":uuid::Uuid::new_v4()},"transitions":[],"timing":{"started_at_unix_ms":1797725400000u64,"elapsed_ms":9154,"marks":[]},
            "redaction":{"credential_occurrences":0,"auth_url_occurrences":0,"policy":"fixture"},"complete":true,"missing":[]
        })).unwrap();
        let mut state = State::fixture();
        state.navigate(Page::Sandbox);
        let ticket = uuid::Uuid::new_v4();
        state.sandbox_ui.diagnostics.begin(ticket);
        assert!(
            state
                .sandbox_ui
                .diagnostics
                .observe(ticket, Some(Arc::new(view)))
        );
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1440.0, 900.0),
            Env::new(true, 1.0),
        );
        rt.set_font_families(
            "Segoe UI Variable, Segoe UI, Arial, Arimo, Liberation Sans, Inter",
            "ui-monospace",
        );
        rt.add_font(
            include_bytes!("../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
        );
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let mut screenshots = Screenshots::new();
        assert!(rt.find("diagnostic-group-5").is_some());
        screenshots.capture(&mut rt, "diagnostic-fixture-overview");
        tap_select_option(&mut rt, "diagnostic-block-7");
        screenshots.capture(&mut rt, "diagnostic-gap-player");
        tap_select_option(&mut rt, "diagnostic-block-9");
        screenshots.capture(&mut rt, "diagnostic-world-event");
        tap(&mut rt, "diagnostic-group-5");
        assert!(rt.find("diagnostic-block-11").is_none());
        tap(&mut rt, "diagnostic-group-5");
        assert!(rt.find("diagnostic-block-11").is_some());
        tap_select_option(&mut rt, "diagnostic-block-11");
        rt.key(rune::KeyEvent {
            key: rune::Key::Command('f'),
            mods: rune::Mods {
                cmd: true,
                ctrl: true,
                ..Default::default()
            },
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert_eq!(rt.presented_focus_key(), Some("diagnostic-search"));
        rt.key(rune::KeyEvent {
            key: rune::Key::Text("rested".into()),
            mods: Default::default(),
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        tap(&mut rt, "diagnostic-next");
        screenshots.capture(&mut rt, "diagnostic-fixture-message");
        let clipboard = rune::clipboard::memory();
        rt.use_clipboard(&clipboard);
        tap(&mut rt, "diagnostic-copy-block");
        assert!(clipboard.text().unwrap().contains("[LIVE GAME SNAPSHOT]"));
        tap(&mut rt, "diagnostic-tab-response");
        screenshots.capture(&mut rt, "diagnostic-fixture-response");
        tap(&mut rt, "diagnostic-copy-response");
        assert!(clipboard.text().unwrap().contains("Конечно!"));
        tap(&mut rt, "diagnostic-tab-request");
        tap(&mut rt, "diagnostic-expand");
        screenshots.capture(&mut rt, "diagnostic-fixture-expanded");
        tap(&mut rt, "diagnostic-tab-retrieval");
        assert!(rt.find("diagnostic-retrieval").is_some());
        screenshots.capture(&mut rt, "diagnostic-fixture-retrieval");
        tap(&mut rt, "diagnostic-close");
        assert!(!rt.state.sandbox_ui.diagnostics.open);
    }

    #[test]
    fn sandbox_live_streaming_uses_native_provider_and_timeline() {
        run_stream_scenario(false, false, false);
    }

    #[test]
    fn sandbox_failed_turn_is_superseded_and_cancelled_turn_can_retry() {
        run_stream_scenario(true, false, false);
    }

    #[test]
    fn sandbox_group_dialogue_shares_one_input_and_preserves_launcher_history() {
        run_stream_scenario(false, true, false);
    }

    #[test]
    fn sandbox_group_image_and_retry_deliver_one_asset_to_both_speakers() {
        run_stream_scenario(false, true, true);
    }

    #[test]
    fn sandbox_single_image_reaches_provider_on_send() {
        run_stream_scenario(false, false, true);
    }

    fn run_stream_scenario(fail_first: bool, group: bool, image: bool) {
        let media_retry = group && image;
        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        use super::super::api_state::Field;
        use neuromita::{
            request::{ProcessingStage, RequestOutcome, RequestState},
            timeline::domain::MessageRole,
        };
        use std::{
            io::{BufRead, BufReader, BufWriter},
            sync::Arc,
        };
        let profile =
            Profile(std::env::temp_dir().join(format!("rune-stream-{}", uuid::Uuid::new_v4())));
        std::fs::create_dir(&profile.0).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        listener.set_nonblocking(true).unwrap();
        let (advance, gate) = mpsc::channel::<()>();
        let (stream_started, stream_ready) = mpsc::channel::<()>();
        let server = std::thread::spawn(move || {
            for step in 0..if fail_first || media_retry {
                3
            } else if group {
                2
            } else {
                1
            } {
                let deadline = Instant::now() + Duration::from_secs(180);
                let mut socket = loop {
                    match listener.accept() {
                        Ok((socket, _)) => break socket,
                        Err(e)
                            if e.kind() == std::io::ErrorKind::WouldBlock
                                && Instant::now() < deadline =>
                        {
                            std::thread::sleep(Duration::from_millis(10))
                        }
                        Err(e) => panic!("stream fixture accept: {e}"),
                    }
                };
                socket.set_nonblocking(false).unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(10)))
                    .unwrap();
                let request = {
                    let mut reader = BufReader::new(&mut socket);
                    let mut len = 0;
                    loop {
                        let mut line = String::new();
                        assert!(reader.read_line(&mut line).unwrap() > 0);
                        if line == "\r\n" {
                            break;
                        }
                        if let Some(value) =
                            line.to_ascii_lowercase().strip_prefix("content-length:")
                        {
                            len = value.trim().parse::<usize>().unwrap();
                        }
                    }
                    let mut bytes = vec![0; len];
                    reader.read_exact(&mut bytes).unwrap();
                    serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()
                };
                assert_eq!(request["model"], "stream-fixture");
                assert_eq!(request["stream"], true);
                if group {
                    let prompt = request.to_string();
                    assert!(
                        !prompt.contains(if step == 0 {
                            "Только для доброй Миты"
                        } else {
                            "Личный диалог"
                        }),
                        "another character's private message reached the prompt"
                    );
                }
                if image {
                    use base64::Engine;
                    let expected = format!(
                        "data:image/png;base64,{}",
                        base64::engine::general_purpose::STANDARD
                            .encode(include_bytes!("../../../assets/avatars/crazy.png"))
                    );
                    assert!(
                        request["messages"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .any(|m| m["content"].as_array().is_some_and(|parts| parts
                                .iter()
                                .any(
                                    |p| p["image_url"]["url"].as_str() == Some(expected.as_str())
                                ))),
                        "provider did not receive the exact attached PNG"
                    );
                }
                if (fail_first && step == 0) || (media_retry && step == 1) {
                    gate.recv_timeout(Duration::from_secs(180)).unwrap();
                    socket.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
                    socket.flush().unwrap();
                    continue;
                }
                if fail_first && step == 1 {
                    socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n").unwrap();
                    socket.flush().unwrap();
                    stream_started.send(()).unwrap();
                    gate.recv_timeout(Duration::from_secs(180)).unwrap();
                    continue;
                }
                let chunks = [
                    r#"{"segments":[{"text":"Привет!"#,
                    " Я рада тебя видеть.",
                    r#" Расскажи, как прошёл твой день?"}]}"#,
                ];
                let frames:Vec<_>=chunks.into_iter().map(|text|format!("data: {}\r\n\r\n",serde_json::json!({"choices":[{"index":0,"delta":{"content":text},"finish_reason":null}]}))).chain(std::iter::once(format!("data: {}\r\n\r\ndata: [DONE]\r\n\r\n",serde_json::json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]})))).collect();
                let len: usize = frames.iter().map(String::len).sum();
                write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n").unwrap();
                socket.flush().unwrap();
                for frame in frames {
                    gate.recv_timeout(Duration::from_secs(180)).unwrap();
                    socket.write_all(frame.as_bytes()).unwrap();
                    socket.flush().unwrap();
                }
            }
        });
        let (mut rt, rx) = open(&profile);
        wait_for(&mut rt, &rx, |s| {
            s.selection.is_some() && s.chat.conversation().snapshot().is_some()
        });
        tap(&mut rt, "api-add");
        wait_for(&mut rt, &rx, |s| {
            s.api_ui.selected.is_some() && !s.api_ui.busy()
        });
        let preset = rt.state.api_ui.selected.unwrap();
        let who = rt.state.selection.unwrap().character;
        rt.update_if(|s, _| {
            s.api_ui.choose_template("ollama");
            s.api_ui.field_mut(Field::Endpoint).replace_text(&address);
            s.api_ui
                .field_mut(Field::Model)
                .replace_text("stream-fixture");
            s.api_ui.model_changed();
            s.api_ui.field_mut(Field::Timeout).replace_text("240000");
            s.api_ui.field_mut(Field::Retries).replace_text("0");
            s.api_ui.draft.stream = true;
            s.api_save();
            true
        });
        wait_for(&mut rt, &rx, |s| !s.api_ui.busy());
        assert!(
            rt.state
                .api_ui
                .record()
                .is_some_and(|r| r.configured && r.stream),
            "{:?}",
            rt.state.api_ui.error
        );
        rt.update_if(|s, _| {
            s.dispatch(Command::ActivePreset(preset));
            s.dispatch(Command::AssignAllPresets(
                who,
                neuromita::settings::PresetSelection::Specific(preset),
            ));
            if group {
                s.dispatch(Command::AssignAllPresets(
                    neuromita::character::CharacterId::Kind,
                    neuromita::settings::PresetSelection::Specific(preset),
                ));
            }
            s.dispatch(Command::VoiceInLauncher(false));
            true
        });
        wait_for(&mut rt, &rx, |s| {
            s.chat
                .conversation()
                .snapshot()
                .is_some_and(|v| v.model.as_ref().is_ok_and(|m| m == "stream-fixture"))
                && s.settings
                    .as_ref()
                    .is_some_and(|v| !v.values.voice.in_launcher)
        });
        rt.update_if(|s, _| {
            s.navigate(Page::Sandbox);
            true
        });
        rt.set_viewport((1120.0, 680.0), 1.0);
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let mut video = std::env::var_os(if group {
            "NEUROMITA_TEST_GROUP_RGBA"
        } else if fail_first {
            "NEUROMITA_TEST_ERROR_RGBA"
        } else {
            "NEUROMITA_TEST_STREAM_RGBA"
        })
        .map(|path| {
            use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer};
            let gpu = Gpu::headless();
            let renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
            let target = Offscreen::new(&gpu.device, 1120, 680);
            (
                gpu,
                renderer,
                target,
                BufWriter::new(std::fs::File::create(path).unwrap()),
            )
        });
        type Video = (
            rune::render::Gpu,
            rune::render::Renderer,
            rune::render::Offscreen,
            BufWriter<std::fs::File>,
        );
        let frame_index = std::cell::Cell::new(0usize);
        let frame = |rt: &mut Runtime<State>, video: &mut Option<Video>| {
            rt.frame(1.0 / 20.0);
            if let (Some((outer, _)), Some((inner, _))) = (
                rt.presented("sandbox-streamed-text"),
                rt.presented("sandbox-streamed-label"),
            ) {
                assert!(
                    inner[0] >= outer[0] - 1.0
                        && inner[1] >= outer[1] - 1.0
                        && inner[0] + inner[2] <= outer[0] + outer[2] + 1.0
                        && inner[1] + inner[3] <= outer[1] + outer[3] + 1.0,
                    "stream text escaped its bubble: {inner:?}, {outer:?}"
                );
            }
            let index = frame_index.get();
            frame_index.set(index + 1);
            if group && !index.is_multiple_of(4) {
                return;
            }
            if let Some((gpu, renderer, target, out)) = video {
                renderer.render_runtime_to_offscreen(&gpu.device, &gpu.queue, target, rt);
                out.write_all(&target.read(&gpu.device)).unwrap();
            }
        };
        let mut screenshots = Screenshots::new();
        let private = if group {
            let event = neuromita::api::ChatApi::publish_message(
                who,
                neuromita::request::UserInput::new("Личный диалог".into()).unwrap(),
            )
            .unwrap();
            let other = neuromita::api::ChatApi::publish_message(
                neuromita::character::CharacterId::Kind,
                neuromita::request::UserInput::new("Только для доброй Миты".into()).unwrap(),
            )
            .unwrap();
            rt.update_if(|s, _| {
                s.dispatch(Command::Refresh);
                true
            });
            wait_for(&mut rt, &rx, |s| {
                s.chat.conversation().snapshot().is_some_and(|v| {
                    v.messages.iter().any(|m| m.event_id == event)
                        && v.messages.iter().any(|m| m.event_id == other)
                })
            });
            assert!(
                rt.state
                    .chat
                    .conversation()
                    .snapshot()
                    .unwrap()
                    .actionable_messages
                    .contains(&event)
            );
            assert!(
                !rt.state
                    .chat
                    .conversation()
                    .snapshot()
                    .unwrap()
                    .actionable_messages
                    .contains(&other)
            );
            for _ in 0..8 {
                frame(&mut rt, &mut video);
            }
            tap(&mut rt, "sandbox-character-trigger");
            for _ in 0..12 {
                frame(&mut rt, &mut video);
            }
            assert!(rt.presented("sandbox-character-check-Kind").is_none());
            screenshots.capture(&mut rt, "sandbox-single-selector");
            tap(&mut rt, "sandbox-group-toggle");
            for _ in 0..8 {
                frame(&mut rt, &mut video);
            }
            assert!(rt.presented("sandbox-character-check-Kind").is_some());
            tap(&mut rt, "sandbox-character-Kind");
            for _ in 0..8 {
                frame(&mut rt, &mut video);
            }
            assert_eq!(rt.state.sandbox_ui.roster_draft().unwrap().len(), 2);
            tap(&mut rt, "sandbox-character-Cappie");
            for _ in 0..8 {
                frame(&mut rt, &mut video);
            }
            assert_eq!(rt.state.sandbox_ui.roster_draft().unwrap().len(), 3);
            tap(&mut rt, "sandbox-character-Cappie");
            assert!(rt.presented("sandbox-group-apply").is_none());
            screenshots.capture(&mut rt, "sandbox-group-selector");
            rt.pointer_down(1000.0, 590.0);
            rt.pointer_up(1000.0, 590.0);
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
            assert!(!rt.state.sandbox_ui.character_menu_open());
            wait_for(&mut rt, &rx, |s| {
                s.chat
                    .conversation()
                    .snapshot()
                    .and_then(|v| v.group.as_ref())
                    .is_some_and(|g| g.roster.len() == 2)
            });
            assert_eq!(
                rt.state
                    .chat
                    .conversation()
                    .snapshot()
                    .unwrap()
                    .messages
                    .iter()
                    .map(|m| m.event_id)
                    .collect::<Vec<_>>(),
                vec![event, other]
            );
            assert!(rt.presented("sandbox-participants-current").is_none());
            Some((event, other))
        } else {
            None
        };
        // Request updates come from the loopback SSE provider.
        for _ in 0..10 {
            frame(&mut rt, &mut video);
        }
        let (x, y) = rt.find("chat-input").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.paste("Привет, Мита! Как ты сегодня?".to_owned());
        if image {
            let path = profile.0.join("player-image.png");
            std::fs::write(&path, include_bytes!("../../../assets/avatars/crazy.png")).unwrap();
            let origin = rt.state.origin().unwrap();
            rt.update_if(|s, _| {
                s.stage_file(origin, path);
                true
            });
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
            assert!(rt.presented("sandbox-file-staged").is_some());
            assert!(rt.state.sandbox_ui.file.is_some());
            screenshots.capture(&mut rt, "sandbox-group-image-staged");
        }
        for _ in 0..14 {
            frame(&mut rt, &mut video);
        }
        if group {
            let (x, y) = rt.find("chat-send").unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
        } else {
            rt.key(rune::KeyEvent {
                key: rune::Key::Enter,
                mods: Default::default(),
            });
        }
        let pump =
            |rt: &mut Runtime<State>, video: &mut Option<Video>, ready: &dyn Fn(&State) -> bool| {
                let deadline = Instant::now() + Duration::from_secs(90);
                while !ready(&rt.state) {
                    assert!(
                        Instant::now() < deadline,
                        "stream fixture timed out: {:?}; {:?}",
                        rt.state.error,
                        rt.state.chat.conversation().snapshot().map(|v| &v.requests)
                    );
                    if let Ok(update) = rx.recv_timeout(Duration::from_millis(15)) {
                        for update in std::iter::once(update).chain(rx.try_iter().take(512)) {
                            if update.rune_route().is_some() {
                                rt.update_if(|s, tx| s.apply_rendered(update, tx));
                            }
                        }
                    }
                    frame(rt, video);
                }
            };
        let latest = |s: &State| -> Option<Arc<neuromita::request::RequestSnapshot>> {
            s.chat
                .conversation()
                .snapshot()?
                .requests
                .requests
                .last()
                .map(|r| r.snapshot.clone())
        };
        pump(&mut rt, &mut video, &|s| {
            latest(s).is_some_and(|r| {
                matches!(
                    r.state,
                    RequestState::Processing(ProcessingStage::GeneratingText)
                ) && (!group
                    || s.chat
                        .conversation()
                        .snapshot()
                        .and_then(|v| v.group.as_ref())
                        .and_then(|g| g.turn.as_ref())
                        .is_some_and(|t| t.request == Some(r.metadata.id)))
            })
        });
        assert!(rt.presented("chat-progress").is_some());
        assert!(rt.presented("sandbox-streamed-text").is_none());
        for _ in 0..24 {
            frame(&mut rt, &mut video);
        }
        if fail_first {
            let first = latest(&rt.state).unwrap().metadata.id;
            advance.send(()).unwrap();
            pump(&mut rt, &mut video, &|s| {
                latest(s).is_some_and(|r| {
                    matches!(
                        r.state,
                        RequestState::Finished(RequestOutcome::TextGenerationFailed(_))
                    )
                })
            });
            assert!(rt.presented("sandbox-request-error").is_some());
            assert!(rt.presented("sandbox-streamed-text").is_none());
            assert_eq!(
                rt.state
                    .chat
                    .conversation()
                    .snapshot()
                    .unwrap()
                    .messages
                    .len(),
                1
            );
            for _ in 0..28 {
                frame(&mut rt, &mut video);
            }
            let (x, y) = rt.find("chat-input").unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.paste("Ничего страшного, попробуем ещё раз.".to_owned());
            for _ in 0..12 {
                frame(&mut rt, &mut video);
            }
            let (x, y) = rt.find("chat-send").unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            pump(&mut rt, &mut video, &|s| {
                latest(s).is_some_and(|r| {
                    r.metadata.id != first
                        && matches!(
                            r.state,
                            RequestState::Processing(ProcessingStage::GeneratingText)
                        )
                })
            });
            let second = latest(&rt.state).unwrap().metadata.id;
            stream_ready
                .recv_timeout(Duration::from_secs(10))
                .expect("fixture must receive the retry before cancellation");
            for _ in 0..20 {
                frame(&mut rt, &mut video);
            }
            assert!(rt.presented("sandbox-request-error").is_none());
            assert_eq!(
                rt.state
                    .chat
                    .conversation()
                    .snapshot()
                    .unwrap()
                    .messages
                    .len(),
                2
            );
            let (x, y) = rt.find("chat-send").unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            pump(&mut rt, &mut video, &|s| {
                latest(s).is_some_and(|r| matches!(r.state, RequestState::Cancelled))
            });
            advance.send(()).unwrap();
            assert!(rt.presented("sandbox-request-stopped").is_some());
            assert!(rt.presented("chat-retry").is_some());
            for _ in 0..24 {
                frame(&mut rt, &mut video);
            }
            let (x, y) = rt.find("chat-retry").unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            pump(&mut rt, &mut video, &|s| {
                latest(s).is_some_and(|r| {
                    r.metadata.id != second
                        && matches!(
                            r.state,
                            RequestState::Processing(ProcessingStage::GeneratingText)
                        )
                })
            });
            for _ in 0..20 {
                frame(&mut rt, &mut video);
            }
            assert!(rt.presented("sandbox-request-stopped").is_none());
            assert_eq!(
                rt.state
                    .chat
                    .conversation()
                    .snapshot()
                    .unwrap()
                    .messages
                    .len(),
                2
            );
        }
        let rounds = if group { 2 } else { 1 };
        for round in 0..rounds {
            let current = latest(&rt.state).unwrap().metadata.id;
            let history = rt.state.chat.conversation().snapshot().unwrap();
            let mut at = history.at;
            let mut messages = Arc::clone(&history.messages);
            let mut actionable = Arc::clone(&history.actionable_messages);
            let mut participants = Arc::clone(&history.participants);
            let mut effects = Arc::clone(&history.accepted_replies);
            let mut revision = history.requests.revision;
            let mut shared_ticks = 0;
            let mut advanced_ticks = 0;
            for text in ["Привет!", "рада тебя видеть", "прошёл твой день"]
            {
                advance.send(()).unwrap();
                pump(&mut rt, &mut video, &|s| {
                    latest(s).is_some_and(|r| {
                        r.streamed_text.as_deref().is_some_and(|v| v.contains(text))
                    })
                });
                let observed = rt.state.chat.conversation().snapshot().unwrap();
                if observed.at == at {
                    assert!(Arc::ptr_eq(&messages, &observed.messages));
                    assert!(Arc::ptr_eq(&actionable, &observed.actionable_messages));
                    assert!(Arc::ptr_eq(&participants, &observed.participants));
                    assert!(Arc::ptr_eq(&effects, &observed.accepted_replies));
                    shared_ticks += 1;
                } else {
                    // Independent canonical observations may advance the Timeline during generation.
                    // Never pin a durable history snapshot to a provisional request's lifetime.
                    println!(
                        "SSE durable fence advanced during progress: {} -> {}",
                        at.through, observed.at.through
                    );
                    assert!(!Arc::ptr_eq(&messages, &observed.messages));
                    assert!(!Arc::ptr_eq(&actionable, &observed.actionable_messages));
                    at = observed.at;
                    messages = Arc::clone(&observed.messages);
                    actionable = Arc::clone(&observed.actionable_messages);
                    participants = Arc::clone(&observed.participants);
                    effects = Arc::clone(&observed.accepted_replies);
                    advanced_ticks += 1;
                }
                assert!(observed.requests.revision > revision);
                revision = observed.requests.revision;
                assert!(rt.presented("sandbox-streamed-text").is_some());
                let revealing = |rt: &Runtime<State>| {
                    rt.elements()
                        .iter()
                        .any(|e| e.key.as_deref() == Some("sandbox-streamed-label") && e.revealing)
                };
                assert!(
                    revealing(&rt),
                    "new provider chunk should have a live word fade"
                );
                for _ in 0..12 {
                    frame(&mut rt, &mut video);
                }
                assert!(
                    !revealing(&rt),
                    "word fade should settle between provider chunks"
                );
            }
            assert!(
                shared_ticks > 0,
                "fixture did not exercise unchanged-fence streaming"
            );
            advance.send(()).unwrap();
            pump(&mut rt, &mut video, &|s| {
                s.chat.conversation().snapshot().is_some_and(|v| {
                    v.messages.iter().any(|m| {
                        m.role == MessageRole::Assistant
                            && m.request_id == Some(current)
                            && m.content.contains("прошёл твой день")
                    })
                })
            });
            let accepted = rt.state.chat.conversation().snapshot().unwrap();
            assert_ne!(accepted.at, at);
            assert!(!Arc::ptr_eq(&messages, &accepted.messages));
            assert!(!Arc::ptr_eq(&actionable, &accepted.actionable_messages));
            println!(
                "SSE round {round}: {shared_ticks} unchanged-fence observations reused all 4 history payloads, {advanced_ticks} changed-fence observations refreshed; durable acceptance invalidated projection"
            );
            if group && round + 1 < rounds {
                pump(&mut rt, &mut video, &|s| {
                    latest(s).is_some_and(|r| {
                        r.metadata.id != current
                            && matches!(
                                r.state,
                                RequestState::Processing(ProcessingStage::GeneratingText)
                            )
                    }) && s
                        .chat
                        .conversation()
                        .snapshot()
                        .and_then(|v| v.group.as_ref())
                        .and_then(|g| g.turn.as_ref())
                        .is_some_and(|t| t.request.is_some_and(|id| id != current))
                });
                for _ in 0..18 {
                    frame(&mut rt, &mut video);
                }
                if media_retry {
                    let failed_id = latest(&rt.state).unwrap().metadata.id;
                    advance.send(()).unwrap();
                    pump(&mut rt, &mut video, &|s| {
                        s.chat
                            .conversation()
                            .snapshot()
                            .and_then(|v| v.group.as_ref())
                            .and_then(|g| g.turn.as_ref())
                            .is_some_and(|t| t.retryable && !t.busy())
                    });
                    assert!(rt.presented("chat-group-retry").is_some());
                    assert_eq!(
                        rt.state
                            .chat
                            .conversation()
                            .snapshot()
                            .unwrap()
                            .messages
                            .iter()
                            .filter(|m| m.role == MessageRole::Assistant)
                            .count(),
                        1
                    );
                    tap(&mut rt, "chat-group-retry");
                    pump(&mut rt, &mut video, &|s| {
                        latest(s).is_some_and(|r| {
                            r.metadata.id != failed_id
                                && matches!(
                                    r.state,
                                    RequestState::Processing(ProcessingStage::GeneratingText)
                                )
                        }) && s
                            .chat
                            .conversation()
                            .snapshot()
                            .and_then(|v| v.group.as_ref())
                            .and_then(|g| g.turn.as_ref())
                            .is_some_and(|t| t.request.is_some_and(|id| id != failed_id))
                    });
                }
            }
        }
        pump(&mut rt, &mut video, &|s| {
            latest(s).is_some_and(|r| {
                matches!(r.state, RequestState::Finished(RequestOutcome::Success(_)))
            }) && (!group
                || s.chat
                    .conversation()
                    .snapshot()
                    .and_then(|v| v.group.as_ref())
                    .and_then(|g| g.turn.as_ref())
                    .is_some_and(|t| {
                        matches!(t.phase, neuromita::presentation::GroupPhase::Completed)
                    }))
        });
        for _ in 0..30 {
            frame(&mut rt, &mut video);
        }
        assert!(rt.presented("chat-progress").is_none());
        assert!(rt.presented("sandbox-streamed-text").is_none());
        let messages = &rt.state.chat.conversation().snapshot().unwrap().messages;
        assert_eq!(
            messages
                .iter()
                .filter(|m| m.role == MessageRole::Assistant)
                .count(),
            if group { 2 } else { 1 }
        );
        assert_eq!(
            messages
                .iter()
                .filter(|m| m.role == MessageRole::User)
                .count(),
            if group {
                3
            } else if fail_first {
                2
            } else {
                1
            }
        );
        if image {
            let visual: Vec<_> = messages
                .iter()
                .filter(|m| m.fields.get("provenance").is_some())
                .collect();
            assert_eq!(visual.len(), 1);
            assert_eq!(
                visual[0].fields["provenance"],
                serde_json::json!({"source":"file","perspective":"player","representation":"frame","trigger":"explicit_send"})
            );
        }
        let opened_image = if image && !group {
            let item = messages
                .iter()
                .find(|m| m.role == MessageRole::User)
                .unwrap();
            let parts = neuromita::timeline::domain::parse_message_content(&item.fields["content"])
                .unwrap();
            assert_eq!(
                parts.iter().filter(|part| part.asset().is_some()).count(),
                1
            );
            assert!(rt.state.sandbox_ui.file.is_none());
            let index = parts
                .iter()
                .position(|part| {
                    matches!(
                        part,
                        neuromita::timeline::domain::TimelineMessagePart::Image { .. }
                    )
                })
                .unwrap();
            Some((item.event_id, index))
        } else {
            None
        };
        if let Some((first, other)) = private {
            let roster = rt.state.chat_roster().unwrap();
            assert!(messages.iter().skip(2).all(|m| roster.matches_message(m)));
            assert_eq!(
                messages
                    .iter()
                    .filter_map(|m| m
                        .speaker
                        .as_deref()
                        .and_then(neuromita::character::CharacterId::parse))
                    .collect::<std::collections::BTreeSet<_>>()
                    .len(),
                2
            );
            assert_eq!(messages[0].event_id, first);
            assert_eq!(messages[1].event_id, other);
            if media_retry {
                let shared = messages
                    .iter()
                    .skip(2)
                    .find(|m| m.role == MessageRole::User)
                    .unwrap();
                let parts =
                    neuromita::timeline::domain::parse_message_content(&shared.fields["content"])
                        .unwrap();
                assert_eq!(parts.iter().filter(|p| p.asset().is_some()).count(), 1);
            }
            let ids = messages.iter().map(|m| m.event_id).collect::<Vec<_>>();
            assert!(
                rt.presented(&format!("sandbox-participants-{}", first.0))
                    .is_some()
            );
            assert!(rt.presented("sandbox-participants-current").is_some());
            assert!(
                rt.presented(&format!("sandbox-participants-{}", messages[2].event_id.0))
                    .is_some()
            );
            for message in messages.iter().skip(3) {
                assert!(
                    rt.presented(&format!("sandbox-participants-{}", message.event_id.0))
                        .is_none()
                );
            }
            screenshots.capture(&mut rt, "sandbox-unified-history");
            tap(&mut rt, "sandbox-character-trigger");
            tap(&mut rt, "sandbox-group-toggle");
            tap(&mut rt, "sandbox-character-choice-item-Kind");
            wait_for(&mut rt, &rx, |s| {
                s.chat.conversation().snapshot().is_some_and(|v| {
                    v.group.is_none() && v.character == neuromita::character::CharacterId::Kind
                })
            });
            assert_eq!(
                rt.state
                    .chat
                    .conversation()
                    .snapshot()
                    .unwrap()
                    .messages
                    .iter()
                    .map(|m| m.event_id)
                    .collect::<Vec<_>>(),
                ids
            );
            assert!(
                !rt.state
                    .chat
                    .conversation()
                    .snapshot()
                    .unwrap()
                    .actionable_messages
                    .contains(&first)
            );
            assert!(
                rt.state
                    .chat
                    .conversation()
                    .snapshot()
                    .unwrap()
                    .actionable_messages
                    .contains(&other)
            );
            screenshots.capture(&mut rt, "sandbox-switched-history");
        }
        if let Some((event, part)) = opened_image {
            rt.update_if(|s, _| {
                s.sandbox_open_image(event, part);
                true
            });
            wait_for(&mut rt, &rx, |s| {
                s.sandbox_ui
                    .messages
                    .image
                    .as_ref()
                    .is_some_and(|v| v.result.is_some())
            });
            let image = rt
                .state
                .sandbox_ui
                .messages
                .image
                .as_ref()
                .unwrap()
                .result
                .as_ref()
                .unwrap()
                .as_ref()
                .unwrap()
                .clone();
            let deadline = Instant::now() + Duration::from_secs(5);
            while !image.is_ready() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            assert!(image.is_ready() && image.error().is_none());
            rt.update_if(|_, _| true);
            screenshots.capture(&mut rt, "sandbox-image-viewer");
            rt.update_if(|s, _| {
                s.sandbox_ui.messages.image.clear();
                true
            });
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
        }
        assert!(rt.state.chat.composer().editor().text.is_empty());
        if !group && !fail_first && !image {
            tap(&mut rt, "sandbox-inspector-toggle");
            tap(&mut rt, "sandbox-inspector-debug");
            tap_select_option(&mut rt, "sandbox-debug-request");
            assert!(
                rt.state.sandbox_ui.diagnostics.open,
                "last-request action should open the viewer"
            );
            wait_for(&mut rt, &rx, |s| s.sandbox_ui.diagnostics.ready());
            let trace = rt
                .state
                .sandbox_ui
                .diagnostics
                .view()
                .expect("actual native request trace");
            assert!(trace.complete && trace.prompt.is_some());
            assert_eq!(
                trace.provider_request.as_ref().unwrap().model.text,
                "stream-fixture"
            );
            assert!(trace.provider_response.as_ref().unwrap().complete);
            assert!(rt.find("sandbox-diagnostics-dialog").is_some());
            screenshots.capture(&mut rt, "diagnostic-context");
            tap(&mut rt, "diagnostic-tab-request");
            tap(&mut rt, "diagnostic-block-1");
            let clipboard = rune::clipboard::memory();
            rt.use_clipboard(&clipboard);
            tap(&mut rt, "diagnostic-copy-block");
            assert!(clipboard.text().unwrap().contains("stream-fixture"));
            screenshots.capture(&mut rt, "diagnostic-request");
            tap(&mut rt, "diagnostic-tab-response");
            screenshots.capture(&mut rt, "diagnostic-response");
            tap(&mut rt, "diagnostic-copy-response");
            assert!(clipboard.text().unwrap().contains("response"));
            tap(&mut rt, "diagnostic-tab-request");
            tap(&mut rt, "diagnostic-block-0");
            screenshots.capture(&mut rt, "diagnostic-usage");
            tap(&mut rt, "diagnostic-copy-all");
            let full: serde_json::Value = serde_json::from_str(&clipboard.text().unwrap()).unwrap();
            assert_eq!(full["provider_request"]["model"]["text"], "stream-fixture");
            rt.key(rune::KeyEvent {
                key: rune::Key::Escape,
                mods: Default::default(),
            });
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
            assert!(!rt.state.sandbox_ui.diagnostics.open);
        }
        if let Some((_, _, _, out)) = &mut video {
            out.flush().unwrap();
        }
        server.join().unwrap();
    }

    #[test]
    fn sandbox_message_design_and_native_mutations() {
        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        use super::super::{features::chat::ChangePhase, settings_state::Edit};
        use neuromita::{
            api::ChatApi, character::CharacterId, request::UserInput,
            settings::StructuredDisplayMode, timeline::domain::MessageRole, turn::ResponseSegment,
        };
        let profile =
            Profile(std::env::temp_dir().join(format!("rune-message-{}", uuid::Uuid::new_v4())));
        std::fs::create_dir(&profile.0).unwrap();
        let (mut rt, rx) = open(&profile);
        let mut screenshots = Screenshots::new();
        wait_for(&mut rt, &rx, |s| {
            s.selection.is_some()
                && s.chat.conversation().snapshot().is_some()
                && s.settings.is_some()
        });
        rt.update_if(|s, _| {
            s.select_settings_tab(super::super::settings_state::Tab::General);
            s.settings_ui.expanded.insert("chat", true);
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        rt.update_if(|_, tx| {
            tx.scroll_into_view("chat-font-up");
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let old_font = rt
            .state
            .settings
            .as_ref()
            .unwrap()
            .values
            .interface
            .font_size;
        tap(&mut rt, "chat-font-up");
        wait_for(&mut rt, &rx, |s| {
            s.settings.as_ref().is_some_and(|v| {
                v.values.interface.font_size == old_font + 1
                    && v.persisted_revision == Some(v.revision)
            }) && !s.settings_locked()
        });
        screenshots.capture_at(&mut rt, "chat-font-settings", Some("chat-font-up"));
        rt.update_if(|s, _| {
            s.edit_settings(Edit::Structured(StructuredDisplayMode::Brief));
            true
        });
        wait_for(&mut rt, &rx, |s| {
            s.settings.as_ref().is_some_and(|v| {
                v.values.interface.structured_display == StructuredDisplayMode::Brief
            }) && !s.settings_locked()
        });
        let who = rt.state.selection.unwrap().character;
        let event = ChatApi::publish_message(
            who,
            UserInput::new("Проверка оформления сообщения".into()).unwrap(),
        )
        .unwrap();
        rt.update_if(|s, _| {
            s.navigate(Page::Sandbox);
            s.dispatch(Command::Refresh);
            true
        });
        wait_for(&mut rt, &rx, |s| {
            s.chat
                .conversation()
                .snapshot()
                .is_some_and(|v| v.messages.iter().any(|m| m.event_id == event))
        });
        let key = format!("sandbox-bubble-{}-0", event.0);
        assert!(rt.presented(&key).unwrap().0[2] <= 600.1);
        let (x, y) = rt.find(&key).unwrap();
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert!(rt.find("sandbox-message-copy").is_some());
        let clipboard = rune::clipboard::memory();
        rt.use_clipboard(&clipboard);
        tap(&mut rt, "sandbox-message-copy");
        assert_eq!(
            clipboard.text().as_ref().map(|text| text.as_str()),
            Some("Проверка оформления сообщения")
        );
        let (x, y) = rt.find(&key).unwrap();
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        tap(&mut rt, "sandbox-message-edit");
        tap(&mut rt, "sandbox-message-edit-input");
        rt.key(rune::KeyEvent {
            key: rune::Key::Command('a'),
            mods: rune::Mods {
                cmd: true,
                ..Default::default()
            },
        });
        rt.paste("Исправленное сообщение".to_owned());
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert_eq!(
            rt.state
                .sandbox_ui
                .messages
                .edit
                .as_ref()
                .unwrap()
                .text
                .text,
            "Исправленное сообщение"
        );
        tap(&mut rt, "sandbox-message-edit-save");
        wait_for(&mut rt, &rx, |s| {
            s.chat
                .operations()
                .change()
                .is_some_and(|c| matches!(c.phase, ChangePhase::Confirm(_)))
        });
        tap(&mut rt, "sandbox-change-abort");
        wait_for(&mut rt, &rx, |s| s.chat.operations().change().is_none());
        assert_eq!(
            rt.state
                .sandbox_ui
                .messages
                .edit
                .as_ref()
                .unwrap()
                .text
                .text,
            "Исправленное сообщение"
        );
        tap(&mut rt, "sandbox-message-edit-save");
        wait_for(&mut rt, &rx, |s| {
            s.chat
                .operations()
                .change()
                .is_some_and(|c| matches!(c.phase, ChangePhase::Confirm(_)))
        });
        let concurrent = ChatApi::publish_message(
            who,
            UserInput::new("Параллельное сообщение".into()).unwrap(),
        )
        .unwrap();
        tap(&mut rt, "sandbox-change-confirm");
        wait_for(&mut rt, &rx, |s| {
            s.chat.operations().change().is_none()
                && s.chat
                    .conversation()
                    .snapshot()
                    .is_some_and(|v| v.messages.iter().any(|m| m.event_id == concurrent))
        });
        assert_eq!(
            rt.state
                .sandbox_ui
                .messages
                .edit
                .as_ref()
                .unwrap()
                .text
                .text,
            "Исправленное сообщение"
        );
        assert!(rt.state.error.is_some());
        tap(&mut rt, "sandbox-message-edit-save");
        wait_for(&mut rt, &rx, |s| {
            s.chat
                .operations()
                .change()
                .is_some_and(|c| matches!(c.phase, ChangePhase::Confirm(_)))
        });
        tap(&mut rt, "sandbox-change-confirm");
        wait_for(&mut rt, &rx, |s| {
            s.chat.operations().change().is_none()
                && s.chat.conversation().snapshot().is_some_and(|v| {
                    v.messages
                        .iter()
                        .any(|m| m.content == "Исправленное сообщение")
                })
        });
        assert!(rt.state.sandbox_ui.messages.edit.is_none());
        let saved = rt
            .state
            .chat
            .conversation()
            .snapshot()
            .unwrap()
            .messages
            .clone();
        let mut reply = (*saved[0]).clone();
        reply.event_id = neuromita::timeline::EventId(uuid::Uuid::new_v4());
        reply.role = MessageRole::Assistant;
        reply.speaker = Some(CharacterId::Crazy.as_str().into());
        let segments = vec![
            ResponseSegment {
                text: "Привет! Как твои дела?".into(),
                emotions: vec!["joy".into()],
                ..Default::default()
            },
            ResponseSegment {
                text: "И тебе привет, Мила!".into(),
                target: Some("Mila".into()),
                ..Default::default()
            },
        ];
        reply.content = segments
            .iter()
            .map(|s| s.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        reply
            .fields
            .insert("content".into(), serde_json::to_value(segments).unwrap());
        let reply_id = reply.event_id;
        rt.update_if(move |s, tx| {
            s.chat.conversation_fixture().edit_snapshot(|snapshot| {
                Arc::make_mut(&mut snapshot.messages).push(Arc::new(reply));
                Arc::make_mut(&mut snapshot.accepted_replies).insert(
                    reply_id,
                    neuromita::character::AcceptedReplyDetails {
                        state_change: Some(neuromita::character::state::CharacterStateDelta {
                            attitude: 2.5,
                            boredom: -1.0,
                            stress: 0.0,
                        }),
                        effects: vec![
                            neuromita::character::AcceptedReplyEffect::Memory(
                                neuromita::memory::MemoryChange::Upsert(
                                    neuromita::memory::MemoryRecord::fact(
                                        neuromita::memory::MemoryId::new(),
                                        neuromita::memory::MemoryPriority::Normal,
                                        "Принятая запись памяти",
                                    ),
                                ),
                            ),
                            neuromita::character::AcceptedReplyEffect::Memory(
                                neuromita::memory::MemoryChange::UpsertRelation(
                                    neuromita::memory::MemoryRelation {
                                        subject: "Мита".into(),
                                        predicate: "помнит".into(),
                                        object: "Игрок".into(),
                                    },
                                ),
                            ),
                            neuromita::character::AcceptedReplyEffect::ReminderToolResult(
                                "Напоминание создано".into(),
                            ),
                            neuromita::character::AcceptedReplyEffect::ReminderDeleted(
                                neuromita::reminders::ReminderDeletion {
                                    reminder_id: neuromita::reminders::ReminderId(
                                        uuid::Uuid::new_v4(),
                                    ),
                                    number: 3,
                                },
                            ),
                        ],
                    },
                );
            });
            tx.scroll_to_bottom_instant("chat-scroll");
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let disclosure = format!("sandbox-structured-{}", reply_id.0);
        let body = format!("sandbox-structured-body-{}", reply_id.0);
        assert!(
            rt.presented(&format!("sandbox-bubble-{}-1", reply_id.0))
                .is_some()
        );
        assert!(rt.presented(&body).is_none());
        screenshots.capture_at(&mut rt, "sandbox-messages-collapsed", Some(&disclosure));
        tap(&mut rt, &disclosure);
        assert!(rt.state.sandbox_ui.messages.expanded(reply_id));
        assert!(rt.presented(&body).is_some());
        for kind in ["memory", "graph", "reminder tool result", "schedule"] {
            let key = format!("sandbox-effect-{}-{kind}", reply_id.0);
            assert!(
                rt.presented(&key).is_none(),
                "internal effect exposed as a model response: {key}"
            );
        }
        let avatar = format!("sandbox-avatar-{}", reply_id.0);
        for viewport in [(1440.0, 900.0), (1120.0, 680.0)] {
            rt.set_viewport(viewport, 1.0);
            rt.update(|_, tx| tx.scroll_into_view(&avatar));
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
            let area = rt.presented(&avatar).unwrap().0;
            let history = rt.presented("chat-scroll").unwrap().0;
            assert_eq!(area[2], area[3], "portrait must retain a square frame");
            assert!(
                area[0] >= history[0]
                    && area[1] >= history[1]
                    && area[0] + area[2] <= history[0] + history[2]
                    && area[1] + area[3] <= history[1] + history[3],
                "portrait clipped by the history pane at {viewport:?}: {area:?}, {history:?}"
            );
        }
        screenshots.capture_at(&mut rt, "sandbox-messages-brief", Some(&avatar));
        rt.update_if(|s, _| {
            std::sync::Arc::make_mut(s.settings.as_mut().unwrap())
                .values
                .interface
                .structured_display = StructuredDisplayMode::Json;
            true
        });
        screenshots.capture_at(&mut rt, "sandbox-messages-json", Some(&disclosure));
        let changes_key = format!("sandbox-structured-changes-{}", reply_id.0);
        rt.frame(0.016);
        assert!(rt.presented(&body).is_some());
        assert!(rt.presented(&changes_key).is_none());
        rt.update_if(|s, _| {
            s.locale = neuromita::localization::LocaleId::english();
            true
        });
        screenshots.capture_at(&mut rt, "sandbox-messages-json-en", Some(&body));
        rt.update_if(move |s, _| {
            s.chat.conversation_fixture().edit_snapshot(|snapshot| {
                snapshot.messages = saved;
                Arc::make_mut(&mut snapshot.accepted_replies).remove(&reply_id);
            });
            true
        });
    }

    fn wait_thumbnail(
        rt: &mut Runtime<State>,
        rx: &mpsc::Receiver<Update>,
        key: &super::super::features::chat::media::ThumbnailKey,
    ) {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(result) = rt.state.sandbox_ui.messages.thumbnails.get(key) {
                let image = result.as_ref().expect("native thumbnail read");
                if image.is_ready() {
                    assert!(image.error().is_none());
                    break;
                }
            }
            assert!(
                Instant::now() < deadline,
                "thumbnail never became ready: {key:?}"
            );
            if let Ok(update) = rx.recv_timeout(Duration::from_millis(50))
                && update.rune_route().is_some()
            {
                rt.update_if(|s, _| s.apply(update));
            }
            rt.frame(0.016);
        }
        rt.update_if(|_, _| true);
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
    }

    #[cfg(unix)]
    #[test]
    #[ignore = "requires FFmpeg in PATH; synthetic DirectShow and screen inputs"]
    fn capture_settings_select_stable_device_and_apply_independent_encoding() {
        use neuromita::{settings::SettingsArea, video_capture::VideoCapture};
        use std::os::unix::fs::PermissionsExt;
        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        let profile = Profile(
            std::env::temp_dir().join(format!("rune-capture-settings-{}", uuid::Uuid::new_v4())),
        );
        std::fs::create_dir(&profile.0).unwrap();
        let executable = profile.0.join("capture-fixture.sh");
        std::fs::write(&executable,r#"#!/bin/sh
[ "$1" = -hide_banner ] && [ "$2" = -nostdin ] || exit 91
shift 2
if [ "$1" = -f ] && [ "$2" = dshow ] && [ "$3" = -list_devices ]; then
  if [ -f "$0.missing" ]; then
    printf '[dshow @ 00] "USB Camera" (video)\n[dshow @ 00]   Alternative name "@device_pnp_first"\n' >&2
  elif [ -f "$0.reversed" ]; then
    printf '[dshow @ 00] "USB Camera" (video)\n[dshow @ 00]   Alternative name "@device_pnp_second"\n[dshow @ 00] "USB Camera" (video)\n[dshow @ 00]   Alternative name "@device_pnp_first"\n' >&2
  else
    printf '[dshow @ 00] "USB Camera" (video)\n[dshow @ 00]   Alternative name "@device_pnp_first"\n[dshow @ 00] "USB Camera" (video)\n[dshow @ 00]   Alternative name "@device_pnp_second"\n' >&2
  fi
  exit 1
elif [ "$1" = -f ] && [ "$2" = dshow ] && [ "$3" = -i ] && [ "$4" = video=@device_pnp_second ]; then
  shift 4
  expected_quality=11
elif [ "$1" = -f ] && [ "$2" = gdigrab ] && [ "$3" = -draw_mouse ] && [ "$4" = 0 ] && [ "$5" = -i ] && [ "$6" = desktop ]; then
  shift 6
  expected_quality=8
else
  exit 92
fi
# Verify the chosen source's encoding quality without requiring physical hardware.
previous=
for arg in "$@"; do
  if [ "$previous" = -q:v ] && [ "$arg" != "$expected_quality" ]; then exit 93; fi
  previous="$arg"
done
exec ffmpeg -hide_banner -nostdin -f lavfi -i color=red:s=64x48 "$@"
"#).unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let capture = VideoCapture::from_binary(executable.clone()).unwrap();
        let (mut rt, rx) = open_with_capture(&profile, Some(capture.clone()));
        wait_for(&mut rt, &rx, |s| {
            s.selection.is_some()
                && s.settings.is_some()
                && s.chat.conversation().snapshot().is_some()
                && s.capture_view().is_some_and(|v| v.available)
        });
        rt.update_if(|s, _| {
            s.select_settings_tab(super::super::settings_state::Tab::Section(
                SettingsArea::Images,
            ));
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        fn click(rt: &mut Runtime<State>, key: &str) {
            let target = key.to_owned();
            rt.update_if(move |_, tx| {
                tx.scroll_into_view(&target);
                true
            });
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
            tap(rt, key);
        }
        assert!(rt.state.sandbox_live() && rt.state.media_idle());
        click(&mut rt, "images-refresh-cameras");
        assert!(
            rt.state.capture_busy(),
            "refresh click did not dispatch: {:?}, {:?}",
            rt.presented("images-refresh-cameras"),
            rt.state.error
        );
        wait_for(&mut rt, &rx, |s| {
            if !s.capture_busy() {
                let v = s.capture_view().unwrap();
                assert_eq!(v.camera_ids.len(), 2, "camera enumeration: {}", v.status);
                true
            } else {
                false
            }
        });
        let mut screenshots = Screenshots::new();
        click(&mut rt, "capture-camera-value");
        screenshots.capture_at(&mut rt, "capture-camera-list", Some("capture-camera-value"));
        tap(&mut rt, "capture-camera-option-1");
        wait_for(&mut rt, &rx, |s| {
            !s.settings_locked()
                && s.settings.as_ref().is_some_and(|v| {
                    v.values.capture.camera.device_id.as_deref() == Some("@device_pnp_second")
                        && v.persisted_revision == Some(v.revision)
                })
        });
        assert!(rt.find("capture-quality-up").is_none());
        assert!(rt.find("images-auto-attach").is_none());
        rt.update_if(|s, _| {
            let mut cfg = s.settings.as_ref().unwrap().values.capture.clone();
            cfg.screen_size = neuromita::settings::CaptureSize {
                width: 48,
                height: 36,
            };
            cfg.camera.size = neuromita::settings::CaptureSize {
                width: 32,
                height: 24,
            };
            cfg.camera.jpeg_quality = 70;
            cfg.camera.interval_ms = 100;
            s.save_standard(neuromita::presentation::StandardSettingsEdit::Capture(cfg));
            true
        });
        wait_for(&mut rt, &rx, |s| {
            !s.settings_locked()
                && s.settings
                    .as_ref()
                    .is_some_and(|v| v.persisted_revision == Some(v.revision))
        });
        assert!(
            rt.state.error.is_none(),
            "capture settings: {:?}",
            rt.state.error
        );
        screenshots.capture_at(
            &mut rt,
            "capture-camera-settings",
            Some("capture-camera-value"),
        );
        rt.update_if(|s, _| {
            s.navigate(Page::Sandbox);
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        tap(&mut rt, "sandbox-toggle-capture");
        assert!(rt.find("sandbox-attachment-menu-item-camera").is_some());
        assert!(rt.find("sandbox-list-cameras").is_none());
        screenshots.capture(&mut rt, "sandbox-attach-menu-webcam");
        tap(&mut rt, "sandbox-attachment-menu-item-camera");
        wait_for(&mut rt, &rx, |s| {
            s.has_capture_preview() && s.sandbox_ui.decoded()
        });
        assert_eq!(
            rt.state.sandbox_ui.images[0].intrinsic_size(),
            Some([32.0, 24.0])
        );
        tap(&mut rt, "sandbox-capture-discard");
        wait_for(&mut rt, &rx, |s| s.media_idle());
        tap(&mut rt, "sandbox-toggle-capture");
        tap(&mut rt, "sandbox-attachment-menu-item-screen");
        wait_for(&mut rt, &rx, |s| {
            s.has_capture_preview() && s.sandbox_ui.decoded()
        });
        assert_eq!(
            rt.state.sandbox_ui.images[0].intrinsic_size(),
            Some([48.0, 36.0])
        );
        tap(&mut rt, "sandbox-capture-discard");
        wait_for(&mut rt, &rx, |s| s.media_idle());
        std::fs::write(executable.with_extension("sh.reversed"), b"").unwrap();
        tap(&mut rt, "sandbox-toggle-capture");
        tap(&mut rt, "sandbox-attachment-menu-item-camera");
        wait_for(&mut rt, &rx, |s| {
            s.has_capture_preview() && s.sandbox_ui.decoded()
        });
        assert_eq!(
            rt.state.sandbox_ui.images[0].intrinsic_size(),
            Some([32.0, 24.0])
        );
        tap(&mut rt, "sandbox-capture-discard");
        wait_for(&mut rt, &rx, |s| s.media_idle());
        std::fs::write(executable.with_extension("sh.missing"), b"").unwrap();
        tap(&mut rt, "sandbox-toggle-capture");
        tap(&mut rt, "sandbox-attachment-menu-item-camera");
        wait_for(&mut rt, &rx, |s| {
            !s.capture_busy()
                && s.capture_view()
                    .is_some_and(|v| v.status.contains("Selected webcam is unavailable"))
        });
        assert!(!rt.state.has_capture_preview());
        assert!(
            rt.state
                .settings
                .as_ref()
                .unwrap()
                .values
                .capture
                .camera
                .device_id
                .is_some()
        );
        drop(rt);
        drop(rx);
        let (rt, rx) = open_with_capture(&profile, Some(capture));
        let c = &rt.state.settings.as_ref().unwrap().values.capture;
        assert_eq!(c.camera.device_id.as_deref(), Some("@device_pnp_second"));
        assert_eq!(
            (
                c.screen_size.width,
                c.screen_size.height,
                c.camera.size.width,
                c.camera.size.height,
                c.camera.jpeg_quality,
                c.camera.interval_ms
            ),
            (48, 36, 32, 24, 70, 100)
        );
        drop(rt);
        drop(rx);
    }

    #[cfg(unix)]
    #[test]
    #[ignore = "requires FFmpeg in PATH; synthetic screen input"]
    fn sandbox_capture_uses_real_native_owner_from_preview_through_persistent_history() {
        run_sandbox_capture_scenario(false);
    }

    #[cfg(unix)]
    #[test]
    #[ignore = "requires FFmpeg in PATH; synthetic DirectShow input"]
    fn sandbox_webcam_uses_real_native_owner_from_preview_through_persistent_history() {
        run_sandbox_capture_scenario(true);
    }

    #[cfg(unix)]
    fn run_sandbox_capture_scenario(webcam: bool) {
        use super::super::api_state::Field;
        use base64::Engine;
        use neuromita::{
            api::ChatApi,
            character::CharacterId,
            request::{RequestOutcome, RequestState, UserInput},
            timeline::domain::{MessageRole, parse_message_content},
            video_capture::VideoCapture,
        };
        use std::io::{BufRead, BufReader};
        use std::os::unix::fs::PermissionsExt;
        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        let profile =
            Profile(std::env::temp_dir().join(format!("rune-capture-{}", uuid::Uuid::new_v4())));
        std::fs::create_dir(&profile.0).unwrap();
        let executable = profile.0.join("capture-fixture.sh");
        std::fs::write(&executable,r#"#!/bin/sh
[ "$1" = -hide_banner ] && [ "$2" = -nostdin ] || exit 91
shift 2
if [ "$1" = -f ] && [ "$2" = dshow ] && [ "$3" = -list_devices ]; then
  printf '[dshow @ 00] "Fixture webcam" (video)\n[dshow @ 00]   Alternative name "@device_pnp_fixture"\n' >&2
  exit 1
elif [ "$1" = -f ] && [ "$2" = dshow ] && [ "$3" = -i ] && [ "$4" = video=@device_pnp_fixture ]; then
  shift 4
elif [ "$1" = -f ] && [ "$2" = gdigrab ] && [ "$3" = -draw_mouse ] && [ "$4" = 0 ] && [ "$5" = -i ] && [ "$6" = desktop ]; then
  shift 6
else
  exit 91
fi
[ ! -f "$0.fail" ] || exit 92
exec ffmpeg -hide_banner -nostdin -f lavfi -i color=red:s=64x48 "$@"
"#).unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
        let capture = VideoCapture::from_binary(executable.clone()).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        listener.set_nonblocking(true).unwrap();
        let (wire, requests) = mpsc::channel();
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let deadline = Instant::now() + Duration::from_secs(60);
                let mut socket = loop {
                    match listener.accept() {
                        Ok((socket, _)) => break socket,
                        Err(e)
                            if e.kind() == std::io::ErrorKind::WouldBlock
                                && Instant::now() < deadline =>
                        {
                            std::thread::sleep(Duration::from_millis(10))
                        }
                        Err(e) => panic!("capture provider: {e}"),
                    }
                };
                socket.set_nonblocking(false).unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(10)))
                    .unwrap();
                let body = {
                    let mut reader = BufReader::new(&mut socket);
                    let mut len = 0;
                    loop {
                        let mut line = String::new();
                        assert!(reader.read_line(&mut line).unwrap() > 0);
                        if line == "\r\n" {
                            break;
                        }
                        if let Some(value) =
                            line.to_ascii_lowercase().strip_prefix("content-length:")
                        {
                            len = value.trim().parse::<usize>().unwrap();
                        }
                    }
                    let mut bytes = vec![0; len];
                    reader.read_exact(&mut bytes).unwrap();
                    serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()
                };
                wire.send(body).unwrap();
                let frames = format!(
                    "data: {}\r\n\r\ndata: {}\r\n\r\ndata: [DONE]\r\n\r\n",
                    serde_json::json!({"choices":[{"index":0,"delta":{"content":"{\"segments\":[{\"text\":\"Кадр получен\"}]}"},"finish_reason":null}]}),
                    serde_json::json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]})
                );
                write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",frames.len(),frames).unwrap();
                socket.flush().unwrap();
            }
        });
        fn assert_wire(
            body: serde_json::Value,
            text: &str,
            parts: &[neuromita::timeline::domain::TimelineMessagePart],
        ) {
            assert_eq!(body["model"], "capture-fixture");
            let message = body["messages"]
                .as_array()
                .unwrap()
                .iter()
                .find(|m| {
                    m["role"] == "user"
                        && m["content"].as_array().is_some_and(|p| {
                            p.iter()
                                .any(|v| v["text"].as_str().is_some_and(|t| t.contains(text)))
                        })
                })
                .expect("capture input reached provider");
            let actual: Vec<_> = message["content"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|p| p["image_url"]["url"].as_str())
                .map(|url| {
                    let bytes = base64::engine::general_purpose::STANDARD
                        .decode(url.strip_prefix("data:image/jpeg;base64,").unwrap())
                        .unwrap();
                    let mut hash = ring::digest::Context::new(&ring::digest::SHA256);
                    hash.update(b"image/jpeg\0");
                    hash.update(&bytes);
                    hash.finish()
                        .as_ref()
                        .iter()
                        .map(|b| format!("{b:02x}"))
                        .collect::<String>()
                })
                .collect();
            let expected: Vec<_> = parts
                .iter()
                .filter_map(|p| p.asset())
                .map(|a| a.digest.clone())
                .collect();
            assert!(!expected.is_empty());
            assert_eq!(actual, expected);
        }
        let (mut rt, rx) = open_with_capture(&profile, Some(capture.clone()));
        let mut screenshots = Screenshots::new();
        wait_for(&mut rt, &rx, |s| {
            s.selection.is_some()
                && s.settings.is_some()
                && s.chat.conversation().snapshot().is_some()
                && s.capture_view().is_some_and(|v| v.available)
        });
        if webcam {
            rt.update_if(|s, _| {
                let mut cfg = s.settings.as_ref().unwrap().values.capture.clone();
                cfg.camera.device_id = Some("@device_pnp_fixture".into());
                s.save_standard(neuromita::presentation::StandardSettingsEdit::Capture(cfg));
                true
            });
            wait_for(&mut rt, &rx, |s| {
                !s.settings_locked()
                    && s.settings.as_ref().is_some_and(|v| {
                        v.values.capture.camera.device_id.as_deref() == Some("@device_pnp_fixture")
                            && v.persisted_revision == Some(v.revision)
                    })
            });
        }
        tap(&mut rt, "api-add");
        wait_for(&mut rt, &rx, |s| {
            s.api_ui.selected.is_some() && !s.api_ui.busy()
        });
        let preset = rt.state.api_ui.selected.unwrap();
        let who = rt.state.selection.unwrap().character;
        rt.update_if(|s, _| {
            s.api_ui.choose_template("ollama");
            s.api_ui.field_mut(Field::Endpoint).replace_text(&address);
            s.api_ui
                .field_mut(Field::Model)
                .replace_text("capture-fixture");
            s.api_ui.model_changed();
            s.api_ui.field_mut(Field::Timeout).replace_text("30000");
            s.api_ui.field_mut(Field::Retries).replace_text("0");
            s.api_ui.draft.stream = true;
            s.api_save();
            true
        });
        wait_for(&mut rt, &rx, |s| !s.api_ui.busy());
        assert!(
            rt.state
                .api_ui
                .record()
                .is_some_and(|r| r.configured && r.stream),
            "{:?}",
            rt.state.api_ui.error
        );
        rt.update_if(|s, _| {
            s.dispatch(Command::ActivePreset(preset));
            s.dispatch(Command::AssignAllPresets(
                who,
                neuromita::settings::PresetSelection::Specific(preset),
            ));
            s.dispatch(Command::VoiceInLauncher(false));
            true
        });
        wait_for(&mut rt, &rx, |s| {
            s.chat
                .conversation()
                .snapshot()
                .is_some_and(|v| v.model.as_ref().is_ok_and(|m| m == "capture-fixture"))
                && s.settings
                    .as_ref()
                    .is_some_and(|v| !v.values.voice.in_launcher)
        });
        let grab = if webcam {
            "sandbox-attachment-menu-item-camera"
        } else {
            "sandbox-attachment-menu-item-screen"
        };
        let expected_source = if webcam { "webcam" } else { "screen" };
        rt.update_if(|s, _| {
            s.navigate(Page::Sandbox);
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let origin = rt.state.origin().unwrap();
        let count = rt
            .state
            .chat
            .conversation()
            .snapshot()
            .unwrap()
            .messages
            .len();
        let before_menu = rt.presented("chat-composer").unwrap().0;
        screenshots.capture(&mut rt, "sandbox-composer-clean");
        tap(&mut rt, "sandbox-toggle-capture");
        assert_eq!(rt.presented("chat-composer").unwrap().0, before_menu);
        assert!(rt.find("sandbox-attachment-menu").is_some());
        assert!(rt.find("sandbox-attachment-menu-item-file").is_some());
        assert!(rt.find("sandbox-attachment-menu-item-camera").is_some());
        assert!(rt.find("sandbox-capture-settings").is_none());
        assert!(rt.find("sandbox-media-scroll").is_none());
        screenshots.capture(&mut rt, "sandbox-attachment-popover");
        rt.key(rune::KeyEvent {
            key: rune::Key::Escape,
            mods: Default::default(),
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert!(!rt.state.sandbox_ui.attach_menu_open());
        assert_eq!(rt.presented("chat-composer").unwrap().0, before_menu);
        tap(&mut rt, "sandbox-toggle-capture");
        let (host, _) = rt.presented("sandbox-chat-host").unwrap();
        rt.pointer_down(host[0] + 4.0, host[1] + 4.0);
        rt.pointer_up(host[0] + 4.0, host[1] + 4.0);
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert!(!rt.state.sandbox_ui.attach_menu_open());
        tap(&mut rt, "sandbox-toggle-capture");
        tap(&mut rt, grab);
        assert!(!rt.state.sandbox_ui.attach_menu_open());
        wait_for(&mut rt, &rx, |s| {
            s.has_capture_preview() && s.sandbox_ui.decoded()
        });
        assert_eq!(rt.state.sandbox_ui.images.len(), 1);
        assert_eq!(
            rt.state
                .chat
                .conversation()
                .snapshot()
                .unwrap()
                .messages
                .len(),
            count
        );
        assert!(rt.presented("sandbox-capture-preview-0").is_none());
        screenshots.capture(&mut rt, "sandbox-native-capture-collapsed");
        tap(&mut rt, "sandbox-capture-preview-toggle");
        assert!(rt.presented("sandbox-capture-preview-0").is_some());
        screenshots.capture(&mut rt, "sandbox-native-capture-preview");
        tap(&mut rt, "sandbox-capture-preview-toggle");
        assert!(rt.presented("sandbox-capture-preview-0").is_none());
        tap(&mut rt, "sandbox-capture-discard");
        wait_for(&mut rt, &rx, |s| {
            !s.has_capture_preview() && !s.capture_busy()
        });
        assert_eq!(
            rt.state
                .chat
                .conversation()
                .snapshot()
                .unwrap()
                .messages
                .len(),
            count
        );
        tap(&mut rt, "sandbox-toggle-capture");
        tap(&mut rt, grab);
        wait_for(&mut rt, &rx, |s| {
            s.has_capture_preview() && s.sandbox_ui.decoded()
        });
        let stale = rt.state.capture_view().unwrap().preview_id.unwrap();
        let other = ChatApi::publish_message(
            origin.character,
            UserInput::new("Concurrent fixture".into()).unwrap(),
        )
        .unwrap();
        rt.update_if(|s, _| {
            s.dispatch(Command::Refresh);
            s.chat
                .composer_mut()
                .editor_mut()
                .replace_text("Не терять черновик");
            s.draft_changed();
            true
        });
        wait_for(&mut rt, &rx, |s| {
            s.chat
                .conversation()
                .snapshot()
                .is_some_and(|v| v.messages.iter().any(|m| m.event_id == other))
        });
        tap(&mut rt, "chat-send");
        wait_for(&mut rt, &rx, |s| {
            s.capture_view().is_some_and(|v| !v.status.is_empty())
                && !s.chat.operations().message_pending()
        });
        assert_eq!(rt.state.capture_view().unwrap().preview_id, Some(stale));
        assert_eq!(rt.state.chat.composer().editor().text, "Не терять черновик");
        tap(&mut rt, "sandbox-capture-discard");
        wait_for(&mut rt, &rx, |s| {
            !s.has_capture_preview() && !s.capture_busy()
        });
        tap(&mut rt, "sandbox-toggle-capture");
        tap(&mut rt, grab);
        wait_for(&mut rt, &rx, |s| {
            s.has_capture_preview() && s.sandbox_ui.decoded()
        });
        rt.update_if(|s, _| {
            s.dispatch(Command::Select(origin, CharacterId::Kind));
            true
        });
        wait_for(&mut rt, &rx, |s| {
            s.selection
                .is_some_and(|v| v.character == CharacterId::Kind)
                && s.chat
                    .conversation()
                    .snapshot()
                    .is_some_and(|v| v.character == CharacterId::Kind)
                && !s.has_capture_preview()
        });
        rt.update_if(|s, _| {
            let o = s.origin().unwrap();
            s.dispatch(Command::Select(o, origin.character));
            true
        });
        wait_for(&mut rt, &rx, |s| {
            s.selection.is_some_and(|v| v.character == origin.character)
                && s.chat
                    .conversation()
                    .snapshot()
                    .is_some_and(|v| v.character == origin.character)
        });
        if !rt.state.sandbox_ui.attach_menu_open() {
            tap(&mut rt, "sandbox-toggle-capture");
        }
        tap(&mut rt, grab);
        wait_for(&mut rt, &rx, |s| {
            s.has_capture_preview() && s.sandbox_ui.decoded()
        });
        rt.update_if(|s, _| {
            s.chat
                .composer_mut()
                .editor_mut()
                .replace_text("Кадры для проверки");
            s.draft_changed();
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        tap(&mut rt, "chat-send");
        wait_for(&mut rt, &rx, |s| {
            !s.has_capture_preview()
                && !s.chat.operations().message_pending()
                && s.chat.conversation().snapshot().is_some_and(|v| {
                    v.requests.requests.iter().any(|r| {
                        matches!(
                            r.snapshot.state,
                            RequestState::Finished(RequestOutcome::Success(_))
                        )
                    })
                })
        });
        let message = rt
            .state
            .chat
            .conversation()
            .snapshot()
            .unwrap()
            .messages
            .iter()
            .find(|m| m.role == MessageRole::User && m.content == "Кадры для проверки")
            .unwrap();
        assert_eq!(
            message.fields["provenance"],
            serde_json::json!({"source":expected_source,"perspective":"player","representation":"frame","trigger":"explicit_send"})
        );
        let id = message.event_id;
        let parts = parse_message_content(&message.fields["content"]).unwrap();
        assert_eq!(
            parts.iter().filter(|part| part.asset().is_some()).count(),
            1
        );
        assert_wire(
            requests.recv_timeout(Duration::from_secs(3)).unwrap(),
            "Кадры для проверки",
            &parts,
        );
        assert!(rt.state.chat.composer().editor().text.is_empty());
        assert!(rt.find("sandbox-buffer-screen-start").is_none());
        assert!(rt.find("sandbox-auto-attach-indicator").is_none());
        std::fs::write(executable.with_extension("sh.fail"), b"").unwrap();
        rt.update_if(|s, _| {
            s.chat
                .composer_mut()
                .editor_mut()
                .replace_text("Только текст");
            s.draft_changed();
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        tap(&mut rt, "chat-send");
        let text_wire = requests
            .recv_timeout(Duration::from_secs(8))
            .expect("text send must not use capture");
        let text = text_wire["messages"].as_array().unwrap().iter().find(|m| {
            m["role"] == "user"
                && m["content"]
                    .as_str()
                    .is_some_and(|v| v.contains("Только текст"))
        });
        assert!(text.is_some(), "text should be sent without a new image");
        wait_for(&mut rt, &rx, |s| !s.chat.operations().message_pending());
        assert!(!rt.state.capture_busy());
        server.join().unwrap();
        drop(rt);
        drop(rx);
        let (mut rt, rx) = open_with_capture(&profile, Some(capture));
        wait_for(&mut rt, &rx, |s| {
            s.chat
                .conversation()
                .snapshot()
                .is_some_and(|v| v.messages.iter().any(|m| m.event_id == id))
        });
        rt.update_if(|s, _| {
            s.navigate(Page::Sandbox);
            true
        });
        let snapshot = rt.state.chat.conversation().snapshot().unwrap();
        let message = snapshot.messages.iter().find(|m| m.event_id == id).unwrap();
        assert_eq!(
            parse_message_content(&message.fields["content"]).unwrap(),
            parts
        );
        assert_eq!(message.fields["provenance"]["source"], expected_source);
        assert!(!rt.state.has_capture_preview());
        rt.update_if(|s, _| {
            s.sandbox_open_image(id, 1);
            true
        });
        wait_for(&mut rt, &rx, |s| {
            s.sandbox_ui.messages.image.as_ref().is_some_and(|v| {
                v.result.as_ref().is_some_and(|r| {
                    r.as_ref()
                        .is_ok_and(|i| i.is_ready() && i.error().is_none())
                })
            })
        });
        screenshots.capture(&mut rt, "sandbox-native-capture-reopened");
    }

    #[test]
    fn rag_mode_hover_explains_fusion_without_selecting_it() {
        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        let profile =
            Profile(std::env::temp_dir().join(format!("rune-rag-hover-{}", uuid::Uuid::new_v4())));
        std::fs::create_dir(&profile.0).unwrap();
        let (mut rt, rx) = open(&profile);
        wait_for(&mut rt, &rx, |s| {
            s.selection.is_some() && s.settings.is_some()
        });
        rt.update_if(|s, _| {
            s.select_settings_tab(super::super::settings_state::Tab::Section(
                neuromita::settings::SettingsArea::Models,
            ));
            s.set_settings_section_open("models-rag", true);
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        rt.update_if(|_, tx| {
            tx.scroll_into_view("models-rag-Fusion");
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let before = rt
            .state
            .settings
            .as_ref()
            .unwrap()
            .values
            .history_generation
            .mode;
        let (x, y) = rt.find("models-rag-Fusion").unwrap();
        rt.pointer_move(x, y);
        for _ in 0..24 {
            rt.frame(0.05);
        }
        let (hint, _) = rt.help_tooltip().expect("Fusion help");
        assert!(
            hint.contains("по смыслу") || hint.contains("semantic search"),
            "{hint}"
        );
        assert_eq!(
            rt.state
                .settings
                .as_ref()
                .unwrap()
                .values
                .history_generation
                .mode,
            before
        );
    }

    #[test]
    fn rag_builder_combines_methods_and_persists_named_profiles() {
        use neuromita::settings::{HistoryGenerationMode, SettingsArea};

        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        let profile = Profile(
            std::env::temp_dir().join(format!("rune-rag-builder-{}", uuid::Uuid::new_v4())),
        );
        std::fs::create_dir(&profile.0).unwrap();
        let (mut rt, rx) = open(&profile);
        wait_for(&mut rt, &rx, |s| {
            s.selection.is_some() && s.settings.is_some()
        });
        rt.update_if(|s, _| {
            s.select_settings_tab(super::super::settings_state::Tab::Section(
                SettingsArea::Models,
            ));
            s.set_settings_section_open("models-rag", true);
            true
        });
        for (control, mode) in [
            ("rag-keyword", HistoryGenerationMode::Keyword),
            ("rag-fts", HistoryGenerationMode::KeywordFts),
        ] {
            tap_select_option(&mut rt, control);
            wait_for(&mut rt, &rx, |s| {
                s.settings.as_ref().is_some_and(|v| {
                    v.values.history_generation.mode == mode
                        && v.persisted_revision == Some(v.revision)
                }) && !s.settings_locked()
            });
        }
        tap_select_option(&mut rt, "rag-use-rrf");
        wait_for(&mut rt, &rx, |s| {
            s.settings
                .as_ref()
                .is_some_and(|v| !v.values.history_generation.use_rrf)
                && !s.settings_locked()
        });
        tap_select_option(&mut rt, "rag-search-memory");
        wait_for(&mut rt, &rx, |s| {
            s.settings
                .as_ref()
                .is_some_and(|v| !v.values.history_generation.search_memory)
                && !s.settings_locked()
        });
        tap_select_option(&mut rt, "rag-weight-fts-up");
        wait_for(&mut rt, &rx, |s| {
            s.settings
                .as_ref()
                .is_some_and(|v| v.values.history_generation.method_weights.fts == 105)
                && !s.settings_locked()
        });
        for control in ["rag-relations", "rag-reranker"] {
            tap_select_option(&mut rt, control);
            wait_for(&mut rt, &rx, |s| {
                s.settings.as_ref().is_some_and(|v| {
                    let h = v.values.history_generation;
                    !h.use_relations
                        && (control == "rag-relations" || !h.use_reranker)
                        && v.persisted_revision == Some(v.revision)
                }) && !s.settings_locked()
            });
        }
        rt.update_if(|s, _| {
            s.knowledge_ui.profile_name = rune::TextEdit::new("My lexical".to_string());
            true
        });
        tap_select_option(&mut rt, "rag-profile-save");
        wait_for(&mut rt, &rx, |s| {
            s.settings.as_ref().is_some_and(|v| {
                v.values.retrieval_profiles.0.contains_key("My lexical")
                    && v.persisted_revision == Some(v.revision)
            }) && !s.settings_locked()
        });
        tap_select_option(&mut rt, "rag-fts");
        wait_for(&mut rt, &rx, |s| {
            s.settings
                .as_ref()
                .is_some_and(|v| v.values.history_generation.mode == HistoryGenerationMode::Keyword)
                && !s.settings_locked()
        });
        tap_select_option(&mut rt, "rag-relations");
        wait_for(&mut rt, &rx, |s| {
            s.settings
                .as_ref()
                .is_some_and(|v| v.values.history_generation.use_relations)
                && !s.settings_locked()
        });
        tap_select_option(&mut rt, "rag-use-rrf");
        wait_for(&mut rt, &rx, |s| {
            s.settings
                .as_ref()
                .is_some_and(|v| v.values.history_generation.use_rrf)
                && !s.settings_locked()
        });
        tap_select_option(&mut rt, "rag-profile-load-0");
        wait_for(&mut rt, &rx, |s| {
            s.settings.as_ref().is_some_and(|v| {
                v.values.history_generation.mode == HistoryGenerationMode::KeywordFts
                    && !v.values.history_generation.use_relations
                    && !v.values.history_generation.use_reranker
                    && !v.values.history_generation.search_memory
                    && v.values.history_generation.search_history
                    && !v.values.history_generation.use_rrf
                    && v.values.history_generation.method_weights.fts == 105
                    && v.persisted_revision == Some(v.revision)
            }) && !s.settings_locked()
        });
        let mut screenshots = Screenshots::new();
        screenshots.capture_at(&mut rt, "rag-methods", Some("rag-weight-fts-value"));
        for (control, links) in [
            ("rag-combination-links", true),
            ("rag-combination-lexical", false),
        ] {
            tap_select_option(&mut rt, control);
            wait_for(&mut rt, &rx, |s| {
                s.settings.as_ref().is_some_and(|v| {
                    let policy = v.values.history_generation;
                    policy.mode == HistoryGenerationMode::KeywordFts
                        && policy.use_relations == links
                        && policy.inline_graph == links
                        && !policy.use_rrf
                        && !policy.use_reranker
                        && !policy.search_memory
                        && policy.method_weights.fts == 105
                        && v.persisted_revision == Some(v.revision)
                }) && !s.settings_locked()
            });
        }
        screenshots.capture_at(&mut rt, "rag-combinations", Some("rag-combination-links"));
        tap_select_option(&mut rt, "rag-profile-delete-0");
        wait_for(&mut rt, &rx, |s| {
            s.settings.as_ref().is_some_and(|v| {
                v.values.retrieval_profiles.0.is_empty()
                    && v.values.history_generation.mode == HistoryGenerationMode::KeywordFts
                    && v.persisted_revision == Some(v.revision)
            }) && !s.settings_locked()
        });
        drop(rt);
        drop(rx);
    }

    #[test]
    fn rag_topic_controls_survive_profile_reopen() {
        use neuromita::settings::{HistoryGenerationMode, SettingsArea};

        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        let profile =
            Profile(std::env::temp_dir().join(format!("rune-rag-topic-{}", uuid::Uuid::new_v4())));
        std::fs::create_dir(&profile.0).unwrap();
        let (mut rt, rx) = open(&profile);
        wait_for(&mut rt, &rx, |s| {
            s.selection.is_some() && s.settings.is_some()
        });
        rt.update_if(|s, _| {
            s.select_settings_tab(super::super::settings_state::Tab::Section(
                SettingsArea::Models,
            ));
            s.set_settings_section_open("models-rag", true);
            true
        });
        tap_select_option(&mut rt, "models-rag-Keyword");
        wait_for(&mut rt, &rx, |s| {
            s.settings.as_ref().is_some_and(|v| {
                v.values.history_generation.mode == HistoryGenerationMode::Keyword
                    && v.persisted_revision == Some(v.revision)
            }) && !s.settings_locked()
        });
        for (control, turns, records, decay, enabled) in [
            ("rag-topic-turns-up", 5, 4, 70, true),
            ("rag-topic-records-down", 5, 3, 70, true),
            ("rag-topic-decay-up", 5, 3, 75, true),
            ("rag-topic-enabled", 5, 3, 75, false),
        ] {
            if !enabled {
                Screenshots::new().capture_at(
                    &mut rt,
                    "rag-topic",
                    Some("settings-rag-embedding-value-trigger"),
                );
            }
            tap_select_option(&mut rt, control);
            wait_for(&mut rt, &rx, |s| {
                s.settings.as_ref().is_some_and(|v| {
                    let t = v.values.history_generation.continuity;
                    (t.turns, t.max_records, t.decay_percent, t.enabled)
                        == (turns, records, decay, enabled)
                        && v.persisted_revision == Some(v.revision)
                }) && !s.settings_locked()
            });
        }
        assert!(rt.find("rag-topic-decay-up").is_none());
        drop(rt);
        drop(rx);
        let (mut rt, rx) = open(&profile);
        wait_for(&mut rt, &rx, |s| {
            s.settings.as_ref().is_some_and(|v| {
                let t = v.values.history_generation.continuity;
                (t.turns, t.max_records, t.decay_percent, t.enabled) == (5, 3, 75, false)
            })
        });
    }

    #[test]
    fn rag_query_tail_controls_save_to_the_profile() {
        use neuromita::settings::{HistoryGenerationMode, HistoryQueryRole, SettingsArea};

        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        let profile =
            Profile(std::env::temp_dir().join(format!("rune-rag-tail-{}", uuid::Uuid::new_v4())));
        std::fs::create_dir(&profile.0).unwrap();
        let (mut rt, rx) = open(&profile);
        wait_for(&mut rt, &rx, |s| {
            s.selection.is_some() && s.settings.is_some()
        });
        rt.update_if(|s, _| {
            s.select_settings_tab(super::super::settings_state::Tab::Section(
                SettingsArea::Models,
            ));
            s.set_settings_section_open("models-rag", true);
            true
        });
        tap_select_option(&mut rt, "models-rag-Keyword");
        wait_for(&mut rt, &rx, |s| {
            s.settings.as_ref().is_some_and(|v| {
                v.values.history_generation.mode == HistoryGenerationMode::Keyword
                    && v.persisted_revision == Some(v.revision)
            }) && !s.settings_locked()
        });
        tap_select_option(&mut rt, "rag-tail-enabled");
        wait_for(&mut rt, &rx, |s| {
            s.settings.as_ref().is_some_and(|v| {
                v.values.history_generation.query_tail.is_some()
                    && v.persisted_revision == Some(v.revision)
            }) && !s.settings_locked()
        });
        tap_select_option(&mut rt, "rag-tail-assistant");
        wait_for(&mut rt, &rx, |s| {
            s.settings.as_ref().is_some_and(|v| {
                v.values
                    .history_generation
                    .query_tail
                    .is_some_and(|tail| tail.role == HistoryQueryRole::Assistant)
                    && v.persisted_revision == Some(v.revision)
            }) && !s.settings_locked()
        });
        Screenshots::new().capture_at(&mut rt, "rag-query-tail", Some("rag-tail-assistant"));

        drop(rt);
        drop(rx);
        let (mut rt, rx) = open(&profile);
        wait_for(&mut rt, &rx, |s| {
            s.settings.as_ref().is_some_and(|v| {
                v.values.history_generation.query_tail.is_some_and(|tail| {
                    tail.role == HistoryQueryRole::Assistant && tail.messages == 2
                })
            })
        });
    }

    #[test]
    fn tv_observation_settings_and_chat_render() {
        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        use super::super::features::chat::media::ThumbnailKey;
        use neuromita::{
            api::ChatApi,
            settings::SettingsArea,
            timeline::{
                conversation::{ConversationMessage, ConversationSpeaker},
                domain::{EventKind, TimelineMessagePart},
                storage::assets::TimelineAssetStore,
            },
        };
        let profile = Profile(
            std::env::temp_dir().join(format!("rune-tv-observation-{}", uuid::Uuid::new_v4())),
        );
        std::fs::create_dir(&profile.0).unwrap();
        let (mut rt, rx) = open(&profile);
        wait_for(&mut rt, &rx, |s| {
            s.selection.is_some()
                && s.settings.is_some()
                && s.chat.conversation().snapshot().is_some()
        });
        rt.update_if(|s, _| {
            s.select_settings_tab(super::super::settings_state::Tab::Section(
                SettingsArea::Images,
            ));
            s.set_settings_section_open("images-mita", true);
            true
        });
        let mut screenshots = Screenshots::new();
        let scroll = |rt: &mut Runtime<State>, key: &str| {
            let key = key.to_owned();
            rt.update_if(move |_, tx| {
                tx.scroll_into_view(&key);
                true
            });
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
        };
        scroll(&mut rt, "settings-section-images-options");
        assert!(rt.find("images-screen-on-send").is_none());
        tap(&mut rt, "settings-section-images-options");
        scroll(&mut rt, "images-screen-on-send");
        assert!(
            !rt.state
                .settings
                .as_ref()
                .unwrap()
                .values
                .capture
                .screen_on_send
        );
        for enabled in [true, false] {
            tap(&mut rt, "images-screen-on-send");
            wait_for(&mut rt, &rx, |s| {
                s.settings.as_ref().is_some_and(|v| {
                    v.values.capture.screen_on_send == enabled
                        && v.persisted_revision == Some(v.revision)
                }) && !s.settings_locked()
            });
        }
        scroll(&mut rt, "settings-section-images-options");
        tap(&mut rt, "settings-section-images-options");
        scroll(&mut rt, "game-images-enable");
        tap(&mut rt, "game-images-enable");
        wait_for(&mut rt, &rx, |s| {
            s.settings.as_ref().is_some_and(|v| {
                !v.values.capture.game_images_allowed && v.persisted_revision == Some(v.revision)
            }) && !s.settings_locked()
        });
        scroll(&mut rt, "game-images-enable");
        tap(&mut rt, "game-images-enable");
        wait_for(&mut rt, &rx, |s| {
            s.settings.as_ref().is_some_and(|v| {
                v.values.capture.game_images_allowed && v.persisted_revision == Some(v.revision)
            }) && !s.settings_locked()
        });
        scroll(&mut rt, "game-camera-enable");
        tap(&mut rt, "game-camera-enable");
        wait_for(&mut rt, &rx, |s| {
            s.settings.as_ref().is_some_and(|v| {
                v.values.capture.game_camera.enabled && v.persisted_revision == Some(v.revision)
            }) && !s.settings_locked()
        });
        scroll(&mut rt, "game-camera-continuous");
        tap(&mut rt, "game-camera-continuous");
        wait_for(&mut rt, &rx, |s| {
            s.settings.as_ref().is_some_and(|v| {
                v.values.capture.game_camera.continuous && v.persisted_revision == Some(v.revision)
            }) && !s.settings_locked()
        });
        scroll(&mut rt, "game-camera-on-demand");
        tap(&mut rt, "game-camera-on-demand");
        wait_for(&mut rt, &rx, |s| {
            s.settings.as_ref().is_some_and(|v| {
                let camera = v.values.capture.game_camera;
                camera.enabled
                    && camera.continuous
                    && !camera.on_demand
                    && v.persisted_revision == Some(v.revision)
            }) && !s.settings_locked()
        });
        screenshots.capture_at(
            &mut rt,
            "game-camera-continuous-settings",
            Some("game-camera-continuous"),
        );

        let who = rt.state.selection.unwrap().character;
        let store =
            TimelineAssetStore::new(profile.0.join("TimelineAssets"), 2 * 1024 * 1024).unwrap();
        let jpeg = include_bytes!("../../../assets/launcher_ui/bg.jpg");
        let asset = store.import("image/jpeg", jpeg.as_slice()).unwrap();
        let mut parts = vec![TimelineMessagePart::Text {
            text: "[TV observation] Heard on TV: Пример субтитров.".into(),
        }];
        parts.extend((0..3).map(|_| TimelineMessagePart::Image {
            asset: asset.clone(),
        }));
        let message = ConversationMessage::new(
            "tv-render-fixture",
            ConversationSpeaker::Player,
            serde_json::to_value(parts).unwrap(),
            [who],
        );
        let event = ChatApi::publish_conversation_message(message).unwrap();
        rt.update_if(|s, _| {
            s.navigate(Page::Sandbox);
            s.dispatch(Command::Refresh);
            true
        });
        wait_for(&mut rt, &rx, |s| {
            s.chat
                .conversation()
                .snapshot()
                .is_some_and(|v| v.messages.iter().any(|m| m.event_id == event))
        });
        let toggle = format!("sandbox-image-series-toggle-{}", event.0);
        scroll(&mut rt, &toggle);
        tap(&mut rt, &toggle);
        for part in 1..=3 {
            wait_thumbnail(
                &mut rt,
                &rx,
                &ThumbnailKey {
                    event,
                    part,
                    asset: asset.clone(),
                },
            );
        }
        rt.update_if(|s, tx| {
            s.chat.conversation_fixture().edit_snapshot(|snapshot| {
                snapshot.messages = Arc::new(
                    snapshot
                        .messages
                        .iter()
                        .map(|message| {
                            if message.event_id != event {
                                return Arc::clone(message);
                            }
                            let mut tv = message.as_ref().clone();
                            tv.kind = EventKind::CharacterObservation;
                            tv.speaker = Some("World".into());
                            tv.fields.insert("tv_observation".into(),serde_json::json!({
                        "source":"youtube","title":"Пример видео","author":"Тестовый канал",
                        "time_seconds":18.0,"subtitles":"Пример субтитров.",
                        "frame_count":3,"frame_times_seconds":[14.0,16.0,18.0],
                    }));
                            Arc::new(tv)
                        })
                        .collect(),
                );
            });
            tx.scroll_to_bottom_instant("chat-scroll");
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let labels = rt
            .elements()
            .into_iter()
            .filter_map(|element| element.text)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            labels.contains("Телевизор")
                && labels.contains("Пример видео")
                && labels.contains("Пример субтитров.")
        );
        assert!(labels.contains("14.0 с"));
        screenshots.capture_at(&mut rt, "tv-observation-chat", Some(&toggle));
        let bubble = format!("sandbox-bubble-{}-0", event.0);
        scroll(&mut rt, &bubble);
        let (x, y) = rt.find(&bubble).unwrap();
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert!(rt.find("sandbox-message-copy").is_some());
        drop(rt);
        drop(rx);
    }

    #[test]
    fn sandbox_image_series_loads_visible_parts_and_fences_hidden_or_foreign_receipts() {
        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        use super::super::{features::chat::ChangePhase, features::chat::media::ThumbnailKey};
        use neuromita::{
            api::ChatApi,
            character::CharacterId,
            timeline::{
                conversation::{ConversationAudience, ConversationMessage, ConversationSpeaker},
                domain::TimelineMessagePart,
                storage::assets::TimelineAssetStore,
            },
        };
        let profile =
            Profile(std::env::temp_dir().join(format!("rune-series-{}", uuid::Uuid::new_v4())));
        std::fs::create_dir(&profile.0).unwrap();
        let (mut rt, rx) = open(&profile);
        let mut screenshots = Screenshots::new();
        wait_for(&mut rt, &rx, |s| {
            s.selection.is_some() && s.chat.conversation().snapshot().is_some()
        });
        rt.update_if(|s, _| {
            s.navigate(Page::Sandbox);
            true
        });
        let origin = rt.state.origin().unwrap();
        let who = origin.character;
        let store =
            TimelineAssetStore::new(profile.0.join("TimelineAssets"), 8 * 1024 * 1024).unwrap();
        let source = [
            include_bytes!("../../../assets/avatars/crazy.png").as_slice(),
            include_bytes!("../../../assets/avatars/kind.png").as_slice(),
            include_bytes!("../../../assets/avatars/mila.png").as_slice(),
        ];
        let assets: Vec<_> = source
            .iter()
            .map(|bytes| store.import("image/png", *bytes).unwrap())
            .collect();
        let single = neuromita::timeline::file_attachments::compose_local_file_message(
            who,
            String::new(),
            TimelineMessagePart::Image {
                asset: assets[0].clone(),
            },
        )
        .unwrap();
        let single_id = ChatApi::publish_conversation_message(single).unwrap();
        rt.update_if(|s, _| {
            s.dispatch(Command::Refresh);
            true
        });
        wait_for(&mut rt, &rx, |s| {
            s.chat
                .conversation()
                .snapshot()
                .is_some_and(|v| v.messages.iter().any(|m| m.event_id == single_id))
        });
        let single_key = ThumbnailKey {
            event: single_id,
            part: 0,
            asset: assets[0].clone(),
        };
        wait_thumbnail(&mut rt, &rx, &single_key);
        let image_size = |rt: &Runtime<State>| {
            rt.state
                .sandbox_ui
                .messages
                .thumbnails
                .get(&single_key)
                .unwrap()
                .as_ref()
                .unwrap()
                .size()
                .unwrap()
        };
        assert_eq!(image_size(&rt)[0], 128);
        rt.set_viewport((1440.0, 900.0), 1.25);
        rt.frame(0.016);
        rt.frame(0.016);
        wait_thumbnail(&mut rt, &rx, &single_key);
        assert_eq!(image_size(&rt)[0], 160);
        rt.set_viewport((1440.0, 900.0), 1.0);
        rt.frame(0.016);
        rt.frame(0.016);
        wait_thumbnail(&mut rt, &rx, &single_key);
        assert_eq!(image_size(&rt)[0], 128);
        let single_widget = format!("sandbox-attachment-{}-0", single_id.0);
        screenshots.capture_at(&mut rt, "sandbox-single-thumbnail", Some(&single_widget));
        let parts: Vec<_> = (0..6)
            .map(|i| TimelineMessagePart::Image {
                asset: assets[i % 3].clone(),
            })
            .collect();
        let mut message = ConversationMessage::new(
            "series-fixture",
            ConversationSpeaker::Player,
            serde_json::to_value(parts).unwrap(),
            [who],
        );
        message.audience = ConversationAudience::player_to(who);
        let event = ChatApi::publish_conversation_message(message).unwrap();
        rt.update_if(|s, _| {
            s.dispatch(Command::Refresh);
            true
        });
        wait_for(&mut rt, &rx, |s| {
            s.chat
                .conversation()
                .snapshot()
                .is_some_and(|v| v.messages.iter().any(|m| m.event_id == event))
        });
        let toggle = format!("sandbox-image-series-toggle-{}", event.0);
        let strip = format!("sandbox-image-series-strip-{}", event.0);
        let tile = |i| format!("sandbox-attachment-{}-{i}", event.0);
        let first_key = ThumbnailKey {
            event,
            part: 0,
            asset: assets[0].clone(),
        };
        assert!(!rt.state.sandbox_ui.messages.series_expanded(event));
        assert!(rt.presented(&strip).is_none());
        screenshots.capture_at(&mut rt, "sandbox-image-series-collapsed", Some(&toggle));
        tap(&mut rt, &toggle);
        for part in 0..4 {
            wait_thumbnail(
                &mut rt,
                &rx,
                &ThumbnailKey {
                    event,
                    part,
                    asset: assets[part % 3].clone(),
                },
            );
        }
        let rect = rt.presented(&tile(0)).unwrap().0;
        assert!(
            (rect[2] - 128.0).abs() < 1.0 && (rect[3] - 80.0).abs() < 1.0,
            "filmstrip tile: {rect:?}"
        );
        screenshots.capture_at(&mut rt, "sandbox-image-series", Some(&strip));
        tap(&mut rt, &toggle);
        assert!(!rt.state.sandbox_ui.messages.series_expanded(event));
        assert!(rt.presented(&strip).is_none());
        screenshots.capture_at(&mut rt, "sandbox-image-series-collapsed", Some(&toggle));
        tap(&mut rt, &toggle);
        assert!(rt.presented(&strip).is_some());
        let last = tile(5);
        rt.update_if(|_, tx| {
            tx.scroll_into_view(&last);
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let last_key = ThumbnailKey {
            event,
            part: 5,
            asset: assets[2].clone(),
        };
        wait_thumbnail(&mut rt, &rx, &last_key);
        tap(&mut rt, &tile(5));
        wait_for(&mut rt, &rx, |s| {
            s.sandbox_ui
                .messages
                .image
                .as_ref()
                .is_some_and(|v| v.result.is_some())
        });
        let ticket = rt.state.sandbox_ui.messages.image.read().unwrap().0;
        rt.update_if(|s, _| {
            s.dispatch(Command::Select(origin, CharacterId::Kind));
            true
        });
        wait_for(&mut rt, &rx, |s| {
            s.selection
                .is_some_and(|v| v.character == CharacterId::Kind)
                && s.chat
                    .conversation()
                    .snapshot()
                    .is_some_and(|v| v.character == CharacterId::Kind)
        });
        assert!(rt.state.sandbox_ui.messages.image.is_none());
        assert!(
            rt.state
                .sandbox_ui
                .messages
                .thumbnails
                .get(&last_key)
                .is_some()
        );
        assert!(
            rt.state
                .chat
                .conversation()
                .snapshot()
                .unwrap()
                .messages
                .iter()
                .any(|m| m.event_id == event)
        );
        assert!(
            !rt.state
                .apply(Update::MessageImage(origin, ticket, Ok(source[2].to_vec())))
        );
        rt.update_if(|s, _| {
            s.sandbox_open_image(event, 5);
            true
        });
        wait_for(&mut rt, &rx, |s| {
            s.sandbox_ui
                .messages
                .image
                .as_ref()
                .is_some_and(|v| v.result.as_ref().is_some_and(Result::is_ok))
        });
        rt.update_if(|s, _| {
            s.sandbox_ui.messages.image.clear();
            true
        });
        let kind_origin = rt.state.origin().unwrap();
        rt.update_if(|s, _| {
            s.dispatch(Command::Select(kind_origin, who));
            true
        });
        wait_for(&mut rt, &rx, |s| {
            s.selection.is_some_and(|v| v.character == who)
                && s.chat
                    .conversation()
                    .snapshot()
                    .is_some_and(|v| v.character == who)
        });
        let bubble = format!("sandbox-bubble-{}-0", event.0);
        rt.update_if(|_, tx| {
            tx.scroll_into_view(&bubble);
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let (x, y) = rt.find(&bubble).unwrap();
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        tap(&mut rt, "sandbox-message-delete");
        wait_for(&mut rt, &rx, |s| {
            s.chat
                .operations()
                .change()
                .is_some_and(|v| matches!(v.phase, ChangePhase::Confirm(_)))
        });
        tap(&mut rt, "sandbox-change-confirm");
        wait_for(&mut rt, &rx, |s| {
            s.chat.operations().change().is_none()
                && s.chat
                    .conversation()
                    .snapshot()
                    .is_some_and(|v| !v.messages.iter().any(|m| m.event_id == event))
        });
        assert!(rt.presented(&strip).is_none());
        assert!(
            rt.state
                .sandbox_ui
                .messages
                .thumbnails
                .get(&first_key)
                .is_none()
        );
        rt.update_if(|s, _| {
            s.sandbox_open_image(event, 0);
            true
        });
        assert!(rt.state.sandbox_ui.messages.image.is_none());
    }

    #[test]
    fn sandbox_inspector_layout_and_dispatch_use_projected_state() {
        use super::super::sandbox_state::InspectorTab;
        use neuromita::{
            audio::controller::{SpeechSessionPhase, SpeechSessionSnapshot},
            presentation::StandardSettingsEdit,
            settings::SettingsArea,
        };
        let (mut state, mut commands) = State::fixture_with_command_channel();
        state.settings = Some(super::super::settings_state::fixture());
        let values = &mut std::sync::Arc::make_mut(state.settings.as_mut().unwrap()).values;
        values.speech.asr.enabled = true;
        values.speech.asr.instant_send = false;
        values.game_link.ignore_requests = false;
        state.connection = Connection::Connected("fixture".into());
        state.selection = Some(ChatSelection {
            character: neuromita::character::CharacterId::Crazy,
            revision: 1,
        });
        state.games_ui.link_sessions = Some(0);
        state.observe_capture(crate::desktop_common::contracts::capture::View {
            available: true,
            cameras: Vec::new(),
            camera_ids: Vec::new(),
            camera_inventory: uuid::Uuid::nil(),
            busy: false,
            frames: std::sync::Arc::from([]),
            preview_id: None,
            preview_origin: None,
            status: String::new(),
        });
        state.navigate(Page::Sandbox);
        state.sandbox_ui.set_inspector_open(true);
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1440.0, 900.0),
            Env::new(true, 1.0),
        );
        rt.add_font(
            include_bytes!("../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
        );
        let rect = |rt: &Runtime<State>, key: &str| {
            rt.presented(key)
                .unwrap_or_else(|| panic!("missing {key}"))
                .0
        };
        let settle = |rt: &mut Runtime<State>| {
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
        };
        settle(&mut rt);
        let mut shots = Screenshots::new();
        for (w, h) in [(1440.0, 900.0), (1120.0, 680.0)] {
            rt.set_viewport((w, h), 1.0);
            for (tab, key) in [
                (InspectorTab::Session, "sandbox-inspector-session"),
                (InspectorTab::State, "sandbox-inspector-state"),
                (InspectorTab::Debug, "sandbox-inspector-debug"),
                (InspectorTab::Actions, "sandbox-inspector-actions"),
            ] {
                settle(&mut rt);
                tap(&mut rt, key);
                assert_eq!(rt.state.sandbox_ui.inspector_tab(), tab);
                let popup = rect(&rt, "sandbox-inspector");
                assert!(
                    popup[0] >= 0.0
                        && popup[1] >= 0.0
                        && popup[0] + popup[2] <= w + 1.0
                        && popup[1] + popup[3] <= h + 1.0
                );
                if tab == InspectorTab::Session {
                    let rows = ["game", "voice", "mic", "rag", "screen", "webcam"];
                    let switches = ["game", "voice", "mic", "rag", "screen", "webcam"];
                    let x = rect(&rt, "sandbox-mic-toggle")[0];
                    let mut y = 0.0;
                    for (row, switch) in rows.into_iter().zip(switches) {
                        let top = rect(&rt, &format!("sandbox-status-{row}"))[1];
                        assert!(top > y, "row order {row}");
                        y = top;
                        assert!(
                            (rect(&rt, &format!("sandbox-{switch}-toggle"))[0] - x).abs() <= 0.6
                        );
                        assert!(rt.find(&format!("sandbox-status-{row}-settings")).is_none());
                        let tile = ["ready", "action", "off", "error", "unknown"]
                            .into_iter()
                            .filter_map(|kind| {
                                rt.presented(&format!("sandbox-status-{row}-{kind}"))
                            })
                            .map(|pair| pair.0)
                            .collect::<Vec<_>>();
                        assert_eq!(tile.len(), 1, "{row} needs one state icon");
                        assert_eq!([tile[0][2], tile[0][3]], [32.0, 32.0]);
                    }
                    assert!(rt.find("sandbox-status-game-action").is_some());
                    assert!(rt.find("sandbox-status-mic-action").is_some());
                    assert!(rt.find("sandbox-status-screen-ready").is_some());
                    assert!(rt.find("sandbox-status-webcam-action").is_some());
                    assert!(rt.find("sandbox-mic-instant-row").is_none());
                    assert!(rt.find("sandbox-capability-observations-divider").is_none());
                    shots.capture_current(
                        &mut rt,
                        &format!("sandbox-capability-icons-{w}x{h}"),
                        w as u32,
                        h as u32,
                    );
                }
                assert!(rt.find("sandbox-game-requests-toggle").is_none());
                assert!(!rt.a11y_json().contains("Запросы из игры"));
                if tab == InspectorTab::State {
                    assert!(
                        rect(&rt, "sandbox-state-actions-divider")[1]
                            < rect(&rt, "sandbox-open-memory")[1]
                    );
                }
                if tab == InspectorTab::Debug {
                    assert!(
                        rect(&rt, "sandbox-debug-actions-divider")[1]
                            < rect(&rt, "sandbox-debug-request")[1]
                    );
                }
                if tab == InspectorTab::Actions {
                    assert!(
                        rt.find("sandbox-history").is_some() && rt.find("sandbox-clear").is_some()
                    );
                }
            }
        }
        rt.pointer_move(1.0, 1.0);
        for (tab, name) in [
            (InspectorTab::Session, "inspector-session"),
            (InspectorTab::State, "inspector-state"),
            (InspectorTab::Debug, "inspector-debug"),
            (InspectorTab::Actions, "inspector-more"),
        ] {
            rt.update(move |s, _| s.sandbox_ui.set_inspector_tab(tab));
            settle(&mut rt);
            shots.capture(&mut rt, name);
        }
        rt.update(|s, _| {
            s.sandbox_ui.set_inspector_tab(InspectorTab::Session);
            s.games_ui.link_sessions = Some(2);
            s.speech
                .observe_session(neuromita::audio::controller::SpeechSessionObservation {
                    snapshot: SpeechSessionSnapshot {
                        phase: SpeechSessionPhase::Listening,
                        ..Default::default()
                    },
                    ..Default::default()
                });
        });
        settle(&mut rt);
        assert!(
            rt.find("sandbox-status-game-ready").is_some()
                && rt.find("sandbox-status-mic-ready").is_some()
        );
        rt.update(|s, _| {
            s.speech
                .observe_session(neuromita::audio::controller::SpeechSessionObservation {
                    snapshot: neuromita::audio::controller::SpeechSessionSnapshot {
                        phase: SpeechSessionPhase::Failed,
                        ..Default::default()
                    },
                    ..Default::default()
                });
        });
        settle(&mut rt);
        assert!(rt.find("sandbox-status-mic-error").is_some());
        assert!(rt.find("sandbox-status-mic-off").is_none());
        shots.capture_current(
            &mut rt,
            "sandbox-capability-icons-error-1440x900",
            1440,
            900,
        );
        assert!(
            rt.a11y_json().contains("Ошибка микрофона")
                || rt.a11y_json().contains("Не удалось открыть микрофон")
        );
        while commands.try_recv().is_ok() {}
        tap(&mut rt, "sandbox-game-toggle");
        let Command::SettingsEdit(
            ticket,
            crate::desktop_common::contracts::SettingsMutation::Standard(
                _,
                StandardSettingsEdit::GameLink(v),
            ),
        ) = commands.try_recv().unwrap()
        else {
            panic!("expected game link edit")
        };
        assert!(!v.enabled && !v.ignore_requests);
        tap(&mut rt, "sandbox-mic-toggle");
        assert!(
            commands.try_recv().is_err(),
            "pending save should lock other toggles"
        );
        rt.update(|s, _| {
            s.apply(Update::SettingsReceipt(ticket, Err("rejected".into())));
        });
        settle(&mut rt);
        assert!(
            rt.find("sandbox-status-game-ready").is_some(),
            "rejection changed the observed permission"
        );
        tap(&mut rt, "sandbox-screen-toggle");
        let Command::SettingsEdit(
            ticket,
            crate::desktop_common::contracts::SettingsMutation::Standard(
                _,
                StandardSettingsEdit::Capture(v),
            ),
        ) = commands.try_recv().unwrap()
        else {
            panic!("expected capture edit")
        };
        assert!(!v.screen_allowed && v.webcam_allowed);
        rt.update(|s, _| {
            let snapshot = std::sync::Arc::make_mut(s.settings.as_mut().unwrap());
            snapshot.values.capture.screen_allowed = false;
            snapshot.revision += 1;
            let revision = snapshot.revision;
            s.settings_ui.observe(&snapshot.values, revision);
            s.apply(Update::SettingsReceipt(ticket, Ok(revision)));
        });
        settle(&mut rt);
        assert!(rt.find("sandbox-status-screen-off").is_some());
        rt.update(|_, tx| tx.focus("sandbox-webcam-toggle", true));
        settle(&mut rt);
        assert_eq!(rt.presented_focus_key(), Some("sandbox-webcam-toggle"));
        rt.key(rune::KeyEvent {
            key: rune::Key::Text(" ".into()),
            mods: Default::default(),
        });
        settle(&mut rt);
        assert!(
            matches!(commands.try_recv().unwrap(), Command::SettingsEdit(_, crate::desktop_common::contracts::SettingsMutation::Standard(_, StandardSettingsEdit::Capture(v))) if !v.screen_allowed && !v.webcam_allowed)
        );
        rt.update(|s, _| s.settings_ui.failed());
        settle(&mut rt);
        tap(&mut rt, "sandbox-mic-toggle");
        assert!(matches!(
            commands.try_recv().unwrap(),
            Command::SettingsEdit(
                _,
                crate::desktop_common::contracts::SettingsMutation::DisableAsr
            )
        ));
        assert!(commands.try_recv().is_err());
        rt.update(|_, tx| tx.focus("sandbox-open-character-settings", true));
        settle(&mut rt);
        assert_eq!(
            rt.presented_focus_key(),
            Some("sandbox-open-character-settings")
        );
        rt.key(rune::KeyEvent {
            key: rune::Key::Tab,
            mods: Default::default(),
        });
        settle(&mut rt);
        assert_ne!(
            rt.presented_focus_key(),
            Some("sandbox-open-character-settings")
        );
        rt.update(|_, tx| tx.focus("sandbox-open-character-settings", true));
        settle(&mut rt);
        rt.key(rune::KeyEvent {
            key: rune::Key::Text(" ".into()),
            mods: Default::default(),
        });
        settle(&mut rt);
        assert_eq!(rt.state.page, Page::Settings);
        assert!(matches!(
            rt.state.settings_ui.tab,
            super::super::settings_state::Tab::Section(SettingsArea::Characters)
        ));
        assert_eq!(
            rt.state.characters_ui.profile().selected(),
            neuromita::character::CharacterId::Crazy
        );
        assert!(!rt.state.sandbox_ui.inspector_open());
        rt.update(|s, _| {
            s.settings_ui.failed();
            s.select_settings_tab(super::super::settings_state::Tab::Section(
                SettingsArea::Games,
            ));
        });
        settle(&mut rt);
        rt.update(|_, tx| tx.scroll_into_view("game-ignore-requests"));
        settle(&mut rt);
        while commands.try_recv().is_ok() {}
        tap(&mut rt, "game-ignore-requests");
        assert!(
            matches!(commands.try_recv().unwrap(), Command::SettingsEdit(_, crate::desktop_common::contracts::SettingsMutation::Standard(_, StandardSettingsEdit::GameLink(v))) if v.enabled && v.ignore_requests)
        );
        rt.update(|s, _| {
            s.settings_ui.failed();
            s.select_settings_tab(super::super::settings_state::Tab::Section(
                SettingsArea::Asr,
            ));
        });
        settle(&mut rt);
        assert!(rt.find("settings-instant").is_some());
    }

    #[test]
    fn history_filter_survives_navigation_and_restart() {
        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        let profile =
            Profile(std::env::temp_dir().join(format!("rune-filter-{}", uuid::Uuid::new_v4())));
        std::fs::create_dir(&profile.0).unwrap();
        for restart in [false, true] {
            let (mut rt, rx) = open(&profile);
            wait_for(&mut rt, &rx, |s| {
                s.settings.is_some()
                    && s.chat.conversation().snapshot().is_some()
                    && s.standard_editable()
            });
            tap(&mut rt, "nav-sandbox");
            assert_eq!(rt.state.all_mitas_history(), restart);
            tap(&mut rt, "sandbox-character-trigger");
            if restart {
                let who = rt.state.selection.unwrap().character;
                tap(
                    &mut rt,
                    &format!("sandbox-character-choice-item-{}", who.as_str()),
                );
            } else {
                tap(&mut rt, "sandbox-all-mitas");
            }
            wait_for(&mut rt, &rx, |s| {
                s.settings.as_ref().is_some_and(|v| {
                    let prefs = v.values.interface.chat_presentation;
                    prefs.hardcore_all_characters && prefs.sandbox_all_characters != restart
                })
            });
            tap(&mut rt, "nav-home");
            tap(&mut rt, "nav-sandbox");
            assert_ne!(rt.state.all_mitas_history(), restart);
        }
    }

    #[test]
    fn sandbox_workspace_layout_attachment_and_display_clear_use_native_owner() {
        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        use super::super::sandbox_state::InspectorTab;
        use neuromita::{character::CharacterId, timeline::domain::parse_message_content};
        let profile = Profile(
            std::env::temp_dir().join(format!("rune-sandbox-acceptance-{}", uuid::Uuid::new_v4())),
        );
        std::fs::create_dir(&profile.0).unwrap();
        let (mut rt, rx) = open(&profile);
        let mut screenshots = Screenshots::new();
        wait_for(&mut rt, &rx, |s| {
            s.selection.is_some() && s.chat.conversation().snapshot().is_some()
        });
        rt.update_if(|s, _| {
            s.navigate(Page::Sandbox);
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert_eq!(rt.state.sandbox_ui.inspector_tab(), InspectorTab::Session);
        let first = rt.state.origin().unwrap();
        screenshots.capture(&mut rt, "sandbox-empty");
        for (w, h) in [(1440.0, 900.0), (1120.0, 680.0)] {
            rt.set_viewport((w, h), 1.0);
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
            let chat = rt.presented("sandbox-chat-host").unwrap().0;
            let header = rt.presented("sandbox-header").unwrap().0;
            let character = rt.presented("sandbox-character-trigger").unwrap().0;
            let model = rt.presented("sandbox-active-model").unwrap().0;
            let settings = rt.presented("sandbox-inspector-toggle").unwrap().0;
            assert!(
                (header[0] + header[2] / 2.0 - character[0] - character[2] / 2.0).abs() < 1.0,
                "character not centered: {header:?}, {character:?}"
            );
            assert!(
                character[0] + character[2] <= model[0] && model[0] + model[2] <= settings[0],
                "header overlaps: {character:?}, {model:?}, {settings:?}"
            );
            assert!(
                rt.presented("sandbox-clear").is_none()
                    && rt.presented("sandbox-history").is_none()
                    && rt.presented("sandbox-refresh").is_none()
            );
            assert!(rt.presented("sandbox-inspector").is_none());
            assert!(rt.presented("sandbox-empty-state").is_some());
            let composer = rt.presented("chat-composer").unwrap().0;
            for (name, area) in [("heading", header), ("composer", composer)] {
                assert!(
                    (area[0] - chat[0]).abs() < 1.0 && (area[2] - chat[2]).abs() < 1.0,
                    "{name} should align with the conversation: {area:?}, {chat:?}"
                );
            }
            assert!(
                composer[1] + composer[3] < h - 60.0,
                "empty composer should sit near the greeting: {composer:?}"
            );
            rt.update(|_, tx| tx.focus("sandbox-inspector-toggle", true));
            rt.frame(0.016);
            assert_eq!(rt.presented_focus_key(), Some("sandbox-inspector-toggle"));
            rt.key(rune::KeyEvent {
                key: rune::Key::Enter,
                mods: Default::default(),
            });
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
            let inspector = rt.presented("sandbox-inspector").unwrap().0;
            let trigger = rt.presented("sandbox-inspector-toggle").unwrap().0;
            assert!(
                (inspector[2] - 320.0).abs() < 1.0,
                "inspector width: {inspector:?}"
            );
            assert!(
                inspector[0] >= 0.0
                    && inspector[1] >= 0.0
                    && inspector[0] + inspector[2] <= trigger[0] + 1.0
                    && inspector[1] + inspector[3] <= h + 1.0,
                "popup placement: {inspector:?}, {trigger:?}"
            );
            assert_eq!(
                rt.presented("sandbox-chat-host").unwrap().0,
                chat,
                "popup resized conversation"
            );
            tap(&mut rt, "sandbox-inspector-close");
            assert!(!rt.state.sandbox_ui.inspector_open());
            tap(&mut rt, "sandbox-inspector-toggle");
            rt.key(rune::KeyEvent {
                key: rune::Key::Escape,
                mods: Default::default(),
            });
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
            assert!(
                !rt.state.sandbox_ui.inspector_open(),
                "Escape must dismiss context popup"
            );
            tap(&mut rt, "sandbox-inspector-toggle");
            rt.pointer_down(chat[0] + 4.0, chat[1] + 4.0);
            rt.pointer_up(chat[0] + 4.0, chat[1] + 4.0);
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
            assert!(
                !rt.state.sandbox_ui.inspector_open(),
                "outside click must dismiss context popup"
            );
            for key in [
                "nav-home",
                "chat-input",
                "sandbox-toggle-capture",
                "sandbox-microphone",
                "chat-send",
                "sandbox-character-trigger",
            ] {
                let (r, _) = rt.presented(key).unwrap_or_else(|| panic!("missing {key}"));
                assert!(
                    r[2] > 0.0
                        && r[3] > 0.0
                        && r[0] >= 0.0
                        && r[1] >= 0.0
                        && r[0] + r[2] <= w + 1.0
                        && r[1] + r[3] <= h + 1.0,
                    "{key} clipped: {r:?}"
                );
            }
        }
        tap(&mut rt, "sandbox-inspector-toggle");
        screenshots.capture(&mut rt, "sandbox-context-session");
        tap(&mut rt, "sandbox-inspector-state");
        assert_eq!(rt.state.sandbox_ui.inspector_tab(), InspectorTab::State);
        assert!(rt.state.sandbox_ui.inspector_open());
        assert!(rt.find("sandbox-character-state").is_some());
        screenshots.capture(&mut rt, "sandbox-state");
        tap(&mut rt, "sandbox-inspector-debug");
        assert!(rt.find("sandbox-debug-session").is_some());
        tap_select_option(&mut rt, "sandbox-debug-request");
        assert!(rt.state.sandbox_ui.diagnostics.open);
        wait_for(&mut rt, &rx, |s| s.sandbox_ui.diagnostics.ready());
        assert!(rt.find("sandbox-diagnostics-dialog").is_some());
        screenshots.capture(&mut rt, "sandbox-debug");
        rt.key(rune::KeyEvent {
            key: rune::Key::Escape,
            mods: Default::default(),
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert!(!rt.state.sandbox_ui.diagnostics.open);
        tap(&mut rt, "sandbox-inspector-toggle");
        tap(&mut rt, "sandbox-inspector-session");
        tap(&mut rt, "sandbox-inspector-close");
        tap(&mut rt, "sandbox-character-trigger");
        rt.update(|_, tx| tx.focus("sandbox-character-choice-item-Kind", true));
        rt.frame(0.016);
        assert_eq!(
            rt.presented_focus_key(),
            Some("sandbox-character-choice-item-Kind")
        );
        assert_eq!(rt.state.selection.unwrap().character, CharacterId::Crazy);
        rt.key(rune::KeyEvent {
            key: rune::Key::Enter,
            mods: Default::default(),
        });
        rt.frame(0.016);
        wait_for(&mut rt, &rx, |s| {
            s.selection
                .is_some_and(|v| v.character == CharacterId::Kind)
                && s.chat
                    .conversation()
                    .snapshot()
                    .is_some_and(|v| v.character == CharacterId::Kind)
        });
        assert!(!rt.state.sandbox_ui.diagnostics.open);
        tap(&mut rt, "sandbox-character-trigger");
        tap(&mut rt, "sandbox-character-choice-item-Crazy");
        wait_for(&mut rt, &rx, |s| {
            s.origin().is_some_and(|o| {
                o.character == CharacterId::Crazy
                    && o.selection_revision != first.selection_revision
            }) && s
                .chat
                .conversation()
                .snapshot()
                .is_some_and(|v| v.character == CharacterId::Crazy)
        });
        let origin = rt.state.origin().unwrap();
        let path = profile.0.join("sandbox-attachment.txt");
        let count = rt
            .state
            .chat
            .conversation()
            .snapshot()
            .unwrap()
            .messages
            .len();
        rt.update_if(|s, _| {
            s.stage_file(first, path.clone());
            true
        });
        assert!(rt.state.sandbox_ui.file.is_none());
        rt.update_if(|s, _| {
            s.chat
                .composer_mut()
                .editor_mut()
                .replace_text("Проверка вложения");
            s.draft_changed();
            s.stage_file(origin, path.clone());
            s.commit_file();
            true
        });
        wait_for(&mut rt, &rx, |s| !s.chat.operations().message_pending());
        assert!(rt.state.sandbox_ui.file.is_some());
        assert_eq!(rt.state.chat.composer().editor().text, "Проверка вложения");
        assert!(
            rt.state.error.is_none(),
            "blocked send should not reach file I/O"
        );
        assert_eq!(
            rt.state
                .chat
                .conversation()
                .snapshot()
                .unwrap()
                .messages
                .len(),
            count
        );
        assert!(rt.find("sandbox-preset-setup").is_some());
        tap(&mut rt, "sandbox-open-preset-settings");
        tap(&mut rt, "api-add");
        wait_for(&mut rt, &rx, |s| {
            s.api_ui.selected.is_some() && !s.api_ui.busy()
        });
        let preset = rt.state.api_ui.selected.unwrap();
        tap(&mut rt, "api-provider-trigger");
        tap_select_option(&mut rt, "api-provider-option-ollama");
        tap(&mut rt, "api-save");
        wait_for(&mut rt, &rx, |s| {
            !s.api_ui.busy() && s.api_ui.record().is_some_and(|p| p.configured)
        });
        rt.update_if(|s, _| {
            s.dispatch(Command::ActivePreset(preset));
            true
        });
        wait_for(&mut rt, &rx, |s| {
            s.character_active_preset() == Some(preset)
        });
        rt.update_if(|s, _| {
            s.navigate(Page::Sandbox);
            true
        });
        wait_for(&mut rt, &rx, |s| {
            s.chat
                .conversation()
                .snapshot()
                .is_some_and(|v| !v.preset_setup_required && v.model.is_ok())
        });
        let origin = rt.state.origin().unwrap();
        rt.update_if(|s, _| {
            if s.sandbox_ui.file.is_none() {
                s.stage_file(origin, path.clone());
            }
            s.commit_file();
            true
        });
        wait_for(&mut rt, &rx, |s| !s.chat.operations().message_pending());
        assert!(
            rt.state.error.is_some(),
            "unreadable file must fail once sending is available"
        );
        screenshots.capture(&mut rt, "sandbox-staged");
        rt.set_viewport((1120.0, 680.0), 1.0);
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        for key in [
            "chat-input",
            "chat-send",
            "sandbox-file-discard",
            "chat-scroll",
        ] {
            let (r, _) = rt.presented(key).unwrap_or_else(|| panic!("missing {key}"));
            assert!(
                r[2] > 0.0 && r[3] > 0.0 && r[1] >= 0.0 && r[1] + r[3] <= 681.0,
                "{key} clipped with staged media: {r:?}"
            );
        }
        rt.set_viewport((1440.0, 900.0), 1.0);
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        std::fs::write(&path, b"sandbox fixture").unwrap();
        rt.update_if(|s, _| {
            s.commit_file();
            true
        });
        wait_for(&mut rt, &rx, |s| {
            s.sandbox_ui.file.is_none()
                && s.chat
                    .conversation()
                    .snapshot()
                    .is_some_and(|v| v.messages.len() == count + 1)
        });
        let message = rt
            .state
            .chat
            .conversation()
            .snapshot()
            .unwrap()
            .messages
            .last()
            .unwrap();
        assert_eq!(message.content, "Проверка вложения");
        assert_eq!(
            parse_message_content(&message.fields["content"])
                .unwrap()
                .iter()
                .filter(|part| part.asset().is_some())
                .count(),
            1
        );
        assert!(rt.state.chat.composer().editor().text.is_empty());
        let asset_key = format!("sandbox-attachment-{}-1", message.event_id.0);
        assert!(
            rt.find(&asset_key).is_some(),
            "committed attachment missing from history"
        );
        assert!(rt.presented("sandbox-empty-state").is_none());
        let composer = rt.presented("chat-composer").unwrap().0;
        assert!(
            composer[1] + composer[3] > 860.0,
            "nonempty composer should be near the bottom: {composer:?}"
        );
        screenshots.capture(&mut rt, "sandbox-session");
        check_history_navigation(&mut rt, &mut screenshots);
        tap(&mut rt, "sandbox-inspector-toggle");
        tap(&mut rt, "sandbox-inspector-actions");
        assert_eq!(rt.state.sandbox_ui.inspector_tab(), InspectorTab::Actions);
        for key in [
            "sandbox-history",
            "sandbox-refresh",
            "sandbox-clear",
            "sandbox-reset-character",
            "sandbox-header-guide",
        ] {
            assert!(rt.find(key).is_some(), "missing {key}");
        }
        screenshots.capture(&mut rt, "sandbox-actions");
        let original = rt.state.chat.conversation().snapshot().unwrap().at;
        tap(&mut rt, "sandbox-clear");
        assert_eq!(rt.state.hidden_chat_through(), Some(original.through));
        assert_eq!(
            rt.state.chat.conversation().snapshot().unwrap().at,
            original
        );
        assert_eq!(
            rt.state
                .chat
                .conversation()
                .snapshot()
                .unwrap()
                .messages
                .len(),
            count + 1
        );
        assert!(rt.state.chat.operations().change().is_none());
        assert!(rt.presented("sandbox-empty-state").is_some());

        tap(&mut rt, "sandbox-inspector-toggle");
        tap(&mut rt, "sandbox-refresh");
        wait_for(&mut rt, &rx, |s| s.hidden_chat_through().is_none());
        assert_eq!(
            rt.state.chat.conversation().snapshot().unwrap().at,
            original
        );
        assert_eq!(
            rt.state
                .chat
                .conversation()
                .snapshot()
                .unwrap()
                .messages
                .len(),
            count + 1
        );
        assert!(rt.presented("sandbox-empty-state").is_none());
        let selected = rt.state.selection.unwrap().character;
        let editor = rt.state.chat_surface_stamp();
        tap(&mut rt, "sandbox-character-trigger");
        tap(&mut rt, "sandbox-all-mitas");
        assert!(rt.state.all_mitas_history());
        assert!(!rt.state.sandbox_live());
        assert!(!rt.state.chat_editor_current(editor));
        assert!(rt.presented("chat-composer").is_none());
        assert_eq!(
            rt.state
                .chat
                .conversation()
                .snapshot()
                .unwrap()
                .messages
                .len(),
            count + 1
        );

        tap(&mut rt, "sandbox-character-trigger");
        tap(
            &mut rt,
            &format!("sandbox-character-choice-item-{}", selected.as_str()),
        );
        assert!(!rt.state.all_mitas_history());
        assert!(rt.state.sandbox_live());
        assert!(!rt.state.chat_editor_current(editor));
        assert!(rt.presented("chat-composer").is_some());
        tap(&mut rt, "nav-home");
        assert_eq!(rt.state.page, Page::Home);
    }

    fn check_history_navigation(rt: &mut Runtime<State>, screenshots: &mut Screenshots) {
        let snapshot = rt.state.chat.conversation().snapshot().unwrap();
        let saved = snapshot.messages.clone();
        let sample = saved.last().unwrap().as_ref().clone();
        let rows: Vec<_> = (0..10_000)
            .map(|i| {
                let mut row = sample.clone();
                row.event_id = neuromita::timeline::EventId(uuid::Uuid::new_v4());
                row.sequence = i;
                row.content = format!("UI history fixture {i}");
                row.fields.insert(
                    "content".into(),
                    serde_json::Value::String(row.content.clone()),
                );
                row.request_id = None;
                Arc::new(row)
            })
            .collect();
        let oldest = rows[0].event_id.0.to_string();
        let middle = rows[5000].event_id.0.to_string();
        let newest = rows[9999].event_id.0.to_string();
        let original_ids: std::collections::HashSet<_> =
            rows.iter().map(|m| m.event_id.0.to_string()).collect();
        rt.update_if(move |s, tx| {
            s.chat
                .conversation_fixture()
                .edit_snapshot(|snapshot| snapshot.messages = Arc::new(rows.into_iter().collect()));
            tx.scroll_to_bottom_instant("chat-scroll");
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert_eq!(rt.state.chat.conversation().history().len(true), 10_000);
        assert!(rt.presented(&newest).is_some());
        assert!(rt.presented(&oldest).is_none());
        let mounted = |rt: &Runtime<State>| {
            rt.elements()
                .iter()
                .filter(|e| {
                    e.path
                        .rsplit('/')
                        .next()
                        .is_some_and(|key| original_ids.contains(key))
                })
                .count()
        };
        assert!(
            mounted(rt) < 250,
            "unbounded mounted history: {}",
            mounted(rt)
        );
        let target = middle.clone();
        rt.update_if(move |_, tx| {
            tx.scroll_center_in_instant("chat-scroll", &target);
            true
        });
        for _ in 0..8 {
            rt.frame(0.016);
        }
        println!(
            "virtual history mounted={} target={:?} viewport={:?}",
            mounted(rt),
            rt.presented(&middle),
            rt.presented("chat-scroll")
        );
        assert!(!rt.state.sandbox_ui.chat_at_bottom);
        assert!(
            rt.presented(&middle).is_some(),
            "unmounted row key could not be reached"
        );
        assert!(mounted(rt) < 250);
        assert!(rt.find("sandbox-older").is_none());
        let before = rt.presented(&middle).unwrap().0[1];
        rt.update_if(|s, _| {
            s.chat.conversation_fixture().edit_snapshot(|snapshot| {
                let mut row = snapshot.messages.last().unwrap().as_ref().clone();
                row.event_id = neuromita::timeline::EventId(uuid::Uuid::new_v4());
                row.sequence += 1;
                Arc::make_mut(&mut snapshot.messages).push(Arc::new(row));
            });
            true
        });
        // settle_all deliberately restores follow-the-end; emulate the actual host's frames.
        for _ in 0..16 {
            rt.frame(0.016);
        }
        let after = rt
            .presented(&middle)
            .expect("append unmounted reader anchor")
            .0[1];
        println!("append reader anchor: {before} -> {after}");
        assert!((after - before).abs() < 2.0, "append moved reader anchor");
        rt.set_viewport((1120.0, 680.0), 1.0);
        for _ in 0..16 {
            rt.frame(0.016);
        }
        println!(
            "virtual history narrow viewport mounted={} target={:?}",
            mounted(rt),
            rt.presented(&middle)
        );
        assert!(mounted(rt) < 250);
        assert!(rt.presented(&middle).is_some());
        rt.set_viewport((1440.0, 900.0), 1.0);
        for _ in 0..16 {
            rt.frame(0.016);
        }
        assert!(rt.find("sandbox-jump-latest").is_some());
        tap(rt, "sandbox-jump-latest");
        for _ in 0..120 {
            if rt.state.sandbox_ui.chat_at_bottom {
                break;
            }
            rt.frame(0.016);
        }
        assert!(rt.state.sandbox_ui.chat_at_bottom);
        screenshots.capture(rt, "sandbox-scroll-fade");
        rt.update_if(move |s, tx| {
            s.chat
                .conversation_fixture()
                .edit_snapshot(|snapshot| snapshot.messages = saved);
            tx.scroll_to_bottom_instant("chat-scroll");
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
    }

    #[test]
    fn native_update_review_fences_receipt_and_reports_preflight_failure() {
        use neuromita::updater::check::{NativeDownloadResult as D, NativeUpdateResult as U};
        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        let profile =
            Profile(std::env::temp_dir().join(format!("rune-update-{}", uuid::Uuid::new_v4())));
        std::fs::create_dir_all(&profile.0).unwrap();
        let (mut rt, rx) = open(&profile);
        wait_for(&mut rt, &rx, |s| s.standard_editable());
        rt.update_if(|s, _| {
            s.select_settings_tab(super::super::settings_state::Tab::Section(
                neuromita::settings::SettingsArea::Updates,
            ));
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        fn click(rt: &mut Runtime<State>, key: &str) {
            let target = key.to_owned();
            rt.update_if(move |_, tx| {
                tx.scroll_into_view(&target);
                true
            });
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
            tap(rt, key);
        }
        assert!(!rt.state.can_install_update());
        click(&mut rt, "updates-install");
        assert!(rt.state.update_ui.review().is_none());
        let name = neuromita::updater::check::native_asset_name(
            std::env::consts::OS,
            std::env::consts::ARCH,
        )
        .unwrap()
        .to_owned();
        let receipt = D::Verified {
            tag: "v9.0.0".into(),
            asset_name: name.clone(),
            size: 1234,
            sha256: "a".repeat(64),
            reused: true,
        };
        rt.update_if(|s, _| {
            let check = uuid::Uuid::new_v4();
            s.update_ui.begin_check(check);
            s.apply(Update::NativeUpdateChecked(
                check,
                Ok(U::Available {
                    tag: "v9.0.0".into(),
                    asset_name: name,
                }),
            ));
            let download = uuid::Uuid::new_v4();
            s.update_ui.begin_download(download);
            s.apply(Update::NativeUpdateDownloaded(
                download,
                Ok(receipt.clone()),
            ))
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert!(rt.state.can_install_update());
        click(&mut rt, "updates-install");
        assert_eq!(rt.state.update_ui.review(), Some(&receipt));
        let mut screenshots = Screenshots::new();
        screenshots.capture_at(
            &mut rt,
            "native-update-review",
            Some("updates-install-confirm"),
        );
        click(&mut rt, "updates-install-cancel");
        assert!(rt.state.update_ui.review().is_none());
        assert!(!rt.state.update_busy());
        click(&mut rt, "updates-install");
        rt.update_if(|s, _| {
            s.select_settings_tab(super::super::settings_state::Tab::General);
            true
        });
        assert!(rt.state.update_ui.review().is_none());
        rt.update_if(|s, _| {
            s.select_settings_tab(super::super::settings_state::Tab::Section(
                neuromita::settings::SettingsArea::Updates,
            ));
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        click(&mut rt, "updates-install");
        rt.update_if(|s, tx| {
            assert!(!s.apply_rendered(
                Update::NativeUpdatePrepared(uuid::Uuid::new_v4(), Err("stale".into())),
                tx
            ));
            false
        });
        assert!(rt.state.update_ui.error().is_none());
        rt.update_if(|s, _| {
            let ticket = uuid::Uuid::new_v4();
            s.update_ui.begin_download(ticket);
            s.apply(Update::NativeUpdateDownloaded(
                ticket,
                Ok(D::NotEligible(U::NotPublished)),
            ));
            true
        });
        assert!(rt.state.update_ui.review().is_none());
        assert!(!rt.state.can_install_update());
        rt.update_if(|s, _| {
            let ticket = uuid::Uuid::new_v4();
            s.update_ui.begin_download(ticket);
            s.apply(Update::NativeUpdateDownloaded(ticket, Ok(receipt)))
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        click(&mut rt, "updates-install");
        click(&mut rt, "updates-install-confirm");
        assert!(matches!(
            rt.state.update_ui.pending(),
            Some(crate::desktop::features::native_update::Operation::Prepare(
                _
            ))
        ));
        assert!(rt.state.update_busy());
        wait_for(&mut rt, &rx, |s| !s.update_ui.busy());
        assert!(
            rt.state
                .update_ui
                .error()
                .is_some_and(|e| e.contains("installed GUI executable"))
        );
        assert!(rt.state.engine_live());
        assert!(!profile.0.join("updates/staged").exists());
    }

    #[test]
    fn skills_settings_controls_update_and_persist() {
        use neuromita::{generation_contract::SkillLoadingMode, settings::SettingsArea};
        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        let profile =
            Profile(std::env::temp_dir().join(format!("rune-skills-{}", uuid::Uuid::new_v4())));
        std::fs::create_dir(&profile.0).unwrap();
        let (mut rt, rx) = open(&profile);
        wait_for(&mut rt, &rx, |s| s.standard_editable());
        rt.update_if(|s, _| {
            s.select_settings_tab(super::super::settings_state::Tab::Section(
                SettingsArea::Models,
            ));
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);

        fn click(rt: &mut Runtime<State>, key: &str) {
            let target = key.to_owned();
            rt.update_if(move |_, tx| {
                tx.scroll_into_view(&target);
                true
            });
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
            tap(rt, key);
        }

        let initial = &rt.state.settings.as_ref().unwrap().values.tools;
        assert!(initial.enabled && initial.memory_search);
        assert!(!initial.load_skill);
        assert_eq!(initial.skill_loading_mode, SkillLoadingMode::OnDemand);
        click(&mut rt, "models-tools-enable");
        wait_for(&mut rt, &rx, |s| {
            s.standard_editable() && !s.settings.as_ref().unwrap().values.tools.enabled
        });
        click(&mut rt, "models-reminder-tools");
        wait_for(&mut rt, &rx, |s| {
            s.standard_editable() && !s.settings.as_ref().unwrap().values.tools.reminders
        });
        click(&mut rt, "models-skills-load");
        wait_for(&mut rt, &rx, |s| {
            s.standard_editable() && s.settings.as_ref().unwrap().values.tools.load_skill
        });
        Screenshots::new().capture_at(&mut rt, "skills-on-demand", Some("models-skills-load"));

        click(&mut rt, "models-skills-eager");
        wait_for(&mut rt, &rx, |s| {
            s.standard_editable()
                && s.settings.as_ref().is_some_and(|snapshot| {
                    snapshot.values.tools.skill_loading_mode == SkillLoadingMode::Eager
                        && snapshot.persisted_revision == Some(snapshot.revision)
                })
        });
        Screenshots::new().capture_at(&mut rt, "skills-eager", Some("models-skills-load"));

        drop(rt);
        drop(rx);
        let (mut rt, rx) = open(&profile);
        wait_for(&mut rt, &rx, |s| s.standard_editable());
        let persisted = &rt.state.settings.as_ref().unwrap().values.tools;
        assert_eq!(persisted.skill_loading_mode, SkillLoadingMode::Eager);
        assert!(persisted.load_skill);
        assert!(!persisted.enabled && !persisted.reminders);
    }

    #[test]
    fn dialogue_settings_appear_in_their_sections_in_a_narrow_window() {
        use super::super::settings_state::Tab;
        use neuromita::{localization::LocaleId, settings::SettingsArea};

        for (locale, title) in [("ru", "Ролевой режим"), ("en", "Roleplay mode")] {
            let mut state = State::fixture();
            state.settings = Some(super::super::settings_state::fixture());
            state.locale = LocaleId::new(locale).unwrap();
            state.navigate(Page::Settings);
            state.select_settings_tab(Tab::Section(SettingsArea::Games));
            state.set_settings_section_open("game-dialogues", true);
            let mut rt = Runtime::new(
                state,
                super::super::view,
                (1120.0, 680.0),
                Env::new(true, 1.0),
            );
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
            assert!(rt.find("dialogue-automatic").is_some());
            assert!(rt.find("game-master").is_some());
            for key in [
                "roleplay-full",
                "retry-attempts-up",
                "current-gap",
                "image-description",
            ] {
                assert!(rt.find(key).is_none(), "{key} is still in Dialogues");
            }

            tap_select_option(&mut rt, "settings-section-game-roleplay");
            assert!(rt.a11y_json().contains(title));
            let (card, _) = rt.presented("settings-group-game-roleplay").unwrap();
            for key in [
                "roleplay-off",
                "roleplay-subtle",
                "roleplay-expressive",
                "roleplay-full",
            ] {
                let (button, _) = rt.presented(key).unwrap();
                assert!(button[0] >= card[0] && button[0] + button[2] <= card[0] + card[2]);
            }
        }
    }

    #[test]
    fn dialogue_settings_controls_update_and_persist() {
        use neuromita::settings::{DialogueSettings, SettingsArea};
        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        let profile =
            Profile(std::env::temp_dir().join(format!("rune-dialogue-{}", uuid::Uuid::new_v4())));
        std::fs::create_dir(&profile.0).unwrap();
        let (mut rt, rx) = open(&profile);
        wait_for(&mut rt, &rx, |s| s.standard_editable());
        use super::super::settings_state::Tab;
        rt.set_viewport((1120.0, 680.0), 1.0);
        fn open_section(rt: &mut Runtime<State>, area: SettingsArea, key: &str) {
            rt.update_if(|s, _| {
                s.select_settings_tab(Tab::Section(area));
                true
            });
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
            tap_select_option(rt, key);
        }
        open_section(
            &mut rt,
            SettingsArea::Games,
            "settings-section-game-roleplay",
        );
        use neuromita::settings::RoleplayMode;
        assert_eq!(
            rt.state
                .settings
                .as_ref()
                .unwrap()
                .values
                .dialogue
                .roleplay_mode,
            RoleplayMode::Off
        );
        for (key, mode) in [
            ("roleplay-subtle", RoleplayMode::Subtle),
            ("roleplay-expressive", RoleplayMode::Expressive),
            ("roleplay-off", RoleplayMode::Off),
            ("roleplay-full", RoleplayMode::Full),
        ] {
            tap_select_option(&mut rt, key);
            wait_for(&mut rt, &rx, |s| {
                s.standard_editable()
                    && s.settings.as_ref().is_some_and(|v| {
                        v.values.dialogue.roleplay_mode == mode
                            && v.persisted_revision == Some(v.revision)
                    })
            });
        }
        let mut screenshots = Screenshots::new();
        screenshots.capture_at(&mut rt, "roleplay-settings", Some("roleplay-full"));
        open_section(
            &mut rt,
            SettingsArea::Games,
            "settings-section-game-dialogues",
        );
        tap_select_option(&mut rt, "dialogue-rounds-up");
        wait_for(&mut rt, &rx, |s| {
            s.standard_editable()
                && s.settings.as_ref().unwrap().values.dialogue.minimum_rounds == 2
        });
        tap_select_option(&mut rt, "dialogue-chain-turns-up");
        wait_for(&mut rt, &rx, |s| {
            s.standard_editable()
                && s.settings
                    .as_ref()
                    .unwrap()
                    .values
                    .dialogue
                    .maximum_chain_turns
                    == 25
        });
        tap_select_option(&mut rt, "dialogue-automatic");
        wait_for(&mut rt, &rx, |s| {
            s.standard_editable() && !s.settings.as_ref().unwrap().values.dialogue.automatic
        });
        use super::super::standard_state::Number;
        assert!(!rt.state.standard_number_enabled(Number::DialogueRounds));
        assert!(!rt.state.standard_number_enabled(Number::DialogueChainTurns));
        assert!(
            rt.state
                .standard_number_enabled(Number::DialogueContinuations)
        );
        assert!(!rt.state.standard_number_enabled(Number::GameMasterRepeat));
        assert!(
            !rt.state
                .settings
                .as_ref()
                .unwrap()
                .values
                .dialogue
                .image_inline_description
        );
        open_section(
            &mut rt,
            SettingsArea::Models,
            "settings-section-models-history-context",
        );
        tap_select_option(&mut rt, "current-gap");
        wait_for(&mut rt, &rx, |s| {
            s.standard_editable()
                && !s
                    .settings
                    .as_ref()
                    .unwrap()
                    .values
                    .dialogue
                    .timing
                    .current_gap
        });
        tap_select_option(&mut rt, "history-gap-minutes-up");
        wait_for(&mut rt, &rx, |s| {
            s.standard_editable()
                && s.settings
                    .as_ref()
                    .unwrap()
                    .values
                    .dialogue
                    .timing
                    .minimum_minutes
                    == 61
        });
        tap_select_option(&mut rt, "history-gaps");
        wait_for(&mut rt, &rx, |s| {
            s.standard_editable()
                && !s
                    .settings
                    .as_ref()
                    .unwrap()
                    .values
                    .dialogue
                    .timing
                    .history_markers
        });
        open_section(
            &mut rt,
            SettingsArea::Models,
            "settings-section-models-generation",
        );
        tap_select_option(&mut rt, "retry-attempts-up");
        wait_for(&mut rt, &rx, |s| {
            s.standard_editable()
                && s.settings
                    .as_ref()
                    .unwrap()
                    .values
                    .dialogue
                    .retries
                    .attempts
                    == 1
        });
        tap_select_option(&mut rt, "fixed-retry-delay");
        wait_for(&mut rt, &rx, |s| {
            s.standard_editable()
                && s.settings
                    .as_ref()
                    .unwrap()
                    .values
                    .dialogue
                    .retries
                    .fixed_delay
        });
        tap_select_option(&mut rt, "retry-delay-down");
        wait_for(&mut rt, &rx, |s| {
            s.standard_editable()
                && s.settings
                    .as_ref()
                    .unwrap()
                    .values
                    .dialogue
                    .retries
                    .delay_ms
                    == 199
        });
        tap_select_option(&mut rt, "retry-maximum-up");
        wait_for(&mut rt, &rx, |s| {
            s.standard_editable()
                && s.settings
                    .as_ref()
                    .unwrap()
                    .values
                    .dialogue
                    .retries
                    .max_delay_ms
                    == 120_001
        });
        screenshots.capture_at(&mut rt, "dialogue-retries", Some("fixed-retry-delay"));
        open_section(
            &mut rt,
            SettingsArea::Images,
            "settings-section-images-vision",
        );
        tap_select_option(&mut rt, "image-description");
        wait_for(&mut rt, &rx, |s| {
            s.standard_editable()
                && s.settings.as_ref().is_some_and(|v| {
                    v.values.dialogue.image_inline_description
                        && v.persisted_revision == Some(v.revision)
                })
        });
        assert!(!rt.state.standard_number_enabled(Number::QualityStep));
        tap_select_option(&mut rt, "image-quality-enabled");
        wait_for(&mut rt, &rx, |s| {
            s.standard_number_enabled(Number::QualityStep)
        });
        tap_select_option(&mut rt, "image-quality-percentage");
        wait_for(&mut rt, &rx, |s| {
            s.standard_editable()
                && s.settings
                    .as_ref()
                    .unwrap()
                    .values
                    .dialogue
                    .image_quality
                    .percentage
        });
        tap_select_option(&mut rt, "image-quality-step-up");
        wait_for(&mut rt, &rx, |s| {
            s.standard_editable()
                && s.settings
                    .as_ref()
                    .unwrap()
                    .values
                    .dialogue
                    .image_quality
                    .step
                    == 6
        });
        tap_select_option(&mut rt, "image-detail-detailed");
        wait_for(&mut rt, &rx, |s| {
            s.standard_editable()
                && s.settings.as_ref().is_some_and(|v| {
                    v.values.dialogue.image_description_detail
                        == neuromita::settings::ImageDescriptionDetail::Detailed
                        && v.persisted_revision == Some(v.revision)
                })
        });
        tap_select_option(&mut rt, "history-image-keep-recent-down");
        wait_for(&mut rt, &rx, |s| {
            s.standard_editable()
                && s.settings.as_ref().is_some_and(|v| {
                    v.values.dialogue.history_image_keep_recent == 0
                        && v.persisted_revision == Some(v.revision)
                })
        });
        rt.update_if(|s, _| {
            s.select_settings_tab(Tab::Section(SettingsArea::Games));
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        tap_select_option(&mut rt, "game-master");
        wait_for(&mut rt, &rx, |s| {
            s.standard_number_enabled(Number::GameMasterRepeat)
        });
        tap_select_option(&mut rt, "game-master-repeat-up");
        wait_for(&mut rt, &rx, |s| {
            s.standard_editable()
                && s.settings
                    .as_ref()
                    .unwrap()
                    .values
                    .dialogue
                    .game_master_repeat
                    == 3
        });
        tap_select_option(&mut rt, "dialogue-continuations-down");
        let expected = DialogueSettings {
            retries: neuromita::settings::DialogueRetries {
                attempts: 1,
                fixed_delay: true,
                delay_ms: 199,
                max_delay_ms: 120_001,
            },
            timing: neuromita::settings::DialogueTiming {
                current_gap: false,
                history_markers: false,
                minimum_minutes: 61,
            },
            history_image_keep_recent: 0,
            image_quality: neuromita::settings::HistoryImageQuality {
                enabled: true,
                percentage: true,
                step: 6,
                ..Default::default()
            },
            image_description_detail: neuromita::settings::ImageDescriptionDetail::Detailed,
            image_inline_description: true,
            roleplay_mode: RoleplayMode::Full,
            game_master_enabled: true,
            game_master_repeat: 3,
            automatic: false,
            minimum_rounds: 2,
            maximum_chain_turns: 25,
            maximum_continuations: 2,
        };
        wait_for(&mut rt, &rx, |s| {
            s.standard_editable()
                && s.settings.as_ref().is_some_and(|v| {
                    v.values.dialogue == expected && v.persisted_revision == Some(v.revision)
                })
        });
        screenshots.capture_at(&mut rt, "dialogue-settings", Some("dialogue-automatic"));
        drop(rt);
        drop(rx);
        let (mut rt, rx) = open(&profile);
        wait_for(&mut rt, &rx, |s| s.standard_editable());
        assert_eq!(
            rt.state.settings.as_ref().unwrap().values.dialogue,
            expected
        );
    }

    #[test]
    fn beat_settings_index_shared_profile_cache_and_persist() {
        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        let profile =
            Profile(std::env::temp_dir().join(format!("rune-beats-{}", uuid::Uuid::new_v4())));
        let music = profile.0.join("music");
        std::fs::create_dir_all(&music).unwrap();
        let sr = 16000u32;
        let frames = sr * 2;
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + frames * 2).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&sr.to_le_bytes());
        wav.extend_from_slice(&(sr * 2).to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&(frames * 2).to_le_bytes());
        for n in 0..frames {
            let value: i16 = if n % (sr / 2) < sr / 100 && n > 0 {
                20000
            } else {
                0
            };
            wav.extend_from_slice(&value.to_le_bytes());
        }
        std::fs::write(music.join("a.wav"), &wav).unwrap();
        std::fs::write(music.join("b.wav"), &wav).unwrap();
        fn click(rt: &mut Runtime<State>, key: &str) {
            let target = key.to_owned();
            rt.update_if(move |_, tx| {
                tx.scroll_into_view(&target);
                true
            });
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
            tap(rt, key);
        }
        fn enter(rt: &mut Runtime<State>) {
            rt.update_if(|s, _| {
                s.select_settings_tab(super::super::settings_state::Tab::Section(
                    neuromita::settings::SettingsArea::Games,
                ));
                s.settings_ui.expanded.insert("game-beat", true);
                true
            });
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
        }
        let (mut rt, rx) = open(&profile);
        wait_for(&mut rt, &rx, |s| s.standard_editable());
        enter(&mut rt);
        wait_for(&mut rt, &rx, |s| {
            s.beat_ui.ticket().is_none() && s.beat_ui.view().is_some()
        });
        assert!(!rt.state.beat_ui.view().unwrap().as_ref().unwrap().ready);
        let cache_root = rt
            .state
            .beat_ui
            .view()
            .unwrap()
            .as_ref()
            .unwrap()
            .cache_root
            .clone();
        click(&mut rt, "beats-cache-open");
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while rt.state.beat_cache_folder_work.pending() {
            rt.frame(0.016);
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(cache_root.is_dir());
        assert_eq!(
            rt.take_path_requests(),
            vec![rune::PathRequest {
                path: cache_root,
                action: rune::PathAction::Open
            }]
        );
        click(&mut rt, "beats-folder");
        assert_eq!(rt.file_dialog().unwrap().0, rune::FileDialogKind::Folder);
        rt.resolve_file_dialog(Some(music.clone())).unwrap();
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        wait_for(&mut rt, &rx, |s| {
            s.standard_editable()
                && s.settings
                    .as_ref()
                    .unwrap()
                    .values
                    .beats
                    .media_root
                    .as_ref()
                    == Some(&music)
        });
        click(&mut rt, "beats-enable");
        wait_for(&mut rt, &rx, |s| {
            s.standard_editable() && s.settings.as_ref().unwrap().values.beats.enabled
        });
        click(&mut rt, "beats-index");
        assert!(rt.state.beat_ui.indexing());
        wait_for(&mut rt, &rx, |s| s.beat_ui.ticket().is_none());
        let summary = rt.state.beat_ui.result().unwrap().as_ref().unwrap();
        assert_eq!(
            (
                summary.scanned,
                summary.generated,
                summary.cache_hits,
                summary.failed
            ),
            (2, 1, 1, 0)
        );
        assert_eq!(
            rt.state
                .beat_ui
                .view()
                .unwrap()
                .as_ref()
                .unwrap()
                .stats
                .entries,
            1
        );
        click(&mut rt, "beats-index");
        wait_for(&mut rt, &rx, |s| s.beat_ui.ticket().is_none());
        assert_eq!(
            rt.state
                .beat_ui
                .result()
                .unwrap()
                .as_ref()
                .unwrap()
                .cache_hits,
            2
        );
        assert!(!rt.state.apply(Update::BeatProgress(
            uuid::Uuid::new_v4(),
            Default::default()
        )));
        let mut screenshots = Screenshots::new();
        screenshots.capture_at(&mut rt, "beat-cache", Some("beats-index"));
        drop(rt);
        drop(rx);
        let (mut rt, rx) = open(&profile);
        wait_for(&mut rt, &rx, |s| s.standard_editable());
        enter(&mut rt);
        assert_eq!(
            rt.state.settings.as_ref().unwrap().values.beats,
            neuromita::settings::BeatSettings {
                enabled: true,
                media_root: Some(music.clone())
            }
        );
        wait_for(&mut rt, &rx, |s| {
            s.beat_ui.ticket().is_none() && s.beat_ui.view().is_some()
        });
        assert_eq!(
            rt.state
                .beat_ui
                .view()
                .unwrap()
                .as_ref()
                .unwrap()
                .stats
                .entries,
            1
        );
        click(&mut rt, "beats-clear");
        wait_for(&mut rt, &rx, |s| {
            s.standard_editable() && s.settings.as_ref().unwrap().values.beats == Default::default()
        });
        click(&mut rt, "beats-refresh");
        wait_for(&mut rt, &rx, |s| s.beat_ui.ticket().is_none());
        let view = rt.state.beat_ui.view().unwrap().as_ref().unwrap();
        assert!(!view.ready);
        assert_eq!(view.stats.entries, 1);
    }

    #[test]
    fn standard_games_and_reminders_use_durable_core_owners() {
        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        use neuromita::{
            games::{UserGameCommand, seabattle::Phase},
            reminders::{AmbiguousPolicy, NonexistentPolicy},
        };
        let profile =
            Profile(std::env::temp_dir().join(format!("rune-standard-{}", uuid::Uuid::new_v4())));
        std::fs::create_dir_all(&profile.0).unwrap();
        let (mut rt, rx) = open(&profile);
        wait_for(&mut rt, &rx, |s| {
            s.selection.is_some() && s.standard_editable()
        });
        let mut screenshots = Screenshots::new();
        fn click(rt: &mut Runtime<State>, key: &str) {
            let target = key.to_owned();
            rt.update_if(move |_, tx| {
                tx.scroll_into_view(&target);
                true
            });
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
            tap(rt, key);
        }
        use super::super::game_windows::{self, GameWindow, Intent, Kind, Windows};
        Windows::attach_fixture(&mut rt.state);
        fn game_runtime(
            s: &State,
            kind: Kind,
        ) -> (Runtime<GameWindow>, mpsc::Receiver<(Kind, u64, Intent)>) {
            let (send, recv) = mpsc::channel();
            let mut game = Runtime::new(
                GameWindow::test(kind, s, move |kind, revision, intent| {
                    let _ = send.send((kind, revision, intent));
                }),
                game_windows::view,
                (800.0, 730.0),
                Env::new(true, 1.0),
            );
            game.add_font(
                include_bytes!("../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
            );
            game.frame(0.016);
            game.settle_all();
            game.frame(0.016);
            (game, recv)
        }
        fn game_click(
            rt: &mut Runtime<State>,
            game: &mut Runtime<GameWindow>,
            recv: &mpsc::Receiver<(Kind, u64, Intent)>,
            key: &str,
        ) {
            game.update_if(|s, tx| {
                let changed = s.observe_state(&rt.state);
                tx.scroll_into_view(key);
                changed
            });
            game.frame(0.016);
            game.settle_all();
            game.frame(0.016);
            if key.starts_with("sea-own-") || key.starts_with("game-square-") {
                game.update(|_, tx| tx.focus(key, true));
                game.frame(0.016);
                assert_eq!(game.presented_focus_key(), Some(key));
                game.key(rune::KeyEvent {
                    key: if key.ends_with("A1") || key.ends_with("e2") {
                        rune::Key::Enter
                    } else {
                        rune::Key::Text(" ".into())
                    },
                    mods: Default::default(),
                });
                game.frame(0.016);
                game.settle_all();
                game.frame(0.016);
            } else {
                let (x, y) = game
                    .find(key)
                    .unwrap_or_else(|| panic!("missing game window control {key}"));
                game.pointer_down(x, y);
                game.pointer_up(x, y);
                game.frame(0.016);
                game.settle_all();
                game.frame(0.016);
            }
            let (kind, revision, intent) = recv
                .try_recv()
                .unwrap_or_else(|e| panic!("game window control {key} must submit intent: {e}"));
            rt.update_if(move |s, _| s.game_intent_fenced(kind, revision, intent));
        }
        fn game_capture(
            rt: &Runtime<State>,
            game: &mut Runtime<GameWindow>,
            screenshots: &mut Screenshots,
            name: &str,
            size: (u32, u32),
        ) {
            game.update_if(|s, _| s.observe_state(&rt.state));
            game.set_viewport((size.0 as f32, size.1 as f32), 1.0);
            game.frame(0.016);
            game.settle_all();
            game.frame(0.016);
            if let Some((dir, gpu, renderer)) = &mut screenshots.target {
                let target = rune::render::Offscreen::new(&gpu.device, size.0, size.1);
                renderer.render_runtime_to_offscreen(&gpu.device, &gpu.queue, &target, game);
                rune::render::write_png(
                    &dir.join(format!("rune-{name}.png")),
                    size.0,
                    size.1,
                    &target.read(&gpu.device),
                )
                .unwrap();
            }
        }
        fn settled(rt: &mut Runtime<State>, rx: &mpsc::Receiver<Update>) {
            wait_for(rt, rx, |s| !s.games_ui.sea_battle().window().busy());
        }
        fn board(rt: &Runtime<State>) -> &neuromita::games::GameProjection {
            rt.state
                .games_ui
                .sea_battle()
                .window()
                .snapshot()
                .unwrap()
                .sea_battle
                .as_ref()
                .unwrap()
        }
        tap(&mut rt, "settings-tab-home");
        click(&mut rt, "sea-open");
        settled(&mut rt, &rx);
        assert!(
            rt.state
                .games_ui
                .sea_battle()
                .window()
                .snapshot()
                .unwrap()
                .position
                .key
                .is_none()
        );
        assert!(rt.find("sea-start").is_none());
        let (mut game, game_rx) = game_runtime(&rt.state, Kind::SeaBattle);
        game_click(&mut rt, &mut game, &game_rx, "sea-auto");
        assert!(!rt.state.games_ui.sea_battle().auto_reactions);
        game_click(&mut rt, &mut game, &game_rx, "sea-start");
        settled(&mut rt, &rx);
        assert_eq!(board(&rt).phase, Phase::Placement);
        assert!(board(&rt).opponent_board.iter().all(|r| r == ".........."));
        let initial = rt
            .state
            .games_ui
            .sea_battle()
            .window()
            .snapshot()
            .unwrap()
            .position;
        game_click(&mut rt, &mut game, &game_rx, "sea-own-A1");
        settled(&mut rt, &rx);
        assert!(board(&rt).own_board[0].starts_with("SSSS"));
        let current = rt
            .state
            .games_ui
            .sea_battle()
            .window()
            .snapshot()
            .unwrap()
            .clone();
        assert_ne!(current.position, initial);
        use crate::desktop_common::contracts::game::{Action, Request};
        let scope = rt.state.games_ui.window(Kind::SeaBattle).scope().unwrap();
        let ticket = uuid::Uuid::new_v4();
        rt.update_if(|s, _| {
            assert!(s.games_ui.begin(scope, current.position, ticket));
            assert!(s.dispatch(Command::Game(Request {
                scope,
                ticket,
                action: Action::SeaBattle {
                    at: initial,
                    action: UserGameCommand::Close
                }
            })));
            false
        });
        wait_for(&mut rt, &rx, |s| {
            s.games_ui.sea_battle().window().error().is_some()
        });
        assert_eq!(
            rt.state.games_ui.sea_battle().window().snapshot(),
            Some(&current)
        );
        game_click(&mut rt, &mut game, &game_rx, "sea-length-3");
        game_click(&mut rt, &mut game, &game_rx, "sea-own-J10");
        settled(&mut rt, &rx);
        assert!(rt.state.games_ui.sea_battle().window().error().is_some());
        assert_eq!(
            rt.state.games_ui.sea_battle().window().snapshot(),
            Some(&current)
        );
        game_click(&mut rt, &mut game, &game_rx, "sea-random");
        settled(&mut rt, &rx);
        assert!(
            board(&rt).remaining.is_empty(),
            "{:?}",
            rt.state.games_ui.sea_battle().window().error()
        );
        assert_eq!(
            board(&rt)
                .own_board
                .iter()
                .map(|r| r.bytes().filter(|b| *b == b'S').count())
                .sum::<usize>(),
            20
        );
        let saved = rt
            .state
            .games_ui
            .sea_battle()
            .window()
            .snapshot()
            .unwrap()
            .clone();
        game_capture(
            &rt,
            &mut game,
            &mut screenshots,
            "sea-battle-window",
            (800, 650),
        );
        assert!(rt.find("sea-board-own").is_none());
        rt.update_if(|s, _| {
            s.select_settings_tab(super::super::settings_state::Tab::Section(
                neuromita::settings::SettingsArea::Games,
            ));
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        click(&mut rt, "minigames-sea");
        wait_for(&mut rt, &rx, |s| {
            s.standard_editable() && !s.settings.as_ref().unwrap().values.minigames.sea_battle
        });
        assert!(
            !rt.state
                .permits_game_start(neuromita::games::GameId::SeaBattle)
        );
        assert!(rt.state.permits_game_start(neuromita::games::GameId::Chess));
        assert_eq!(
            rt.state.games_ui.sea_battle().window().snapshot(),
            Some(&saved)
        );
        screenshots.capture_at(&mut rt, "game-permissions", Some("minigames-sea"));
        drop(game);
        drop(game_rx);
        tap(&mut rt, "settings-tab-models");
        click(&mut rt, "settings-section-models-reminders");
        rt.update_if(|s, _| {
            s.reminders_ui.zone.replace_text("Europe/Berlin");
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        click(&mut rt, "reminders-zone-save");
        wait_for(&mut rt, &rx, |s| {
            s.standard_editable()
                && s.settings
                    .as_ref()
                    .unwrap()
                    .values
                    .reminders
                    .timezone
                    .as_str()
                    == "Europe/Berlin"
        });
        click(&mut rt, "reminders-ambiguous-late");
        wait_for(&mut rt, &rx, |s| {
            s.standard_editable()
                && s.settings
                    .as_ref()
                    .unwrap()
                    .values
                    .reminders
                    .policy
                    .ambiguous
                    == AmbiguousPolicy::Latest
        });
        click(&mut rt, "reminders-nonexistent-reject");
        wait_for(&mut rt, &rx, |s| {
            s.standard_editable()
                && s.settings
                    .as_ref()
                    .unwrap()
                    .values
                    .reminders
                    .policy
                    .nonexistent
                    == NonexistentPolicy::Reject
        });
        let expected = rt.state.settings.as_ref().unwrap().values.reminders.clone();
        screenshots.capture_at(&mut rt, "standard-reminders", Some("reminders-zone"));
        click(&mut rt, "settings-section-models-web");
        rt.update_if(|s, _| {
            s.web_ui
                .endpoint
                .replace_text("https://search.example.org/search");
            s.web_ui.hosts.replace_text("docs.example.org");
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        click(&mut rt, "web-config-save");
        wait_for(&mut rt, &rx, |s| {
            s.standard_editable()
                && s.settings
                    .as_ref()
                    .unwrap()
                    .values
                    .tools
                    .web
                    .search_endpoint
                    .is_some()
        });
        let web = rt.state.settings.as_ref().unwrap().values.tools.web.clone();
        screenshots.capture_at(&mut rt, "standard-web-tools", Some("web-search-endpoint"));
        drop(rt);
        drop(rx);
        let (mut rt, rx) = open(&profile);
        wait_for(&mut rt, &rx, |s| {
            s.selection.is_some() && s.standard_editable()
        });
        assert_eq!(
            rt.state.settings.as_ref().unwrap().values.reminders,
            expected
        );
        assert_eq!(rt.state.settings.as_ref().unwrap().values.tools.web, web);
        assert!(
            !rt.state
                .settings
                .as_ref()
                .unwrap()
                .values
                .minigames
                .sea_battle
        );
        Windows::attach_fixture(&mut rt.state);
        tap(&mut rt, "settings-tab-home");
        click(&mut rt, "sea-open");
        settled(&mut rt, &rx);
        assert_eq!(
            rt.state.games_ui.sea_battle().window().snapshot(),
            Some(&saved)
        );
        let (mut game, game_rx) = game_runtime(&rt.state, Kind::SeaBattle);
        game_click(&mut rt, &mut game, &game_rx, "sea-close");
        settled(&mut rt, &rx);
        assert!(
            rt.state
                .games_ui
                .sea_battle()
                .window()
                .snapshot()
                .unwrap()
                .sea_battle
                .is_none()
        );
        game.update_if(|s, tx| {
            let changed = s.observe_state(&rt.state);
            tx.scroll_into_view("sea-start");
            changed
        });
        game.frame(0.016);
        game.settle_all();
        game.frame(0.016);
        let (x, y) = game.find("sea-start").unwrap();
        game.pointer_down(x, y);
        game.pointer_up(x, y);
        game.frame(0.016);
        assert!(
            game_rx.try_recv().is_err(),
            "disabled match start dispatched"
        );
        drop(game);
        drop(game_rx);
        click(&mut rt, "game-chess-open");
        wait_for(&mut rt, &rx, |s| !s.games_ui.chess().window().busy());
        let (mut game, game_rx) = game_runtime(&rt.state, Kind::Chess);
        game_click(&mut rt, &mut game, &game_rx, "game-chess-new");
        wait_for(&mut rt, &rx, |s| !s.games_ui.chess().window().busy());
        assert!(
            rt.state
                .games_ui
                .chess()
                .game()
                .is_some_and(|g| g.player_turn())
        );
        game_click(&mut rt, &mut game, &game_rx, "game-square-e2");
        game_click(&mut rt, &mut game, &game_rx, "game-square-e4");
        wait_for(&mut rt, &rx, |s| !s.games_ui.chess().window().busy());
        assert!(
            rt.state.games_ui.chess().game().is_some_and(|g| g
                .moves
                .first()
                .is_some_and(|m| m == "e2e4")
                && g.moves.len() == 2)
        );
        game_capture(&rt, &mut game, &mut screenshots, "chess-window", (620, 730));
        assert!(rt.find("game-square-a8").is_none());
        game_click(&mut rt, &mut game, &game_rx, "game-chess-close");
        wait_for(&mut rt, &rx, |s| !s.games_ui.chess().window().busy());
        assert!(rt.state.games_ui.chess().game().is_none());
    }

    #[test]
    fn dataset_browser_pages_filters_exports_and_deletes_native_records() {
        use neuromita::finetune::{
            FineTuneSample, FineTuneSettings, FineTuneStore, MessageRole, Rating, RatingFilter,
            Retention, SampleMessage, UtcTimestamp,
        };
        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        let profile = Profile(
            std::env::temp_dir().join(format!("rune-data-browser-{}", uuid::Uuid::new_v4())),
        );
        std::fs::create_dir_all(&profile.0).unwrap();
        let directory = profile.0.join("datasets");
        FineTuneSettings::create_new(
            &profile.0.join("finetune.json"),
            &FineTuneSettings::new(directory.clone(), false, Retention::Unlimited).unwrap(),
        )
        .unwrap();
        let store = FineTuneStore::open(directory).unwrap();
        let mut ids = Vec::new();
        for i in 0..45 {
            let mut sample = FineTuneSample::new(
                UtcTimestamp::parse("2026-11-30T23:59:59.999999999Z").unwrap(),
                if i % 2 == 0 { "Crazy" } else { "Kind" },
                Some("fixture".into()),
                vec![SampleMessage::text(MessageRole::User, "input")],
                "output",
            );
            sample.rating = Some(if i % 2 == 0 {
                Rating::Positive
            } else {
                Rating::Negative
            });
            store.append_sample(&sample, Retention::Unlimited).unwrap();
            if i % 2 == 0 {
                ids.push(sample.id);
            }
        }
        let (mut rt, rx) = open(&profile);
        rt.update_if(|s, _| {
            s.select_settings_tab(super::super::settings_state::Tab::Section(
                neuromita::settings::SettingsArea::Datasets,
            ));
            true
        });
        wait_for(&mut rt, &rx, |s| {
            !s.dataset_ui.busy() && s.dataset_active().is_some()
        });
        fn click(rt: &mut Runtime<State>, key: &str) {
            let target = key.to_owned();
            rt.update_if(move |_, tx| {
                tx.scroll_into_view(&target);
                true
            });
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
            tap(rt, key);
        }
        click(&mut rt, "dataset-browser-open");
        assert!(rt.state.dataset_ui.browser().is_some());
        assert_eq!(rt.state.dataset_active().unwrap().samples.matched, 45);
        click(&mut rt, "dataset-rating-value");
        tap(&mut rt, "dataset-rating-option-positive");
        rt.update_if(|s, _| {
            let scope = s.dataset_scope();
            s.dataset_browser_edit(
                scope,
                crate::desktop::features::dataset::BrowserField::Start,
            )
            .unwrap()
            .replace_text("2026-11-30");
            s.dataset_browser_edit(scope, crate::desktop::features::dataset::BrowserField::End)
                .unwrap()
                .replace_text("2026-11-30");
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        click(&mut rt, "dataset-filter-apply");
        wait_for(&mut rt, &rx, |s| {
            !s.dataset_ui.busy()
                && s.dataset_active()
                    .is_some_and(|v| v.query.filters.rating == RatingFilter::PositiveOnly)
        });
        assert_eq!(rt.state.dataset_active().unwrap().samples.matched, 23);
        let mut screenshots = Screenshots::new();
        screenshots.capture(&mut rt, "dataset-browser");
        click(&mut rt, "dataset-page-next");
        wait_for(&mut rt, &rx, |s| {
            !s.dataset_ui.busy() && s.dataset_active().is_some_and(|v| v.query.offset == 20)
        });
        assert_eq!(
            rt.state
                .dataset_active()
                .unwrap()
                .samples
                .rows
                .iter()
                .map(|r| r.id)
                .collect::<Vec<_>>(),
            ids[20..]
        );
        rt.update(|_, tx| tx.focus("dataset-format-raw", true));
        rt.frame(0.016);
        assert_eq!(rt.presented_focus_key(), Some("dataset-format-raw"));
        rt.key(rune::KeyEvent {
            key: rune::Key::Down,
            mods: Default::default(),
        });
        rt.frame(0.016);
        assert_eq!(
            rt.state.dataset_ui.browser().unwrap().format,
            neuromita::finetune::ExportFormat::ShareGpt
        );
        rt.key(rune::KeyEvent {
            key: rune::Key::Up,
            mods: Default::default(),
        });
        rt.frame(0.016);
        assert_eq!(
            rt.state.dataset_ui.browser().unwrap().format,
            neuromita::finetune::ExportFormat::RawJsonl
        );
        click(&mut rt, "dataset-export");
        assert_eq!(rt.file_dialog().unwrap().0, rune::FileDialogKind::Save);
        let output = profile.0.join("filtered.jsonl");
        rt.resolve_file_dialog(Some(output.clone())).unwrap();
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        wait_for(&mut rt, &rx, |s| {
            !s.dataset_ui.busy() && s.dataset_ui.export().is_some()
        });
        assert_eq!(
            rt.state
                .dataset_ui
                .export()
                .unwrap()
                .as_ref()
                .unwrap()
                .written,
            23
        );
        assert!(
            std::fs::read_to_string(&output)
                .unwrap()
                .lines()
                .all(
                    |line| serde_json::from_str::<serde_json::Value>(line).unwrap()["character_id"]
                        == "Crazy"
                )
        );
        let id = ids[20];
        click(&mut rt, &format!("dataset-inspect-{id}"));
        wait_for(&mut rt, &rx, |s| {
            !s.dataset_ui.busy()
                && s.dataset_active()
                    .is_some_and(|v| v.preview.as_ref().is_some_and(|p| p.id == id))
        });
        let preview = rt.state.dataset_active().unwrap().preview.as_ref().unwrap();
        assert!(
            preview.text.contains("[user]\ninput") && preview.text.contains("[response]\noutput")
        );
        screenshots.capture(&mut rt, "dataset-preview");
        click(&mut rt, "dataset-preview-back");
        let key = format!("dataset-delete-{id}");
        click(&mut rt, &key);
        assert_eq!(rt.state.dataset_ui.browser().unwrap().delete, Some(id));
        click(&mut rt, "dataset-delete-cancel");
        assert_eq!(store.stats().unwrap().total, 45);
        click(&mut rt, &key);
        screenshots.capture(&mut rt, "dataset-delete");
        click(&mut rt, "dataset-delete-confirm");
        wait_for(&mut rt, &rx, |s| {
            !s.dataset_ui.busy() && s.dataset_active().is_some_and(|v| v.samples.matched == 22)
        });
        assert_eq!(store.list(&Default::default(), 100).unwrap().matched, 44);
        assert!(
            !rt.state
                .dataset_active()
                .unwrap()
                .samples
                .rows
                .iter()
                .any(|r| r.id == id)
        );
        click(&mut rt, "dataset-browser-close");
        assert!(rt.state.dataset_ui.browser().is_none());
    }

    #[test]
    fn chat_presentation_settings_apply_to_sandbox_and_persist() {
        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        use neuromita::{api::ChatApi, request::UserInput, timeline::domain::MessageRole};
        let profile = Profile(
            std::env::temp_dir().join(format!("rune-chat-presentation-{}", uuid::Uuid::new_v4())),
        );
        std::fs::create_dir_all(&profile.0).unwrap();
        let (mut rt, rx) = open(&profile);
        wait_for(&mut rt, &rx, |s| {
            s.selection.is_some() && s.settings.is_some()
        });
        rt.update_if(|s, _| {
            s.select_settings_tab(super::super::settings_state::Tab::General);
            s.settings_ui.expanded.insert("chat", true);
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        fn click(rt: &mut Runtime<State>, key: &str) {
            let target = key.to_owned();
            rt.update_if(move |_, tx| {
                tx.scroll_into_view(&target);
                true
            });
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
            tap(rt, key);
        }
        click(&mut rt, "chat-bubble-width-down");
        wait_for(&mut rt, &rx, |s| {
            s.settings.as_ref().is_some_and(|v| {
                v.values.interface.chat_presentation.max_bubble_width == 550
                    && v.persisted_revision == Some(v.revision)
            }) && !s.settings_locked()
        });
        click(&mut rt, "settings-chat-timestamps");
        wait_for(&mut rt, &rx, |s| {
            s.settings.as_ref().is_some_and(|v| {
                !v.values.interface.chat_presentation.show_timestamps
                    && v.persisted_revision == Some(v.revision)
            }) && !s.settings_locked()
        });
        click(&mut rt, "settings-chat-system");
        wait_for(&mut rt, &rx, |s| {
            s.settings.as_ref().is_some_and(|v| {
                !v.values.interface.chat_presentation.show_system_messages
                    && v.persisted_revision == Some(v.revision)
            }) && !s.settings_locked()
        });
        click(&mut rt, "settings-structured-brief");
        wait_for(&mut rt, &rx, |s| {
            s.settings.as_ref().is_some_and(|v| {
                v.values.interface.structured_display
                    == neuromita::settings::StructuredDisplayMode::Brief
                    && v.persisted_revision == Some(v.revision)
            }) && !s.settings_locked()
        });
        click(&mut rt, "settings-structured-expanded");
        wait_for(&mut rt, &rx, |s| {
            s.settings.as_ref().is_some_and(|v| {
                v.values
                    .interface
                    .chat_presentation
                    .structured_expanded_by_default
                    && v.persisted_revision == Some(v.revision)
            }) && !s.settings_locked()
        });
        let mut screenshots = Screenshots::new();
        screenshots.capture_at(
            &mut rt,
            "chat-presentation-settings",
            Some("settings-structured-off"),
        );
        let who = rt.state.selection.unwrap().character;
        let event = ChatApi::publish_message(
            who,
            UserInput::new("A sufficiently long message to test bubble width. ".repeat(12))
                .unwrap(),
        )
        .unwrap();
        rt.update_if(|s, _| {
            s.navigate(Page::Sandbox);
            s.dispatch(Command::Refresh);
            true
        });
        wait_for(&mut rt, &rx, |s| {
            s.chat
                .conversation()
                .snapshot()
                .is_some_and(|v| v.messages.iter().any(|m| m.event_id == event))
        });
        let key = format!("sandbox-bubble-{}-0", event.0);
        let timestamp = format!("sandbox-message-timestamp-{}-0", event.0);
        assert!(rt.presented(&key).unwrap().0[2] <= 550.1);
        assert!(rt.find(&timestamp).is_none());
        let system = neuromita::timeline::EventId(uuid::Uuid::new_v4());
        rt.update_if(|s, tx| {
            s.chat.conversation_fixture().edit_snapshot(|v| {
                let mut message = v
                    .messages
                    .iter()
                    .find(|m| m.event_id == event)
                    .unwrap()
                    .as_ref()
                    .clone();
                message.event_id = system;
                message.role = MessageRole::System;
                message.content = "System fixture".into();
                Arc::make_mut(&mut v.messages).push(Arc::new(message));
            });
            tx.scroll_to_bottom_instant("chat-scroll");
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let system_key = format!("sandbox-bubble-{}-0", system.0);
        assert!(rt.find(&system_key).is_none());
        rt.update_if(|s, _| {
            std::sync::Arc::make_mut(s.settings.as_mut().unwrap())
                .values
                .interface
                .chat_presentation
                .show_system_messages = true;
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert!(rt.find(&system_key).is_some());
        rt.update_if(|s, _| {
            let p = &mut std::sync::Arc::make_mut(s.settings.as_mut().unwrap())
                .values
                .interface
                .chat_presentation;
            p.show_timestamps = true;
            p.max_bubble_width = 0;
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert!(rt.find(&timestamp).is_some());
        assert!(rt.presented(&key).unwrap().0[2] > 550.0);
        drop(rt);
        drop(rx);
        let (rt, rx) = open(&profile);
        assert_eq!(
            rt.state
                .settings
                .as_ref()
                .unwrap()
                .values
                .interface
                .chat_presentation,
            neuromita::settings::ChatPresentationSettings {
                max_bubble_width: 550,
                show_timestamps: false,
                show_system_messages: false,
                structured_expanded_by_default: true,
                ..Default::default()
            }
        );
        drop(rt);
        drop(rx);
    }

    #[test]
    fn data_and_mcp_settings_use_native_owners() {
        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        let profile =
            Profile(std::env::temp_dir().join(format!("rune-data-{}", uuid::Uuid::new_v4())));
        std::fs::create_dir_all(&profile.0).unwrap();
        let (mut rt, rx) = open(&profile);
        wait_for(&mut rt, &rx, |s| s.standard_editable());
        let mut screenshots = Screenshots::new();
        fn click(rt: &mut Runtime<State>, key: &str) {
            let target = key.to_owned();
            rt.update_if(move |_, tx| {
                tx.scroll_into_view(&target);
                true
            });
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
            tap(rt, key);
        }
        rt.update_if(|s, _| {
            s.select_settings_tab(super::super::settings_state::Tab::Section(
                neuromita::settings::SettingsArea::Datasets,
            ));
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        wait_for(&mut rt, &rx, |s| !s.dataset_ui.busy());
        assert!(
            rt.state.dataset_ui.view().is_some_and(|v| v.is_ok()),
            "dataset refresh: {:?}",
            rt.state.dataset_ui.view().and_then(|v| v.as_ref().err())
        );
        click(&mut rt, "dataset-config-save");
        assert!(
            rt.state.dataset_ui.busy(),
            "dataset save not dispatched: dirty={}, valid={:?}, conflict={}, error={:?}",
            rt.state.dataset_ui.draft().dirty(),
            rt.state.dataset_ui.draft().value(),
            rt.state.dataset_ui.draft().conflict,
            rt.state.error
        );
        wait_for(&mut rt, &rx, |s| !s.dataset_ui.busy());
        assert!(
            rt.state
                .dataset_ui
                .view()
                .is_some_and(|v| v.as_ref().is_ok_and(|d| d.config.is_some())),
            "dataset save: {:?}",
            rt.state.dataset_ui.view().and_then(|v| v.as_ref().err())
        );
        assert!(
            neuromita::finetune::FineTuneSettings::load(&profile.0.join("finetune.json"))
                .unwrap()
                .enabled
        );
        screenshots.capture_at(&mut rt, "data-config", Some("dataset-config-save"));
        assert!(rt.find("mcp-enable").is_none());
        rt.update_if(|s, tx| {
            tx.scroll_to_x(
                "settings-tab-viewport",
                s.settings_ui.tab_scroll.read().max[0],
            );
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        tap(&mut rt, "settings-tab-mcp");
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert_eq!(
            rt.state.settings_ui.tab,
            super::super::settings_state::Tab::Mcp
        );
        assert!(rt.find("dataset-config-save").is_none());
        assert!(rt.find("mcp-enable").is_some());
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        rt.update_if(|s, _| {
            s.mcp_ui
                .endpoint
                .replace_text(format!("http://{address}/mcp"));
            for (field, target) in [
                (super::super::features::mcp::Field::Enabled, true),
                (super::super::features::mcp::Field::Write, false),
                (super::super::features::mcp::Field::Content, false),
            ] {
                let old = s.mcp_ui.model.checked(field);
                if old != target {
                    s.mcp_ui.model.toggle(s.mcp_ui.model.epoch(), field, old);
                }
            }
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        click(&mut rt, "mcp-apply");
        wait_for(&mut rt, &rx, |s| {
            s.mcp_ui
                .status()
                .is_some_and(|v| v.endpoint == format!("http://{address}/mcp"))
        });
        assert!(
            rt.state.mcp_ui.status().unwrap().active,
            "MCP: {:?}",
            rt.state.mcp_ui.status()
        );
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            use serde_json::{json,Value};
            async fn decode(response:reqwest::Response)->Value{let body=response.text().await.unwrap();let data=body.lines().filter_map(|line|line.strip_prefix("data:").map(str::trim)).find(|v|!v.is_empty()).unwrap_or(&body);serde_json::from_str(data).unwrap_or_else(|e|panic!("{e}: {body}"))}
            let request=reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(8)).build().unwrap().post(format!("http://{address}/mcp")).header("Accept","application/json, text/event-stream");
            let initial=request.try_clone().unwrap().json(&json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"rune-test","version":"1"}}})).send().await.unwrap().error_for_status().unwrap();
            let session=initial.headers().get("mcp-session-id").unwrap().clone();let body=decode(initial).await;let protocol=body["result"]["protocolVersion"].as_str().unwrap();
            let request=request.header("mcp-session-id",session).header("mcp-protocol-version",protocol);
            request.try_clone().unwrap().json(&json!({"jsonrpc":"2.0","method":"notifications/initialized"})).send().await.unwrap().error_for_status().unwrap();
            for (id,name,args,expected) in [(2,"presenter_memory_recall",json!({}),"--allow-content"),(3,"presenter_graph",json!({"action":"apply"}),"--allow-write")] {
                let result=decode(request.try_clone().unwrap().json(&json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":args}})).send().await.unwrap().error_for_status().unwrap()).await;
                assert!(result["error"].to_string().contains(expected),"{result}");
            }
        });
        wait_for(&mut rt, &rx, |s| {
            s.standard_editable() && s.settings.as_ref().is_some_and(|v| v.values.mcp.enabled)
        });
        screenshots.capture_at(&mut rt, "mcp-active", Some("mcp-apply"));
        click(&mut rt, "mcp-enable");
        click(&mut rt, "mcp-apply");
        wait_for(&mut rt, &rx, |s| {
            s.mcp_ui.status().is_some_and(|v| !v.active)
        });
        assert!(std::net::TcpStream::connect_timeout(&address, Duration::from_secs(1)).is_err());
        wait_for(&mut rt, &rx, |s| {
            s.standard_editable() && !s.settings.as_ref().unwrap().values.mcp.enabled
        });
        rt.update_if(|s, _| {
            s.select_settings_tab(super::super::settings_state::Tab::Section(
                neuromita::settings::SettingsArea::Games,
            ));
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert!(
            !rt.state
                .settings
                .as_ref()
                .unwrap()
                .values
                .game_link
                .ignore_requests
        );
        click(&mut rt, "game-ignore-requests");
        wait_for(&mut rt, &rx, |s| {
            s.standard_editable()
                && s.settings
                    .as_ref()
                    .unwrap()
                    .values
                    .game_link
                    .ignore_requests
        });
        drop(rt);
        drop(rx);
        let (mut rt, rx) = open(&profile);
        rt.update_if(|s, _| {
            s.select_settings_tab(super::super::settings_state::Tab::Section(
                neuromita::settings::SettingsArea::Datasets,
            ));
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        wait_for(&mut rt, &rx, |s| {
            s.dataset_ui
                .view()
                .is_some_and(|v| v.as_ref().is_ok_and(|d| d.active.is_some()))
        });
        screenshots.capture_at(&mut rt, "data-active", Some("dataset-clear"));
        assert!(
            rt.state
                .settings
                .as_ref()
                .unwrap()
                .values
                .game_link
                .ignore_requests
        );
        tap(&mut rt, "nav-sandbox");
        wait_for(&mut rt, &rx, |s| s.sandbox_live() && s.standard_editable());
        tap(&mut rt, "sandbox-inspector-toggle");
        let connections = rt.state.games_ui.link_sessions;
        assert!(rt.find("sandbox-game-requests-toggle").is_none());
        assert!(
            rt.state
                .settings
                .as_ref()
                .unwrap()
                .values
                .game_link
                .ignore_requests
        );
        rt.update_if(|s, _| {
            s.navigate(Page::Settings);
            s.select_settings_tab(super::super::settings_state::Tab::Section(
                neuromita::settings::SettingsArea::Games,
            ));
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        click(&mut rt, "game-ignore-requests");
        wait_for(&mut rt, &rx, |s| {
            s.standard_editable()
                && !s
                    .settings
                    .as_ref()
                    .unwrap()
                    .values
                    .game_link
                    .ignore_requests
        });
        assert_eq!(rt.state.games_ui.link_sessions, connections);
    }

    #[test]
    fn engine_hardware_refresh_and_managed_cleanup_use_real_desktop_owner() {
        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        use super::super::engine_state::Maintenance;
        let profile = Profile(
            std::env::temp_dir().join(format!("rune-engine-acceptance-{}", uuid::Uuid::new_v4())),
        );
        std::fs::create_dir_all(&profile.0).unwrap();
        let (mut rt, rx) = open(&profile);
        let mut screenshots = Screenshots::new();
        wait_for(&mut rt, &rx, |s| {
            s.engine_ui.hardware.is_some() && s.engine_ui.runtime_observed
        });
        tap(&mut rt, "settings-tab-engine");
        assert!(rt.find("engine-workspace").is_some());
        #[cfg(not(windows))]
        {
            let inventory = rt.state.engine_ui.hardware.as_ref().unwrap();
            assert!(inventory.devices.is_empty());
            assert!(
                inventory
                    .errors
                    .iter()
                    .any(|e| e.contains("not implemented"))
            );
        }
        tap(&mut rt, "engine-refresh");
        assert!(rt.state.engine_ui.refreshing);
        rt.update_if(|s, _| {
            s.engine_intent(
                s.engine_binding(),
                super::super::engine_state::EngineIntent::Refresh,
            );
            true
        });
        wait_for(&mut rt, &rx, |s| !s.engine_ui.refreshing);
        assert!(rt.state.engine_ui.hardware_error.is_none());
        assert!(rt.state.engine_ui.hardware.is_some());
        tap(&mut rt, "engine-open-hub");
        assert_eq!(rt.state.page, Page::AiHub);
        rt.update_if(|s, _| {
            s.navigate(Page::Settings);
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let runtime = profile.0.join("AIData/NativeRuntime");
        std::fs::create_dir_all(&runtime).unwrap();
        std::fs::create_dir_all(profile.0.join("AIData/NativeModels/revisions")).unwrap();
        let user_file = runtime.join("user-file.txt");
        std::fs::write(&user_file, b"not owned by native installer").unwrap();
        let orphan = profile
            .0
            .join("AIData/.NativeRuntime.native-staging")
            .join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&orphan).unwrap();
        std::fs::write(
            orphan.join("interrupted.tmp"),
            b"fixture interrupted install",
        )
        .unwrap();
        fn scroll(rt: &mut Runtime<State>, key: &'static str) {
            rt.update_if(|_, tx| {
                tx.scroll_into_view(key);
                true
            });
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
        }
        scroll(&mut rt, "engine-clean");
        tap(&mut rt, "engine-clean");
        assert!(matches!(
            rt.state.engine_ui.cleanup.phase(),
            Maintenance::Confirm
        ));
        assert!(orphan.exists());
        scroll(&mut rt, "engine-clean-cancel");
        tap(&mut rt, "engine-clean-cancel");
        assert!(matches!(
            rt.state.engine_ui.cleanup.phase(),
            Maintenance::Idle
        ));
        assert!(orphan.exists());
        scroll(&mut rt, "engine-clean");
        tap(&mut rt, "engine-clean");
        scroll(&mut rt, "engine-clean-confirm");
        tap(&mut rt, "engine-clean-confirm");
        assert!(matches!(
            rt.state.engine_ui.cleanup.phase(),
            Maintenance::Running(_)
        ));
        wait_for(&mut rt, &rx, |s| {
            matches!(s.engine_ui.cleanup.phase(), Maintenance::Finished(_))
        });
        assert!(matches!(
            rt.state.engine_ui.cleanup.phase(),
            Maintenance::Finished(Ok(1))
        ));
        assert!(!orphan.exists());
        assert_eq!(
            std::fs::read(&user_file).unwrap(),
            b"not owned by native installer"
        );
        scroll(&mut rt, "engine-clean");
        tap(&mut rt, "engine-clean");
        scroll(&mut rt, "engine-clean-confirm");
        tap(&mut rt, "engine-clean-confirm");
        wait_for(&mut rt, &rx, |s| {
            matches!(s.engine_ui.cleanup.phase(), Maintenance::Finished(_))
        });
        assert!(matches!(
            rt.state.engine_ui.cleanup.phase(),
            Maintenance::Finished(Ok(0))
        ));
        screenshots.capture_at(&mut rt, "engine-maintenance", Some("engine-clean"));
    }

    #[test]
    fn engine_status_distinguishes_unobserved_failure_and_disconnection() {
        use super::super::engine_state::Maintenance;
        use neuromita::ai_runtime::{
            AiService,
            runtime_status::{RuntimePhase, ServiceRuntimeStatus},
        };
        let mut s = State::fixture();
        assert!(!s.engine_ui.runtime_observed);
        assert!(s.apply(Update::RuntimeStatus(RuntimeSnapshot::default())));
        assert!(s.engine_ui.runtime_observed);
        assert!(!s.apply(Update::RuntimeStatus(RuntimeSnapshot::default())));
        let mut snapshot = RuntimeSnapshot::default();
        snapshot.services.insert(
            AiService::Embedding,
            ServiceRuntimeStatus {
                phase: RuntimePhase::Failed,
                last_error: Some("fixture worker failure".into()),
                ..Default::default()
            },
        );
        assert!(s.apply(Update::RuntimeStatus(snapshot)));
        assert_eq!(
            s.engine_ui
                .runtime_status
                .service(AiService::Embedding)
                .phase,
            RuntimePhase::Failed
        );
        s.engine_ui.refreshing = true;
        let ticket = uuid::Uuid::new_v4();
        assert!(s.engine_ui.cleanup.review(s.engine_ui.cleanup.generation()));
        assert!(
            s.engine_ui
                .cleanup
                .submitted(s.engine_ui.cleanup.generation(), ticket, Ok(()))
        );
        s.apply(Update::Error("fixture disconnect".into()));
        assert!(!s.engine_ui.runtime_observed && !s.engine_ui.refreshing);
        assert_eq!(
            s.engine_ui.hardware_error.as_deref(),
            Some("fixture disconnect")
        );
        assert!(
            matches!(s.engine_ui.cleanup.phase(),Maintenance::Finished(Err(e)) if e=="fixture disconnect")
        );
        assert!(!s.apply(Update::NativeRuntimeCleaned(ticket, Ok(1))));
        s.engine_intent(
            s.engine_binding(),
            super::super::engine_state::EngineIntent::Review,
        );
        assert!(!s.engine_can_clean());
    }

    #[test]
    fn character_portraits_render_in_library() {
        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        use neuromita::character::CharacterId;
        let profile = Profile(
            std::env::temp_dir().join(format!("rune-character-portraits-{}", uuid::Uuid::new_v4())),
        );
        std::fs::create_dir(&profile.0).unwrap();
        let (mut rt, rx) = open(&profile);
        wait_for(&mut rt, &rx, |s| {
            s.selection.is_some() && s.characters_ui.profile().ready()
        });
        tap(&mut rt, "settings-tab-characters");
        let mut screenshots = Screenshots::new();
        for (id, key, name) in [
            (
                CharacterId::Creepy,
                "characters-select-Creepy",
                "creepy-portrait",
            ),
            (CharacterId::TwoD, "characters-select-TwoD", "twod-portrait"),
        ] {
            rt.update_if(|_, tx| {
                tx.scroll_into_view(key);
                true
            });
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
            tap(&mut rt, key);
            assert_eq!(rt.state.characters_ui.profile().selected(), id);
            wait_for(&mut rt, &rx, |s| s.characters_ui.profile().ready());
            screenshots.capture_at(&mut rt, name, Some(key));
        }
    }

    #[test]
    fn vision_route_survives_restart_and_can_be_revoked() {
        use super::super::api_state::PresetMenuAction;
        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        let profile = Profile(
            std::env::temp_dir().join(format!("rune-vision-route-{}", uuid::Uuid::new_v4())),
        );
        std::fs::create_dir(&profile.0).unwrap();
        let (mut rt, rx) = open(&profile);
        wait_for(&mut rt, &rx, |s| {
            s.selection.is_some() && s.api_ui.catalog.is_some()
        });
        tap(&mut rt, "api-add");
        wait_for(&mut rt, &rx, |s| {
            s.api_ui.selected.is_some() && !s.api_ui.busy()
        });
        let id = rt.state.api_ui.selected.unwrap();
        tap(&mut rt, "api-provider-trigger");
        tap_select_option(&mut rt, "api-provider-option-ollama");
        tap(&mut rt, "api-save");
        wait_for(&mut rt, &rx, |s| {
            !s.api_ui.busy() && s.api_ui.record().is_some_and(|r| r.configured)
        });
        let active = rt.state.api_workspace_read().active;
        let toggle = |rt: &mut Runtime<State>| {
            rt.update_if(|s, _| {
                let (revision, _) = s.api_workspace_read().vision_route().unwrap();
                s.api_open_menu(s.api_action_scope(), id);
                s.api_menu_choose(s.api_action_scope(), id, PresetMenuAction::Vision(revision));
                true
            });
        };
        toggle(&mut rt);
        wait_for(&mut rt, &rx, |s| {
            !s.api_ui.busy() && s.api_workspace_read().vision_route().unwrap().1 == Some(id)
        });
        assert_eq!(rt.state.api_workspace_read().active, active);
        drop(rt);
        drop(rx);
        let (mut rt, rx) = open(&profile);
        wait_for(&mut rt, &rx, |s| {
            s.selection.is_some()
                && s.api_workspace_read()
                    .vision_route()
                    .is_some_and(|(_, vision)| vision == Some(id))
        });
        assert!(rt.find(&format!("api-vision-{}", id.0)).is_some());
        toggle(&mut rt);
        wait_for(&mut rt, &rx, |s| {
            !s.api_ui.busy() && s.api_workspace_read().vision_route().unwrap().1.is_none()
        });
        assert_eq!(rt.state.api_workspace_read().active, active);
    }

    #[test]
    fn character_workspace_saves_independent_profile_and_refreshes_prompt_inventory() {
        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        use neuromita::{character::CharacterId, settings::PresetSelection};
        let profile = Profile(std::env::temp_dir().join(format!(
            "rune-character-acceptance-{}",
            uuid::Uuid::new_v4()
        )));
        std::fs::create_dir(&profile.0).unwrap();
        let (mut rt, rx) = open(&profile);
        wait_for(&mut rt, &rx, |s| {
            s.selection.is_some() && s.characters_ui.profile().ready()
        });
        let active = rt.state.selection.unwrap();
        assert_eq!(active.character, CharacterId::Crazy);
        tap(&mut rt, "api-add");
        wait_for(&mut rt, &rx, |s| {
            s.api_ui.selected.is_some() && !s.api_ui.busy()
        });
        let preset = rt.state.api_ui.selected.unwrap();
        tap(&mut rt, "api-provider-trigger");
        tap_select_option(&mut rt, "api-provider-option-ollama");
        assert_eq!(rt.state.api_ui.draft.template, "ollama");
        tap(&mut rt, "api-save");
        wait_for(&mut rt, &rx, |s| {
            !s.api_ui.busy() && s.api_ui.record().is_some_and(|r| r.configured)
        });
        tap(&mut rt, "settings-tab-characters");
        tap(&mut rt, "characters-select-Kind");
        assert_eq!(
            rt.state.characters_ui.profile().selected(),
            CharacterId::Kind
        );
        assert_eq!(rt.state.selection, Some(active));
        assert!(!rt.state.character_debug_mounted());
        scroll(&mut rt, "settings-section-characters-debug");
        tap(&mut rt, "settings-section-characters-debug");
        assert!(rt.state.character_debug_mounted());
        wait_for(&mut rt, &rx, |s| {
            s.characters_ui
                .debug
                .as_ref()
                .is_some_and(|(id, _, _)| *id == CharacterId::Kind)
        });
        scroll(&mut rt, "settings-section-characters-debug");
        tap(&mut rt, "settings-section-characters-debug");
        scroll(&mut rt, "characters-reload");
        let fixture_set = profile.0.join("Prompts/Kind/FixturePack");
        std::fs::create_dir_all(&fixture_set).unwrap();
        std::fs::write(fixture_set.join("main_template.txt"), "fixture prompt").unwrap();
        std::fs::write(
            fixture_set.join("info.json"),
            r#"{"author":"Fixture Author","version":"7","description":"Fixture description"}"#,
        )
        .unwrap();
        tap(&mut rt, "characters-reload");
        wait_for(&mut rt, &rx, |s| {
            s.characters_ui
                .profile()
                .available_sets()
                .any(|set| set.name == "FixturePack")
        });
        tap(&mut rt, "characters-prompt-trigger");
        tap(&mut rt, "characters-prompt-option-FixturePack");
        assert_eq!(
            rt.state
                .characters_ui
                .profile()
                .effective_prompt()
                .unwrap()
                .author,
            "Fixture Author"
        );
        assert!(rt.state.characters_ui.profile().dirty());
        tap(&mut rt, "characters-select-Crazy");
        assert_eq!(
            rt.state.characters_ui.profile().selected(),
            CharacterId::Kind
        );
        assert_eq!(
            rt.state
                .api_ui
                .catalog
                .as_ref()
                .unwrap()
                .assignments
                .profile(CharacterId::Kind)
                .prompt_set,
            None
        );
        fn scroll(rt: &mut Runtime<State>, key: &'static str) {
            rt.update_if(|_, tx| {
                tx.scroll_into_view(key);
                true
            });
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
        }
        scroll(&mut rt, "settings-section-characters-provider");
        tap(&mut rt, "settings-section-characters-provider");
        scroll(&mut rt, "characters-common-trigger");
        tap(&mut rt, "characters-common-trigger");
        tap(&mut rt, &format!("characters-common-option-{}", preset.0));
        assert_eq!(
            rt.state.characters_ui.profile().draft().presets.reply,
            PresetSelection::Specific(preset)
        );
        assert_eq!(
            rt.state.characters_ui.profile().draft().presets.initiate,
            PresetSelection::Specific(preset)
        );
        scroll(&mut rt, "characters-split");
        tap(&mut rt, "characters-split");
        scroll(&mut rt, "characters-react-trigger");
        tap(&mut rt, "characters-react-trigger");
        tap(&mut rt, "characters-react-option-active");
        let expected = rt.state.characters_ui.profile().draft().clone();
        assert_eq!(expected.presets.react, PresetSelection::Active);
        tap(&mut rt, "characters-save");
        assert!(rt.state.characters_ui.profile().pending());
        wait_for(&mut rt, &rx, |s| !s.characters_ui.profile().pending());
        assert!(
            !rt.state.characters_ui.profile().dirty(),
            "{:?}",
            rt.state.characters_ui.profile().error()
        );
        assert_eq!(
            rt.state
                .api_ui
                .catalog
                .as_ref()
                .unwrap()
                .assignments
                .profile(CharacterId::Kind),
            expected
        );
        assert_eq!(rt.state.selection, Some(active));
        scroll(&mut rt, "settings-section-characters-history");
        tap(&mut rt, "settings-section-characters-history");
        scroll(&mut rt, "characters-history-open");
        tap(&mut rt, "characters-history-open");
        wait_for(&mut rt, &rx, |s| {
            s.characters_ui
                .data
                .history()
                .is_some_and(|h| h.pending().is_none())
        });
        let history = rt.state.characters_ui.data.history().unwrap();
        assert!(history.error().is_none(), "{:?}", history.error());
        assert_eq!(history.page().unwrap().character, CharacterId::Kind);
        assert_eq!(rt.state.selection, Some(active));
        tap(&mut rt, "characters-history-close");
        assert!(rt.state.characters_ui.data.history().is_none());
        drop(rt);
        drop(rx);
        let (rt, _rx) = open(&profile);
        let routes = &rt.state.api_ui.catalog.as_ref().unwrap().assignments;
        assert_eq!(routes.profile(CharacterId::Kind), expected);
        assert_eq!(routes.profile(CharacterId::Crazy), Default::default());
    }

    #[test]
    fn character_memory_editor_commits_and_transfers_without_switching_chat() {
        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        use neuromita::{character::CharacterId, memory::MemoryState};
        let profile = Profile(
            std::env::temp_dir().join(format!("rune-memory-acceptance-{}", uuid::Uuid::new_v4())),
        );
        std::fs::create_dir(&profile.0).unwrap();
        let (mut rt, rx) = open(&profile);
        let mut screenshots = Screenshots::new();
        wait_for(&mut rt, &rx, |s| {
            s.selection.is_some() && s.characters_ui.profile().ready()
        });
        let active = rt.state.selection.unwrap();
        tap(&mut rt, "settings-tab-characters");
        tap(&mut rt, "characters-select-Kind");
        fn scroll(rt: &mut Runtime<State>, key: &'static str) {
            rt.update_if(|_, tx| {
                tx.scroll_into_view(key);
                true
            });
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
        }
        fn ready(rt: &mut Runtime<State>, rx: &mpsc::Receiver<Update>) {
            wait_for(rt, rx, |s| {
                s.characters_ui
                    .data
                    .memory()
                    .is_some_and(|d| !d.editor().pending())
            });
            let d = rt.state.characters_ui.data.memory().unwrap().editor();
            assert!(d.error().is_none(), "{:?}", d.error());
            assert!(d.page().is_some());
        }
        scroll(&mut rt, "settings-section-characters-history");
        tap(&mut rt, "settings-section-characters-history");
        scroll(&mut rt, "characters-memory-open");
        tap(&mut rt, "characters-memory-open");
        ready(&mut rt, &rx);
        assert_eq!(
            rt.state
                .characters_ui
                .data
                .memory()
                .unwrap()
                .editor()
                .page()
                .unwrap()
                .snapshot()
                .character(),
            CharacterId::Kind
        );
        tap(&mut rt, "memory-add");
        tap(&mut rt, "memory-content");
        rt.paste("fixture memory A".to_owned());
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        tap(&mut rt, "memory-save");
        assert!(
            rt.state
                .characters_ui
                .data
                .memory()
                .unwrap()
                .editor()
                .pending()
        );
        ready(&mut rt, &rx);
        let id = rt
            .state
            .characters_ui
            .data
            .memory()
            .unwrap()
            .editor()
            .page()
            .unwrap()
            .snapshot()
            .records()
            .iter()
            .find(|r| r.content == "fixture memory A")
            .unwrap()
            .id;
        let key = format!("memory-record-{}", id.0);
        let current = |s: &State| {
            s.characters_ui
                .data
                .memory()
                .unwrap()
                .editor()
                .page()
                .unwrap()
                .snapshot()
                .records()
                .iter()
                .find(|r| r.id == id)
                .unwrap()
                .clone()
        };
        tap(&mut rt, &key);
        tap(&mut rt, "memory-content");
        rt.key(rune::KeyEvent {
            key: rune::Key::Command('a'),
            mods: rune::Mods {
                cmd: true,
                ..Default::default()
            },
        });
        rt.paste("fixture memory B".to_owned());
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        tap(&mut rt, "memory-save");
        ready(&mut rt, &rx);
        assert_eq!(current(&rt.state).content, "fixture memory B");
        tap(&mut rt, &key);
        screenshots.capture(&mut rt, "character-memory");
        tap(&mut rt, "memory-protect");
        ready(&mut rt, &rx);
        assert!(current(&rt.state).protected);
        tap(&mut rt, &key);
        tap(&mut rt, "memory-delete");
        assert!(
            !rt.state
                .characters_ui
                .data
                .memory()
                .unwrap()
                .editor()
                .pending()
        );
        assert!(rt.find("memory-delete-confirm").is_none());
        tap(&mut rt, "memory-protect");
        ready(&mut rt, &rx);
        assert!(!current(&rt.state).protected);
        tap(&mut rt, &key);
        tap(&mut rt, "memory-forget");
        ready(&mut rt, &rx);
        assert_eq!(current(&rt.state).state, MemoryState::Forgotten);
        tap(&mut rt, &key);
        tap(&mut rt, "memory-restore");
        ready(&mut rt, &rx);
        assert_eq!(current(&rt.state).state, MemoryState::Active);
        tap(&mut rt, "memory-export");
        assert_eq!(rt.file_dialog().unwrap().0, rune::FileDialogKind::Save);
        let archive = profile.0.join("memory-export.json");
        rt.resolve_file_dialog(Some(archive.clone())).unwrap();
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        ready(&mut rt, &rx);
        let json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&archive).unwrap()).unwrap();
        assert_eq!(json["source_character"], "Kind");
        assert_eq!(json["scope"], "retained_memory_records");
        tap(&mut rt, &key);
        tap(&mut rt, "memory-delete");
        assert_eq!(current(&rt.state).state, MemoryState::Active);
        tap(&mut rt, "memory-delete-confirm");
        ready(&mut rt, &rx);
        assert_eq!(current(&rt.state).state, MemoryState::Deleted);
        tap(&mut rt, "memory-close");
        tap(&mut rt, "characters-select-Cappie");
        scroll(&mut rt, "characters-memory-open");
        tap(&mut rt, "characters-memory-open");
        ready(&mut rt, &rx);
        assert!(
            !rt.state
                .characters_ui
                .data
                .memory()
                .unwrap()
                .editor()
                .page()
                .unwrap()
                .snapshot()
                .records()
                .iter()
                .any(|r| r.id == id)
        );
        tap(&mut rt, "memory-import");
        assert_eq!(rt.file_dialog().unwrap().0, rune::FileDialogKind::Open);
        rt.resolve_file_dialog(Some(archive.clone())).unwrap();
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        ready(&mut rt, &rx);
        assert!(
            !rt.state
                .characters_ui
                .data
                .memory()
                .unwrap()
                .editor()
                .page()
                .unwrap()
                .snapshot()
                .records()
                .iter()
                .any(|r| r.id == id)
        );
        screenshots.capture(&mut rt, "character-memory-import");
        tap(&mut rt, "memory-import-cancel");
        assert!(rt.find("memory-import-confirm").is_none());
        assert!(
            !rt.state
                .characters_ui
                .data
                .memory()
                .unwrap()
                .editor()
                .page()
                .unwrap()
                .snapshot()
                .records()
                .iter()
                .any(|r| r.id == id)
        );
        tap(&mut rt, "memory-import");
        rt.resolve_file_dialog(Some(archive.clone())).unwrap();
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        ready(&mut rt, &rx);
        tap(&mut rt, "memory-import-confirm");
        ready(&mut rt, &rx);
        assert_eq!(current(&rt.state).content, "fixture memory B");
        assert_eq!(current(&rt.state).state, MemoryState::Active);
        assert_eq!(rt.state.selection, Some(active));
        drop(rt);
        drop(rx);
        let (mut rt, rx) = open(&profile);
        wait_for(&mut rt, &rx, |s| {
            s.selection.is_some() && s.characters_ui.profile().ready()
        });
        tap(&mut rt, "settings-tab-characters");
        tap(&mut rt, "characters-select-Kind");
        scroll(&mut rt, "settings-section-characters-history");
        tap(&mut rt, "settings-section-characters-history");
        scroll(&mut rt, "characters-memory-open");
        tap(&mut rt, "characters-memory-open");
        ready(&mut rt, &rx);
        assert_eq!(current(&rt.state).state, MemoryState::Deleted);
        tap(&mut rt, "memory-close");
        tap(&mut rt, "characters-select-Cappie");
        scroll(&mut rt, "characters-memory-open");
        tap(&mut rt, "characters-memory-open");
        ready(&mut rt, &rx);
        assert_eq!(current(&rt.state).state, MemoryState::Active);
    }

    #[test]
    fn character_history_editor_exports_and_commits_scoped_changes() {
        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        use neuromita::{api::ChatApi, character::CharacterId, request::UserInput};
        let profile = Profile(
            std::env::temp_dir().join(format!("rune-history-acceptance-{}", uuid::Uuid::new_v4())),
        );
        std::fs::create_dir(&profile.0).unwrap();
        let (mut rt, rx) = open(&profile);
        let mut screenshots = Screenshots::new();
        wait_for(&mut rt, &rx, |s| {
            s.selection.is_some() && s.characters_ui.profile().ready()
        });
        let active = rt.state.selection.unwrap();
        let target = ChatApi::publish_message(
            CharacterId::Kind,
            UserInput::new("history-original".into()).unwrap(),
        )
        .unwrap();
        ChatApi::publish_message(
            CharacterId::Crazy,
            UserInput::new("history-private".into()).unwrap(),
        )
        .unwrap();
        tap(&mut rt, "settings-tab-characters");
        tap(&mut rt, "characters-select-Kind");
        fn scroll(rt: &mut Runtime<State>, key: &str) {
            let key = key.to_owned();
            rt.update_if(move |_, tx| {
                tx.scroll_into_view(&key);
                true
            });
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
        }
        fn ready(rt: &mut Runtime<State>, rx: &mpsc::Receiver<Update>) {
            wait_for(rt, rx, |s| {
                s.characters_ui
                    .data
                    .history()
                    .is_some_and(|h| h.pending().is_none())
            });
            let h = rt.state.characters_ui.data.history().unwrap();
            assert!(h.error().is_none(), "{:?}", h.error());
        }
        scroll(&mut rt, "settings-section-characters-history");
        tap(&mut rt, "settings-section-characters-history");
        scroll(&mut rt, "characters-history-open");
        tap(&mut rt, "characters-history-open");
        ready(&mut rt, &rx);
        let key = format!("characters-history-message-{}", target.0);
        let page = |s: &State| {
            s.characters_ui
                .data
                .history()
                .unwrap()
                .page()
                .unwrap()
                .messages
                .iter()
                .map(|m| m.content.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(page(&rt.state), ["history-original"]);
        rt.update(|_, tx| tx.focus(&key, true));
        rt.frame(0.016);
        assert_eq!(rt.presented_focus_key(), Some(key.as_str()));
        rt.key(rune::KeyEvent {
            key: rune::Key::Enter,
            mods: Default::default(),
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        scroll(&mut rt, "history-edit-content");
        tap(&mut rt, "history-edit-content");
        rt.key(rune::KeyEvent {
            key: rune::Key::Command('a'),
            mods: rune::Mods {
                cmd: true,
                ..Default::default()
            },
        });
        rt.paste("history-revised".to_owned());
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        scroll(&mut rt, "history-edit-save");
        tap(&mut rt, "history-edit-save");
        ready(&mut rt, &rx);
        assert_eq!(page(&rt.state), ["history-original"]);
        scroll(&mut rt, "history-cancel");
        tap(&mut rt, "history-cancel");
        assert_eq!(page(&rt.state), ["history-original"]);
        scroll(&mut rt, "history-edit-save");
        tap(&mut rt, "history-edit-save");
        ready(&mut rt, &rx);
        scroll(&mut rt, "history-confirm");
        tap(&mut rt, "history-confirm");
        ready(&mut rt, &rx);
        assert_eq!(page(&rt.state), ["history-revised"]);
        tap(&mut rt, &key);
        screenshots.capture(&mut rt, "character-history");
        scroll(&mut rt, "history-export");
        tap(&mut rt, "history-export");
        let file = profile.0.join("history-text.json");
        rt.resolve_file_dialog(Some(file.clone())).unwrap();
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        ready(&mut rt, &rx);
        let json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
        assert_eq!(json["messages"].as_array().unwrap().len(), 1);
        assert_eq!(json["messages"][0]["content"], "history-revised");
        scroll(&mut rt, "history-hide");
        tap(&mut rt, "history-hide");
        ready(&mut rt, &rx);
        scroll(&mut rt, "history-confirm");
        tap(&mut rt, "history-confirm");
        ready(&mut rt, &rx);
        assert!(page(&rt.state).is_empty());
        ChatApi::publish_message(
            CharacterId::Kind,
            UserInput::new("clear first".into()).unwrap(),
        )
        .unwrap();
        ChatApi::publish_message(
            CharacterId::Kind,
            UserInput::new("clear second".into()).unwrap(),
        )
        .unwrap();
        tap(&mut rt, "characters-history-refresh");
        ready(&mut rt, &rx);
        assert_eq!(page(&rt.state), ["clear first", "clear second"]);
        scroll(&mut rt, "history-clear");
        tap(&mut rt, "history-clear");
        ready(&mut rt, &rx);
        assert_eq!(page(&rt.state).len(), 2);
        scroll(&mut rt, "history-confirm");
        tap(&mut rt, "history-confirm");
        ready(&mut rt, &rx);
        assert!(page(&rt.state).is_empty());
        // A committed response with a failed follow-up read must invalidate the old prefix.
        rt.state
            .characters_ui
            .data
            .history_mut()
            .unwrap()
            .record_request(
                super::super::features::history::HistoryRequest::Apply(u64::MAX),
                Ok(()),
            );
        assert!(rt.state.character_history_action_result(
            u64::MAX,
            CharacterId::Kind,
            Ok(
                crate::desktop_common::contracts::CharacterHistoryOutcome::Applied(Err(
                    "fixture refresh failure".into()
                ))
            )
        ));
        assert!(
            rt.state
                .characters_ui
                .data
                .history()
                .unwrap()
                .page()
                .is_none()
        );
        assert!(rt.state.characters_ui.data.history().unwrap().browse());
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        tap(&mut rt, "characters-history-refresh");
        ready(&mut rt, &rx);
        assert!(page(&rt.state).is_empty());
        assert_eq!(rt.state.selection, Some(active));
        scroll(&mut rt, "characters-history-close");
        tap(&mut rt, "characters-history-close");
        tap(&mut rt, "characters-select-Crazy");
        scroll(&mut rt, "characters-history-open");
        tap(&mut rt, "characters-history-open");
        ready(&mut rt, &rx);
        assert_eq!(page(&rt.state), ["history-private"]);
    }

    #[test]
    fn character_maintenance_reviews_capacity_graph_and_rejects_stale_plans() {
        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        use neuromita::{
            character::CharacterMemorySnapshot,
            memory::{
                MemoryCommand, MemoryId, MemoryKind, MemoryPriority, MemoryRecord, MemoryRelation,
                MemoryState,
            },
        };
        let profile = Profile(
            std::env::temp_dir().join(format!("rune-maintenance-{}", uuid::Uuid::new_v4())),
        );
        std::fs::create_dir(&profile.0).unwrap();
        let (mut rt, rx) = open(&profile);
        let mut screenshots = Screenshots::new();
        wait_for(&mut rt, &rx, |s| {
            s.selection.is_some() && s.characters_ui.profile().ready()
        });
        let active = rt.state.selection.unwrap();
        tap(&mut rt, "settings-tab-characters");
        tap(&mut rt, "characters-select-Kind");
        fn scroll(rt: &mut Runtime<State>, key: &str) {
            let key = key.to_owned();
            rt.update_if(move |_, tx| {
                tx.scroll_into_view(&key);
                true
            });
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
        }
        fn click(rt: &mut Runtime<State>, key: &str) {
            scroll(rt, key);
            tap(rt, key);
        }
        fn settled(rt: &mut Runtime<State>, rx: &mpsc::Receiver<Update>) {
            wait_for(rt, rx, |s| {
                s.characters_ui
                    .data
                    .memory()
                    .is_some_and(|d| !d.editor().pending())
            });
        }
        fn ready(rt: &mut Runtime<State>, rx: &mpsc::Receiver<Update>) {
            settled(rt, rx);
            assert!(
                rt.state
                    .characters_ui
                    .data
                    .memory()
                    .unwrap()
                    .editor()
                    .error()
                    .is_none(),
                "{:?}",
                rt.state
                    .characters_ui
                    .data
                    .memory()
                    .unwrap()
                    .editor()
                    .error()
            );
        }
        fn snapshot(rt: &Runtime<State>) -> CharacterMemorySnapshot {
            rt.state
                .characters_ui
                .data
                .memory()
                .unwrap()
                .editor()
                .page()
                .unwrap()
                .snapshot()
                .clone()
        }
        fn owner_edit(
            rt: &mut Runtime<State>,
            rx: &mpsc::Receiver<Update>,
            commands: Vec<MemoryCommand>,
        ) {
            let ticket = uuid::Uuid::new_v4();
            let expected = snapshot(rt);
            assert!(
                rt.state
                    .dispatch(Command::MemoryEdit(ticket, expected, commands))
            );
            let deadline = Instant::now() + Duration::from_secs(30);
            loop {
                let update = rx
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .unwrap();
                match update {
                    Update::MemorySaved(id) if id == ticket => break,
                    Update::MemoryEditError(id, e) if id == ticket => {
                        panic!("fixture owner edit failed: {e}")
                    }
                    other => {
                        if other.rune_route().is_some() {
                            rt.update_if(|s, _| s.apply(other));
                        }
                    }
                }
            }
        }
        click(&mut rt, "settings-section-characters-maintenance");
        click(&mut rt, "characters-maintenance-open");
        ready(&mut rt, &rx);
        let ids = [
            MemoryId(uuid::Uuid::new_v4()),
            MemoryId(uuid::Uuid::new_v4()),
            MemoryId(uuid::Uuid::new_v4()),
            MemoryId(uuid::Uuid::new_v4()),
        ];
        let mut protected = MemoryRecord::fact(ids[0], MemoryPriority::Low, "fixture protected");
        protected.protected = true;
        owner_edit(
            &mut rt,
            &rx,
            vec![
                MemoryCommand::ImportRecord { record: protected },
                MemoryCommand::ImportRecord {
                    record: MemoryRecord::fact(
                        ids[1],
                        MemoryPriority::Critical,
                        "fixture critical",
                    ),
                },
                MemoryCommand::ImportRecord {
                    record: MemoryRecord::fact(
                        ids[2],
                        MemoryPriority::Normal,
                        "fixture graph source",
                    ),
                },
            ],
        );
        click(&mut rt, "memory-refresh");
        ready(&mut rt, &rx);
        let explicit = MemoryRelation {
            subject: "fixture".into(),
            predicate: "keeps".into(),
            object: "canonical".into(),
        };
        let extracted = MemoryRelation {
            subject: "fixture".into(),
            predicate: "has".into(),
            object: "derived".into(),
        };
        let revision = snapshot(&rt).source_revision(ids[2]).unwrap();
        owner_edit(
            &mut rt,
            &rx,
            vec![
                MemoryCommand::LinkEntities(explicit.clone()),
                MemoryCommand::ReplaceExtractedRelations {
                    source: ids[2],
                    expected_revision: revision,
                    relations: vec![extracted.clone()],
                },
            ],
        );
        click(&mut rt, "memory-refresh");
        ready(&mut rt, &rx);
        assert_eq!(snapshot(&rt).extracted_relations().len(), 1);
        click(&mut rt, "memory-graph-open");
        let geometry_id = rt
            .state
            .characters_ui
            .data
            .memory()
            .unwrap()
            .graph
            .as_ref()
            .unwrap()
            .geometry_id();
        assert_eq!(
            rt.state
                .characters_ui
                .data
                .memory()
                .unwrap()
                .graph
                .as_ref()
                .unwrap()
                .page()
                .total_edges,
            2
        );
        assert!(rt.find("memory-graph-canvas").is_some());
        assert!(rt.find("memory-graph-clear").is_none());
        let before = rt.stats.rebuilds;
        rt.update_if(|s, tx| s.apply_rendered(Update::GraphCapability(true), tx));
        rt.frame(0.016);
        assert_eq!(
            rt.stats.rebuilds, before,
            "graph browser does not consume reindex capability"
        );
        assert!(rt.state.characters_ui.graph_reindex);
        screenshots.capture_at(&mut rt, "character-graph", Some("memory-graph-canvas"));
        let extracted_key = super::super::character_memory_graph::edge_key(&extracted);
        click(&mut rt, &extracted_key);
        assert!(rt.find("memory-graph-edge-back").is_some());
        screenshots.capture_at(
            &mut rt,
            "character-graph-source",
            Some("memory-graph-details"),
        );
        click(&mut rt, "memory-graph-edge-back");
        scroll(&mut rt, &extracted_key);
        rt.update(|_, tx| tx.focus(&extracted_key, true));
        rt.frame(0.016);
        assert_eq!(rt.presented_focus_key(), Some(extracted_key.as_str()));
        rt.key(rune::KeyEvent {
            key: rune::Key::Enter,
            mods: Default::default(),
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert_eq!(
            rt.state
                .characters_ui
                .data
                .memory()
                .unwrap()
                .graph
                .as_ref()
                .unwrap()
                .selected_relation(),
            Some(&extracted)
        );
        click(&mut rt, "memory-graph-edge-back");
        click(
            &mut rt,
            &super::super::character_memory_graph::node_key("fixture"),
        );
        click(&mut rt, "memory-graph-focus");
        assert_eq!(
            rt.state
                .characters_ui
                .data
                .memory()
                .unwrap()
                .graph
                .as_ref()
                .unwrap()
                .page()
                .matching_edges,
            2
        );
        for _ in 0..4 {
            click(&mut rt, "memory-graph-zoom-in");
        }
        assert!(rt.scroll_max_f64("memory-graph-canvas").unwrap().1 > 0.0);
        scroll(&mut rt, "memory-graph-canvas");
        let (x, y) = rt.find("memory-graph-canvas").expect("graph viewport");
        let pan_before = rt.scroll_offset_f64("memory-graph-canvas").unwrap();
        rt.set_wheel_glide(false);
        rt.wheel(x, y, -64.0);
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let pan_after = rt.scroll_offset_f64("memory-graph-canvas").unwrap();
        assert!(
            pan_after.1 > pan_before.1,
            "zoomed graph did not pan: {pan_before:?} -> {pan_after:?}"
        );
        assert_eq!(
            rt.state
                .characters_ui
                .data
                .memory()
                .unwrap()
                .graph
                .as_ref()
                .unwrap()
                .geometry_id(),
            geometry_id
        );
        click(&mut rt, "memory-graph-zoom-reset");
        assert_eq!(
            rt.state
                .characters_ui
                .data
                .memory()
                .unwrap()
                .graph
                .as_ref()
                .unwrap()
                .geometry_id(),
            geometry_id
        );
        click(&mut rt, "memory-graph-all");
        assert_eq!(
            rt.state
                .characters_ui
                .data
                .memory()
                .unwrap()
                .graph
                .as_ref()
                .unwrap()
                .geometry_id(),
            geometry_id
        );
        let scope = |rt: &Runtime<State>| {
            rt.state
                .characters_ui
                .data
                .memory()
                .unwrap()
                .graph
                .as_ref()
                .unwrap()
                .scope(rt.state.navigation_epoch())
        };
        let old_scope = scope(&rt);
        let mut old_query_revision = 0;
        rt.update(|s, _| {
            old_query_revision = s.graph_query_at(old_scope).unwrap().content_revision()
        });
        click(&mut rt, "memory-graph-search");
        rt.paste("DERIVED".to_owned());
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        rt.update(|s, _| {
            use super::super::character_memory_graph::FilterIntent;
            s.graph_filter_at(old_scope, old_query_revision, FilterIntent::Search);
            s.graph_filter_at(old_scope, old_query_revision, FilterIntent::All);
            assert_eq!(s.graph_query_at(old_scope).unwrap().text, "DERIVED");
            assert_eq!(
                s.characters_ui
                    .data
                    .memory()
                    .unwrap()
                    .graph
                    .as_ref()
                    .unwrap()
                    .page()
                    .matching_edges,
                2
            );
        });
        click(&mut rt, "memory-graph-submit");
        assert_eq!(
            rt.state
                .characters_ui
                .data
                .memory()
                .unwrap()
                .graph
                .as_ref()
                .unwrap()
                .page()
                .matching_edges,
            1
        );
        let filtered_scope = scope(&rt);
        rt.update(|s, _| {
            s.select_graph_edge_at(old_scope, &extracted);
            assert!(s.graph_query_at(old_scope).is_none());
            s.select_graph_edge_at(filtered_scope, &explicit);
        });
        assert!(
            rt.state
                .characters_ui
                .data
                .memory()
                .unwrap()
                .graph
                .as_ref()
                .unwrap()
                .selected_relation()
                .is_none()
        );
        click(&mut rt, &extracted_key);
        click(&mut rt, "memory-refresh");
        ready(&mut rt, &rx);
        assert_eq!(
            rt.state
                .characters_ui
                .data
                .memory()
                .unwrap()
                .graph
                .as_ref()
                .unwrap()
                .page()
                .matching_edges,
            1
        );
        assert_eq!(
            rt.state
                .characters_ui
                .data
                .memory()
                .unwrap()
                .graph
                .as_ref()
                .unwrap()
                .selected_relation(),
            Some(&extracted)
        );
        assert_eq!(snapshot(&rt).relations().len(), 2);
        assert_eq!(rt.state.selection, Some(active));
        let before_close = scope(&rt);
        click(&mut rt, "memory-graph-back");
        assert!(
            rt.state
                .characters_ui
                .data
                .memory()
                .unwrap()
                .graph
                .is_none()
        );
        rt.update(|s, _| {
            assert!(s.graph_query_at(before_close).is_none());
            s.select_graph_edge_at(before_close, &extracted);
        });
        click(&mut rt, &format!("memory-record-{}", ids[2].0));
        rt.update_if(|s, tx| s.apply_rendered(Update::GraphCapability(true), tx));
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert!(rt.state.characters_ui.graph_reindex);
        let before = rt.stats.rebuilds;
        rt.update_if(|s, tx| s.apply_rendered(Update::GraphCapability(false), tx));
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert!(
            rt.stats.rebuilds > before,
            "mounted maintenance consumes reindex capability"
        );
        let before = rt.stats.rebuilds;
        rt.update_if(|s, tx| s.apply_rendered(Update::GraphCapability(false), tx));
        rt.frame(0.016);
        assert_eq!(rt.stats.rebuilds, before);
        assert!(!rt.state.characters_ui.graph_reindex);
        click(&mut rt, "memory-graph-reindex");
        assert!(
            !rt.state
                .characters_ui
                .data
                .memory()
                .unwrap()
                .editor()
                .pending()
        );
        click(&mut rt, "memory-graph-clear");
        ready(&mut rt, &rx);
        assert_eq!(snapshot(&rt).extracted_relations().len(), 1);
        screenshots.capture_at(
            &mut rt,
            "character-graph-review",
            Some("memory-maintenance-confirm"),
        );
        click(&mut rt, "memory-maintenance-confirm");
        ready(&mut rt, &rx);
        assert!(snapshot(&rt).extracted_relations().is_empty());
        assert!(snapshot(&rt).relations().contains(&explicit));
        click(&mut rt, "memory-capacity-limit/value/input");
        rt.key(rune::KeyEvent {
            key: rune::Key::Command('a'),
            mods: rune::Mods {
                cmd: true,
                ..Default::default()
            },
        });
        rt.paste("2".to_owned());
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        click(&mut rt, "memory-capacity-preview");
        ready(&mut rt, &rx);
        assert_eq!(
            snapshot(&rt)
                .records()
                .iter()
                .filter(|r| r.kind == MemoryKind::Fact && r.state == MemoryState::Active)
                .count(),
            3
        );
        click(&mut rt, "memory-maintenance-cancel");
        assert!(rt.find("memory-maintenance-confirm").is_none());
        click(&mut rt, "memory-capacity-preview");
        ready(&mut rt, &rx);
        owner_edit(
            &mut rt,
            &rx,
            vec![MemoryCommand::ImportRecord {
                record: MemoryRecord::fact(ids[3], MemoryPriority::Low, "fixture late fact"),
            }],
        );
        click(&mut rt, "memory-maintenance-confirm");
        settled(&mut rt, &rx);
        assert!(
            rt.state
                .characters_ui
                .data
                .memory()
                .unwrap()
                .editor()
                .error()
                .is_some()
        );
        click(&mut rt, "memory-refresh");
        ready(&mut rt, &rx);
        assert_eq!(
            snapshot(&rt)
                .records()
                .iter()
                .filter(|r| r.kind == MemoryKind::Fact && r.state == MemoryState::Active)
                .count(),
            4
        );
        click(&mut rt, "memory-capacity-preview");
        ready(&mut rt, &rx);
        screenshots.capture_at(
            &mut rt,
            "character-capacity-review",
            Some("memory-maintenance-confirm"),
        );
        click(&mut rt, "memory-maintenance-confirm");
        ready(&mut rt, &rx);
        let after = snapshot(&rt);
        for (id, state) in ids.into_iter().zip([
            MemoryState::Active,
            MemoryState::Active,
            MemoryState::Forgotten,
            MemoryState::Forgotten,
        ]) {
            assert_eq!(
                after.records().iter().find(|r| r.id == id).unwrap().state,
                state
            );
        }
        assert_eq!(rt.state.selection, Some(active));
        click(&mut rt, &format!("memory-record-{}", ids[2].0));
        click(&mut rt, "memory-recall-query/value/input");
        rt.paste("fixture graph source".to_owned());
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        click(&mut rt, "memory-recall");
        let recall = rt
            .state
            .characters_ui
            .data
            .memory()
            .unwrap()
            .recall_ticket()
            .unwrap();
        let before = rt.stats.rebuilds;
        rt.update_if(|s, tx| {
            s.apply_rendered(
                Update::MemoryRecallResult(uuid::Uuid::new_v4(), Err("foreign recall".into())),
                tx,
            )
        });
        rt.frame(0.016);
        assert_eq!(rt.stats.rebuilds, before);
        assert_eq!(
            rt.state
                .characters_ui
                .data
                .memory()
                .unwrap()
                .recall_ticket(),
            Some(recall)
        );
        wait_for(&mut rt, &rx, |s| {
            s.characters_ui
                .data
                .memory()
                .is_some_and(|d| d.recall_result().is_some())
        });
        let result = rt
            .state
            .characters_ui
            .data
            .memory()
            .unwrap()
            .recall_result()
            .unwrap();
        assert!(
            matches!(result,Ok(Some(text)) if text.contains("fixture graph source")),
            "{result:?}"
        );
        let before = rt.stats.rebuilds;
        rt.update_if(|s, tx| {
            s.apply_rendered(
                Update::MemoryRecallResult(recall, Err("duplicate recall".into())),
                tx,
            )
        });
        rt.frame(0.016);
        assert_eq!(rt.stats.rebuilds, before);
        assert!(
            matches!(rt.state.characters_ui.data.memory().unwrap().recall_result(),Some(Ok(Some(text))) if text.contains("fixture graph source"))
        );
        click(&mut rt, "memory-recall");
        let retry = rt
            .state
            .characters_ui
            .data
            .memory()
            .unwrap()
            .recall_ticket()
            .unwrap();
        let before = rt.stats.rebuilds;
        rt.update_if(|s, tx| {
            s.apply_rendered(
                Update::MemoryRecallResult(retry, Err("visible recall failure".into())),
                tx,
            )
        });
        rt.frame(0.016);
        assert!(rt.stats.rebuilds > before);
        assert!(
            matches!(rt.state.characters_ui.data.memory().unwrap().recall_result(),Some(Err(e)) if e=="visible recall failure")
        );
        click(&mut rt, "memory-recall");
        let retired = rt
            .state
            .characters_ui
            .data
            .memory()
            .unwrap()
            .recall_ticket()
            .unwrap();
        click(&mut rt, &format!("memory-record-{}", ids[0].0));
        let before = rt.stats.rebuilds;
        rt.update_if(|s, tx| {
            s.apply_rendered(
                Update::MemoryRecallResult(retired, Ok(Some("retired recall".into()))),
                tx,
            )
        });
        rt.frame(0.016);
        assert_eq!(rt.stats.rebuilds, before);
        assert!(
            rt.state
                .characters_ui
                .data
                .memory()
                .unwrap()
                .recall_result()
                .is_none()
        );
        click(&mut rt, "memory-refresh");
        ready(&mut rt, &rx);
        assert_eq!(
            snapshot(&rt)
                .records()
                .iter()
                .find(|r| r.id == ids[2])
                .unwrap()
                .state,
            MemoryState::Forgotten
        );
        click(&mut rt, &format!("memory-record-{}", ids[2].0));
        click(&mut rt, "memory-restore");
        ready(&mut rt, &rx);
        click(&mut rt, &format!("memory-record-{}", ids[2].0));
        click(&mut rt, "memory-content");
        rt.key(rune::KeyEvent {
            key: rune::Key::Command('a'),
            mods: rune::Mods {
                cmd: true,
                ..Default::default()
            },
        });
        rt.paste("stale local edit".to_owned());
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        owner_edit(
            &mut rt,
            &rx,
            vec![MemoryCommand::Update {
                id: ids[2],
                priority: None,
                content: "external edit".into(),
            }],
        );
        click(&mut rt, "memory-save");
        settled(&mut rt, &rx);
        assert!(
            rt.state
                .characters_ui
                .data
                .memory()
                .unwrap()
                .editor()
                .error()
                .is_some()
        );
        click(&mut rt, "memory-discard");
        click(&mut rt, "memory-refresh");
        ready(&mut rt, &rx);
        assert_eq!(
            snapshot(&rt)
                .records()
                .iter()
                .find(|r| r.id == ids[2])
                .unwrap()
                .content,
            "external edit"
        );
        click(&mut rt, "memory-export");
        let file = profile.0.join("no-clobber.json");
        std::fs::write(&file, b"original").unwrap();
        rt.resolve_file_dialog(Some(file.clone())).unwrap();
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        settled(&mut rt, &rx);
        assert!(
            rt.state
                .characters_ui
                .data
                .memory()
                .unwrap()
                .editor()
                .error()
                .is_some()
        );
        assert_eq!(std::fs::read(&file).unwrap(), b"original");
        assert!(!std::fs::read_dir(&profile.0).unwrap().any(|e| {
            e.unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".pending")
        }));
    }

    struct RecipeVideo {
        screenshots: Screenshots,
        output: Option<std::path::PathBuf>,
        target: Option<rune::render::Offscreen>,
        clip: String,
        frame: usize,
    }
    impl RecipeVideo {
        fn new() -> Self {
            let screenshots = Screenshots::new();
            let output =
                std::env::var_os("NEUROMITA_TEST_RECIPE_VIDEO_DIR").map(std::path::PathBuf::from);
            let target = output.as_ref().map(|_| {
                let (_, gpu, _) = screenshots
                    .target
                    .as_ref()
                    .expect("video capture requires NEUROMITA_TEST_CAPTURE_DIR");
                rune::render::Offscreen::new(&gpu.device, 1440, 900)
            });
            Self {
                screenshots,
                output,
                target,
                clip: String::new(),
                frame: 0,
            }
        }
        fn start(&mut self, clip: &str) {
            self.clip = clip.to_owned();
            self.frame = 0;
            if let Some(dir) = &self.output {
                std::fs::create_dir_all(dir.join(clip)).unwrap();
            }
        }
        fn capture<S: 'static>(&mut self, rt: &mut Runtime<S>, name: &str) {
            self.screenshots.capture(rt, name);
        }
        fn frames(&mut self, rt: &mut Runtime<State>, count: usize) {
            let (Some(dir), Some(target), Some((_, gpu, renderer))) =
                (&self.output, &self.target, &mut self.screenshots.target)
            else {
                return;
            };
            for _ in 0..count {
                rt.frame(1.0 / 12.0);
                renderer.render_runtime_to_offscreen(&gpu.device, &gpu.queue, target, rt);
                let pixels = target.read(&gpu.device);
                rune::render::write_png(
                    &dir.join(&self.clip).join(format!("{:05}.png", self.frame)),
                    1440,
                    900,
                    &pixels,
                )
                .unwrap();
                if let Some((x, y)) = rt.pointer() {
                    use std::io::Write;
                    let mut trace = std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(dir.join(&self.clip).join("pointer.tsv"))
                        .unwrap();
                    writeln!(trace, "{}\t{}\t{}\t{}", self.frame, x, y, rt.pressing()).unwrap();
                }
                self.frame += 1;
            }
        }
        fn tap(&mut self, rt: &mut Runtime<State>, key: &str) {
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
            if self.output.is_none() {
                tap(rt, key);
                return;
            }
            let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
            rt.pointer_move(x, y);
            self.frames(rt, 2);
            rt.pointer_down(x, y);
            self.frames(rt, 1);
            rt.pointer_up(x, y);
            self.frames(rt, 5);
            rt.settle_all();
            rt.frame(0.016);
        }
    }

    #[test]
    fn hub_native_backend_listbox_keeps_install_separate_and_fences_stale_choices() {
        use super::super::hub_state::Confirm;
        use neuromita::ai_runtime::{
            native_model::NativeBackend, native_worker_package::WorkerBackendDependency,
        };
        let mut state = State::fixture();
        state.hub = super::super::hub_fixture::fixture();
        state.page = Page::AiHub;
        state.preview = false;
        let (owner, mut commands) = DesktopRuntime::test_channel();
        state.runtime = Some(owner);
        let key = state
            .model_catalog()
            .packages()
            .iter()
            .find(|p| p.key.package_id == "f5-tts")
            .unwrap()
            .key
            .clone();
        state.hub.select_package(key);
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1440.0, 900.0),
            Env::new(true, 1.0),
        );
        rt.add_font(
            include_bytes!("../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
        );
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let press = |rt: &mut Runtime<State>, key| {
            rt.key(rune::KeyEvent {
                key,
                mods: Default::default(),
            });
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
        };
        tap(&mut rt, "hub-backend");
        assert!(rt.find("hub-backend-options").is_some());
        assert!(rt.find("hub-backend-install-trt").is_some());
        rt.update_if(|_, tx| {
            tx.focus("hub-backend-options-item-cuda", true);
            false
        });
        rt.frame(0.016);
        press(&mut rt, rune::Key::Down);
        assert_eq!(
            rt.presented_focus_key(),
            Some("hub-backend-options-item-wgpu")
        );
        assert_eq!(
            rt.state.hub.browser().backend_id(),
            Some(NativeBackend::Cuda)
        );
        press(&mut rt, rune::Key::Down);
        assert_eq!(
            rt.presented_focus_key(),
            Some("hub-backend-options-item-cuda")
        );
        press(&mut rt, rune::Key::Down);
        press(&mut rt, rune::Key::Enter);
        assert_eq!(
            rt.state.hub.browser().backend_id(),
            Some(NativeBackend::Wgpu)
        );
        assert!(rt.state.hub.browser().detail_menu().is_none());
        assert_eq!(rt.presented_focus_key(), Some("hub-backend"));
        assert!(commands.try_recv().is_err());
        tap(&mut rt, "hub-backend");
        tap_select_option(&mut rt, "hub-backend-install-trt");
        assert!(matches!(
            rt.state.hub.browser().confirmation(),
            Some(Confirm::Runtime(WorkerBackendDependency::TensorRtRtx))
        ));
        assert_eq!(
            rt.state.hub.browser().backend_id(),
            Some(NativeBackend::Wgpu)
        );
        assert!(commands.try_recv().is_err());
        tap(&mut rt, "hub-confirm-cancel");
        let old_scope = rt.state.hub.detail_scope();
        rt.update_if(|s, _| {
            let gpu = s.hub.browser().gpu_id().map(str::to_owned);
            s.hub.choose_gpu("missing-adapter");
            assert_eq!(s.hub.browser().gpu_id(), gpu.as_deref());
            let key = s
                .model_catalog()
                .packages()
                .iter()
                .find(|p| p.key.package_id == "silero-tts")
                .unwrap()
                .key
                .clone();
            s.hub.select_package(key);
            assert!(!s.hub.admits_detail(&old_scope));
            s.hub
                .request_backend_install(NativeBackend::Trt, WorkerBackendDependency::TensorRtRtx);
            assert!(s.hub.browser().confirmation().is_none());
            let speaker = s.hub.browser().voice_speaker().map(str::to_owned);
            s.hub.choose_speaker("missing-speaker");
            assert_eq!(s.hub.browser().voice_speaker(), speaker.as_deref());
            true
        });
        assert!(commands.try_recv().is_err());
    }

    #[test]
    fn hub_model_parameters_preserve_core_commands_and_compact_choices() {
        use super::super::hub_state::{Confirm, DetailTab};
        use crate::desktop_common::contracts::{Command, WorkerBrowserCommand};
        use neuromita::ai_runtime::native_model::NativeBackend;
        use neuromita::settings::InferenceParameter;
        let mut state = State::fixture();
        state.hub = super::super::hub_fixture::fixture();
        state.page = Page::AiHub;
        state.preview = false;
        let (owner, mut commands) = DesktopRuntime::test_channel();
        state.runtime = Some(owner);
        let key = |hub: &super::super::hub_state::Hub, id: &str| {
            hub.catalog()
                .packages()
                .iter()
                .find(|p| p.key.package_id == id)
                .unwrap()
                .key
                .clone()
        };
        state.hub.select_package(key(&state.hub, "f5-tts"));
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1440.0, 900.0),
            Env::new(true, 1.0),
        );
        rt.add_font(
            include_bytes!("../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
        );
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let mut shots = Screenshots::new();
        shots.capture(&mut rt, "hub-parameters-f5");
        assert!(rt.find("hub-weights-section").is_none());
        assert_eq!(rt.state.hub.browser().gpu_id(), Some("fixture-gpu"));
        assert!(rt.find("hub-model-install").is_none());
        assert!(rt.find("hub-save-steps").is_none());
        tap(&mut rt, "hub-gpu");
        shots.capture(&mut rt, "hub-parameters-gpu-choice");
        assert!(rt.find("hub-gpu-options-item-").is_none());
        tap_select_option(&mut rt, "hub-gpu-options-item-fixture-gpu2");
        assert_eq!(rt.state.hub.browser().gpu_id(), Some("fixture-gpu2"));
        tap(&mut rt, "hub-backend");
        shots.capture(&mut rt, "hub-parameters-backend-choice");
        assert!(rt.find("hub-backend-install-trt").is_some());
        tap(&mut rt, "hub-backend-install-trt");
        assert!(matches!(
            rt.state.hub.browser().confirmation(),
            Some(Confirm::Runtime(_))
        ));
        assert!(commands.try_recv().is_err());
        tap(&mut rt, "hub-confirm-cancel");
        tap(&mut rt, "hub-backend");
        tap_select_option(&mut rt, "hub-backend-options-item-wgpu");
        assert_eq!(
            rt.state.hub.browser().backend_id(),
            Some(NativeBackend::Wgpu)
        );
        assert_eq!(rt.state.hub.browser().gpu_id(), Some("fixture-gpu"));
        tap(&mut rt, "hub-model");
        tap_select_option(&mut rt, "hub-model-options-item-f5_tts_cross_lingual");
        assert!(matches!(
            rt.state.hub.browser().confirmation(),
            Some(Confirm::Model(_))
        ));
        tap(&mut rt, "hub-confirm-cancel");
        assert_eq!(rt.state.hub.browser().model_id(), Some("f5_tts_ru"));
        tap(&mut rt, "hub-rvc-toggle-f5-tts");
        assert!(commands.try_recv().is_err());
        assert!(
            rt.state
                .hub
                .voice_conversion_enabled(&rt.state.hub.model().unwrap().receipts[0])
        );
        assert!(!rt.state.hub.model().unwrap().receipts[0].rvc_enabled);
        rt.update_if(|s, _| {
            s.hub
                .fixture_parameter_mut(InferenceParameter::Steps)
                .unwrap()
                .replace_text("24");
            s.hub
                .fixture_parameter_mut(InferenceParameter::Seed)
                .unwrap()
                .replace_text("123");
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        tap(&mut rt, "hub-save-execution");
        assert!(matches!(
            rt.state.hub.browser().confirmation(),
            Some(Confirm::Execution)
        ));
        tap(&mut rt, "hub-confirm-accept");
        match commands.try_recv().unwrap() {
            Command::HubWorkerAt(
                _,
                HubWorkerAction::Browse(WorkerBrowserCommand::SaveConfiguration {
                    execution: Some((NativeBackend::Wgpu, Some(gpu))),
                    edits,
                    conversions,
                    ..
                }),
            ) => {
                assert_eq!(gpu, "fixture-gpu");
                assert_eq!(
                    conversions,
                    vec![neuromita::settings::WorkerVoiceConversionEdit {
                        model: neuromita::settings::SpeechModelReference::rust(
                            "f5_tts_ru",
                            "f5-tts"
                        ),
                        enabled: true
                    }]
                );
                assert_eq!(
                    edits,
                    vec![
                        neuromita::settings::WorkerInferenceEdit::Parameter(
                            InferenceParameter::Steps,
                            24
                        ),
                        neuromita::settings::WorkerInferenceEdit::Parameter(
                            InferenceParameter::Seed,
                            123
                        )
                    ]
                );
            }
            _ => panic!("expected one atomic configuration command"),
        }
        assert!(commands.try_recv().is_err());
        rt.update_if(|s, _| {
            s.hub.fixture_clear_pending();
            let key = s.hub.browser().selected().cloned().unwrap();
            s.hub.select_package(key);
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert!(rt.find("hub-detail-resources").is_none());
        rt.update_if(|s, _| {
            s.hub.fixture_clear_pending();
            s.hub.select_package(key(&s.hub, "silero-tts"));
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert_eq!(rt.state.hub.browser().detail_tab(), DetailTab::Parameters);
        assert!(rt.find("hub-gpu").is_none());
        assert!(rt.find("hub-backend").is_none());
        shots.capture(&mut rt, "hub-parameters-silero");
        rt.set_viewport((1120.0, 680.0), 1.0);
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let save = rt.presented("hub-save-execution").unwrap().0;
        assert!(
            save[1] + save[3] <= 656.0,
            "voice save must fit compact viewport: {save:?}"
        );
        rt.set_viewport((1440.0, 900.0), 1.0);
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        tap(&mut rt, "hub-character");
        shots.capture(&mut rt, "hub-parameters-character-choice");
        tap_select_option(&mut rt, "hub-character-options-item-Kind");
        assert_eq!(
            rt.state.hub.browser().voice_character(),
            neuromita::character::CharacterId::Kind
        );
        tap(&mut rt, "hub-speaker");
        tap_select_option(&mut rt, "hub-speaker-options-item-xenia");
        assert_eq!(rt.state.hub.browser().voice_speaker(), Some("xenia"));
        assert!(rt.state.hub.has_draft_changes());
        tap(&mut rt, "hub-model");
        tap_select_option(&mut rt, "hub-model-options-item-v3_en");
        assert!(matches!(
            rt.state.hub.browser().confirmation(),
            Some(Confirm::Model(_))
        ));
        tap(&mut rt, "hub-confirm-accept");
        assert_eq!(rt.state.hub.browser().model_id(), Some("v3_en"));
        assert_eq!(rt.state.hub.browser().detail_menu(), None);
        tap(&mut rt, "hub-speaker");
        assert!(rt.find("hub-speaker-options-item-en_0").is_some());
        shots.capture(&mut rt, "hub-parameters-speaker-choice");
        rt.key(rune::KeyEvent {
            key: rune::Key::Escape,
            mods: Default::default(),
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert!(rt.state.hub.browser().detail_menu().is_none());
        // Additional model install uses its exact ID, rather than the worker default.
        assert!(commands.try_recv().is_err());
        tap(&mut rt, "hub-model-install");
        assert!(
            matches!(commands.try_recv().unwrap(),Command::HubWorkerAt(_, HubWorkerAction::Browse(WorkerBrowserCommand::PrepareRecipe{model:Some(id),..})) if id=="v3_en")
        );
    }

    #[test]
    fn hub_installation_popup_projects_background_recipe_and_requires_review() {
        use super::super::hub_state::{Confirm, Pending, RecipeStage};
        use crate::desktop_common::contracts::{
            Command, WorkerBrowserCommand, WorkerBrowserUpdate,
        };
        use neuromita::ai_runtime::{
            native_model::NativeBackend,
            native_worker_package::WorkerPackage,
            native_worker_recipe::{
                WorkerRecipeEntry, WorkerRecipeModel, WorkerRecipePlan, WorkerRecipeSelection,
            },
        };
        use neuromita::presentation::ai_hub_catalog::SpeechHubResourceState;
        use neuromita::settings::WorkerExecutionPreference;
        let mut state = State::fixture();
        state.hub = super::super::hub_fixture::fixture();
        state.preview = false;
        let (owner, mut commands) = DesktopRuntime::test_channel();
        state.runtime = Some(owner);
        state.navigate(Page::AiHub);
        assert!(matches!(
            commands.try_recv().unwrap(),
            Command::CheckWorkerUpdates(None)
        ));
        let pos = state
            .model_catalog()
            .packages()
            .iter()
            .position(|p| p.key.package_id == "silero-tts")
            .unwrap();
        let mut package = state
            .hub
            .fixture_catalog_mut()
            .fixture_packages_mut()
            .remove(pos);
        package.verified = false;
        package.rvc_available = false;
        for model in &mut package.models {
            model.readiness.weights_ready = false;
        }
        let key = package.key.clone();
        let card = state
            .hub
            .fixture_catalog_mut()
            .fixture_cards_mut()
            .iter_mut()
            .find(|c| c.key.as_ref() == Some(&key))
            .unwrap();
        card.status = SpeechHubResourceState::Discovered;
        let index: serde_json::Value = serde_json::from_slice(include_bytes!(
            "../../../resources/native-workers/staged-release-index.json"
        ))
        .unwrap();
        let packages: Vec<WorkerPackage> =
            serde_json::from_value(index["packages"].clone()).unwrap();
        let mut descriptor = packages
            .iter()
            .find(|p| p.package_id == "silero-tts")
            .unwrap()
            .clone();
        descriptor.archive.sha256 = key.archive_sha256.clone();
        package.version = descriptor.package_version.clone();
        card.version = Some(descriptor.package_version.clone());
        card.bytes = Some(descriptor.archive.size_bytes);
        let selection = WorkerRecipeSelection {
            package_id: key.package_id.clone(),
            archive_sha256: key.archive_sha256.clone(),
            model_ids: vec!["v5_ru".into()],
            include_rvc: true,
            replace_archive: None,
        };
        let review = |selection: WorkerRecipeSelection| {
            let models = selection
                .model_ids
                .iter()
                .map(|id| WorkerRecipeModel {
                    id: id.clone(),
                    title: if id == "v5_ru" {
                        "Silero v5 Russian".into()
                    } else {
                        "Silero v3 English".into()
                    },
                    bytes: if id == "v5_ru" {
                        145_380_000
                    } else {
                        57_194_546
                    },
                    installed: false,
                    destination: "fixture/weights".into(),
                    revision: [0; 32],
                })
                .collect();
            Box::new(WorkerRecipePlan {
                entries: vec![WorkerRecipeEntry {
                    package: descriptor.clone(),
                    execution: WorkerExecutionPreference {
                        backend: NativeBackend::Flex,
                        gpu: None,
                    },
                    recommended: false,
                    installed: true,
                    destination: "fixture/worker".into(),
                    models,
                    archive_cached: false,
                }],
                pending_rvc: selection.include_rvc.then(|| {
                    packages
                        .iter()
                        .find(|p| p.package_id == "rvc-v2")
                        .unwrap()
                        .clone()
                }),
                selection,
                runtimes: vec![],
                settings_revision: None,
                inventory_revision: 0,
            })
        };
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1440.0, 900.0),
            Env::new(true, 1.0),
        );
        rt.add_font(
            include_bytes!("../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
        );
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let mut video = RecipeVideo::new();
        video.start("01-preparation-cancellation");
        let card_height = rt.presented("hub-card-silero-tts").unwrap().0[3];
        video.frames(&mut rt, 6);
        video.tap(&mut rt, "hub-open-silero-tts");
        assert!(matches!(
            rt.state.hub.browser().confirmation(),
            Some(Confirm::Package(_))
        ));
        assert!(rt.state.hub.recipe().is_none());
        assert!(
            commands.try_recv().is_err(),
            "information must not download anything"
        );
        video.capture(&mut rt, "install-info");
        video.tap(&mut rt, "hub-confirm-cancel");
        video.tap(&mut rt, "hub-install-silero-tts");
        assert!(
            rt.state.hub.browser().confirmation().is_none(),
            "direct install stays in card"
        );
        assert!(matches!(
            commands.try_recv().unwrap(),
            Command::HubWorkerAt(
                _,
                HubWorkerAction::Browse(WorkerBrowserCommand::PrepareRecipe { .. })
            )
        ));
        for percent in [12, 35, 67] {
            rt.update_if(|s, _| {
                s.hub.download.set(Some((
                    format!("Получено {:.1} / 24 МиБ", 24.0 * percent as f32 / 100.0),
                    percent,
                    true,
                )));
                true
            });
            video.frames(&mut rt, 4);
        }
        video.frames(&mut rt, 8);
        video.capture(&mut rt, "install-card-preparing");
        video.tap(&mut rt, "hub-install-silero-tts");
        video.capture(&mut rt, "install-preparing");
        video.tap(&mut rt, "hub-confirm-cancel");
        assert_eq!(rt.state.hub.recipe().unwrap().stage, RecipeStage::Preparing);
        assert!(
            commands.try_recv().is_err(),
            "closing the popup must not cancel the transfer"
        );
        // Explicit cancellation is separate, and leaves the worker in its verified inventory state.
        assert_eq!(
            rt.presented("hub-card-silero-tts").unwrap().0[3],
            card_height
        );
        video.tap(&mut rt, "hub-cancel-silero-tts");
        assert!(
            commands.try_recv().is_err(),
            "destructive action requires confirmation"
        );
        video.frames(&mut rt, 10);
        video.capture(&mut rt, "install-cancel-review");
        video.tap(&mut rt, "hub-cancel-keep");
        assert!(rt.state.hub.browser().confirmation().is_none());
        assert!(commands.try_recv().is_err());
        video.tap(&mut rt, "hub-cancel-silero-tts");
        video.tap(&mut rt, "hub-cancel-confirm");
        assert!(
            matches!(commands.try_recv().unwrap(),Command::CancelWorkerRecipe(ticket) if Some(ticket)==rt.state.hub.pending_ticket())
        );
        assert_eq!(
            rt.state.hub.recipe().unwrap().stage,
            RecipeStage::Cancelling
        );
        rt.update_if(|s, _| {
            s.hub.download.set(None);
            s.hub.result(
                s.hub.pending_ticket().unwrap(),
                Err("fixture cancellation".into()),
            );
            true
        });
        assert_eq!(rt.state.hub.recipe().unwrap().stage, RecipeStage::Cancelled);
        assert_eq!(
            rt.presented("hub-card-silero-tts").unwrap().0[3],
            card_height
        );
        video.tap(&mut rt, "hub-install-silero-tts");
        video.capture(&mut rt, "install-cancelled");
        video.frames(&mut rt, 9);
        video.tap(&mut rt, "hub-confirm-accept");
        assert!(matches!(
            commands.try_recv().unwrap(),
            Command::HubWorkerAt(
                _,
                HubWorkerAction::Browse(WorkerBrowserCommand::PrepareRecipe { .. })
            )
        ));
        video.tap(&mut rt, "hub-confirm-cancel");
        // Project a verified archive result while the modal is closed.
        package.verified = true;
        rt.update_if(|s, _| {
            s.hub
                .fixture_catalog_mut()
                .fixture_packages_mut()
                .push(package);
            s.hub
                .fixture_catalog_mut()
                .fixture_cards_mut()
                .iter_mut()
                .find(|c| c.key.as_ref() == Some(&key))
                .unwrap()
                .status = SpeechHubResourceState::PackageOnly;
            s.hub.fixture_clear_pending();
            s.hub.download.set(None);
            s.hub
                .fixture_recipe_mut()
                .unwrap()
                .prepared(selection.clone(), Ok(review(selection.clone())));
            true
        });
        assert!(rt.state.hub.browser().confirmation().is_none());
        assert_eq!(rt.state.hub.recipe().unwrap().stage, RecipeStage::Review);
        assert!(
            commands.try_recv().is_err(),
            "model weights require confirmation"
        );
        video.start("02-selection-installation");
        video.frames(&mut rt, 9);
        video.capture(&mut rt, "install-card-review");
        video.tap(&mut rt, "hub-install-silero-tts");
        video.capture(&mut rt, "install-review");
        video.tap(&mut rt, "hub-recipe-model-trigger");
        video.frames(&mut rt, 7);
        video.capture(&mut rt, "install-model-selector");
        video.tap(&mut rt, "hub-recipe-models-option-v5_ru");
        assert!(
            rt.state
                .hub
                .recipe()
                .unwrap()
                .selection
                .as_ref()
                .unwrap()
                .model_ids
                .is_empty()
        );
        video.tap(&mut rt, "hub-recipe-models-option-v5_ru");
        video.tap(&mut rt, "hub-recipe-models-option-v3_en");
        assert!(
            commands.try_recv().is_err(),
            "checkbox edits are batched while the menu is open"
        );
        video.frames(&mut rt, 7);
        video.capture(&mut rt, "install-models-checked");
        rt.key(rune::KeyEvent {
            key: rune::Key::Escape,
            mods: Default::default(),
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let selected = match commands.try_recv().unwrap() {
            Command::HubWorkerAt(
                _,
                HubWorkerAction::Browse(WorkerBrowserCommand::PreviewRecipe(selection)),
            ) => selection,
            _ => panic!("expected review"),
        };
        assert_eq!(selected.model_ids, vec!["v3_en", "v5_ru"]);
        rt.update_if(|s, _| {
            s.hub.result(
                s.hub.pending_ticket().unwrap(),
                Ok(WorkerBrowserUpdate::RecipePlan(review(selected.clone()))),
            );
            true
        });
        video.frames(&mut rt, 6);
        // RVC archive discovery is its own consent boundary, never installs weights implicitly.
        video.tap(&mut rt, "hub-confirm-accept");
        assert!(matches!(
            commands.try_recv().unwrap(),
            Command::HubWorkerAt(
                _,
                HubWorkerAction::Browse(WorkerBrowserCommand::DiscoverRecipeRvc { .. })
            )
        ));
        video.tap(&mut rt, "hub-confirm-cancel");
        rt.update_if(|s, _| {
            let mut plan = review(selected.clone());
            plan.pending_rvc = None;
            s.hub.result(
                s.hub.pending_ticket().unwrap(),
                Ok(WorkerBrowserUpdate::RecipePlan(plan)),
            );
            true
        });
        assert_eq!(rt.state.hub.recipe().unwrap().stage, RecipeStage::Review);
        assert!(commands.try_recv().is_err());
        video.tap(&mut rt, "hub-install-silero-tts");
        video.tap(&mut rt, "hub-confirm-accept");
        assert!(matches!(
            commands.try_recv().unwrap(),
            Command::HubWorkerAt(
                _,
                HubWorkerAction::Browse(WorkerBrowserCommand::ConfirmRecipe { .. })
            )
        ));
        for percent in [8, 22, 42] {
            rt.update_if(|s, _| {
                s.hub.download.set(Some((
                    "Загрузка весов Silero v5 Russian".into(),
                    percent,
                    true,
                )));
                true
            });
            video.frames(&mut rt, 4);
        }
        video.capture(&mut rt, "install-resources");
        video.tap(&mut rt, "hub-recipe-cancel-operation");
        assert!(commands.try_recv().is_err());
        video.tap(&mut rt, "hub-cancel-keep");
        assert!(matches!(
            rt.state.hub.browser().confirmation(),
            Some(Confirm::Package(_))
        ));
        video.tap(&mut rt, "hub-confirm-cancel");
        video.frames(&mut rt, 10);
        video.capture(&mut rt, "install-card-resources");
        for percent in [57, 78, 95] {
            rt.update_if(|s, _| {
                s.hub.download.set(Some((
                    "Загрузка весов Silero v5 Russian".into(),
                    percent,
                    true,
                )));
                true
            });
            video.frames(&mut rt, 4);
        }
        assert_eq!(rt.state.hub.pending_kind(), Some(Pending::RecipeInstall));
        assert!(commands.try_recv().is_err());
        // Completion is independent of modal visibility, and readiness comes from inventory.
        rt.update_if(|s, _| {
            s.hub.download.set(None);
            s.apply(Update::WorkerBrowserAt(
                s.hub.pending_ticket().unwrap(),
                Ok(WorkerBrowserUpdate::Installed {
                    reused: false,
                    warning: None,
                }),
            ));
            s.hub
                .fixture_catalog_mut()
                .fixture_cards_mut()
                .iter_mut()
                .find(|c| c.key.as_ref() == Some(&key))
                .unwrap()
                .status = SpeechHubResourceState::PackageAndAssets;
            true
        });
        assert_eq!(rt.state.hub.recipe().unwrap().stage, RecipeStage::Complete);
        assert!(
            rt.state.hub.browser().confirmation().is_none(),
            "background completion must not reopen the popup"
        );
        video.frames(&mut rt, 18);
        assert!(rt.find("hub-confirm-layer").is_none());
        video.capture(&mut rt, "install-card-complete");
        video.frames(&mut rt, 9);
        assert!(commands.try_recv().is_err());
    }

    #[test]
    fn hub_update_starts_without_opening_a_resource_modal() {
        use crate::desktop_common::contracts::WorkerBrowserCommand;
        let mut state = State::fixture();
        state.hub = super::super::hub_fixture::fixture();
        state.preview = false;
        let (owner, mut commands) = DesktopRuntime::test_channel();
        state.runtime = Some(owner);
        state.navigate(Page::AiHub);
        assert!(matches!(
            commands.try_recv().unwrap(),
            Command::CheckWorkerUpdates(None)
        ));
        let card = state
            .hub
            .fixture_catalog_mut()
            .fixture_cards_mut()
            .iter_mut()
            .find(|card| card.id == "f5-tts")
            .unwrap();
        let old = card.key.clone().unwrap();
        card.update_available = true;
        state.hub_update_worker(old.clone(), Some("f5_tts_ru".into()));
        assert!(state.hub.browser().confirmation().is_none());
        assert!(matches!(commands.try_recv().unwrap(),
            Command::HubWorkerAt(_, HubWorkerAction::Browse(WorkerBrowserCommand::PrepareRecipe { digest, update: true, .. }))
            if digest == old.archive_sha256));

        use super::super::hub_state::{Pending, RecipeStage};
        use crate::desktop_common::contracts::WorkerBrowserUpdate;
        state
            .hub
            .fixture_recipe_mut()
            .unwrap()
            .transition(RecipeStage::Installing);
        let ticket = state.hub.fixture_pending(Pending::RecipeInstall);
        state.apply(Update::WorkerBrowserAt(
            ticket,
            Ok(WorkerBrowserUpdate::Installed {
                reused: false,
                warning: None,
            }),
        ));
        assert!(state.hub.verifying_install(&old));
        assert!(state.hub.notice.is_none());
        assert!(!state.hub.update_available(&old));
        state.hub_update_worker(old.clone(), None);
        assert!(commands.try_recv().is_err());

        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1440.0, 900.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        tap(&mut rt, "hub-update-f5-tts");
        assert!(commands.try_recv().is_err());
        assert!(rt.state.hub.pending_kind().is_none());
        rt.update(|s, _| {
            s.hub.replace_catalog(&IndexedCatalog::default());
        });
        assert!(!rt.state.hub.verifying_install(&old));
        assert!(rt.state.hub.notice.is_none());
    }

    #[test]
    fn hub_opens_a_cached_package_and_checks_updates_on_request() {
        let mut state = State::fixture();
        state.hub = super::super::hub_fixture::fixture();
        state.preview = false;
        let (owner, mut commands) = DesktopRuntime::test_channel();
        state.runtime = Some(owner);
        state.navigate(Page::AiHub);
        assert!(matches!(
            commands.try_recv().unwrap(),
            Command::CheckWorkerUpdates(None)
        ));
        state.navigate(Page::AiHub);
        let key = state.model_catalog().packages()[0].key.clone();
        state.hub_open(key);
        assert!(state.hub.model().is_some());
        assert!(state.hub.pending_kind().is_none());
        assert!(commands.try_recv().is_err());
        let mut ui = Runtime::new(
            state,
            super::super::view,
            (1440.0, 900.0),
            Env::new(true, 1.0),
        );
        ui.frame(0.016);
        ui.settle_all();
        ui.frame(0.016);
        tap(&mut ui, "hub-detail-check-updates");
        assert!(matches!(
            commands.try_recv().unwrap(),
            Command::CheckWorkerUpdates(Some(_))
        ));
    }

    #[test]
    fn hub_installs_only_the_selected_missing_model() {
        use super::super::hub_state::{Confirm, Pending, RecipeStage};
        use crate::desktop_common::contracts::WorkerBrowserCommand;
        let mut state = State::fixture();
        state.hub = super::super::hub_fixture::fixture();
        state.preview = false;
        let (owner, mut commands) = DesktopRuntime::test_channel();
        state.runtime = Some(owner);
        state.navigate(Page::AiHub);
        assert!(matches!(
            commands.try_recv().unwrap(),
            Command::CheckWorkerUpdates(None)
        ));
        let key = state
            .model_catalog()
            .packages()
            .iter()
            .find(|p| p.key.package_id == "silero-tts")
            .unwrap()
            .key
            .clone();
        state.hub.select_package(key.clone());
        assert_eq!(state.hub.browser().model_id(), Some("v5_ru"));
        assert!(state.hub.model().unwrap().readiness.weights_ready);
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1440.0, 900.0),
            Env::new(true, 1.0),
        );
        rt.add_font(
            include_bytes!("../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
        );
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert!(rt.find("hub-model-install").is_none());
        tap(&mut rt, "hub-model");
        tap_select_option(&mut rt, "hub-model-options-item-v3_en");
        assert_eq!(rt.state.hub.browser().model_id(), Some("v3_en"));
        assert!(rt.find("hub-detail-resources").is_none());
        let model_row = rt.presented("hub-model-section").unwrap().0;
        tap(&mut rt, "hub-model-install");
        assert!(rt.state.hub.browser().confirmation().is_none());
        assert!(rt.find("hub-operation-status").is_some());
        assert_eq!(rt.presented("hub-model-section").unwrap().0, model_row);
        assert_eq!(rt.state.hub.pending_kind(), Some(Pending::RecipePrepare));
        assert_eq!(rt.state.hub.recipe().unwrap().stage, RecipeStage::Preparing);
        assert!(
            matches!(commands.try_recv().unwrap(),Command::HubWorkerAt(_, HubWorkerAction::Browse(WorkerBrowserCommand::PrepareRecipe { model:Some(id), .. })) if id == "v3_en")
        );
        assert!(commands.try_recv().is_err());
        tap(&mut rt, "hub-session-open");
        assert!(
            matches!(rt.state.hub.browser().confirmation(),Some(Confirm::Package(k)) if k == &key)
        );
        tap(&mut rt, "hub-confirm-cancel");
        assert!(rt.state.hub.browser().confirmation().is_none());
        assert!(!rt.state.hub.recipe().unwrap().review_auto_open);
        assert_eq!(rt.state.hub.pending_kind(), Some(Pending::RecipePrepare));
        assert!(commands.try_recv().is_err());
    }

    #[test]
    fn hub_review_excludes_installed_models_and_rvc() {
        use super::super::hub_state::{RecipeSession, RecipeStage};
        use neuromita::ai_runtime::native_worker_recipe::WorkerRecipeSelection;
        let mut state = State::fixture();
        state.hub = super::super::hub_fixture::fixture();
        state.preview = false;
        state.navigate(Page::AiHub);
        let key = state
            .model_catalog()
            .packages()
            .iter()
            .find(|p| p.key.package_id == "silero-tts")
            .unwrap()
            .key
            .clone();
        state.hub.select_package(key.clone());
        let mut recipe = RecipeSession::new(key.clone());
        recipe.transition(RecipeStage::Review);
        recipe.selection = Some(WorkerRecipeSelection {
            package_id: key.package_id.clone(),
            archive_sha256: key.archive_sha256.clone(),
            model_ids: vec!["v3_en".into()],
            include_rvc: false,
            replace_archive: None,
        });
        state.hub.fixture_set_recipe(recipe);
        state.hub_show_recipe(key);
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1440.0, 900.0),
            Env::new(true, 1.0),
        );
        rt.add_font(
            include_bytes!("../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
        );
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert!(rt.find("hub-recipe-rvc-installed").is_some());
        assert!(rt.find("hub-recipe-rvc").is_none());
        tap(&mut rt, "hub-recipe-model-trigger");
        assert!(rt.find("hub-recipe-models-option-v5_ru").is_some());
        rt.update_if(|s, _| {
            s.hub_toggle_recipe_model("v5_ru");
            s.hub_toggle_recipe_rvc();
            true
        });
        let selection = rt.state.hub.recipe().unwrap().selection.as_ref().unwrap();
        assert_eq!(selection.model_ids, vec!["v3_en"]);
        assert!(!selection.include_rvc);
        let mut video = RecipeVideo::new();
        video.capture(&mut rt, "install-review-missing-only");
    }

    #[test]
    fn hub_recipe_completion_preserves_explicit_modal_visibility() {
        use super::super::hub_state::{Confirm, Pending, RecipeSession, RecipeStage};
        use crate::desktop_common::contracts::WorkerBrowserUpdate;
        for (opened, left_page, cancel_prompt) in [
            (false, false, false),
            (true, false, false),
            (true, true, false),
            (false, false, true),
            (true, false, true),
        ] {
            let mut state = State::fixture();
            state.hub = super::super::hub_fixture::fixture();
            state.navigate(Page::AiHub);
            let key = state
                .model_catalog()
                .packages()
                .iter()
                .find(|p| p.key.package_id == "silero-tts")
                .unwrap()
                .key
                .clone();
            let mut recipe = RecipeSession::new(key.clone());
            recipe.transition(RecipeStage::Installing);
            state.hub.fixture_set_recipe(recipe);
            state.hub.fixture_pending(Pending::RecipeInstall);
            if opened {
                state.hub_show_recipe(key.clone());
            }
            if cancel_prompt {
                state.hub_request_cancel_recipe();
            }
            if left_page {
                state.navigate(Page::Home);
            }
            assert_eq!(state.hub.pending_kind(), Some(Pending::RecipeInstall));
            assert_eq!(state.hub.recipe().unwrap().stage, RecipeStage::Installing);
            state.apply(Update::WorkerBrowserAt(
                state.hub.pending_ticket().unwrap(),
                Ok(WorkerBrowserUpdate::Installed {
                    reused: false,
                    warning: None,
                }),
            ));
            if left_page {
                state.navigate(Page::AiHub);
            }
            assert_eq!(state.hub.recipe().unwrap().stage, RecipeStage::Complete);
            assert_eq!(
                state.hub.browser().confirmation().is_some(),
                opened && !left_page
            );
            if opened && !left_page {
                assert!(
                    matches!(state.hub.browser().confirmation(),Some(Confirm::Package(k)) if k == &key)
                );
            }
            let mut rt = Runtime::new(
                state,
                super::super::view,
                (1440.0, 900.0),
                Env::new(true, 1.0),
            );
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
            assert_eq!(rt.find("hub-confirm-layer").is_some(), opened && !left_page);
            if opened && !left_page {
                let mut video = RecipeVideo::new();
                video.capture(&mut rt, "install-complete-kept-open");
            }
        }
    }

    #[test]
    fn hub_published_update_warning_is_not_cancellation() {
        use super::super::hub_state::{Pending, RecipeSession, RecipeStage};
        use crate::desktop_common::contracts::WorkerBrowserUpdate;
        let mut state = State::fixture();
        state.hub = super::super::hub_fixture::fixture();
        let key = state
            .model_catalog()
            .packages()
            .iter()
            .find(|p| p.key.package_id == "silero-tts")
            .unwrap()
            .key
            .clone();
        let mut recipe = RecipeSession::new(key);
        recipe.transition(RecipeStage::Installing);
        recipe.transition(RecipeStage::Cancelling);
        state.hub.fixture_set_recipe(recipe);
        state.hub.fixture_pending(Pending::RecipeInstall);
        let warning = "TTS worker reinitialization failed".to_owned();
        state.apply(Update::WorkerBrowserAt(
            state.hub.pending_ticket().unwrap(),
            Ok(WorkerBrowserUpdate::Installed {
                reused: false,
                warning: Some(warning.clone()),
            }),
        ));
        let recipe = state.hub.recipe().unwrap();
        assert_eq!(recipe.stage, RecipeStage::Complete);
        assert_eq!(recipe.error.as_ref(), Some(&warning));
        assert_eq!(state.hub.error.as_ref(), Some(&warning));
    }

    #[test]
    fn gallery_preview_uses_native_zoom_metadata_and_resets_on_navigation() {
        use super::super::gallery_state::Photo;
        let profile =
            Profile(std::env::temp_dir().join(format!("rune-gallery-{}", uuid::Uuid::new_v4())));
        std::fs::create_dir(&profile.0).unwrap();
        let mut state = State::fixture();
        state.navigate(Page::Gallery);
        let mut photos = Vec::new();
        for (i, (w, h)) in [(960u32, 540u32), (320, 240)].into_iter().enumerate() {
            let path = profile.0.join(format!("photo-{i}.png"));
            let pixels = (0..h)
                .flat_map(|y| {
                    (0..w).flat_map(move |x| [(x % 256) as u8, (y % 256) as u8, 150, 255])
                })
                .collect::<Vec<_>>();
            rune::render::write_png(&path, w, h, &pixels).unwrap();
            let m = std::fs::metadata(&path).unwrap();
            photos.push(Photo {
                path,
                modified: m.modified().unwrap(),
                bytes: m.len(),
            });
        }
        let first_key = photos[0].key();
        state.gallery_ui.replace(Ok(photos), true);
        for (_, image) in &state.gallery_ui.thumbs {
            image.wait().unwrap();
        }
        let first = state.gallery_ui.thumbs[0].1.id();
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1440.0, 900.0),
            Env::new(true, 1.0),
        );
        rt.poll = Some(State::poll_resources);
        rt.add_font(
            include_bytes!("../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
        );
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert_eq!(rt.state.gallery_ui.thumbs[0].1.size(), Some([240, 135]));
        rt.set_viewport((1440.0, 900.0), 1.25);
        rt.frame(0.016);
        rt.frame(0.016);
        assert_eq!(rt.state.gallery_ui.thumbs[0].1.wait().unwrap(), [300, 169]);
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        rt.set_viewport((1440.0, 900.0), 1.0);
        rt.frame(0.016);
        rt.frame(0.016);
        assert_eq!(rt.state.gallery_ui.thumbs[0].1.wait().unwrap(), [240, 135]);
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        tap(&mut rt, &first_key);
        let image = &rt.state.gallery_ui.selected().unwrap().1;
        image.wait().unwrap();
        assert_ne!(image.id(), first);
        assert_eq!(image.size(), Some([960, 540]));
        assert!(rt.state.gallery_ui.thumbs.is_empty());
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let stage_key = rt.state.gallery_read().unwrap().binding.stage_key();
        assert!(rt.find("gallery-metadata").is_some());
        assert!(rt.find(&stage_key).is_some());
        assert!(rt.presented("gallery-stage-viewport").unwrap().0[2] > 500.0);
        let (x, y) = rt.find(&stage_key).unwrap();
        rt.wheel_event(rune::WheelEvent::new(0.0, 160.0).at(x, y).mods(rune::Mods {
            ctrl: true,
            ..Default::default()
        }));
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert!(rt.state.gallery_ui.zoom.zoomed());
        let mut screenshots = Screenshots::new();
        screenshots.capture(&mut rt, "gallery-zoom");
        tap(&mut rt, "gallery-next");
        assert!(!rt.state.gallery_ui.zoom.zoomed());
        assert_eq!(
            rt.state.gallery_ui.selected().unwrap().1.wait().unwrap(),
            [320, 240]
        );
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        screenshots.capture(&mut rt, "gallery-fit");
        tap(&mut rt, "gallery-prev");
        assert!(!rt.state.gallery_ui.zoom.zoomed());
        rt.state.gallery_ui.selected().unwrap().1.wait().unwrap();
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let old_binding = rt.state.gallery_read().unwrap().binding;
        let old_stage = old_binding.stage_key();
        let (x, y) = rt.find("gallery-stage-image").unwrap();
        rt.pointer_down(x, y);
        rt.frame(0.016);
        rt.update(move |s, tx| {
            s.gallery_intent(
                old_binding,
                super::super::gallery_state::GalleryIntent::Navigate(
                    super::super::features::gallery::Action::Step(1),
                ),
                tx,
            )
        });
        rt.state.gallery_ui.selected().unwrap().1.wait().unwrap();
        rt.frame(0.016);
        rt.frame(0.016);
        assert_ne!(
            rt.state.gallery_read().unwrap().binding.stage_key(),
            old_stage
        );
        assert!(rt.find(&old_stage).is_none());
        rt.pointer_up(x, y);
        rt.frame(0.016);
        assert_eq!(
            rt.state.gallery_ui.zoom.scale(),
            1.0,
            "old release must not zoom a replacement image"
        );
        tap(&mut rt, "gallery-back");
        assert!(rt.state.gallery_ui.selected().is_none());
        assert!(rt.find(&first_key).is_some());
        rt.update_if(|s, _| {
            s.navigate(Page::Home);
            true
        });
        rt.frame(0.016);
        assert!(rt.state.gallery_ui.selected().is_none());
        assert!(rt.state.gallery_ui.thumbs.is_empty());
        rt.update_if(|s, _| {
            s.navigate(Page::Gallery);
            true
        });
        rt.frame(0.016);
        assert_eq!(rt.state.gallery_ui.thumbs.len(), 2);
    }

    #[test]
    fn logs_page_exposes_native_tail_and_opens_sandbox_debug() {
        use super::super::sandbox_state::InspectorTab;
        let mut state = State::fixture();
        state.navigate(Page::Logs);
        state.sandbox_ui.message_timezone = Some(chrono_tz::Europe::Moscow);
        state.sync_log_language();
        state
            .log_ui
            .observe(Ok(super::super::log_reader::LogDelta::fixture(
                false,
                concat!(
                    r#"2026-12-28T19:39:05Z INFO neuromita::diagnostics::attempt: attempt_v1 {"provider":"Gemini","model":"gemini-3.1-flash-lite","number":1,"result":"Success","retry_ms":null}"#,
                    "\n",
                    r#"2026-12-28T19:39:51Z WARN neuromita::diagnostics::attempt: attempt_v1 {"provider":"Gemini","model":"gemini-3.1-flash-lite","number":1,"result":"InvalidResponse","retry_ms":0}"#,
                    "\n",
                    "2026-12-28T19:39:52Z WARN neuromita::diagnostics::generation: text generation failed stage=ProviderResponseMalformed http_status=200\n",
                    r#"2026-12-28T19:40:00Z WARN neuromita::diagnostics::attempt: attempt_v1 {"provider":"OpenAI","model":"test-model","number":1,"result":{"Http":503},"retry_ms":200}"#,
                    "\n",
                    r#"2026-12-28T19:40:03Z INFO neuromita::diagnostics::attempt: attempt_v1 {"provider":"OpenAI","model":"test-model","number":2,"result":"Success","retry_ms":null}"#,
                ),
            )));
        assert!(state.log_ui.copy_text().contains("22:39:51"));
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1440.0, 900.0),
            Env::new(true, 1.0),
        );
        rt.add_font(
            include_bytes!("../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
        );
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert!(rt.find("logs-scroll").is_some());
        assert!(rt.find("logs-copy").is_some());
        let mut shots = Screenshots::new();
        shots.capture(&mut rt, "logs-live-tail");
        tap(&mut rt, "logs-sort-Model");
        tap(&mut rt, "logs-sort-Model");
        assert!(
            rt.state
                .log_ui
                .copy_text()
                .starts_with("WARN  28.12.2026 22:40:00")
        );
        tap(&mut rt, "logs-filter-Level-trigger");
        shots.capture(&mut rt, "logs-level-menu");
        tap(&mut rt, "logs-filter-Level-option-WARN");
        tap(&mut rt, "logs-filter-Provider");
        for ch in "open".chars() {
            rt.key(rune::KeyEvent {
                key: rune::Key::Text(ch.to_string()),
                mods: Default::default(),
            });
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
        }
        assert_eq!(rt.state.log_ui.copy_text().lines().count(), 1);
        assert!(rt.state.log_ui.copy_text().contains("503"));
        shots.capture(&mut rt, "logs-column-filters");
        tap(&mut rt, "logs-filter-Level-trigger");
        tap(&mut rt, "logs-filter-Level-option-all");
        assert_eq!(rt.state.log_ui.copy_text().lines().count(), 2);
        tap(&mut rt, "logs-reset");
        tap(&mut rt, "logs-order");
        assert!(
            rt.state
                .log_ui
                .copy_text()
                .lines()
                .next()
                .unwrap()
                .contains("22:40:03")
        );
        tap(&mut rt, "logs-scope");
        tap(&mut rt, "logs-scope");
        assert!(rt.state.log_ui.is_empty());
        tap(&mut rt, "logs-reset");
        assert_eq!(rt.state.log_ui.copy_text().lines().count(), 5);
        tap(&mut rt, "logs-issues");
        assert!(rt.state.log_ui.issues_only());
        assert_eq!(rt.state.log_ui.copy_text().lines().count(), 3);
        assert!(!rt.state.log_ui.copy_text().contains("HTTP 200"));
        shots.capture(&mut rt, "logs-issues");
        tap(&mut rt, "logs-toggle");
        assert!(rt.state.log_ui.technical());
        assert!(rt.state.log_ui.copy_text().contains("http_status=200"));
        tap(&mut rt, "logs-issues");
        assert_eq!(rt.state.log_ui.copy_text().lines().count(), 5);
        tap(&mut rt, "logs-toggle");
        rt.update_if(|s,_|s.log_ui.observe(Ok(super::super::log_reader::LogDelta::fixture(false,concat!(
            "2026-12-28T19:41:00Z INFO neuromita::diagnostics: lifecycle boundary stage=gui_start outcome=started\n",
            "2026-12-28T19:41:01Z INFO neuromita::diagnostics::desktop: first conversation snapshot ready\n",
            "2026-12-28T19:41:02Z INFO neuromita::diagnostics::capture: ASR restart requested\n",
            "2026-12-28T19:41:03Z INFO neuromita::diagnostics::worker: RVC session initialized"
        )))));
        shots.capture(&mut rt, "logs-mixed");
        tap(&mut rt, "logs-scope");
        tap(&mut rt, "logs-scope");
        assert_eq!(rt.state.log_ui.copy_text().lines().count(), 4);
        tap(&mut rt, "logs-sandbox-debug");
        assert_eq!(rt.state.page, Page::Sandbox);
        assert_eq!(rt.state.sandbox_ui.inspector_tab(), InspectorTab::Debug);
        assert!(rt.state.sandbox_ui.inspector_open());
        assert!(rt.find("sandbox-debug-session").is_some());
    }

    #[test]
    fn logs_virtual_rows_preserve_append_identity_and_copy_current_tail() {
        let mut state = State::fixture();
        state.navigate(Page::Logs);
        let raw = (0..499)
            .map(|i| format!("INFO session line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        state
            .log_ui
            .observe(Ok(super::super::log_reader::LogDelta::fixture(false, &raw)));
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1440.0, 900.0),
            Env::new(true, 1.0),
        );
        rt.add_font(
            include_bytes!("../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
        );
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let mounted = |rt: &Runtime<State>| {
            rt.elements()
                .iter()
                .filter(|e| {
                    e.path.contains("logs-document-")
                        && e.path
                            .rsplit('/')
                            .next()
                            .is_some_and(|key| key.starts_with("l-"))
                })
                .count()
        };
        println!("virtual log mounted={} of 499", mounted(&rt));
        let viewport = rt.presented("scroll").expect("log viewport").0;
        let line = rt.presented("l-498").expect("last row").0;
        // Native LogView uses Rune's default two-viewport overscan on each side.
        let budget = (viewport[3] / line[3]).ceil() as usize * 5 + 32;
        assert!(mounted(&rt) > 0 && mounted(&rt) <= budget);
        assert!(rt.find("l-498").is_some());
        assert!(rt.find("l-0").is_none());
        rt.update_if(|_, tx| {
            tx.scroll_center_in_instant("scroll", "l-250");
            true
        });
        for _ in 0..16 {
            rt.frame(0.016);
        }
        let before = rt.presented("l-250").expect("reader row").0[1];
        let next = format!("{}WARN · Система", "INFO · Система\n".repeat(499));
        rt.update_if(|s, _| {
            s.log_ui
                .observe(Ok(super::super::log_reader::LogDelta::fixture(
                    false,
                    "WARN final line",
                )))
        });
        for _ in 0..16 {
            rt.frame(0.016);
        }
        let after = rt.presented("l-250").expect("appended reader row").0[1];
        println!(
            "log append anchor={before} -> {after}; mounted={} of 500",
            mounted(&rt)
        );
        assert!((before - after).abs() < 2.0);
        assert!(mounted(&rt) <= budget);
        assert!(rt.find("l-0").is_none() && rt.find("l-499").is_none());
        let (x, y) = rt.find("logs-copy").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.016);
        assert_eq!(rt.take_copy_request().as_deref(), Some(next.as_str()));
        assert!(rt.find("l-250").is_some(), "copy must not move the reader");
        rt.update_if(|s, _| {
            s.log_ui
                .observe(Ok(super::super::log_reader::LogDelta::fixture(
                    false,
                    "ERROR after eviction",
                )))
        });
        for _ in 0..16 {
            rt.frame(0.016);
        }
        assert_eq!(rt.state.log_ui.document().line(0).unwrap().seq(), 1);
        let after_evict = rt.presented("l-250").expect("reader row after eviction").0[1];
        println!("log eviction anchor={after} -> {after_evict}");
        assert!((after - after_evict).abs() < 2.0);
        tap(&mut rt, "logs-copy");
        let expected = format!("{}\nERROR · Система", next.split_once('\n').unwrap().1);
        assert_eq!(rt.take_copy_request().as_deref(), Some(expected.as_str()));
        rt.update_if(|s, _| {
            s.log_ui
                .observe(Ok(super::super::log_reader::LogDelta::fixture(
                    true,
                    "ERROR rotated fixture",
                )))
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.path.contains("logs-document-1"))
        );
        assert!(rt.find("l-250").is_none());
        tap(&mut rt, "logs-copy");
        assert_eq!(rt.take_copy_request().as_deref(), Some("ERROR · Система"));
        tap(&mut rt, "logs-toggle");
        tap(&mut rt, "logs-copy");
        assert_eq!(
            rt.take_copy_request().as_deref(),
            Some("ERROR target=system")
        );
    }

    #[test]
    fn layout_asr_same_band_resizes_without_root_rebuild() {
        let mut state = State::fixture();
        state.hub = super::super::hub_fixture::fixture();
        state.settings = Some(super::super::settings_state::fixture());
        state
            .speech
            .observe(&state.settings.as_ref().unwrap().values.speech.asr);
        state.navigate(Page::Settings);
        state.select_settings_tab(super::super::settings_state::Tab::Section(
            neuromita::settings::SettingsArea::Asr,
        ));
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1440.0, 900.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let baseline = rt.stats.rebuilds;
        let original = rt.presented("settings-asr-behavior").unwrap().0;
        for width in [1460.0, 1500.0, 1600.0, 1550.0] {
            rt.set_viewport((width, 900.0), 1.0);
            for _ in 0..5 {
                rt.frame(0.016);
            }
        }
        let now = rt.presented("settings-asr-behavior").unwrap().0;
        assert!(now[2] > original[2] + 30.0);
        println!(
            "ASR same-band rebuilds={}, width {} -> {}",
            rt.stats.rebuilds - baseline,
            original[2],
            now[2]
        );
        assert_eq!(rt.stats.rebuilds, baseline);
        rt.set_viewport((1120.0, 680.0), 1.25);
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let behavior = rt.presented("settings-asr-behavior").unwrap().0;
        let recognition = rt.presented("settings-asr-recognition").unwrap().0;
        assert!((behavior[0] - recognition[0]).abs() < 2.0);
        assert!(recognition[1] > behavior[1]);
        assert!(rt.stats.rebuilds > baseline);
    }

    #[test]
    fn layout_voice_volume_fills_native_available_width() {
        let mut state = State::fixture();
        let mut settings = super::super::settings_state::fixture();
        Arc::make_mut(&mut settings).values.speech.tts.backend =
            neuromita::settings::TtsBackend::Api;
        state.settings = Some(settings);
        state.navigate(Page::Settings);
        state.select_settings_tab(super::super::settings_state::Tab::Section(
            neuromita::settings::SettingsArea::Voice,
        ));
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1600.0, 900.0),
            Env::new(true, 1.0),
        );
        for (width, scale) in [(1600.0, 1.0), (1800.0, 1.0), (1120.0, 1.25), (1600.0, 1.0)] {
            rt.set_viewport((width, 900.0), scale);
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
            let card = rt.presented("settings-output").unwrap().0;
            let slider = rt.presented("settings-volume").unwrap().0;
            assert!(slider[2] > 20.0);
            assert!(
                slider[0] >= card[0] + 140.0 && slider[0] + slider[2] <= card[0] + card[2] - 44.0
            );
            // Fixed 140pt label, 44pt value, 2x10pt gaps, 2x16pt padding.
            assert!(
                (slider[2] - (card[2] - 236.0)).abs() < 2.0,
                "card={card:?}, slider={slider:?}"
            );
            println!(
                "voice volume: viewport={width}, DPI={scale}, card={}, slider={}",
                card[2], slider[2]
            );
        }
    }

    #[test]
    fn layout_native_split_panes_resize_cancel_and_keyboard() {
        use neuromita::settings::SettingsArea;
        let mut state = State::fixture();
        state.settings = Some(super::super::settings_state::fixture());
        state.api_ui.observe(super::super::api_state::fixture());
        state.api_ui.select(neuromita::generation::PresetId(1));
        state.navigate(Page::Settings);
        state.select_settings_tab(super::super::settings_state::Tab::Section(
            SettingsArea::Api,
        ));
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1600.0, 900.0),
            Env::new(true, 1.0),
        );
        for (area, pane, sidebar, splitter, min_first, min_second) in [
            (
                SettingsArea::Api,
                "api-workspace",
                "api-sidebar",
                "api-splitter",
                310.0,
                440.0,
            ),
            (
                SettingsArea::Characters,
                "characters-workspace",
                "characters-library",
                "characters-splitter",
                240.0,
                350.0,
            ),
        ] {
            rt.update(|s, _| {
                s.select_settings_tab(super::super::settings_state::Tab::Section(area))
            });
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
            let start = rt.presented(sidebar).unwrap().0[2];
            let (x, y) = rt.find(splitter).unwrap();
            rt.pointer_down(x, y);
            rt.pointer_move(x + 75.0, y);
            rt.frame(0.016);
            rt.pointer_up(x + 75.0, y);
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
            let after = rt.presented(sidebar).unwrap().0[2];
            assert!(after > start + 40.0, "{sidebar}: {start} -> {after}");
            let (x, y) = rt.find(splitter).unwrap();
            rt.pointer_down(x, y);
            rt.pointer_move(x - 60.0, y);
            rt.frame(0.016);
            rt.key(rune::KeyEvent {
                key: rune::Key::Escape,
                mods: Default::default(),
            });
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
            let restored = rt.presented(sidebar).unwrap().0[2];
            assert!(
                (restored - after).abs() < 2.0,
                "{sidebar} cancel {after} -> {restored}"
            );
            rt.update(|_, tx| tx.focus(splitter, true));
            rt.frame(0.016);
            rt.key(rune::KeyEvent {
                key: rune::Key::Right,
                mods: Default::default(),
            });
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
            let keyboard = rt.presented(sidebar).unwrap().0[2];
            assert!(keyboard > restored);
            for (width, scale) in [(1120.0, 1.25), (920.0, 1.25), (1600.0, 1.0)] {
                rt.set_viewport((width, 900.0), scale);
                rt.frame(0.016);
                rt.settle_all();
                rt.frame(0.016);
                let available = rt.presented(pane).unwrap().0[2] - 9.0;
                let first = rt.presented(sidebar).unwrap().0[2];
                assert!(first > 0.0 && first < available);
                if available >= min_first + min_second {
                    assert!(first >= min_first - 1.0 && available - first >= min_second - 1.0);
                }
            }
            println!("{sidebar}: {start} -> {after}, cancel={restored}, keyboard={keyboard}");
        }
    }

    #[test]
    fn asr_toolbar_adapts_picker_widths_and_centers_icon_buttons() {
        let mut state = State::fixture();
        state.hub = super::super::hub_fixture::fixture();
        state.settings = Some(super::super::settings_state::fixture());
        state
            .speech
            .observe(&state.settings.as_ref().unwrap().values.speech.asr);
        state.navigate(Page::Settings);
        state.select_settings_tab(super::super::settings_state::Tab::Section(
            neuromita::settings::SettingsArea::Asr,
        ));
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1440.0, 900.0),
            Env::new(true, 1.0),
        );
        rt.add_font(
            include_bytes!("../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
        );
        let mut previous = [0.0; 3];
        for width in [1440.0, 1600.0] {
            rt.set_viewport((width, 900.0), 1.0);
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
            let rect = |key| {
                rt.presented(key)
                    .unwrap_or_else(|| panic!("missing {key}"))
                    .0
            };
            let fields = rect("settings-asr-pickers");
            let model = rect("settings-asr-model-value-trigger");
            let device = rect("settings-asr-device-value");
            let backend = rect("settings-asr-backend-value");
            let catalog = rect("settings-asr-catalog");
            let device_refresh = rect("settings-asr-refresh-devices");
            assert!(
                (model[1] - backend[1]).abs() <= 1.0,
                "{model:?} vs {backend:?}"
            );
            assert!(
                (device[1] - backend[1]).abs() <= 1.0,
                "{device:?} vs {backend:?}"
            );
            assert!(catalog[0] + catalog[2] < device[0]);
            assert!(device_refresh[0] + device_refresh[2] < backend[0]);
            assert!((backend[0] + backend[2] - fields[0] - fields[2]).abs() <= 1.0);
            let widths = [model[2], device[2], backend[2]];
            for (current, last) in widths.into_iter().zip(previous) {
                assert!(current - last > 1.0, "{widths:?} vs {previous:?}");
            }
            if width == 1440.0 {
                assert!((320.0..=345.0).contains(&model[2]), "{model:?}");
                assert!((330.0..=350.0).contains(&device[2]), "{device:?}");
                assert!((150.0..=165.0).contains(&backend[2]), "{backend:?}");
            }
            previous = widths;
            let button = rect("settings-asr-refresh-models");
            let glyph = rect("settings-asr-refresh-models-glyph");
            assert!(
                ((button[0] + button[2] / 2.0) - (glyph[0] + glyph[2] / 2.0)).abs() <= 1.0,
                "{button:?} vs {glyph:?}"
            );
            assert!(
                ((button[1] + button[3] / 2.0) - (glyph[1] + glyph[3] / 2.0)).abs() <= 1.0,
                "{button:?} vs {glyph:?}"
            );
            println!("{width}px viewport picker widths: {widths:?}");
        }

        rt.set_viewport((1120.0, 680.0), 1.0);
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let rect = |key| {
            rt.presented(key)
                .unwrap_or_else(|| panic!("missing {key}"))
                .0
        };
        let model = rect("settings-asr-model-value-trigger");
        let device = rect("settings-asr-device-value");
        let backend = rect("settings-asr-backend-value");
        let fields = rect("settings-asr-pickers");
        assert!(
            model[1] < device[1] && device[1] < backend[1],
            "{model:?} {device:?} {backend:?}"
        );
        for last in [
            rect("settings-asr-catalog"),
            rect("settings-asr-refresh-devices"),
            backend,
        ] {
            assert!(
                (last[0] + last[2] - fields[0] - fields[2]).abs() <= 1.0,
                "{last:?} vs {fields:?}"
            );
        }
        println!(
            "stacked picker widths: {} / {} / {}",
            model[2], device[2], backend[2]
        );
        Screenshots::new().capture(&mut rt, "asr-toolbar-grid");
    }

    #[test]
    fn asr_input_device_help_shows_only_full_clipped_names() {
        use neuromita::audio::input_catalog::AudioInputDevice;
        let long =
            "Microphone FIFINE (USB Audio Device) — very long device name to demonstrate overflow";
        let short = "USB (FIFINE)";
        let mut state = State::fixture();
        state.settings = Some(super::super::settings_state::fixture());
        let prefs = &mut std::sync::Arc::make_mut(state.settings.as_mut().unwrap())
            .values
            .speech
            .asr;
        prefs.audio_backend = "Wasapi".into();
        prefs.device_id = "long".into();
        state.speech.observe(prefs);
        state.speech.observe_devices(
            [
                ("long", long, "Wasapi"),
                ("short", short, "Wasapi"),
                ("other", short, "DirectShow"),
            ]
            .into_iter()
            .map(|(id, name, backend)| AudioInputDevice {
                id: id.into(),
                name: name.into(),
                backend: backend.into(),
            })
            .collect(),
        );
        state.navigate(Page::Settings);
        state.select_settings_tab(super::super::settings_state::Tab::Section(
            neuromita::settings::SettingsArea::Asr,
        ));
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1440.0, 900.0),
            Env::new(true, 1.0),
        );
        rt.add_font(
            include_bytes!("../../../assets/fonts/fontawesome6-solid-6.7.2.ttf").as_slice(),
        );
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let hover = |rt: &mut Runtime<State>, key| {
            let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
            rt.pointer_move(x, y);
            for _ in 0..24 {
                rt.frame(0.05);
            }
        };
        hover(&mut rt, "settings-asr-device-value/text");
        assert_eq!(rt.help_tooltip().map(|(text, _)| text), Some(long));
        tap(&mut rt, "settings-asr-device-value");
        assert!(
            rt.state
                .speech
                .picker(crate::desktop::features::speech::InputPicker::Device)
                .is_open()
        );
        assert!(
            rt.find("settings-asr-device-option-10:DirectShowother")
                .is_none()
        );
        hover(&mut rt, "settings-asr-device-option-6:Wasapilong");
        assert_eq!(rt.help_tooltip().map(|(text, _)| text), Some(long));
        Screenshots::new().capture(&mut rt, "asr-input-device-tooltip");
        hover(&mut rt, "settings-asr-device-option-6:Wasapishort");
        assert!(rt.help_tooltip().is_none());
        for (id, name) in [("long", long), ("short", short)] {
            let key = format!("settings-asr-device-option-6:Wasapi{id}");
            let entry = rt
                .elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some(key.as_str()))
                .unwrap();
            assert_eq!(entry.label.as_deref(), Some(name));
        }
        // Native Kit pointer hover is visual-only; keyboard highlight remains separate.
        assert_eq!(
            rt.state
                .speech
                .picker(crate::desktop::features::speech::InputPicker::Device)
                .active(),
            Some("6:Wasapilong")
        );
        rt.key(rune::KeyEvent {
            key: rune::Key::Down,
            mods: Default::default(),
        });
        rt.frame(0.016);
        assert_eq!(
            rt.state
                .speech
                .picker(crate::desktop::features::speech::InputPicker::Device)
                .active(),
            Some("6:Wasapishort")
        );
        rt.key(rune::KeyEvent {
            key: rune::Key::Enter,
            mods: Default::default(),
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert!(
            !rt.state
                .speech
                .picker(crate::desktop::features::speech::InputPicker::Device)
                .is_open()
        );
        assert_eq!(
            rt.state
                .settings
                .as_ref()
                .unwrap()
                .values
                .speech
                .asr
                .device_id,
            "short"
        );
        hover(&mut rt, "settings-asr-device-value/text");
        assert!(rt.help_tooltip().is_none());

        // Pointer selection is independent of the keyboard highlight.
        tap(&mut rt, "settings-asr-device-value");
        tap(&mut rt, "settings-asr-device-option-6:Wasapilong");
        assert_eq!(
            rt.state
                .settings
                .as_ref()
                .unwrap()
                .values
                .speech
                .asr
                .device_id,
            "long"
        );

        // With no backend selected, equally named cross-backend devices remain distinct.
        rt.update(|s, _| {
            s.edit_settings(super::super::settings_state::Edit::AsrBackend(String::new()))
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        tap(&mut rt, "settings-asr-device-value");
        for (key, name) in [
            (
                "settings-asr-device-option-6:Wasapishort",
                "USB (FIFINE) (Wasapi)",
            ),
            (
                "settings-asr-device-option-10:DirectShowother",
                "USB (FIFINE) (DirectShow)",
            ),
        ] {
            let entry = rt
                .elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some(key))
                .unwrap();
            assert_eq!(entry.label.as_deref(), Some(name));
        }
    }

    fn feedback_rects(rt: &Runtime<State>, keys: &[&str]) -> Vec<[f32; 4]> {
        keys.iter()
            .map(|key| {
                rt.presented(key)
                    .unwrap_or_else(|| panic!("missing {key}"))
                    .0
            })
            .collect()
    }

    fn assert_feedback_geometry(rt: &mut Runtime<State>, keys: &[&str], baseline: &[[f32; 4]]) {
        // Check the settling frames, not only the final position after animations.
        for _ in 0..8 {
            rt.frame(0.016);
            let current = feedback_rects(rt, keys);
            for ((key, before), after) in keys.iter().zip(baseline).zip(current) {
                for (a, b) in before.iter().zip(after) {
                    assert!((a - b).abs() <= 0.6, "{key}: {before:?} -> {after:?}");
                }
            }
        }
    }

    #[test]
    fn voice_set_copy_keeps_name_and_size_without_implementation_note() {
        use neuromita::ai_runtime::{
            voice_set::{VoiceSetInventory, VoiceSetSummary},
            voice_set_distribution::VoiceSetInstallPlan,
        };
        let mut state = State::fixture();
        state.locale = neuromita::localization::LocaleId::new("ru").unwrap();
        state.hub = super::super::hub_fixture::fixture();
        state.navigate(Page::AiHub);
        state
            .hub
            .set_category(super::super::hub_state::Category::Voices);
        let id = neuromita::ai_runtime::voice_set::VoiceSetReference {
            id: "fixture-voice-set".into(),
            revision: "a".repeat(64),
        };
        state
            .hub
            .fixture_catalog_mut()
            .fixture_voice_inventory(Some(Ok(Box::new(VoiceSetInventory {
                available: vec![VoiceSetSummary {
                    identity: id.clone(),
                    name: "Набор для Миты".into(),
                    locale: "ru".into(),
                    version: "1.0".into(),
                    catalog_verified: true,
                }],
                ..Default::default()
            }))));
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1440.0, 900.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert!(rt.a11y_json().contains("Набор для Миты"));
        assert!(!rt.a11y_json().contains("независимо от TTS"));
        rt.update(move |s, _| {
            s.hub
                .set_confirmation(Some(super::super::hub_state::Confirm::VoiceSet(
                    VoiceSetInstallPlan {
                        identity: id,
                        missing_characters: Vec::new(),
                        installed_files: Vec::new(),
                        missing_files: Vec::new(),
                        download_bytes: 2 * 1024 * 1024,
                    },
                )));
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let a11y = rt.a11y_json();
        assert!(a11y.contains("Набор для Миты") && a11y.contains("2.0 MiB"));
        assert!(!a11y.contains("независимо от TTS"));
        Screenshots::new().capture(&mut rt, "voice-set-copy");
    }

    #[test]
    fn sidebar_footer_keeps_community_above_flat_language_and_actual_version() {
        let mut state = State::fixture();
        state.settings = Some(super::super::settings_state::fixture());
        state.locale = neuromita::localization::LocaleId::new("ru").unwrap();
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1440.0, 900.0),
            Env::new(true, 1.0),
        );
        for (width, height) in [(1440.0, 900.0), (1120.0, 620.0)] {
            rt.set_viewport((width, height), 1.0);
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
            let rect = |key| {
                rt.presented(key)
                    .unwrap_or_else(|| panic!("missing {key}"))
                    .0
            };
            let nav = rect("nav-scroll");
            let community = rect("sidebar-community");
            let links = rect("community-links");
            let divider = rect("sidebar-footer-divider");
            let bottom = rect("sidebar-footer-bottom");
            let language = rect("language-shortcut");
            let version = rect("sidebar-version");
            assert!(nav[1] + nav[3] <= community[1] + 0.6);
            assert!(links[1] + links[3] < divider[1] && divider[1] + divider[3] < bottom[1]);
            assert!(language[0] + language[2] < version[0]);
            assert!((language[0] - bottom[0]).abs() <= 0.6);
            assert!((version[0] + version[2] - bottom[0] - bottom[2]).abs() <= 0.6);
            assert!((bottom[1] + bottom[3] - height + 15.0).abs() <= 0.6);
            for key in [
                "community-discord",
                "community-github",
                "community-youtube",
                "community-boosty",
                "language-shortcut",
            ] {
                assert!(
                    rt.elements()
                        .iter()
                        .any(|element| element.key.as_deref() == Some(key) && element.focusable)
                );
            }
        }
        let a11y = rt.a11y_json();
        assert!(!a11y.contains("Ядро подключено"));
        assert!(a11y.contains(&format!("v{}", neuromita::version::VERSION)));
        Screenshots::new().capture(&mut rt, "sidebar-footer");
        rt.update(|_, tx| tx.focus("language-shortcut", true));
        rt.frame(0.016);
        assert_eq!(rt.presented_focus_key(), Some("language-shortcut"));
        rt.key(rune::KeyEvent {
            key: rune::Key::Text(" ".into()),
            mods: Default::default(),
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert_eq!(rt.state.page, Page::Settings);
        assert!(matches!(
            rt.state.settings_ui.tab,
            super::super::settings_state::Tab::Section(neuromita::settings::SettingsArea::Language)
        ));
    }

    #[test]
    fn asr_number_stepper_disables_focused_arrows_and_callbacks() {
        struct Picker {
            enabled: bool,
            edit: rune::TextEdit,
            steps: Vec<i32>,
        }
        let mut rt = Runtime::new(
            Picker {
                enabled: true,
                edit: rune::TextEdit::new("0.800"),
                steps: Vec::new(),
            },
            |s: &Picker, _| {
                rune::col()
                    .child(rune::el().key("before").focusable(true).size(20.0, 20.0))
                    .child(super::super::settings_kit::spinbox(
                        &s.edit,
                        "number",
                        "Threshold",
                        s.enabled,
                        |s: &mut Picker| &mut s.edit,
                        |s: &mut Picker, step| s.steps.push(step),
                    ))
                    .child(rune::el().key("after").focusable(true).size(20.0, 20.0))
            },
            (280.0, 130.0),
            Env::new(true, 1.0),
        );
        let keys = ["number-up", "number-down"];
        let key = |key| rune::KeyEvent {
            key,
            mods: Default::default(),
        };
        for arrow in keys {
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
            let (x, y) = rt.find(arrow).unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.016);
        }
        assert_eq!(rt.state.steps, [1, -1]);
        rt.update(|_, tx| tx.focus("number-up", true));
        rt.frame(0.016);
        assert_eq!(rt.presented_focus_key(), Some("number-up"));
        rt.key(key(rune::Key::Text(" ".into())));
        rt.frame(0.016);
        assert_eq!(rt.state.steps, [1, -1, 1]);
        rt.update(|s, _| s.enabled = false);
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert!(!keys.contains(&rt.presented_focus_key().unwrap_or_default()));
        for arrow in keys {
            assert!(
                rt.elements()
                    .iter()
                    .any(|e| e.key.as_deref() == Some(arrow) && !e.focusable)
            );
            rt.update(|_, tx| tx.focus(arrow, true));
            rt.frame(0.016);
            assert_ne!(rt.presented_focus_key(), Some(arrow));
            assert!(!rt.accessibility_action(arrow, rune::rune_a11y::Action::Click, None));
            let (x, y) = rt.find(arrow).unwrap();
            rt.pointer_move(x, y);
            assert_eq!(rt.cursor(), rune::Cursor::Default);
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.016);
            rt.key(key(rune::Key::Text(" ".into())));
        }
        rt.update(|_, tx| tx.focus("before", true));
        rt.frame(0.016);
        rt.key(key(rune::Key::Tab));
        rt.frame(0.016);
        assert_eq!(rt.presented_focus_key(), Some("after"));
        assert_eq!(rt.state.steps, [1, -1, 1]);
        rt.update(|s, _| s.enabled = true);
        rt.frame(0.016);
        let (x, y) = rt.find("number-down").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.016);
        assert_eq!(rt.state.steps, [1, -1, 1, -1]);
        rt.update(|s, tx| {
            s.edit.replace_text("0.345");
            tx.focus("number-value", true);
        });
        rt.frame(0.016);
        assert_eq!(rt.presented_focus_key(), Some("input"));
        rt.update(|_, tx| tx.focus("after", true));
        rt.frame(0.016);
        assert_eq!(rt.state.edit.text, "0.345");
        assert_eq!(
            rt.state.steps,
            [1, -1, 1, -1],
            "blur must not commit an unapplied draft"
        );
        rt.update(|_, tx| tx.focus("number-value", true));
        rt.frame(0.016);
        rt.key(key(rune::Key::Enter));
        rt.frame(0.016);
        assert_eq!(rt.state.steps, [1, -1, 1, -1, 0]);
    }

    #[test]
    fn asr_number_stepper_in_settings_cannot_step_disabled_threshold() {
        let mut state = State::fixture();
        state.settings = Some(super::super::settings_state::fixture());
        state.navigate(Page::Settings);
        state.select_settings_tab(super::super::settings_state::Tab::Section(
            neuromita::settings::SettingsArea::Asr,
        ));
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1440.0, 900.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        rt.update(|_, tx| tx.scroll_into_view("settings-asr-threshold"));
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let threshold = super::super::features::speech::Number::Threshold;
        let before = rt.state.speech.number(threshold).text.clone();
        for arrow in ["settings-asr-threshold-up", "settings-asr-threshold-down"] {
            assert!(
                rt.elements()
                    .iter()
                    .any(|e| e.key.as_deref() == Some(arrow) && !e.focusable)
            );
            tap(&mut rt, arrow);
        }
        assert_eq!(rt.state.speech.number(threshold).text, before);
        assert!(rt.state.settings_ui.pending.is_none());
    }

    fn assert_trailing_feedback(rt: &Runtime<State>) {
        let rects = feedback_rects(
            rt,
            &[
                "settings-section-header",
                "settings-section-heading",
                "settings-operation-feedback",
            ],
        );
        let [header, heading, status] = [rects[0], rects[1], rects[2]];
        assert!(status[2] > 45.0);
        assert!(
            status[0] >= heading[0] + heading[2],
            "heading overlaps feedback: {rects:?}"
        );
        assert!(
            (header[0] + header[2] - status[0] - status[2]).abs() <= 0.6,
            "feedback is not at the trailing edge: {rects:?}"
        );
        assert!(
            (heading[1] + heading[3] * 0.5 - status[1] - status[3] * 0.5).abs() <= 0.6,
            "feedback is not on the heading row: {rects:?}"
        );
    }

    #[test]
    fn operation_feedback_keeps_asr_geometry_during_real_save_and_rapid_clicks() {
        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        let profile = Profile(
            std::env::temp_dir().join(format!("rune-asr-stable-status-{}", uuid::Uuid::new_v4())),
        );
        std::fs::create_dir(&profile.0).unwrap();
        let (mut rt, rx) = open(&profile);
        // Connected + catalog is not a persistence barrier on a newly created profile.
        wait_for(&mut rt, &rx, |s| {
            s.settings_ui.pending.is_none()
                && s.settings.as_ref().is_some_and(|v| {
                    matches!(
                        v.persistence,
                        neuromita::settings::PersistenceState::Saved(_)
                    )
                })
        });
        rt.update(|state, _| {
            state.select_settings_tab(super::super::settings_state::Tab::Section(
                neuromita::settings::SettingsArea::Asr,
            ))
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let button = "settings-asr-confirm-streamed";
        rt.update(|_, tx| tx.scroll_into_view(button));
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let keys = [
            "settings-section-header",
            "settings-section-heading",
            "settings-section-content",
            "settings-scroll-asr",
            "settings-asr-confirm-streamed-row",
            button,
            "settings-operation-feedback",
        ];
        let baseline = feedback_rects(&rt, &keys);
        assert_trailing_feedback(&rt);
        let spinner = "settings-save-spinner";
        assert!(rt.presented(spinner).is_none());
        let previous = rt
            .state
            .settings
            .as_ref()
            .unwrap()
            .values
            .speech
            .asr
            .confirm_streamed_text;
        tap(&mut rt, button);
        assert!(rt.state.settings_ui.pending.is_some());
        // Hold the real Core reply in the channel while pointer clicks race it.
        for _ in 0..5 {
            tap(&mut rt, button);
        }
        assert!(rt.state.settings_ui.pending.is_some());
        assert_feedback_geometry(&mut rt, &keys, &baseline);
        let spinner_rect = rt.presented(spinner).unwrap().0;
        assert!((spinner_rect[2] - 16.0).abs() <= 0.6 && (spinner_rect[3] - 16.0).abs() <= 0.6);
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.key.as_deref() == Some(spinner) && !e.focusable)
        );
        wait_for(&mut rt, &rx, |s| {
            s.settings_ui.pending.is_none()
                && s.settings.as_ref().is_some_and(|v| {
                    v.values.speech.asr.confirm_streamed_text != previous
                        && matches!(
                            v.persistence,
                            neuromita::settings::PersistenceState::Saved(_)
                        )
                })
        });
        assert_feedback_geometry(&mut rt, &keys, &baseline);
        assert!(rt.presented(spinner).is_none());
        rt.update(|s, _| {
            s.apply(Update::ReleaseError(
                "Fixture: the save failed without replacing controls.".repeat(7),
            ));
        });
        assert_feedback_geometry(&mut rt, &keys, &baseline);
        let status = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("settings-operation-feedback"))
            .unwrap();
        assert!(!status.focusable);
        assert!(rt.presented(spinner).is_none());
    }

    #[test]
    fn operation_feedback_keeps_api_and_hub_geometry() {
        let mut state = State::fixture();
        state.settings = Some(super::super::settings_state::fixture());
        state.api_ui.observe(super::super::api_state::fixture());
        state.api_ui.select(neuromita::generation::PresetId(1));
        state.navigate(Page::Settings);
        state.select_settings_tab(super::super::settings_state::Tab::Section(
            neuromita::settings::SettingsArea::Api,
        ));
        let mut rt = Runtime::new(
            state,
            super::super::view,
            (1440.0, 900.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        for width in [1120.0, 1440.0, 1600.0] {
            rt.set_viewport((width, 900.0), 1.0);
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
            let api = [
                "settings-section-header",
                "settings-section-heading",
                "api-editor-panel",
                "api-connection-scroll",
                "api-tab-connection",
                "settings-operation-feedback",
            ];
            let baseline = feedback_rects(&rt, &api);
            assert_trailing_feedback(&rt);
            rt.update(|s, _| {
                s.api_ui.test_begin_check();
            });
            assert_feedback_geometry(&mut rt, &api, &baseline);
            assert!(rt.presented("settings-save-spinner").is_none());
            rt.update(|s, _| {
                s.api_ui.test_end_check();
                s.api_ui.error = Some("API fixture failure; no form movement.".repeat(6));
            });
            assert_feedback_geometry(&mut rt, &api, &baseline);
            rt.update(|s, _| s.api_ui.error = None);
            assert_feedback_geometry(&mut rt, &api, &baseline);
        }

        rt.update(|s, _| {
            s.hub = super::super::hub_fixture::fixture();
            s.navigate(Page::AiHub);
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let hub = [
            "hub-header",
            "hub-search",
            "hub-catalog-scroll",
            "hub-operation-feedback",
        ];
        let baseline = feedback_rects(&rt, &hub);
        rt.update(|s, _| {
            s.hub
                .fixture_pending(super::super::hub_state::Pending::Refresh);
        });
        assert_feedback_geometry(&mut rt, &hub, &baseline);
        rt.update(|s, _| {
            s.hub.fixture_clear_pending();
            s.hub.notice = Some(super::super::strings::hub_installed());
        });
        assert_feedback_geometry(&mut rt, &hub, &baseline);
        rt.update(|s, _| {
            s.hub.notice = None;
            s.hub.error = Some("Hub fixture operation failed.".repeat(7));
        });
        assert_feedback_geometry(&mut rt, &hub, &baseline);
    }

    #[test]
    fn schema_files_editor_and_disabled_values_survive_real_core() {
        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        use neuromita::generation::parameter_schema::{Dialect, Schema};
        use serde_json::json;
        let profile = Profile(
            std::env::temp_dir().join(format!("rune-schema-acceptance-{}", uuid::Uuid::new_v4())),
        );
        std::fs::create_dir(&profile.0).unwrap();
        let (mut rt, rx) = open(&profile);
        tap(&mut rt, "api-add");
        wait_for(&mut rt, &rx, |s| {
            s.api_ui.selected.is_some() && !s.api_ui.busy()
        });
        let id = rt.state.api_ui.selected.unwrap();
        tap(&mut rt, "api-provider-trigger");
        tap_select_option(&mut rt, "api-provider-option-ollama");
        assert_eq!(rt.state.api_ui.draft.template, "ollama");
        tap(&mut rt, "api-tab-generation");
        tap(&mut rt, "api-export");
        assert_eq!(rt.file_dialog().unwrap().0, rune::FileDialogKind::Save);
        let exported = profile.0.join("exported.json");
        rt.resolve_file_dialog(Some(exported.clone())).unwrap();
        wait_schema_file(&mut rt);
        let mut schema = Schema::read(
            &std::fs::read(&exported).unwrap(),
            Dialect::OpenaiChatCompletions,
        )
        .unwrap();
        assert_eq!(schema.id, "local-openai");
        assert!(
            !std::fs::read_to_string(&exported)
                .unwrap()
                .contains("credential")
        );
        schema.fields.push(serde_json::from_value(json!({"id":"custom","path":["sampling","custom"],"type":"integer","default":7,"minimum":0,"maximum":20})).unwrap());
        let import = profile.0.join("import.json");
        std::fs::write(&import, serde_json::to_vec(&schema).unwrap()).unwrap();
        tap(&mut rt, "api-import");
        assert_eq!(rt.file_dialog().unwrap().0, rune::FileDialogKind::Open);
        rt.resolve_file_dialog(Some(import.clone())).unwrap();
        wait_schema_file(&mut rt);
        assert_eq!(
            rt.state.api_ui.draft.parameters.document().unwrap().schema,
            schema
        );
        let mut bad = schema.clone();
        bad.fields.last_mut().unwrap().path = vec!["messages".into()];
        std::fs::write(&import, serde_json::to_vec(&bad).unwrap()).unwrap();
        tap(&mut rt, "api-import");
        rt.resolve_file_dialog(Some(import)).unwrap();
        wait_schema_file(&mut rt);
        assert!(rt.state.api_ui.error.is_some());
        assert_eq!(
            rt.state.api_ui.draft.parameters.document().unwrap().schema,
            schema
        );
        tap(&mut rt, "api-customize");
        assert!(rt.state.api_ui.draft.parameters.dialog.is_some());
        tap(&mut rt, "api-schema-tab-json");
        tap(&mut rt, "api-schema-tab-fields");
        rt.update(|_, tx| {
            tx.scroll_into_view("api-schema-field-1");
            tx.focus("api-schema-field-1", true);
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert_eq!(rt.presented_focus_key(), Some("api-schema-field-1"));
        rt.key(rune::KeyEvent {
            key: rune::Key::Enter,
            mods: Default::default(),
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert_eq!(
            rt.state
                .api_ui
                .draft
                .parameters
                .dialog
                .as_ref()
                .unwrap()
                .selected_index(),
            Some(1)
        );
        tap(&mut rt, "api-schema-add");
        tap(&mut rt, "api-schema-save");
        assert!(rt.state.api_ui.draft.parameters.dialog.is_none());
        assert!(
            rt.state
                .api_ui
                .draft
                .parameters
                .document()
                .unwrap()
                .schema
                .fields
                .iter()
                .any(|f| f.id == "parameter_1")
        );
        fn scroll(rt: &mut Runtime<State>, key: &'static str) {
            rt.update_if(|_, tx| {
                tx.scroll_into_view(key);
                true
            });
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
        }
        scroll(&mut rt, "api-send-custom");
        tap(&mut rt, "api-send-custom");
        scroll(&mut rt, "api-param-custom");
        tap(&mut rt, "api-param-custom/value/input");
        rt.update_if(|_, tx| {
            tx.focus("api-param-custom/value/input", true);
            true
        });
        rt.frame(0.016);
        // Replace the selected default using the text input's ordinary selection action.
        rt.key(rune::KeyEvent {
            key: rune::Key::Command('a'),
            mods: rune::Mods {
                cmd: true,
                ..Default::default()
            },
        });
        rt.paste("9".to_owned());
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert_eq!(
            rt.state.api_ui.draft.parameters.document().unwrap().values["custom"],
            json!(9)
        );
        tap(&mut rt, "api-send-custom");
        let expected = rt.state.api_ui.draft.parameters.edit().unwrap();
        assert!(!expected.enabled.contains("custom"));
        tap(&mut rt, "api-save");
        assert!(rt.state.api_ui.busy());
        wait_for(&mut rt, &rx, |s| !s.api_ui.busy());
        assert!(!rt.state.api_ui.dirty(), "{:?}", rt.state.api_ui.error);
        drop(rt);
        drop(rx);
        let (rt, _rx) = open(&profile);
        let record = rt
            .state
            .api_ui
            .catalog
            .as_ref()
            .unwrap()
            .records
            .iter()
            .find(|r| r.id == id)
            .unwrap();
        assert_eq!(record.parameters.as_ref(), Some(&expected));
        assert!(
            expected
                .compile(Dialect::OpenaiChatCompletions)
                .unwrap()
                .get("sampling")
                .is_none()
        );
    }

    #[test]
    fn routing_controls_save_and_reopen_through_real_core() {
        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        use neuromita::generation::openrouter_routing::{DataCollection, ProviderSort};
        let profile = Profile(
            std::env::temp_dir().join(format!("rune-routing-acceptance-{}", uuid::Uuid::new_v4())),
        );
        std::fs::create_dir(&profile.0).unwrap();
        let (mut rt, rx) = open(&profile);
        tap(&mut rt, "api-add");
        wait_for(&mut rt, &rx, |s| {
            s.api_ui.selected.is_some() && !s.api_ui.busy()
        });
        let id = rt.state.api_ui.selected.unwrap();
        tap(&mut rt, "api-provider-trigger");
        tap_select_option(&mut rt, "api-provider-option-openrouter");
        assert_eq!(rt.state.api_ui.draft.template, "openrouter");
        assert_eq!(rt.state.api_ui.draft.template, "openrouter");
        fn scroll(rt: &mut Runtime<State>, key: &'static str) {
            rt.update_if(|_, tx| {
                tx.scroll_into_view(key);
                true
            });
            rt.frame(0.016);
            rt.settle_all();
            rt.frame(0.016);
        }
        scroll(&mut rt, "settings-section-api-routing");
        tap(&mut rt, "settings-section-api-routing");
        scroll(&mut rt, "api-routing-enabled");
        tap(&mut rt, "api-routing-enabled");
        scroll(&mut rt, "api-routing-tail-system");
        tap(&mut rt, "api-routing-tail-system");
        scroll(&mut rt, "api-routing-order");
        tap(&mut rt, "api-routing-order/value/input");
        rt.paste("groq, together, groq".to_owned());
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        scroll(&mut rt, "api-routing-sort-trigger");
        tap(&mut rt, "api-routing-sort-trigger");
        tap(&mut rt, "api-routing-sort-option-2");
        scroll(&mut rt, "api-routing-data-trigger");
        tap(&mut rt, "api-routing-data-trigger");
        tap(&mut rt, "api-routing-data-option-2");
        scroll(&mut rt, "api-routing-zdr");
        tap(&mut rt, "api-routing-zdr");
        scroll(&mut rt, "api-routing-prompt");
        tap(&mut rt, "api-routing-prompt/value/input");
        rt.paste("0,05".to_owned());
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        let expected = rt
            .state
            .api_ui
            .edit()
            .unwrap()
            .connection
            .unwrap()
            .routing
            .unwrap();
        assert!(expected.enabled && expected.zdr && !expected.tail_system_to_user);
        assert_eq!(expected.order, ["groq", "together"]);
        assert_eq!(expected.sort, Some(ProviderSort::Latency));
        assert_eq!(expected.data_collection, Some(DataCollection::Deny));
        assert_eq!(expected.max_price.prompt, Some(0.05));
        tap(&mut rt, "api-save");
        assert!(rt.state.api_ui.busy());
        wait_for(&mut rt, &rx, |s| !s.api_ui.busy());
        assert!(!rt.state.api_ui.dirty(), "{:?}", rt.state.api_ui.error);
        drop(rt);
        drop(rx);
        let (rt, _rx) = open(&profile);
        let record = rt
            .state
            .api_ui
            .catalog
            .as_ref()
            .unwrap()
            .records
            .iter()
            .find(|r| r.id == id)
            .unwrap();
        assert_eq!(record.routing.as_ref(), Some(&expected));
    }

    #[test]
    fn shutdown_retires_stalled_catalog_probe_and_releases_the_profile() {
        use neuromita::generation::{PresetProtocol, SecretKey, preset_probe::PresetProbe};
        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        let profile = Profile(
            std::env::temp_dir().join(format!("rune-shutdown-probe-{}", uuid::Uuid::new_v4())),
        );
        std::fs::create_dir(&profile.0).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let (mut rt, rx) = open_with_capture(&profile, None);
        tap(&mut rt, "api-add");
        wait_for(&mut rt, &rx, |s| {
            s.api_ui.selected.is_some() && !s.api_ui.busy()
        });
        let id = rt.state.api_ui.selected.unwrap();
        let probe = PresetProbe {
            protocol: PresetProtocol::Gemini,
            endpoint: format!("http://{}/v1", listener.local_addr().unwrap()),
            key: Some(SecretKey::new("fixture-key")),
        };
        let runtime = rt.state.runtime.take().unwrap();
        runtime
            .commands
            .try_send(Command::CheckPreset(41, id, probe))
            .unwrap();
        let _stalled = accept_probe_stream(&listener);
        let started = Instant::now();
        drop(runtime);
        let elapsed = started.elapsed();
        eprintln!("desktop shutdown with unanswered local probe: {elapsed:?}");
        assert!(elapsed < Duration::from_secs(20));
        let mut receipts = 0;
        let mut stopped = false;
        for update in rx.try_iter() {
            match update {
                Update::PresetChecked(41, result) => {
                    assert!(!stopped && result.is_err());
                    receipts += 1;
                }
                Update::Stopped => stopped = true,
                _ => {}
            }
        }
        assert_eq!(receipts, 1);
        assert!(stopped);
        drop(rt);
        let (reopened, _) = open_with_capture(&profile, None);
        assert!(
            reopened
                .state
                .api_ui
                .catalog
                .as_ref()
                .unwrap()
                .records
                .iter()
                .any(|r| r.id == id)
        );
    }

    fn accept_probe_stream(listener: &TcpListener) -> std::net::TcpStream {
        listener.set_nonblocking(true).unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        let socket = loop {
            match listener.accept() {
                Ok((socket, _)) => break socket,
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(e) => panic!("fixture accept: {e}"),
            }
        };
        // On Windows the accepted socket can inherit the listener's nonblocking mode.
        socket.set_nonblocking(false).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        socket
    }

    #[test]
    fn click_check_and_save_reopens_persisted_draft() {
        let _exclusive = crate::CORE_TEST_MUTEX.blocking_lock();
        use super::super::api_state::Field;
        let profile = Profile(
            std::env::temp_dir().join(format!("rune-api-acceptance-{}", uuid::Uuid::new_v4())),
        );
        std::fs::create_dir(&profile.0).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let server = std::thread::spawn(move || {
            let mut socket = accept_probe_stream(&listener);
            let mut req = Vec::new();
            while !req.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                socket.read_exact(&mut byte).unwrap();
                req.push(byte[0]);
            }
            assert!(String::from_utf8_lossy(&req).starts_with("GET /v1/models HTTP/1.1"));
            let body = r#"{"data":[{"id":"fixture-model","name":"Fixture Free","canonical_slug":"free-canonical","is_free":true,"context_length":4096,"currency":"USD","pricing":{"prompt":"0","completion":"0"},"rpm":100},{"id":"fixture-paid","name":"Fixture Paid","canonical_slug":"paid-canonical","is_free":false,"context_length":131072,"currency":"USD","pricing":{"prompt":"0.000002","completion":"0.000005"},"rpm":9},{"id":"fixture-unknown"}]}"#;
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
        });
        let (mut rt, rx) = open(&profile);
        tap(&mut rt, "api-add");
        wait_for(&mut rt, &rx, |s| {
            s.api_ui.selected.is_some() && !s.api_ui.busy()
        });
        let backup = rt.state.api_ui.selected.unwrap();
        tap(&mut rt, "api-provider-trigger");
        tap_select_option(&mut rt, "api-provider-option-ollama");
        assert_eq!(rt.state.api_ui.draft.template, "ollama");
        tap(&mut rt, "api-save");
        wait_for(&mut rt, &rx, |s| {
            !s.api_ui.busy() && s.api_ui.record().is_some_and(|r| r.configured)
        });
        tap(&mut rt, "api-add");
        wait_for(&mut rt, &rx, |s| {
            s.api_ui.selected.is_some_and(|id| id != backup) && !s.api_ui.busy()
        });
        let id = rt.state.api_ui.selected.unwrap();
        tap(&mut rt, "api-provider-trigger");
        tap_select_option(&mut rt, "api-provider-option-ollama");
        assert_eq!(rt.state.api_ui.draft.template, "ollama");
        assert_eq!(rt.state.api_ui.draft.template, "ollama");
        tap(&mut rt, "api-url-address");
        rt.paste(format!("http://{address}/v1/chat/completions"));
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert_eq!(rt.state.api_ui.field(Field::Endpoint).text, address);
        let field = rt.presented("api-url-address").unwrap().0;
        let line = rt.text_line("api-url-address", 0).unwrap().rect;
        assert!(
            ((line[1] + line[3] / 2.0) - (field[1] + field[3] / 2.0)).abs() <= 2.0,
            "{line:?} vs {field:?}"
        );
        tap(&mut rt, "api-check");
        assert!(
            rt.state.api_ui.checking().is_some(),
            "check click did not dispatch"
        );
        wait_for(&mut rt, &rx, |s| s.api_ui.probe_result().is_some());
        assert!(
            rt.state.api_ui.probe_result().unwrap().is_ok(),
            "{:?}",
            rt.state.api_ui.probe_result()
        );
        server.join().unwrap();
        let clipboard = rune::clipboard::memory();
        rt.use_clipboard(&clipboard);
        assert!(rt.find("api-model-option-fixture-model").is_some());
        assert!(rt.find("api-model-option-fixture-paid").is_none());
        tap(&mut rt, "api-models-copy");
        let copied = clipboard.text().expect("model table copied");
        assert!(
            copied.contains("Input $/1M")
                && copied.contains("fixture-model")
                && !copied.contains("fixture-paid"),
            "{copied:?}"
        );
        tap(&mut rt, "api-models-paid");
        assert!(rt.find("api-model-option-fixture-paid").is_some());
        tap(&mut rt, "api-models-list/viewport/content/header/context");
        tap(&mut rt, "api-models-list/viewport/content/header/context");
        tap(&mut rt, "api-models-copy");
        let copied = clipboard.text().expect("sorted table copied");
        assert!(copied.contains("Requests PER Minute"), "{copied:?}");
        assert!(
            copied.find("fixture-paid").unwrap() < copied.find("fixture-model").unwrap(),
            "{copied:?}"
        );
        tap(&mut rt, "api-models-search/value/input");
        rt.paste("free-canonical".to_owned());
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        assert!(rt.find("api-model-option-fixture-paid").is_none());
        assert_eq!(
            rt.state
                .api_ui
                .models_ui
                .selected(rt.state.api_ui.probe_result().unwrap().as_ref().unwrap()),
            Some("fixture-model")
        );
        tap(&mut rt, "api-model-option-fixture-model");
        tap(&mut rt, "api-models-use");
        assert_eq!(rt.state.api_ui.field(Field::Model).text, "fixture-model");
        assert!(rt.state.api_ui.dirty());
        tap(&mut rt, "settings-section-api-advanced");
        rt.update_if(|_, tx| {
            tx.scroll_into_view("api-pipeline");
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        tap(&mut rt, "api-pipeline");
        assert!(rt.state.api_ui.draft.pipeline_dialog.is_some());
        tap(&mut rt, "api-transform-add");
        tap(&mut rt, "api-transform-add");
        tap(&mut rt, "api-transform-up");
        tap(&mut rt, "api-transform-cancel");
        assert!(rt.state.api_ui.draft.transforms.is_empty());
        tap(&mut rt, "api-pipeline");
        tap(&mut rt, "api-transform-add");
        tap(&mut rt, "api-transform-choice-trigger");
        tap(
            &mut rt,
            "api-transform-choice-option-ensure_alternating_roles",
        );
        tap(&mut rt, "api-transform-add");
        tap(&mut rt, "api-transform-up");
        tap(&mut rt, "api-transform-apply");
        use neuromita::generation::MessageTransformKind;
        assert_eq!(
            rt.state
                .api_ui
                .draft
                .transforms
                .iter()
                .map(|t| t.kind())
                .collect::<Vec<_>>(),
            [
                MessageTransformKind::EnsureAlternatingRoles,
                MessageTransformKind::NormalizeSystemMessages
            ]
        );
        tap(&mut rt, "settings-section-api-reserve-keys");
        rt.update_if(|_, tx| {
            tx.scroll_into_view("api-reserve-add");
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        tap(&mut rt, "api-reserve-add");
        rt.update_if(|_, tx| {
            tx.scroll_into_view("api-reserve-key-1");
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        tap(&mut rt, "api-reserve-key-1/value/input");
        rt.paste("fixture-reserve-gui-key".to_owned());
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        rt.update_if(|_, tx| {
            tx.scroll_into_view("api-reserve-distribute");
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        tap(&mut rt, "api-reserve-distribute");
        rt.update_if(|_, tx| {
            tx.scroll_into_view("settings-section-api-fallbacks");
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        tap(&mut rt, "settings-section-api-fallbacks");
        rt.update_if(|_, tx| {
            tx.scroll_into_view("api-fallback-add");
            true
        });
        rt.frame(0.016);
        rt.settle_all();
        rt.frame(0.016);
        tap(&mut rt, "api-fallback-add");
        assert!(rt.find("api-fallback-model-2/value/input").is_none());
        let resilience = rt.state.api_ui.edit().unwrap().resilience.unwrap();
        assert_eq!(resilience.reserve_keys.len(), 1);
        assert!(resilience.distribute);
        assert_eq!(resilience.fallbacks[0].preset_id, backup);
        tap(&mut rt, "api-save");
        assert!(rt.state.api_ui.busy(), "save click did not dispatch");
        wait_for(&mut rt, &rx, |s| !s.api_ui.busy());
        assert!(!rt.state.api_ui.dirty(), "{:?}", rt.state.api_ui.error);
        assert_eq!(rt.state.api_ui.record().unwrap().model, "fixture-model");
        let disk = std::fs::read_to_string(profile.0.join("presets.json")).unwrap();
        assert!(disk.contains("fixture-model"));
        assert!(!disk.contains("fixture-reserve-gui-key"));
        drop(rt);
        drop(rx);
        let (rt, _rx) = open(&profile);
        let record = rt
            .state
            .api_ui
            .catalog
            .as_ref()
            .unwrap()
            .records
            .iter()
            .find(|r| r.id == id)
            .unwrap();
        assert_eq!(record.model, "fixture-model");
        assert!(record.distribute_keys);
        assert_eq!(record.reserve_keys.len(), 1);
        assert_eq!(
            record.reserve_keys[0].key.as_ref().unwrap().expose(),
            "fixture-reserve-gui-key"
        );
        assert_eq!(record.fallbacks[0].preset_id, backup);
        assert_eq!(record.template_id, "ollama");
        assert_eq!(
            record.endpoint,
            format!("http://{address}/v1/chat/completions")
        );
        assert_eq!(
            record
                .transforms
                .iter()
                .map(|t| t.kind())
                .collect::<Vec<_>>(),
            [
                MessageTransformKind::EnsureAlternatingRoles,
                MessageTransformKind::NormalizeSystemMessages
            ]
        );
    }
}
