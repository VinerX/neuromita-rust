//! Settings navigation and typed user intents. Live settings stay owned by the Core.
use super::{
    components::scoped_combobox::ScopedComboboxState,
    shell_route::{Mount, SectionLease},
};
use super::{state::State, strings as tr};
use crate::desktop_common::contracts::{Command, SettingsMutation};
use neuromita::{
    ai_runtime::{AiService, voice_set::VoiceSetReference},
    localization::LocalizedText,
    settings::{
        AppSettings, AsrRecognitionMode, PersistenceState, SettingsArea, SettingsSnapshot,
        SpeechModelReference, StructuredDisplayMode, TtsBackend, Volume,
    },
};
use std::sync::Arc;

pub use super::shell_route::Tab;
impl Tab {
    pub fn all() -> impl Iterator<Item = Self> {
        std::iter::once(Self::General)
            .chain(
                [
                    SettingsArea::Language,
                    SettingsArea::Api,
                    SettingsArea::Characters,
                    SettingsArea::Voice,
                    SettingsArea::Asr,
                    SettingsArea::AiEngine,
                    SettingsArea::Games,
                    SettingsArea::Models,
                    SettingsArea::Images,
                    SettingsArea::Updates,
                    SettingsArea::Datasets,
                ]
                .into_iter()
                .map(Self::Section),
            )
            .chain(std::iter::once(Self::Mcp))
    }
    pub fn key(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Mcp => "mcp",
            Self::Section(area) => match area {
                SettingsArea::Language => "language",
                SettingsArea::Api => "runtime",
                SettingsArea::Characters => "characters",
                SettingsArea::Voice => "voice",
                SettingsArea::Asr => "asr",
                SettingsArea::AiEngine => "engine",
                SettingsArea::Games => "home",
                SettingsArea::Models => "models",
                SettingsArea::Images => "images",
                SettingsArea::Updates => "updates",
                SettingsArea::Datasets => "data",
            },
        }
    }
    pub fn title(self) -> LocalizedText {
        match self {
            Self::General => tr::settings_tab_general(),
            Self::Mcp => tr::settings_tab_mcp(),
            Self::Section(area) => match area {
                SettingsArea::Language => tr::settings_tab_language(),
                SettingsArea::Api => tr::settings_tab_api(),
                SettingsArea::Characters => tr::settings_tab_characters(),
                SettingsArea::Voice => tr::settings_tab_voice(),
                SettingsArea::Asr => tr::settings_tab_asr(),
                SettingsArea::AiEngine => tr::settings_tab_engine(),
                SettingsArea::Games => tr::settings_tab_game(),
                SettingsArea::Models => tr::settings_tab_models(),
                SettingsArea::Images => tr::settings_tab_images(),
                SettingsArea::Updates => tr::settings_tab_updates(),
                SettingsArea::Datasets => tr::settings_tab_data(),
            },
        }
    }
    pub fn visible(self, values: Option<&AppSettings>) -> bool {
        match self {
            Self::General | Self::Mcp => true,
            Self::Section(area) => values.is_none_or(|v| v.interface.visibility.is_visible(area)),
        }
    }
}

