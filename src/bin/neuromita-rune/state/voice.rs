use super::State;
use crate::desktop::{
    components::scoped_combobox::ScopedComboboxState,
    features::local_voice::{Toggle, VoiceEpoch},
    model_catalog::Choice,
    settings_kit as sk,
    settings_state::{Edit, Tab},
};
use crate::desktop_common::contracts::Command;
use neuromita::{
    ai_runtime::{AiService, runtime_status::RuntimePhase, voice_set::VoiceSetReference},
    settings::{AppSettings, SettingsArea, TtsBackend},
};

impl State {
    pub(in crate::desktop) fn voice_surface_scope(&self) -> Option<VoiceEpoch> {
        (self.settings_observe(&[SettingsArea::Voice])
            && self.settings.is_some()
            && !self.onboarding.requires_consent
            && !self.onboarding.requires_guide)
            .then(|| self.voice_controls.epoch())
    }

    pub(in crate::desktop) fn voice_scope(&self) -> Option<VoiceEpoch> {
        self.voice_surface_scope()
            .filter(|_| !self.settings_locked())
    }

    pub(in crate::desktop) fn retire_voice_surface(&mut self) {
        self.voice_controls.reset();
        self.voice_settings.retire();
    }

    pub(in crate::desktop) fn invalidate_voice_controls(&mut self) {
        self.voice_controls.retire();
        self.voice_settings.retire();
    }

    pub(in crate::desktop) fn observe_voice_controls(&mut self, next: &AppSettings) {
        if self
            .voice_controls
            .observe(self.settings.as_ref().map(|s| &s.values), next)
        {
            self.voice_settings.retire();
        }
    }

    pub(in crate::desktop) fn voice_volume_draft(&self) -> Option<u8> {
        self.voice_controls.volume_draft()
    }
    pub(in crate::desktop) fn clear_voice_volume(&mut self) {
        self.voice_controls.clear_volume();
    }

    pub(in crate::desktop) fn toggle_voice_at(
        &mut self,
        scope: Option<VoiceEpoch>,
        field: Toggle,
        expected: bool,
    ) {
        let Some(epoch) = scope.filter(|_| self.voice_scope() == scope) else {
            return;
        };
        let Some(settings) = self.settings.as_ref() else {
            return;
        };
        let Some(value) = self
            .voice_controls
            .plan_toggle(epoch, &settings.values, field, expected)
        else {
            return;
        };
        self.edit_settings(match field {
            Toggle::Enabled => Edit::TtsEnabled(value),
            Toggle::Preload => Edit::Preload(value),
            Toggle::LazyInit => Edit::LazyInit(value),
            Toggle::Launcher => Edit::VoiceInChat(value),
        });
    }

    pub(in crate::desktop) fn choose_voice_backend_at(
        &mut self,
        scope: Option<VoiceEpoch>,
        backend: TtsBackend,
    ) {
        let Some(epoch) = scope.filter(|_| self.voice_scope() == scope) else {
            return;
        };
        let Some(settings) = self.settings.as_ref() else {
            return;
        };
        if let Some(backend) = self
            .voice_controls
            .plan_backend(epoch, &settings.values, backend)
        {
            self.edit_settings(Edit::Backend(backend));
        }
    }

    pub(in crate::desktop) fn change_voice_volume_at(
        &mut self,
        scope: Option<VoiceEpoch>,
        value: f32,
        done: bool,
    ) {
        let Some(epoch) = scope.filter(|_| self.voice_scope() == scope) else {
            return;
        };
        let Some(settings) = self.settings.as_ref() else {
            return;
        };
        if let Some(value) = self
            .voice_controls
            .volume(epoch, &settings.values, value, done)
        {
            self.edit_settings(Edit::Volume(value));
        }
    }

    pub(in crate::desktop) fn voice_set_choices(&self) -> Vec<Choice<VoiceSetReference>> {
        let mut choices = self.model_catalog().voice_choices();
        if self.preview && choices.is_empty() {
            if let Some(reference) = self
                .settings
                .as_ref()
                .and_then(|s| s.values.speech.voice_set.as_ref())
            {
                choices.push(Choice {
                    key: format!("{}@{}", reference.id, reference.revision),
                    title: "Ru VoiceSet, ru, 1.0.0".into(),
                    reference: reference.clone(),
                });
            }
        }
        choices
    }

