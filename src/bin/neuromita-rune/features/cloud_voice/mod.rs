//! Cloud voice presentation owner. No transport, window or renderer dependency.
use neuromita::{
    character::CharacterId,
    remote_voice::{
        MODEL_IDS, RemoteVoiceConfig, RemoteVoiceConfiguration, RemoteVoicePreset,
        RemoteVoiceReadiness,
    },
};
use rune::{SecretInput, TextEdit};
use uuid::Uuid;
pub mod portraits;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CloudScope {
    epoch: u64,
    revision: u64,
}

#[derive(Clone, Copy)]
pub enum TextField {
    Name,
    VoiceId,
    Sample,
}

#[derive(Clone, Copy)]
pub struct ProfileRead<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub model: &'a str,
    pub speed_percent: u16,
}

pub enum Intent {
    Add,
    Delete,
    Select(String),
    Save,
    Preview(String),
    Cancel,
}

pub enum Request {
    Add,
    Delete,
    SelectWithSave(String, RemoteVoicePreset),
    Save(RemoteVoicePreset),
    Preview(String, Option<CharacterId>, RemoteVoicePreset),
    Cancel,
}

/// One editor owns the observed revision, draft, pending command and provider operation status.
/// A watch notification cannot settle a command. Only its matching receipt can.
pub struct CloudVoiceEditor {
    epoch: u64,
    revision: Option<u64>,
    remote: Option<RemoteVoiceConfig>,
    preset: Option<RemoteVoicePreset>,
    name: TextEdit,
    api_key: SecretInput,
    voice_id: TextEdit,
    busy: bool,
    pending: Option<Uuid>,
    status: String,
    command_error: Option<String>,
    character: Option<CharacterId>,
    sample: TextEdit,
}
impl Default for CloudVoiceEditor {
    fn default() -> Self {
        Self {
            epoch: 0,
            revision: None,
            remote: None,
            preset: None,
            name: TextEdit::new(""),
            api_key: SecretInput::empty(),
            voice_id: TextEdit::new(""),
            busy: false,
            pending: None,
            status: String::new(),
            command_error: None,
            character: Some(CharacterId::Crazy),
            sample: TextEdit::new(""),
        }
    }
}

impl CloudVoiceEditor {
    fn advance(&mut self) {
        self.epoch = self
            .epoch
            .checked_add(1)
            .expect("cloud voice editor epoch exhausted");
    }

