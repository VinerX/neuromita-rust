//! Composition boundary between Rune callbacks, SpeechFeature and existing desktop contracts.
use super::{Page, State};
use crate::desktop::{
    components::scoped_combobox::ScopedComboboxState,
    features::speech::{
        InputChoice, InputPicker, Number, NumberCommit, ReviewScope, SettingToggle, SpeechFeature,
    },
    model_catalog::SpeechPickerProjection,
    settings_state::{Edit, Tab},
};
use crate::desktop_common::contracts::Command;
use neuromita::{
    ai_runtime::{AiService, runtime_status::RuntimePhase},
    settings::{AppSettings, SettingsArea, TtsBackend},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::desktop) struct ChatMicrophoneBinding {
    surface: super::ChatSurfaceStamp,
    control: crate::desktop::features::speech::microphone::Binding,
}

pub(in crate::desktop) struct ChatMicrophoneRead {
    pub active: bool,
    pub binding: Option<ChatMicrophoneBinding>,
}

pub(in crate::desktop) enum ChatTranscriptRead<'a> {
    Review {
        text: &'a rune::TextEdit,
        revision: u64,
        pending: bool,
        scope: Option<ReviewScope>,
        confirm_enabled: bool,
    },
    Partial {
        text: &'a str,
        live: &'a rune::LiveText,
    },
}

impl State {
    fn chat_microphone_enabled(&self) -> bool {
        self.settings
            .as_ref()
            .is_some_and(|v| !v.closed && v.values.speech.asr.enabled)
    }

    pub(in crate::desktop) fn chat_microphone_read(&self) -> ChatMicrophoneRead {
        let surface = self.chat_surface_stamp();
        let binding = if self.chat_surface_current(surface) && self.sandbox_live() {
            self.speech
                .microphone_binding(self.chat_microphone_enabled())
                .map(|control| ChatMicrophoneBinding { surface, control })
        } else {
            None
        };
        ChatMicrophoneRead {
            active: self.speech.microphone_active(),
            binding,
        }
    }

    pub(in crate::desktop) fn chat_microphone_intent(
        &mut self,
        binding: Option<ChatMicrophoneBinding>,
    ) -> bool {
        let Some(binding) = binding.filter(|b| self.chat_microphone_read().binding == Some(*b))
        else {
            return false;
        };
        let Some(origin) = self.origin() else {
            return false;
        };
        let ticket = uuid::Uuid::new_v4();
        let action = binding.control.action;
        if self.dispatch(Command::ChatSpeechToggle(
            ticket,
            origin,
            self.speech.session_stamp(),
            action.start(),
        )) {
            let enabled = self.chat_microphone_enabled();
            self.speech
                .microphone_submitted(binding.control, ticket, enabled)
        } else {
            true
        }
    }