    pub(in crate::desktop) fn voice_set_picker(&self) -> &ScopedComboboxState {
        self.voice_settings.picker()
    }

    pub(in crate::desktop) fn voice_set_picker_enabled(&self, scope: Option<VoiceEpoch>) -> bool {
        self.local_voice_scope(scope)
            && self.settings_ui.pending_voice_set().is_none()
            && !sk::voice_choices_loading(self)
            && (self.model_catalog().has_voice_choices()
                || (self.preview
                    && self
                        .settings
                        .as_ref()
                        .is_some_and(|s| s.values.speech.voice_set.is_some())))
    }

    fn local_voice_scope(&self, scope: Option<VoiceEpoch>) -> bool {
        scope.is_some()
            && self.voice_scope() == scope
            && self
                .settings
                .as_ref()
                .is_some_and(|s| s.values.speech.tts.backend == TtsBackend::Local)
    }

    pub(in crate::desktop) fn reconcile_voice_picker_scope(&mut self) {
        if self.settings_observe(&[SettingsArea::Voice])
            && !self.voice_set_picker_enabled(self.voice_scope())
        {
            self.voice_settings.retire();
        }
    }

    pub(in crate::desktop) fn voice_set_picker_at(
        &mut self,
        scope: Option<VoiceEpoch>,
    ) -> Option<&mut ScopedComboboxState> {
        self.voice_set_picker_enabled(scope)
            .then(|| self.voice_settings.picker_mut())
    }

    pub(in crate::desktop) fn choose_voice_set_at(&mut self, scope: Option<VoiceEpoch>, key: &str) {
        if !self.voice_set_picker_enabled(scope) {
            return;
        }
        if let Some(choice) = self.voice_set_choices().into_iter().find(|c| c.key == key) {
            self.edit_settings(Edit::VoiceSet(choice.reference));
        }
    }

    pub(in crate::desktop) fn local_tts_status(&self) -> (bool, bool, bool) {
        let phase = self.engine_ui.service(AiService::Tts);
        let selected = self
            .settings
            .as_ref()
            .and_then(|s| s.values.speech.model_for(AiService::Tts));
        let available = selected
            .as_ref()
            .is_some_and(|m| self.model_catalog().speech_available(AiService::Tts, m));
        let ready = phase.phase == RuntimePhase::ModelReady
            && phase
                .active_model
                .as_ref()
                .zip(selected.as_ref())
                .is_some_and(|(active, selected)| {
                    active.plugin_id == selected.model_id
                        && active.asset_revision.as_deref() == selected.source_key()
                });
        (available, ready, phase.phase == RuntimePhase::Starting)
    }

    pub(in crate::desktop) fn local_tts_start_enabled(
        &self,
        scope: Option<VoiceEpoch>,
        expected_ready: bool,
    ) -> bool {
        if !self.local_voice_scope(scope)
            || !self.engine_live()
            || self
                .settings_ui
                .pending_speech_model(AiService::Tts)
                .is_some()
            || self.settings_ui.pending_voice_set().is_some()
            || !self
                .settings
                .as_ref()
                .is_some_and(|s| s.values.speech.tts.enabled)
        {
            return false;
        }
        let (available, ready, starting) = self.local_tts_status();
        available && ready == expected_ready && !starting
    }

    pub(in crate::desktop) fn start_local_tts_at(
        &mut self,
        scope: Option<VoiceEpoch>,
        expected_ready: bool,
    ) {
        if self.local_tts_start_enabled(scope, expected_ready)
            && self.dispatch(Command::StartLocalTts)
        {
            self.retire_voice_surface();
        }
    }

    pub(in crate::desktop) fn open_voice_engine_at(&mut self, scope: Option<VoiceEpoch>) {
        if scope.is_some()
            && self.voice_surface_scope() == scope
            && self
                .settings
                .as_ref()
                .is_some_and(|s| s.values.speech.tts.backend == TtsBackend::Local)
        {
            self.select_settings_tab(Tab::Section(SettingsArea::AiEngine));
        }
    }
}
