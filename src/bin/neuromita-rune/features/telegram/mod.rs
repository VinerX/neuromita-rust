//! Presentation-only Telegram settings and authentication drafts.
use neuromita::settings::{TtsBackend, TtsPreferences};
use neuromita::telegram_admin::TelegramRuntime;
use rune::{SecretInput, TextEdit};
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Field {
    Service,
    Wait,
    Interval,
    ApiId,
    Hash,
    Phone,
    Code,
    Password,
}
impl Field {
    pub fn secret(self) -> bool {
        matches!(
            self,
            Self::ApiId | Self::Hash | Self::Phone | Self::Code | Self::Password
        )
    }
}

pub struct TelegramFeature {
    hide_private: bool,
    edits: BTreeMap<Field, TextEdit>,
    secrets: BTreeMap<Field, SecretInput>,
    phase: i32,
    runtime: TelegramRuntime,
    epoch: u64,
    status: String,
    observed: Option<(String, u16, u16, TtsBackend, bool)>,
}
impl Default for TelegramFeature {
    fn default() -> Self {
        let fields = [
            Field::Service,
            Field::Wait,
            Field::Interval,
            Field::ApiId,
            Field::Hash,
            Field::Phone,
            Field::Code,
            Field::Password,
        ];
        Self {
            edits: fields
                .into_iter()
                .filter(|f| !f.secret())
                .map(|f| (f, TextEdit::new("")))
                .collect(),
            secrets: fields
                .into_iter()
                .filter(|f| f.secret())
                .map(|f| {
                    let mut input = SecretInput::empty();
                    input.set_revealed(f == Field::Code);
                    (f, input)
                })
                .collect(),
            hide_private: true,
            phase: 0,
            runtime: TelegramRuntime::Unchecked,
            epoch: 0,
            status: String::new(),
            observed: None,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TelegramEpoch(u64);

pub enum SettingsIntent {
    Service(String),
    Wait(u16),
    Interval(u16),
}

pub struct ConnectIntent {
    pub api_id: String,
    pub api_hash: String,
    pub phone: String,
}

pub enum AuthIntent {
    Code(String),
    Password(String),
}

impl TelegramFeature {
    fn advance(&mut self) {
        self.epoch = self
            .epoch
            .checked_add(1)
            .expect("telegram editor epoch exhausted");
    }

    pub fn epoch(&self) -> TelegramEpoch {
        TelegramEpoch(self.epoch)
    }
    pub fn phase(&self) -> i32 {
        self.phase
    }
    pub fn status(&self) -> &str {
        &self.status
    }
    pub fn matches(&self, epoch: TelegramEpoch) -> bool {
        self.epoch() == epoch
    }

    pub fn edit_text(&mut self, epoch: TelegramEpoch, field: Field) -> Option<&mut TextEdit> {
        if !self.matches(epoch) {
            return None;
        }
        self.edits.get_mut(&field)
    }

    pub fn edit_secret(&mut self, epoch: TelegramEpoch, field: Field) -> Option<&mut SecretInput> {
        if !self.matches(epoch) || !self.field_available(field) {
            return None;
        }
        self.secrets.get_mut(&field)
    }

    fn field_available(&self, field: Field) -> bool {
        match field {
            Field::Code => self.phase == 1,
            Field::Password => self.phase == 2,
            _ => true,
        }
    }

    pub fn settings_intent(
        &self,
        epoch: TelegramEpoch,
        field: Field,
    ) -> Result<Option<SettingsIntent>, ()> {
        if !self.matches(epoch) {
            return Ok(None);
        }
        let Some(edit) = self.edits.get(&field) else {
            return Ok(None);
        };
        let value = &edit.text;
        Ok(Some(match field {
            Field::Service => SettingsIntent::Service(value.clone()),
            Field::Wait => SettingsIntent::Wait(value.parse().map_err(|_| ())?),
            Field::Interval => SettingsIntent::Interval(value.parse().map_err(|_| ())?),
            _ => return Ok(None),
        }))
    }

    pub fn connect_intent(&self, epoch: TelegramEpoch) -> Option<ConnectIntent> {
        self.matches(epoch).then(|| ConnectIntent {
            api_id: self.secret(Field::ApiId).expose_secret(str::to_owned),
            api_hash: self.secret(Field::Hash).expose_secret(str::to_owned),
            phone: self.secret(Field::Phone).expose_secret(str::to_owned),
        })
    }

    pub fn auth_intent(&self, epoch: TelegramEpoch, field: Field) -> Option<AuthIntent> {
        if !self.matches(epoch) || !self.field_available(field) {
            return None;
        }
        match field {
            Field::Code => Some(AuthIntent::Code(
                self.secret(field).expose_secret(str::to_owned),
            )),
            Field::Password => Some(AuthIntent::Password(
                self.secret(field).expose_secret(str::to_owned),
            )),
            _ => None,
        }
    }

    pub fn connection_admitted(&mut self, epoch: TelegramEpoch) {
        if self.matches(epoch) {
            self.advance();
        }
    }

    pub fn auth_admitted(&mut self, epoch: TelegramEpoch, field: Field) {
        if !self.matches(epoch)
            || !matches!(field, Field::Code | Field::Password)
            || !self.field_available(field)
        {
            return;
        }
        self.secret_mut(field).clear_and_hide();
        if field == Field::Code {
            self.secret_mut(field).set_revealed(true);
        }
        self.advance();
    }

    #[cfg(test)]
    pub fn fixture_field_mut(&mut self, field: Field) -> &mut TextEdit {
        self.field_mut(field)
    }

    pub fn field(&self, field: Field) -> &TextEdit {
        &self.edits[&field]
    }
    fn field_mut(&mut self, field: Field) -> &mut TextEdit {
        self.edits.get_mut(&field).expect("fixed field registry")
    }
    pub fn secret(&self, field: Field) -> &SecretInput {
        &self.secrets[&field]
    }
    fn secret_mut(&mut self, field: Field) -> &mut SecretInput {
        self.secrets
            .get_mut(&field)
            .expect("fixed secret field registry")
    }
    fn set(&mut self, field: Field, value: impl Into<String>) {
        if field.secret() {
            self.secret_mut(field).replace(value.into());
        } else {
            self.field_mut(field).replace_text(value);
        }
    }
    pub fn prefill_if_empty(
        &mut self,
        values: neuromita::preset_transfer::python_providers::TelegramCredentials,
    ) -> bool {
        if self.phase != 0
            || self
                .secrets
                .values()
                .any(|field| field.expose_secret(|s| !s.is_empty()))
        {
            return false;
        }
        self.import_credentials(values);
        true
    }

    pub fn import_credentials(
        &mut self,
        values: neuromita::preset_transfer::python_providers::TelegramCredentials,
    ) {
        self.close_secret_fields();
        self.set(Field::ApiId, values.api_id);
        self.set(Field::Hash, values.api_hash);
        self.set(Field::Phone, values.phone);
    }

    pub fn observe_privacy(&mut self, hide_private: bool) {
        if self.hide_private != hide_private {
            self.hide_private = hide_private;
            self.close_secret_fields();
        }
    }

    pub fn close_secret_fields(&mut self) {
        self.advance();
        for (field, secret) in &mut self.secrets {
            let visible = match field {
                Field::Code => true,
                Field::ApiId | Field::Hash | Field::Phone => !self.hide_private,
                _ => false,
            };
            secret.set_revealed(visible);
        }
    }
    pub fn runtime(&self) -> TelegramRuntime {
        self.runtime
    }

    pub fn observe_telegram_auth(
        &mut self,
        phase: i32,
        status: String,
        runtime: TelegramRuntime,
    ) -> bool {
        if self.phase == phase && self.status == status && self.runtime == runtime {
            return false;
        }
        if self.phase != phase {
            self.secret_mut(Field::Code).clear_and_hide();
            self.secret_mut(Field::Code).set_revealed(true);
            self.secret_mut(Field::Password).clear_and_hide();
        }
        self.advance();
        self.phase = phase;
        self.runtime = runtime;
        self.status = status;
        true
    }
    pub fn interrupted(&mut self, error: &str) {
        self.observe_telegram_auth(0, error.to_owned(), TelegramRuntime::Unchecked);
        self.secret_mut(Field::Code).clear_and_hide();
        self.secret_mut(Field::Code).set_revealed(true);
        self.secret_mut(Field::Password).clear_and_hide();
        self.close_secret_fields();
    }
    pub fn observe(&mut self, p: &TtsPreferences) {
        let observed = (
            p.telegram_service.clone(),
            p.telegram_wait_seconds,
            p.telegram_interval_seconds,
            p.backend,
            p.telegram_auto_connect,
        );
        let service_changed = self.observed.as_ref().is_none_or(|old| old.0 != observed.0);
        let wait_changed = self.observed.as_ref().is_none_or(|old| old.1 != observed.1);
        let interval_changed = self.observed.as_ref().is_none_or(|old| old.2 != observed.2);
        if service_changed {
            self.set(Field::Service, &observed.0);
        }
        if wait_changed {
            self.set(Field::Wait, observed.1.to_string());
        }
        if interval_changed {
            self.set(Field::Interval, observed.2.to_string());
        }
        if self.observed.as_ref().is_none_or(|old| old.3 != observed.3) {
            self.close_secret_fields();
        } else if self.observed.as_ref() != Some(&observed) {
            self.advance();
        }
        self.observed = Some(observed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn telegram_privacy_applies_to_credentials_only_across_reopen() {
        let mut ui = TelegramFeature::default();
        for field in [Field::ApiId, Field::Hash, Field::Phone] {
            ui.secret_mut(field).replace_str("fixture");
            assert!(!ui.secret(field).is_revealed());
        }
        let epoch = ui.epoch();
        ui.observe_privacy(false);
        assert!(!ui.matches(epoch));
        ui.close_secret_fields();
        for field in [Field::ApiId, Field::Hash, Field::Phone] {
            assert!(ui.secret(field).is_revealed());
        }
        assert!(!ui.secret(Field::Password).is_revealed());
        assert!(ui.secret(Field::Code).is_revealed());
        let epoch = ui.epoch();
        ui.observe_privacy(false);
        assert!(ui.matches(epoch));
        ui.observe_privacy(true);
        for field in [Field::ApiId, Field::Hash, Field::Phone] {
            assert!(!ui.secret(field).is_revealed());
            assert!(!ui.secret(field).is_empty());
        }
    }

    #[test]
    fn secret_voice_draft_visibility_and_auth_phase_lifecycle() {
        let mut ui = TelegramFeature::default();
        assert!(ui.secret(Field::Code).is_revealed());
        assert!(!ui.secret(Field::Password).is_revealed());
        ui.observe_telegram_auth(1, "code required".into(), TelegramRuntime::Ready);
        ui.secret_mut(Field::Code).replace_str("123456");
        ui.observe_telegram_auth(1, "retry".into(), TelegramRuntime::Ready);
        assert!(
            ui.secret(Field::Code)
                .expose_secret(|value| value == "123456")
        );
        ui.observe_telegram_auth(2, "password required".into(), TelegramRuntime::Ready);
        assert!(ui.secret(Field::Code).is_empty());
        ui.secret_mut(Field::Password)
            .replace_str("fixture-password");
        ui.secret_mut(Field::Password).set_revealed(true);
        ui.close_secret_fields();
        assert!(!ui.secret(Field::Password).is_revealed());
        assert!(!ui.secret(Field::Password).is_empty());
        ui.observe_telegram_auth(3, "connected".into(), TelegramRuntime::Ready);
        assert!(ui.secret(Field::Password).is_empty());
    }

    #[test]
    fn authorization_callbacks_cannot_cross_phase_aba_or_reuse_admitted_input() {
        let mut ui = TelegramFeature::default();
        ui.observe_telegram_auth(1, "code".into(), TelegramRuntime::Ready);
        let first = ui.epoch();
        ui.edit_secret(first, Field::Code)
            .unwrap()
            .replace_str("123456");
        ui.observe_telegram_auth(2, "password".into(), TelegramRuntime::Ready);
        ui.observe_telegram_auth(1, "code".into(), TelegramRuntime::Ready);
        assert!(ui.edit_secret(first, Field::Code).is_none());
        assert!(ui.auth_intent(first, Field::Code).is_none());
        let second = ui.epoch();
        assert!(ui.edit_secret(second, Field::Password).is_none());
        ui.edit_secret(second, Field::Code)
            .unwrap()
            .replace_str("654321");
        assert!(
            matches!(ui.auth_intent(second, Field::Code), Some(AuthIntent::Code(s)) if s == "654321")
        );
        ui.auth_admitted(second, Field::Code);
        assert!(ui.secret(Field::Code).is_empty());
        assert!(ui.auth_intent(second, Field::Code).is_none());
        assert!(ui.secret(Field::Code).is_revealed());
    }

    #[test]
    fn backend_and_surface_retirement_preserve_unrelated_drafts() {
        let mut ui = TelegramFeature::default();
        let mut prefs = TtsPreferences::default();
        ui.observe(&prefs);
        let first = ui.epoch();
        ui.edit_text(first, Field::Interval)
            .unwrap()
            .replace_text("21");
        ui.edit_secret(first, Field::Hash)
            .unwrap()
            .replace_str("fixture-secret");
        ui.edit_secret(first, Field::Hash)
            .unwrap()
            .set_revealed(true);
        prefs.telegram_wait_seconds = 42;
        ui.observe(&prefs);
        assert!(ui.edit_text(first, Field::Interval).is_none());
        assert_eq!(ui.field(Field::Interval).text, "21");
        assert_eq!(ui.field(Field::Wait).text, "42");
        let before_backend = ui.epoch();
        prefs.backend = TtsBackend::Api;
        ui.observe(&prefs);
        prefs.backend = TtsBackend::Telegram;
        ui.observe(&prefs);
        assert!(ui.edit_secret(before_backend, Field::Hash).is_none());
        assert!(!ui.secret(Field::Hash).is_revealed());
        assert!(
            ui.secret(Field::Hash)
                .expose_secret(|s| s == "fixture-secret")
        );
        let current = ui.epoch();
        assert!(matches!(
            ui.settings_intent(current, Field::Interval),
            Ok(Some(SettingsIntent::Interval(21)))
        ));
        ui.close_secret_fields();
        assert!(ui.connect_intent(current).is_none());
        let next = ui.epoch();
        ui.edit_text(next, Field::Wait).unwrap().replace_text("bad");
        assert!(ui.settings_intent(next, Field::Wait).is_err());
    }
}