#[derive(Clone, Debug)]
pub enum Edit {
    Visibility(SettingsArea, bool),
    HidePrivate(bool),
    Structured(StructuredDisplayMode),
    TtsEnabled(bool),
    TelegramAuto(bool),
    TelegramService(String),
    TelegramWait(u16),
    TelegramInterval(u16),
    Backend(TtsBackend),
    Preload(bool),
    LazyInit(bool),
    VoiceInChat(bool),
    VoiceInGame(bool),
    Volume(u8),
    Model(AiService, SpeechModelReference),
    VoiceSet(VoiceSetReference),
    AsrEnabled(bool),
    InputMode(String),
    RecognitionMode(AsrRecognitionMode),
    ConfirmStreamedText(bool),
    InstantSend(bool),
    DelayedSend(bool),
    MergeChat(bool),
    PauseSpeaking(bool),
    AsrDevice(String, String),
    AsrBackend(String),
    AsrLanguage(String),
    AsrNumbers(Vec<(super::features::speech::Number, u32)>),
    Standard(neuromita::presentation::StandardSettingsEdit),
}
impl Edit {
    fn candidate(&self, before: &AppSettings) -> Result<AppSettings, String> {
        let mut v = before.clone();
        match self {
            Self::Standard(edit) => edit.project(&mut v),
            Self::Visibility(area, on) => v.interface.visibility.set_visible(*area, *on),
            Self::HidePrivate(on) => v.interface.hide_private = *on,
            Self::Structured(mode) => v.interface.structured_display = *mode,
            Self::TelegramAuto(on) => v.speech.tts.telegram_auto_connect = *on,
            Self::TelegramService(text) => v.speech.tts.telegram_service = text.clone(),
            Self::TelegramWait(n) => v.speech.tts.telegram_wait_seconds = *n,
            Self::TelegramInterval(n) => v.speech.tts.telegram_interval_seconds = *n,
            Self::TtsEnabled(on) => v.speech.tts.enabled = *on,
            Self::Backend(backend) => v.speech.tts.backend = *backend,
            Self::Preload(on) => v.speech.tts.local_auto_load = *on,
            Self::LazyInit(on) => v.speech.tts.local_lazy_init = *on,
            Self::VoiceInChat(on) => v.voice.in_launcher = *on,
            Self::VoiceInGame(on) => v.voice.in_game = *on,
            Self::Volume(n) => v.voice.volume = Volume::new(*n).map_err(|e| e.to_string())?,
            Self::Model(service, model) => v
                .speech
                .select_model(*service, Some(model.clone()))
                .map_err(|e| e.to_string())?,
            Self::VoiceSet(reference) => v.speech.voice_set = Some(reference.clone()),
            Self::AsrEnabled(on) => v.speech.asr.enabled = *on,
            Self::InputMode(mode) => v.speech.asr.input_mode = mode.clone(),
            Self::RecognitionMode(mode) => v.speech.asr.recognition_mode = *mode,
            Self::ConfirmStreamedText(on) => v.speech.asr.confirm_streamed_text = *on,
            Self::InstantSend(on) => v.speech.asr.instant_send = *on,
            Self::DelayedSend(on) => v.speech.asr.delayed_send = *on,
            Self::MergeChat(on) => v.speech.asr.merge_chat = *on,
            Self::PauseSpeaking(on) => v.speech.asr.pause_while_speaking = *on,
            Self::AsrDevice(backend, device) => {
                v.speech.asr.audio_backend = backend.clone();
                v.speech.asr.device_id = device.clone();
            }
            Self::AsrBackend(backend) => {
                if v.speech.asr.audio_backend != *backend {
                    v.speech.asr.audio_backend = backend.clone();
                    v.speech.asr.device_id.clear();
                }
            }
            Self::AsrLanguage(language) => {
                let model = v
                    .speech
                    .selected_model_id(AiService::Asr)
                    .ok_or("No ASR model selected")?
                    .to_owned();
                v.speech.asr.model_languages.insert(model, language.clone());
            }
            Self::AsrNumbers(values) => {
                for &(number, value) in values {
                    let (min, max, _) = number.range();
                    if !(min..=max).contains(&value) {
                        return Err("ASR parameter outside permitted range".into());
                    }
                    number.set(&mut v.speech.asr, value);
                }
            }
        }
        v.validate().map_err(|e| e.to_string())?;
        Ok(v)
    }
    fn command(&self, candidate: AppSettings, revision: u64, ticket: uuid::Uuid) -> Command {
        use SettingsMutation as M;
        let mutation = match self {
            Self::Standard(edit) => M::Standard(revision, edit.clone()),
            Self::Visibility(area, on) => M::Visibility(*area, *on),
            Self::HidePrivate(on) => M::HidePrivate(*on),
            Self::Structured(mode) => M::Structured(*mode),
            Self::TtsEnabled(_)
            | Self::Backend(_)
            | Self::Preload(_)
            | Self::LazyInit(_)
            | Self::TelegramAuto(_)
            | Self::TelegramService(_)
            | Self::TelegramWait(_)
            | Self::TelegramInterval(_) => M::Tts(candidate.speech.tts),
            Self::VoiceInChat(on) => M::VoiceInLauncher(*on),
            Self::VoiceInGame(on) => M::VoiceInGame(*on),
            Self::Volume(n) => M::Volume(*n),
            Self::Model(service, reference) => {
                return Command::SpeechSelectAt(
                    ticket,
                    crate::desktop_common::contracts::SpeechSelector::Model(
                        *service,
                        reference.clone(),
                    ),
                );
            }
            Self::VoiceSet(reference) => {
                return Command::SpeechSelectAt(
                    ticket,
                    crate::desktop_common::contracts::SpeechSelector::VoiceSet(reference.clone()),
                );
            }
            Self::AsrEnabled(on) => M::AsrEnabled(*on),
            Self::InputMode(_)
            | Self::RecognitionMode(_)
            | Self::ConfirmStreamedText(_)
            | Self::InstantSend(_)
            | Self::DelayedSend(_)
            | Self::MergeChat(_)
            | Self::PauseSpeaking(_)
            | Self::AsrDevice(..)
            | Self::AsrBackend(_)
            | Self::AsrNumbers(_) => M::Asr(candidate.speech.asr, None),
            Self::AsrLanguage(language) => M::Asr(candidate.speech.asr, Some(language.clone())),
        };
        Command::SettingsEdit(ticket, mutation)
    }
    #[cfg(test)]
    pub fn observed(&self, settings: &AppSettings) -> bool {
        self.candidate(settings).is_ok_and(|v| v == *settings)
    }
}