    pub fn scope(&self) -> Option<CloudScope> {
        Some(CloudScope {
            epoch: self.epoch,
            revision: self.revision?,
        })
    }
    pub fn active(&self, scope: CloudScope) -> bool {
        self.scope() == Some(scope) && !self.pending()
    }
    pub fn editable(&self, scope: CloudScope) -> bool {
        self.active(scope) && !self.busy && self.preset.is_some()
    }
    pub fn busy(&self) -> bool {
        self.busy
    }
    pub fn pending(&self) -> bool {
        self.pending.is_some()
    }
    #[cfg(test)]
    pub fn revision(&self) -> Option<u64> {
        self.revision
    }
    pub fn status(&self) -> &str {
        self.command_error.as_deref().unwrap_or(&self.status)
    }
    pub fn character(&self) -> Option<CharacterId> {
        self.character
    }
    pub fn draft(&self) -> Option<&RemoteVoicePreset> {
        self.preset.as_ref()
    }
    pub fn profile_read(&self) -> Option<ProfileRead<'_>> {
        self.preset.as_ref().map(|p| ProfileRead {
            id: &p.id,
            name: &p.name,
            model: &p.model,
            speed_percent: p.speed_percent,
        })
    }
    pub fn profiles(&self) -> impl Iterator<Item = (&str, &str)> {
        self.remote.iter().flat_map(|config| {
            config
                .presets
                .iter()
                .map(|preset| (preset.id.as_str(), preset.name.as_str()))
        })
    }
    pub fn text(&self, field: TextField) -> &TextEdit {
        match field {
            TextField::Name => &self.name,
            TextField::VoiceId => &self.voice_id,
            TextField::Sample => &self.sample,
        }
    }
    pub fn key(&self) -> &SecretInput {
        &self.api_key
    }
    pub fn text_at(&mut self, scope: CloudScope, field: TextField) -> Option<&mut TextEdit> {
        if !self.editable(scope) {
            return None;
        }
        Some(match field {
            TextField::Name => &mut self.name,
            TextField::VoiceId => &mut self.voice_id,
            TextField::Sample => &mut self.sample,
        })
    }
    pub fn key_at(&mut self, scope: CloudScope) -> Option<&mut SecretInput> {
        self.editable(scope).then_some(&mut self.api_key)
    }
    pub fn select_at(&mut self, scope: CloudScope, character: Option<CharacterId>) -> bool {
        if !self.editable(scope) {
            return false;
        }
        self.select_character(character);
        true
    }
    pub fn model_at(&mut self, scope: CloudScope, id: &str) -> bool {
        if !self.editable(scope) || !MODEL_IDS.contains(&id) {
            return false;
        }
        self.preset.as_mut().expect("editable draft").model = id.into();
        true
    }
    pub fn speed_at(&mut self, scope: CloudScope, expected: u16, delta: i32) -> bool {
        if !self.editable(scope) {
            return false;
        }
        let preset = self.preset.as_mut().expect("editable draft");
        if preset.speed_percent != expected {
            return false;
        }
        preset.speed_percent = (i32::from(expected) + delta).clamp(50, 200) as u16;
        true
    }
    pub fn retire_surface(&mut self) {
        self.advance();
        self.api_key.set_revealed(false);
    }
    pub fn interrupted(&mut self, error: &str) {
        if self.pending.take().is_some() || self.busy {
            self.command_error = Some(error.into());
        }
        self.busy = false;
        self.revision = None;
        self.status.clear();
        self.retire_surface();
    }
    #[cfg(test)]
    pub fn pending_ticket(&self) -> Option<Uuid> {
        self.pending
    }
    pub fn readiness(&self, character: Option<CharacterId>) -> Option<RemoteVoiceReadiness> {
        self.revision?;
        Some(self.remote.as_ref()?.readiness(character))
    }
    #[cfg(test)]
    pub fn remote_fixture(&self) -> Option<&RemoteVoiceConfig> {
        self.remote.as_ref()
    }

    pub fn admitted(&mut self, scope: CloudScope, ticket: Uuid) -> bool {
        if !self.active(scope) {
            return false;
        }
        self.pending = Some(ticket);
        self.command_error = None;
        self.advance();
        true
    }
    pub fn finish(&mut self, ticket: Uuid, result: Result<(), String>) -> bool {
        if self.pending != Some(ticket) {
            return false;
        }
        self.pending = None;
        self.command_error = result.err();
        self.advance();
        true
    }
    pub fn observe(&mut self, snapshot: RemoteVoiceConfiguration, status: &str) -> bool {
        if self
            .revision
            .is_some_and(|revision| revision >= snapshot.revision)
        {
            return false;
        }
        if self.revision.is_none() {
            self.remote = None;
            self.command_error = None;
        }
        self.revision = Some(snapshot.revision);
        self.busy = snapshot.busy;
        self.status = status.into();
        self.observe_config(snapshot.config);
        self.advance();
        true
    }
    fn observe_config(&mut self, config: RemoteVoiceConfig) {
        let previous = self.remote.take();
        let previous = previous.as_ref().and_then(|c| c.active().ok());
        if let Ok(p) = config.active() {
            if previous != Some(p) || self.preset.is_none() {
                // Match existing editor semantics for changed authoritative active preset. An unchanged
                // active preset (including status-only observations) preserves unsaved fields.
                self.name.replace_text(&p.name);
                self.api_key.replace_str(&p.api_key);
                self.preset = Some(RemoteVoicePreset {
                    id: p.id.clone(),
                    name: p.name.clone(),
                    template_id: p.template_id.clone(),
                    api_key: String::new(),
                    model: p.model.clone(),
                    speed_percent: p.speed_percent,
                    default_voice_id: p.default_voice_id.clone(),
                    character_voice_ids: p.character_voice_ids.clone(),
                });
                self.api_key.set_revealed(false);
                self.load_voice_id();
            }
        } else {
            self.preset = None;
            self.name.replace_text("");
            self.api_key.clear_and_hide();
            self.voice_id.replace_text("");
        }
        self.remote = Some(config);
    }
    fn load_voice_id(&mut self) {
        let value = self
            .preset
            .as_ref()
            .map(|p| match self.character {
                Some(c) => p.character_voice_ids.get(&c).cloned().unwrap_or_default(),
                None => p.default_voice_id.clone(),
            })
            .unwrap_or_default();
        self.voice_id.replace_text(value);
    }
    fn store_voice_id(&mut self) {
        let value = self.voice_id.text.clone();
        if let Some(p) = &mut self.preset {
            if let Some(c) = self.character {
                if value.is_empty() {
                    p.character_voice_ids.remove(&c);
                } else {
                    p.character_voice_ids.insert(c, value);
                }
            } else {
                p.default_voice_id = value;
            }
        }
    }
    fn select_character(&mut self, c: Option<CharacterId>) {
        if self.character == c {
            return;
        }
        self.advance();
        self.store_voice_id();
        self.character = c;
        self.load_voice_id();
    }
    fn current_preset(&mut self) -> Option<RemoteVoicePreset> {
        self.store_voice_id();
        let p = self.preset.as_mut()?;
        p.name = self.name.text.clone();
        let mut command = p.clone();
        command.api_key = self.api_key.expose_secret(str::to_owned);
        Some(command)
    }
    pub fn plan(&mut self, scope: CloudScope, intent: Intent) -> Option<(u64, Request)> {
        if !self.active(scope) {
            return None;
        }
        let revision = scope.revision;
        if matches!(intent, Intent::Cancel) {
            return self.busy.then_some((revision, Request::Cancel));
        }
        let config = self.remote.as_ref().filter(|_| !self.busy)?;
        let active = config.active().ok()?;
        let request = match intent {
            Intent::Add if config.presets.len() < 32 => Request::Add,
            Intent::Delete if config.presets.len() > 1 => Request::Delete,
            Intent::Select(id) if id != active.id && config.presets.iter().any(|p| p.id == id) => {
                Request::SelectWithSave(id, self.current_preset()?)
            }
            Intent::Save => Request::Save(self.current_preset()?),
            Intent::Preview(fallback) => {
                let text = if self.sample.text.is_empty() {
                    fallback
                } else {
                    self.sample.text.clone()
                };
                Request::Preview(text, self.character, self.current_preset()?)
            }
            _ => return None,
        };
        Some((revision, request))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_voice_status_ignores_drafts_and_expires_on_disconnect() {
        let mut editor = CloudVoiceEditor::default();
        let character = Some(CharacterId::Kind);
        assert_eq!(editor.readiness(character), None);
        let mut config = RemoteVoiceConfig::default();
        config.presets[0].api_key = "fixture".into();
        config.presets[0]
            .character_voice_ids
            .insert(CharacterId::Kind, "a".repeat(32));
        editor.observe(
            RemoteVoiceConfiguration {
                revision: 1,
                config,
                phase: "idle".into(),
                busy: false,
            },
            "",
        );
        editor.api_key.replace_str("");
        assert_eq!(
            editor.readiness(character),
            Some(RemoteVoiceReadiness::Configured)
        );
        assert_eq!(
            editor.readiness(None),
            Some(RemoteVoiceReadiness::MissingVoice)
        );
        editor.interrupted("shutdown");
        assert_eq!(editor.readiness(character), None);
    }

    #[test]
    fn secret_voice_draft_only_materializes_key_for_presenter_command() {
        let mut ui = CloudVoiceEditor::default();
        let mut config = RemoteVoiceConfig::default();
        config.presets[0].api_key = "fixture-cloud-key".into();
        ui.observe_config(config.clone());
        assert!(ui.preset.as_ref().unwrap().api_key.is_empty());
        assert!(
            ui.api_key
                .expose_secret(|value| value == "fixture-cloud-key")
        );
        ui.api_key.replace_str("fixture-cloud-edit");
        let command = ui.current_preset().unwrap();
        assert_eq!(command.api_key, "fixture-cloud-edit");
        assert!(ui.preset.as_ref().unwrap().api_key.is_empty());
        ui.observe_config(config.clone());
        assert!(
            ui.api_key
                .expose_secret(|value| value == "fixture-cloud-edit")
        );
        config.presets[0].api_key = "fixture-cloud-external".into();
        ui.api_key.set_revealed(true);
        ui.observe_config(config);
        assert!(
            ui.api_key
                .expose_secret(|value| value == "fixture-cloud-external")
        );
        assert!(!ui.api_key.is_revealed());
    }
    #[test]
    fn stale_character_and_reconnect_callbacks_never_reenter_same_revision() {
        let mut editor = CloudVoiceEditor::default();
        let snapshot = || RemoteVoiceConfiguration {
            revision: 3,
            config: RemoteVoiceConfig::default(),
            phase: "idle".into(),
            busy: false,
        };
        editor.observe(snapshot(), "");
        let original = editor.scope().unwrap();
        editor
            .text_at(original, TextField::VoiceId)
            .unwrap()
            .replace_text("fixture-first");
        assert!(editor.select_at(original, None));
        let other = editor.scope().unwrap();
        assert!(editor.select_at(other, Some(CharacterId::Crazy)));
        assert_eq!(editor.text(TextField::VoiceId).text, "fixture-first");
        assert!(editor.text_at(original, TextField::VoiceId).is_none());
        assert!(editor.plan(original, Intent::Save).is_none());
        let before = editor.scope().unwrap();
        editor.interrupted("shutdown");
        assert!(editor.scope().is_none());
        editor.observe(snapshot(), "");
        assert!(editor.text_at(before, TextField::Name).is_none());
        let current = editor.scope().unwrap();
        editor.retire_surface();
        assert!(editor.key_at(current).is_none());
    }

    #[test]
    fn watch_and_receipt_have_distinct_ownership_and_failed_admission_retires_nothing() {
        let mut editor = CloudVoiceEditor::default();
        let config = RemoteVoiceConfig::default();
        let snapshot = |revision, busy| RemoteVoiceConfiguration {
            revision,
            config: config.clone(),
            phase: "idle".into(),
            busy,
        };
        editor.observe(snapshot(5, false), "");
        let first = editor.scope().unwrap();
        let ticket = Uuid::new_v4();
        assert!(matches!(
            editor.plan(first, Intent::Add),
            Some((5, Request::Add))
        ));
        assert!(!editor.pending());
        assert_eq!(editor.scope(), Some(first));
        assert!(editor.admitted(first, ticket));
        assert!(!editor.admitted(first, Uuid::new_v4()));
        editor.observe(snapshot(6, false), "saved");
        assert_eq!(editor.pending_ticket(), Some(ticket));
        assert!(!editor.finish(Uuid::new_v4(), Ok(())));
        assert!(!editor.observe(snapshot(5, false), "stale"));
        editor.retire_surface();
        assert!(editor.finish(ticket, Err("rejected".into())));
        assert!(!editor.finish(ticket, Ok(())));
        assert_eq!(editor.status(), "rejected");
        assert!(editor.plan(first, Intent::Add).is_none());
        editor.observe(snapshot(7, true), "previewing");
        let busy = editor.scope().unwrap();
        assert!(editor.plan(busy, Intent::Save).is_none());
        assert!(matches!(
            editor.plan(busy, Intent::Cancel),
            Some((7, Request::Cancel))
        ));
    }
}
