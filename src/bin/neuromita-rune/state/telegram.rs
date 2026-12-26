//! Maps scoped Telegram UI intentions onto existing application commands.
use super::State;
use crate::desktop::{
    features::telegram::{AuthIntent, Field, SettingsIntent, TelegramEpoch, TelegramFeature},
    settings_state::Edit,
};
use crate::desktop_common::contracts::{Command, TelegramCommand};
use neuromita::settings::{SettingsArea, TtsBackend, TtsPreferences};

impl State {
    pub(in crate::desktop) fn telegram(&self) -> &TelegramFeature {
        &self.telegram_ui
    }

    pub(in crate::desktop) fn observe_telegram_settings(&mut self, preferences: &TtsPreferences) {
        self.telegram_ui.observe(preferences);
    }

    pub(in crate::desktop) fn telegram_scope(&self) -> Option<TelegramEpoch> {
        (self.settings_observe(&[SettingsArea::Voice])
            && !self.settings_locked()
            && !self.onboarding.requires_consent
            && !self.onboarding.requires_guide
            && self
                .settings
                .as_ref()
                .is_some_and(|s| s.values.speech.tts.backend == TtsBackend::Telegram))
        .then(|| self.telegram_ui.epoch())
    }

    pub(in crate::desktop) fn telegram_text_at(
        &mut self,
        scope: Option<TelegramEpoch>,
        field: Field,
    ) -> Option<&mut rune::TextEdit> {
        let epoch = scope.filter(|_| self.telegram_scope() == scope)?;
        self.telegram_ui.edit_text(epoch, field)
    }

    pub(in crate::desktop) fn telegram_secret_at(
        &mut self,
        scope: Option<TelegramEpoch>,
        field: Field,
    ) -> Option<&mut rune::SecretInput> {
        let epoch = scope.filter(|_| self.telegram_scope() == scope)?;
        if matches!(field, Field::Code | Field::Password) && !self.engine_live() {
            return None;
        }
        self.telegram_ui.edit_secret(epoch, field)
    }

    pub(in crate::desktop) fn commit_telegram(
        &mut self,
        scope: Option<TelegramEpoch>,
        field: Field,
    ) {
        let Some(epoch) = scope.filter(|_| self.telegram_scope() == scope) else {
            return;
        };
        let edit = match self.telegram_ui.settings_intent(epoch, field) {
            Ok(Some(SettingsIntent::Service(value))) => Edit::TelegramService(value),
            Ok(Some(SettingsIntent::Wait(value))) => Edit::TelegramWait(value),
            Ok(Some(SettingsIntent::Interval(value))) => Edit::TelegramInterval(value),
            Ok(None) => return,
            Err(()) => {
                self.error = Some(self.t(crate::desktop::strings::ref_voice_invalid_number()));
                return;
            }
        };
        self.edit_settings(edit);
    }

    pub(in crate::desktop) fn telegram_toggle_auto(
        &mut self,
        scope: Option<TelegramEpoch>,
        expected: bool,
    ) {
        if scope.is_some()
            && self.telegram_scope() == scope
            && self
                .settings
                .as_ref()
                .is_some_and(|s| s.values.speech.tts.telegram_auto_connect == expected)
        {
            self.edit_settings(Edit::TelegramAuto(!expected));
        }
    }

    pub(in crate::desktop) fn telegram_connect(&mut self, scope: Option<TelegramEpoch>) {
        if !self.engine_live() {
            return;
        }
        let Some(epoch) = scope.filter(|_| self.telegram_scope() == scope) else {
            return;
        };
        let Some(intent) = self.telegram_ui.connect_intent(epoch) else {
            return;
        };
        if self.dispatch(Command::Telegram(TelegramCommand::Connect {
            api_id: intent.api_id,
            api_hash: intent.api_hash,
            phone: intent.phone,
        })) {
            self.telegram_ui.connection_admitted(epoch);
        }
    }

    pub(in crate::desktop) fn telegram_disconnect(&mut self, scope: Option<TelegramEpoch>) {
        if !self.engine_live() || self.telegram_ui.phase() == 0 {
            return;
        }
        let Some(epoch) = scope.filter(|_| self.telegram_scope() == scope) else {
            return;
        };
        if self.dispatch(Command::Telegram(TelegramCommand::Disconnect)) {
            self.telegram_ui.connection_admitted(epoch);
        }
    }

    pub(in crate::desktop) fn telegram_auth(&mut self, scope: Option<TelegramEpoch>, field: Field) {
        if !self.engine_live() {
            return;
        }
        let Some(epoch) = scope.filter(|_| self.telegram_scope() == scope) else {
            return;
        };
        let Some(intent) = self.telegram_ui.auth_intent(epoch, field) else {
            return;
        };
        let command = match intent {
            AuthIntent::Code(value) => TelegramCommand::Code(value),
            AuthIntent::Password(value) => TelegramCommand::Password(value),
        };
        if self.dispatch(Command::Telegram(command)) {
            self.telegram_ui.auth_admitted(epoch, field);
        }
    }
}