pub struct PendingEdit {
    ticket: uuid::Uuid,
    accepted_at: Option<u64>,
}

#[derive(Default)]
pub struct SettingsUi {
    pub tab: Tab,
    pub pending: Option<PendingEdit>,
    pending_selectors: Vec<(uuid::Uuid, crate::desktop_common::contracts::SpeechSelector)>,
    pub tab_scroll: super::components::scoped_scroll::ScrollOwner<rune::ScrollPos>,
    pub expanded: std::collections::BTreeMap<&'static str, bool>,
    disclosure_epochs: std::collections::BTreeMap<&'static str, u64>,
    standard_session: u64,
    pub language_combo: ScopedComboboxState,
}
impl SettingsUi {
    pub(super) fn disclosure_epoch(&self, key: &'static str) -> u64 {
        self.disclosure_epochs.get(key).copied().unwrap_or(0)
    }
    pub(super) fn standard_session(&self) -> u64 {
        self.standard_session
    }
    pub(super) fn retire_standard_session(&mut self) {
        self.standard_session = self.standard_session.wrapping_add(1);
    }

    pub fn pending_speech_model(&self, service: AiService) -> Option<&SpeechModelReference> {
        use crate::desktop_common::contracts::SpeechSelector;
        self.pending_selectors
            .iter()
            .find_map(|(_, selector)| match selector {
                SpeechSelector::Model(pending, model) if *pending == service => Some(model),
                _ => None,
            })
    }

    pub fn pending_voice_set(&self) -> Option<&VoiceSetReference> {
        use crate::desktop_common::contracts::SpeechSelector;
        self.pending_selectors
            .iter()
            .find_map(|(_, selector)| match selector {
                SpeechSelector::VoiceSet(reference) => Some(reference),
                _ => None,
            })
    }

    pub fn begin_speech_selection(
        &mut self,
        ticket: uuid::Uuid,
        selector: crate::desktop_common::contracts::SpeechSelector,
    ) {
        debug_assert!(
            !self
                .pending_selectors
                .iter()
                .any(|(_, pending)| selector.same_picker(pending))
        );
        self.pending_selectors.push((ticket, selector));
    }