    pub(in crate::desktop) fn chat_transcript_read(&self) -> Option<ChatTranscriptRead<'_>> {
        if self.mount().page() != Some(Page::Sandbox) {
            return None;
        }
        if let Some(review) = self.speech.review() {
            return Some(ChatTranscriptRead::Review {
                text: review.text(),
                revision: review.revision(),
                pending: review.pending(),
                scope: self.speech_review_scope(),
                confirm_enabled: self.can_confirm_speech_review(),
            });
        }
        if !self
            .settings
            .as_ref()?
            .values
            .speech
            .asr
            .confirm_streamed_text
        {
            return None;
        }
        Some(ChatTranscriptRead::Partial {
            text: self.live_speech_partial()?,
            live: self.speech.partial_text(),
        })
    }

    pub(in crate::desktop) fn live_speech_partial(&self) -> Option<&str> {
        self.speech.live_partial(self.origin())
    }

    pub(in crate::desktop) fn inline_speech_partial(&self) -> Option<&str> {
        if self
            .settings
            .as_ref()?
            .values
            .speech
            .asr
            .confirm_streamed_text
        {
            return None;
        }
        self.live_speech_partial()
    }

    pub(in crate::desktop) fn speech_review_scope(&self) -> Option<ReviewScope> {
        if self.mount().page() != Some(Page::Sandbox) {
            return None;
        }
        self.speech
            .review_scope(self.origin(), self.navigation_epoch())
    }

    pub(in crate::desktop) fn speech_review_edit(
        &mut self,
        scope: Option<ReviewScope>,
    ) -> Option<&mut rune::TextEdit> {
        if self.mount().page() != Some(Page::Sandbox) {
            return None;
        }
        let origin = self.origin();
        let navigation = self.navigation_epoch();
        self.speech.edit_review(scope, origin, navigation)
    }

    pub fn can_confirm_speech_review(&self) -> bool {
        self.sandbox_live()
            && self.speech_review_scope().is_some()
            && self.speech.can_confirm_review()
    }

    pub(in crate::desktop) fn resolve_speech_review(
        &mut self,
        scope: Option<ReviewScope>,
        confirm: bool,
    ) {
        if self.mount().page() != Some(Page::Sandbox) || !self.sandbox_live() {
            return;
        }
        let Some(request) =
            self.speech
                .plan_review(scope, self.origin(), self.navigation_epoch(), confirm)
        else {
            return;
        };
        if self.dispatch(Command::ResolveSpeechReview(
            request.scope.origin(),
            request.scope.revision(),
            request.text,
        )) {
            self.speech.review_admitted(request.scope);
        }
    }

    pub(in crate::desktop) fn asr_model_ready(&self, v: &AppSettings) -> bool {
        let Some(reference) = v.speech.model_for(AiService::Asr) else {
            return false;
        };
        self.model_catalog()
            .speech_available(AiService::Asr, &reference)
    }

    pub(in crate::desktop) fn asr_streaming_support(&self) -> Option<bool> {
        let selected = self
            .settings
            .as_ref()?
            .values
            .speech
            .model_for(AiService::Asr)?;
        SpeechFeature::streaming_support(&selected, self.engine_ui.service(AiService::Asr))
    }

    pub(in crate::desktop) fn speech_model_picker(
        &self,
        service: AiService,
    ) -> SpeechPickerProjection {
        self.model_catalog().speech_picker(
            service,
            self.settings
                .as_ref()
                .and_then(|snapshot| snapshot.values.speech.model_for(service)),
            self.settings_ui.pending_speech_model(service).cloned(),
            crate::desktop::settings_kit::worker_choices_loading(self),
        )
    }

    fn speech_model_scope(&self, epoch: u64, service: AiService) -> bool {
        if self.mount().settings().is_none()
            || self.navigation_epoch() != epoch
            || self.settings_locked()
        {
            return false;
        }
        match service {
            AiService::Asr => self.settings_ui.tab == Tab::Section(SettingsArea::Asr),
            AiService::Tts => {
                self.settings_ui.tab == Tab::Section(SettingsArea::Voice)
                    && self.settings.as_ref().is_some_and(|snapshot| {
                        snapshot.values.speech.tts.backend == TtsBackend::Local
                    })
            }
            _ => false,
        }
    }

    fn speech_model_picker_enabled(&self, epoch: u64, service: AiService) -> bool {
        self.speech_model_scope(epoch, service)
            && self.settings_ui.pending_speech_model(service).is_none()
            && !crate::desktop::settings_kit::worker_choices_loading(self)
            && self.model_catalog().has_selectable_models(service)
    }

    fn speech_input_picker_enabled(&self, epoch: u64, picker: InputPicker) -> bool {
        if !self.asr_settings_scope(epoch) || self.settings_locked() {
            return false;
        }
        let Some(snapshot) = self.settings.as_ref() else {
            return false;
        };
        let preferences = &snapshot.values.speech.asr;
        match picker {
            InputPicker::Device => self.speech.devices().iter().any(|d| {
                preferences.audio_backend.is_empty() || d.backend == preferences.audio_backend
            }),
            InputPicker::Backend => !self.speech.devices().is_empty(),
            InputPicker::Mode | InputPicker::Recognition => true,
            InputPicker::Language => {
                self.asr_model_ready(&snapshot.values)
                    && snapshot
                        .values
                        .speech
                        .selected_model_id(AiService::Asr)
                        .and_then(neuromita::ai_runtime::speech_languages::asr_language_capability)
                        .is_some_and(|c| !c.choices.is_empty())
            }
        }
    }

    pub(in crate::desktop) fn reconcile_speech_picker_scopes(&mut self) {
        let epoch = self.navigation_epoch();
        if self.asr_settings_scope(epoch) {
            for picker in [
                InputPicker::Device,
                InputPicker::Backend,
                InputPicker::Mode,
                InputPicker::Recognition,
                InputPicker::Language,
            ] {
                if !self.speech_input_picker_enabled(epoch, picker) {
                    self.speech.picker_mut(picker).retire();
                }
            }
        }
        if self.mount().settings().is_some() {
            for service in [AiService::Asr, AiService::Tts] {
                if !self.speech_model_picker_enabled(epoch, service)
                    && let Some(binding) = self.speech.model_picker_mut(service)
                {
                    binding.retire();
                }
            }
        }
    }

    pub(in crate::desktop) fn speech_model_combo_at(
        &mut self,
        epoch: u64,
        service: AiService,
    ) -> Option<&mut ScopedComboboxState> {
        if !self.speech_model_picker_enabled(epoch, service) {
            return None;
        }
        self.speech.model_picker_mut(service)
    }

    pub(in crate::desktop) fn speech_input_combo_at(
        &mut self,
        epoch: u64,
        picker: InputPicker,
    ) -> Option<&mut ScopedComboboxState> {
        if !self.speech_input_picker_enabled(epoch, picker) {
            return None;
        }
        Some(self.speech.picker_mut(picker))
    }

    pub(in crate::desktop) fn choose_speech_model_at(
        &mut self,
        epoch: u64,
        service: AiService,
        key: &str,
    ) {
        if !self.speech_model_picker_enabled(epoch, service) {
            return;
        }
        let picker = self.speech_model_picker(service);
        if let Some(reference) = picker.admitted_reference(key) {
            self.edit_settings(Edit::Model(service, reference.clone()));
        }
    }

    pub(in crate::desktop) fn open_asr_catalog_at(&mut self, epoch: u64) {
        if !self.asr_settings_scope(epoch) {
            return;
        }
        self.navigate(Page::AiHub);
        self.hub
            .show_catalog_category(crate::desktop::hub_state::Category::Asr);
    }

    pub(in crate::desktop) fn choose_speech_input(
        &mut self,
        epoch: u64,
        picker: InputPicker,
        model: Option<&neuromita::settings::SpeechModelReference>,
        id: &str,
    ) {
        if !self.speech_input_picker_enabled(epoch, picker) {
            return;
        }
        let Some(settings) = self.settings.as_ref() else {
            return;
        };
        if !picker.admits_model(model, settings.values.speech.asr_model.as_ref()) {
            return;
        }
        let Some(choice) = self.speech.plan_input_choice(
            picker,
            id,
            &settings.values.speech.asr,
            self.asr_streaming_support(),
        ) else {
            return;
        };
        let edit = match choice {
            InputChoice::Device { backend, id } => Edit::AsrDevice(backend, id),
            InputChoice::Backend(id) => Edit::AsrBackend(id),
            InputChoice::Mode(id) => Edit::InputMode(id),
            InputChoice::Recognition(mode) => Edit::RecognitionMode(mode),
            InputChoice::Language(id) => Edit::AsrLanguage(id),
        };
        self.edit_settings(edit);
    }

    pub(in crate::desktop) fn asr_number_enabled(&self, n: Number) -> bool {
        self.standard_editable()
            && self.settings.as_ref().is_some_and(|snapshot| {
                SpeechFeature::number_enabled(
                    n,
                    &snapshot.values.speech.asr,
                    n != Number::Delay && self.asr_model_ready(&snapshot.values),
                )
            })
    }

    pub(in crate::desktop) fn asr_apply_enabled(&self) -> bool {
        self.standard_editable()
            && self
                .settings
                .as_ref()
                .is_some_and(|snapshot| self.asr_model_ready(&snapshot.values))
    }

    fn asr_settings_scope(&self, epoch: u64) -> bool {
        self.mount().settings() == Some(Tab::Section(SettingsArea::Asr))
            && self.navigation_epoch() == epoch
    }

    pub(in crate::desktop) fn toggle_asr_at(
        &mut self,
        epoch: u64,
        field: SettingToggle,
        expected: bool,
    ) {
        if !self.asr_settings_scope(epoch) || self.settings_locked() {
            return;
        }
        let Some(settings) = self.settings.as_ref() else {
            return;
        };
        if field.value(&settings.values.speech.asr) != expected
            || (field == SettingToggle::Enabled
                && !expected
                && !self.asr_model_ready(&settings.values))
        {
            return;
        }
        let edit = match field {
            SettingToggle::Enabled => Edit::AsrEnabled(!expected),
            SettingToggle::InstantSend => Edit::InstantSend(!expected),
            SettingToggle::DelayedSend => Edit::DelayedSend(!expected),
            SettingToggle::MergeChat => Edit::MergeChat(!expected),
            SettingToggle::PauseSpeaking => Edit::PauseSpeaking(!expected),
            SettingToggle::ConfirmStreamedText => Edit::ConfirmStreamedText(!expected),
        };
        self.edit_settings(edit);
    }

    pub(in crate::desktop) fn refresh_speech_inventory_at(&mut self, epoch: u64) {
        if self.asr_settings_scope(epoch) && !self.preview && !self.settings_locked() {
            self.dispatch(Command::RefreshSpeechInventory);
        }
    }

    pub(in crate::desktop) fn restart_asr_at(&mut self, epoch: u64) {
        if !self.asr_settings_scope(epoch) || self.preview || self.settings_locked() {
            return;
        }
        if self.settings.as_ref().is_some_and(|settings| {
            settings.values.speech.asr.enabled && self.asr_model_ready(&settings.values)
        }) && self.engine_ui.service(AiService::Asr).phase != RuntimePhase::Starting
        {
            self.dispatch(Command::RestartAsrWorker);
        }
    }

    pub(in crate::desktop) fn microphone_test_at(
        &mut self,
        epoch: u64,
        expected_running: bool,
        backend: &str,
        device: &str,
    ) {
        if !self.asr_settings_scope(epoch)
            || self.preview
            || self.speech.monitor().status.running != expected_running
        {
            return;
        }
        let Some(settings) = self.settings.as_ref() else {
            return;
        };
        let preferences = &settings.values.speech.asr;
        let status = &self.speech.monitor().status;
        if preferences.audio_backend != backend
            || preferences.device_id != device
            || (expected_running && !status.device.is_empty() && status.device != device)
        {
            return;
        }
        if !expected_running
            && (self.settings_locked()
                || !self
                    .speech
                    .devices()
                    .iter()
                    .any(|d| d.backend == backend && d.id == device))
        {
            return;
        }
        self.dispatch(Command::MicrophoneTest(
            !expected_running,
            backend.into(),
            device.into(),
        ));
    }

    pub(in crate::desktop) fn asr_number_edit(
        &mut self,
        epoch: u64,
        n: Number,
    ) -> Option<&mut rune::TextEdit> {
        (self.asr_settings_scope(epoch) && self.asr_number_enabled(n))
            .then(|| self.speech.number_mut(n))
    }

    pub(in crate::desktop) fn commit_asr_number_at(&mut self, epoch: u64, n: Number, step: i32) {
        if !self.asr_settings_scope(epoch) || !self.asr_number_enabled(n) {
            return;
        }
        let Some(settings) = self.settings.as_ref() else {
            return;
        };
        let commit = self
            .speech
            .plan_number(&settings.values.speech.asr, n, step);
        self.finish_asr_number(commit);
    }

    pub(in crate::desktop) fn apply_asr_numbers_at(&mut self, epoch: u64) {
        if !self.asr_settings_scope(epoch) || !self.asr_apply_enabled() {
            return;
        }
        let commit = self.speech.plan_numbers();
        self.finish_asr_number(commit);
    }

    fn finish_asr_number(&mut self, commit: NumberCommit) {
        match commit {
            NumberCommit::Unchanged => {}
            NumberCommit::Invalid => {
                self.error = Some(self.t(crate::desktop::strings::ref_asr_invalid_number()))
            }
            NumberCommit::Write(values) => self.edit_settings(Edit::AsrNumbers(values)),
        }
    }
}