    pub fn finish_speech_selection(
        &mut self,
        ticket: uuid::Uuid,
        selector: &crate::desktop_common::contracts::SpeechSelector,
    ) -> bool {
        let Some(index) = self
            .pending_selectors
            .iter()
            .position(|(id, pending)| *id == ticket && pending == selector)
        else {
            return false;
        };
        self.pending_selectors.swap_remove(index);
        true
    }
    pub fn navigate(&mut self, tab: Tab) {
        self.tab = tab;
        self.language_combo.retire();
    }
    pub(super) fn begin(&mut self, ticket: uuid::Uuid) {
        debug_assert!(self.pending.is_none());
        self.language_combo.retire();
        self.pending = Some(PendingEdit {
            ticket,
            accepted_at: None,
        });
    }

    fn finish_observed(&mut self, revision: u64) -> bool {
        if self
            .pending
            .as_ref()
            .and_then(|p| p.accepted_at)
            .is_some_and(|accepted| revision >= accepted)
        {
            self.pending = None;
            return true;
        }
        false
    }

    pub fn observe(&mut self, values: &AppSettings, revision: u64) {
        self.finish_observed(revision);
        if !self.tab.visible(Some(values)) {
            self.navigate(Tab::General);
        }
    }
    pub fn failed(&mut self) {
        self.pending = None;
    }

    pub fn interrupted(&mut self) {
        self.failed();
        self.pending_selectors.clear();
    }
}
pub(super) struct SectionRead {
    pub open: bool,
    pub binding: Option<SectionLease>,
}

pub(super) struct LanguagePickerRead<'a> {
    pub binding: SectionLease,
    pub picker: &'a ScopedComboboxState,
    pub enabled: bool,
}

impl State {
    pub(super) fn settings_section_open(&self, key: &'static str, default_open: bool) -> bool {
        self.settings_ui
            .expanded
            .get(key)
            .copied()
            .unwrap_or(default_open)
    }
    fn settings_section_ancestor_open(&self, key: &'static str) -> bool {
        key != "beats-cache" || self.settings_section_open("game-beat", false)
    }
    pub(super) fn settings_section_read(
        &self,
        key: &'static str,
        default_open: bool,
    ) -> SectionRead {
        let open = self.settings_section_open(key, default_open);
        let binding = self
            .mount()
            .settings()
            .filter(|_| self.settings_section_ancestor_open(key))
            .and_then(|tab| self.mount_lease(Mount::Settings(tab)))
            .map(|mount| {
                SectionLease::new(
                    mount,
                    key,
                    default_open,
                    self.settings_ui.disclosure_epoch(key),
                    open,
                )
            });
        SectionRead { open, binding }
    }
    pub(super) fn admits_section(&self, binding: SectionLease) -> bool {
        self.settings_section_ancestor_open(binding.key)
            && binding.admits(
                self.mount(),
                self.navigation_epoch(),
                self.settings_ui.disclosure_epoch(binding.key),
                self.settings_section_open(binding.key, binding.default_open),
            )
    }
    pub(super) fn settings_section_intent(&mut self, binding: SectionLease) {
        if self.admits_section(binding) {
            self.set_settings_section_open(binding.key, !binding.open);
        }
    }
    pub(super) fn language_picker_read(&self) -> Option<LanguagePickerRead<'_>> {
        if self.mount().settings() != Some(Tab::Section(SettingsArea::Language)) {
            return None;
        }
        let binding = self.settings_section_read("language", true).binding?;
        Some(LanguagePickerRead {
            binding,
            picker: &self.settings_ui.language_combo,
            enabled: binding.open && !self.settings_locked(),
        })
    }
    fn language_picker_admits(&self, binding: SectionLease) -> bool {
        self.mount().settings() == Some(Tab::Section(SettingsArea::Language))
            && binding.key == "language"
            && binding.open
            && self.admits_section(binding)
            && !self.settings_locked()
    }
    pub(super) fn language_picker_at(
        &mut self,
        binding: SectionLease,
    ) -> Option<&mut ScopedComboboxState> {
        if !self.language_picker_admits(binding) {
            return None;
        }
        Some(&mut self.settings_ui.language_combo)
    }
    pub(super) fn choose_language_at(
        &mut self,
        binding: SectionLease,
        locale: neuromita::localization::LocaleId,
    ) {
        if self.language_picker_admits(binding) {
            self.change_language(locale);
        }
    }
    pub(super) fn pending_voice_set(&self) -> Option<&VoiceSetReference> {
        self.settings_ui.pending_voice_set()
    }
    pub(super) fn settings_save_pending(&self) -> bool {
        self.settings_ui.pending.is_some()
            || self.pending_language.is_some()
            || self
                .settings
                .as_ref()
                .is_some_and(|snapshot| snapshot.persistence == PersistenceState::Pending)
    }
    pub(super) fn set_settings_section_open(&mut self, key: &'static str, open: bool) {
        let previous = self.settings_ui.expanded.insert(key, open);
        if previous != Some(open) {
            let epoch = self.settings_ui.disclosure_epochs.entry(key).or_default();
            *epoch = epoch.checked_add(1).expect("section generation exhausted");
            match key {
                "characters-debug" if open => self.refresh_character_debug(),
                "characters-danger" => self.characters_ui.global.dismiss(),
                "characters-prompt" | "characters-provider" => {
                    self.retire_character_profile_surface()
                }
                "models-rag" => self.knowledge_ui.close(),
                "language" => self.settings_ui.language_combo.retire(),
                "game-beat" => {
                    let child = self
                        .settings_ui
                        .disclosure_epochs
                        .entry("beats-cache")
                        .or_default();
                    *child = child.checked_add(1).expect("section generation exhausted");
                    self.retire_beat_surface();
                }
                "updates-native" => self.retire_updater_surface(),
                "engine-maintenance" if !open => self.engine_ui.close_confirmation(),
                "beats-cache" => self.retire_beat_cache_actions(),
                _ => {}
            }
        }

        if key == "characters-history" && previous.unwrap_or(false) != open {
            self.retire_character_data_entry();
        }
        if previous.unwrap_or(false) != open
            && matches!(
                key,
                "api-reserve-keys" | "api-fallbacks" | "api-routing" | "api-advanced"
            )
        {
            let draft = &mut self.api_ui.draft;
            draft.invalidate_bindings();
            if !open {
                match key {
                    "api-reserve-keys" | "api-fallbacks" => draft.resilience.close_popups(),
                    "api-routing" => draft.routing.close_popups(),
                    "api-advanced" if draft.pipeline_dialog.is_some() => draft.retire(),
                    _ => {}
                }
            }
        }
        self.reconcile_camera_picker_scope();
    }

    pub(super) fn finish_settings_edit(
        &mut self,
        ticket: uuid::Uuid,
        result: Result<u64, String>,
    ) -> bool {
        let Some(pending) = self
            .settings_ui
            .pending
            .as_mut()
            .filter(|p| p.ticket == ticket && p.accepted_at.is_none())
        else {
            return false;
        };
        match result {
            Ok(revision) => {
                pending.accepted_at = Some(revision);
                let settled = self
                    .settings
                    .as_ref()
                    .is_some_and(|s| self.settings_ui.finish_observed(s.revision));
                if settled {
                    self.numeric_ui.finish_if_idle(false);
                    self.clear_voice_volume();
                }
                settled
            }
            Err(error) => {
                self.settings_ui.failed();
                self.clear_voice_volume();
                self.numeric_ui.reject();
                self.error = Some(error);
                true
            }
        }
    }

    pub fn settings_locked(&self) -> bool {
        self.settings_ui.pending.is_some()
            || self.pending_language.is_some()
            || self.settings.is_none()
    }
    pub fn edit_settings(&mut self, edit: Edit) {
        use crate::desktop_common::contracts::SpeechSelector;
        if matches!(edit, Edit::Standard(_)) && !self.standard_editable() {
            return;
        }
        let selector = match &edit {
            Edit::Model(service, model) => Some(SpeechSelector::Model(*service, model.clone())),
            Edit::VoiceSet(reference) => Some(SpeechSelector::VoiceSet(reference.clone())),
            _ => None,
        };
        if self.settings_locked()
            || selector.as_ref().is_some_and(|selector| {
                self.settings_ui
                    .pending_selectors
                    .iter()
                    .any(|(_, pending)| selector.same_picker(pending))
            })
        {
            return;
        }
        let Some(snapshot) = self.settings.as_ref() else {
            return;
        };
        let values = match edit.candidate(&snapshot.values) {
            Ok(v) if v != snapshot.values => v,
            Ok(_) => {
                self.clear_voice_volume();
                return;
            }
            Err(e) => {
                self.error = Some(e);
                self.settings_ui.failed();
                self.clear_voice_volume();
                return;
            }
        };
        if self.preview {
            let revision = snapshot.revision + 1;
            let previous_mount = self.mount();
            let tts_backend_changed =
                snapshot.values.speech.tts.backend != values.speech.tts.backend;
            self.settings_ui.observe(&values, revision);
            if tts_backend_changed {
                self.speech.retire_tts_model_picker();
                self.cloud_voice_ui.close_popups();
            }
            self.observe_standard(&values);
            self.observe_telegram_settings(&values.speech.tts);
            self.speech.observe(&values.speech.asr);
            self.observe_voice_controls(&values);
            self.clear_voice_volume();
            self.settings = Some(Arc::new(SettingsSnapshot {
                closed: false,
                revision,
                values,
                persisted_revision: Some(revision),
                persistence: PersistenceState::Saved(revision),
            }));
            self.reconcile_mount(previous_mount);
            self.reconcile_speech_picker_scopes();
            self.reconcile_camera_picker_scope();
            self.reconcile_voice_picker_scope();
            self.reconcile_knowledge_pickers();
            return;
        }
        let ticket = uuid::Uuid::new_v4();
        if self.dispatch(edit.command(values, snapshot.revision, ticket)) {
            if let Some(selector) = selector {
                self.settings_ui.begin_speech_selection(ticket, selector);
            } else {
                self.settings_ui.begin(ticket);
                self.invalidate_voice_controls();
            }
            self.reconcile_speech_picker_scopes();
            self.reconcile_camera_picker_scope();
            self.reconcile_voice_picker_scope();
            self.reconcile_knowledge_pickers();
        } else {
            self.settings_ui.failed();
            self.clear_voice_volume();
        }
    }
}

pub fn fixture() -> Arc<SettingsSnapshot> {
    let mut values = AppSettings::initial_profile();
    values.speech.tts.enabled = true;
    values.speech.tts.backend = TtsBackend::Local;
    values
        .speech
        .select_model(
            AiService::Tts,
            Some(SpeechModelReference::rust("f5_tts_ru", "f5-tts")),
        )
        .unwrap();
    values
        .speech
        .select_model(
            AiService::Asr,
            Some(SpeechModelReference::rust(
                "whisper_large_v3_turbo",
                "f5-tts",
            )),
        )
        .unwrap();
    values.speech.voice_set = Some(VoiceSetReference {
        id: "ru-voice-set".into(),
        revision: "c".repeat(64),
    });
    values.voice.in_launcher = true;
    Arc::new(SettingsSnapshot {
        closed: false,
        revision: 1,
        values,
        persisted_revision: Some(1),
        persistence: PersistenceState::Saved(1),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_and_voice_selections_do_not_lock_unrelated_settings() {
        use crate::desktop_common::contracts::SpeechSelector;

        let (mut state, mut commands) = State::fixture_with_command_channel();
        state.settings = Some(fixture());
        let speech = SpeechModelReference::rust("v5_ru", "silero-tts");
        let voice = VoiceSetReference {
            id: "another-set".into(),
            revision: "a".repeat(64),
        };
        state.edit_settings(Edit::Model(AiService::Tts, speech.clone()));
        state.edit_settings(Edit::VoiceSet(voice.clone()));
        assert!(matches!(
            commands.try_recv().unwrap(),
            Command::SpeechSelectAt(_, SpeechSelector::Model(AiService::Tts, _))
        ));
        let Command::SpeechSelectAt(ticket, SpeechSelector::VoiceSet(_)) =
            commands.try_recv().unwrap()
        else {
            panic!("expected VoiceSet selection")
        };
        assert!(!state.settings_locked());
        assert_eq!(
            state.settings_ui.pending_speech_model(AiService::Tts),
            Some(&speech)
        );
        assert_eq!(state.settings_ui.pending_voice_set(), Some(&voice));
        assert!(
            state
                .settings_ui
                .finish_speech_selection(ticket, &SpeechSelector::VoiceSet(voice))
        );
        assert!(state.settings_ui.pending_voice_set().is_none());
        assert_eq!(
            state.settings_ui.pending_speech_model(AiService::Tts),
            Some(&speech)
        );
    }
    #[test]
    fn edits_preserve_other_settings_and_wait_for_observation() {
        let initial = fixture();
        let edit = Edit::Preload(true);
        assert!(!edit.observed(&initial.values));
        let next = edit.candidate(&initial.values).unwrap();
        assert!(edit.observed(&next));
        assert_eq!(next.speech.tts_model, initial.values.speech.tts_model);
        assert_eq!(next.voice, initial.values.voice);
        let mut ui = SettingsUi::default();
        let ticket = uuid::Uuid::new_v4();
        ui.begin(ticket);
        ui.observe(&initial.values, initial.revision);
        assert!(ui.pending.is_some());
        ui.observe(&next, initial.revision + 1);
        assert!(
            ui.pending.is_some(),
            "value observation is not a command receipt"
        );
        ui.pending.as_mut().unwrap().accepted_at = Some(initial.revision + 2);
        ui.observe(&next, initial.revision + 1);
        assert!(ui.pending.is_some());
        ui.observe(&initial.values, initial.revision + 2);
        assert!(
            ui.pending.is_none(),
            "superseding external observation must still settle the accepted command"
        );
    }
    #[test]
    fn hiding_a_section_returns_to_general() {
        let mut ui = SettingsUi {
            tab: Tab::Section(SettingsArea::Voice),
            ..Default::default()
        };
        let next = Edit::Visibility(SettingsArea::Voice, false)
            .candidate(&fixture().values)
            .unwrap();
        ui.observe(&next, 2);
        assert_eq!(ui.tab, Tab::General);
    }
    #[test]
    fn asr_language_and_numeric_edits_preserve_selection() {
        let initial = fixture();
        let model = initial
            .values
            .speech
            .selected_model_id(AiService::Asr)
            .unwrap()
            .to_owned();
        let next = Edit::AsrLanguage("en".into())
            .candidate(&initial.values)
            .unwrap();
        assert_eq!(
            next.speech
                .asr
                .model_languages
                .get(&model)
                .map(String::as_str),
            Some("en")
        );
        assert_eq!(next.speech.asr_model, initial.values.speech.asr_model);
        assert_eq!(next.speech.tts, initial.values.speech.tts);
        let next2 = Edit::AsrNumbers(vec![(super::super::features::speech::Number::Delay, 3500)])
            .candidate(&next)
            .unwrap();
        assert_eq!(next2.speech.asr.send_delay_ms, 3500);
        assert_eq!(
            next2.speech.asr.model_languages,
            next.speech.asr.model_languages
        );
    }
    #[test]
    fn asr_cannot_be_enabled_without_a_selected_model() {
        let empty = AppSettings::initial_profile();
        assert!(Edit::AsrEnabled(true).candidate(&empty).is_err());
    }
}
