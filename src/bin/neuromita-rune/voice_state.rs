//! Composition of the cloud voice editor and its Rune surface controls.
use super::features::cloud_voice::{
    ProfileRead,
    portraits::{PortraitRead, PortraitRevision, PortraitViewport},
};
use super::{
    components::scoped_combobox::ScopedComboboxState,
    features::cloud_voice::{CloudScope, CloudVoiceEditor, Intent, Request, TextField},
    state::State,
};
use crate::desktop_common::contracts::{Command, RemoteVoiceAction};
use neuromita::{
    character::CharacterId,
    remote_voice::{RemoteVoiceConfig, RemoteVoiceConfiguration, RemoteVoiceReadiness},
    settings::{SettingsArea, TtsBackend},
};
use rune::{SecretInput, TextEdit};

#[derive(Clone, Copy)]
pub enum Picker {
    Profile,
    Model,
}

#[derive(Default)]
pub struct CloudVoiceUi {
    editor: CloudVoiceEditor,
    surface_epoch: u64,
    portraits: PortraitViewport,
    profile_combo: ScopedComboboxState,
    model_combo: ScopedComboboxState,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct PortraitBinding {
    surface: u64,
    revision: PortraitRevision,
}

pub(super) struct CloudVoiceRead<'a> {
    pub profile: Option<ProfileRead<'a>>,
    pub profiles: Vec<(&'a str, &'a str)>,
    pub name: &'a TextEdit,
    pub voice_id: &'a TextEdit,
    pub sample: &'a TextEdit,
    pub key: &'a SecretInput,
    pub character: Option<CharacterId>,
    pub profile_picker: &'a ScopedComboboxState,
    pub model_picker: &'a ScopedComboboxState,
    pub portraits: PortraitRead,
    pub portrait_binding: Option<PortraitBinding>,
    pub busy: bool,
    pub pending: bool,
    pub status: &'a str,
}

impl CloudVoiceUi {
    #[cfg(test)]
    pub fn portraits_moving(&self) -> bool {
        self.portraits.read().moving
    }
    #[cfg(test)]
    pub fn portrait_fixture(&self) -> PortraitRead {
        self.portraits.read()
    }

    pub fn tick_portraits(&mut self, now: f64, tx: &mut rune::Tx) -> bool {
        let changed = self.portraits.tick(now);
        if self.portraits.read().moving {
            tx.wake_after(std::time::Duration::ZERO);
        }
        changed
    }

    #[cfg(test)]
    pub fn editor(&self) -> &CloudVoiceEditor {
        &self.editor
    }
    pub fn readiness(&self, character: Option<CharacterId>) -> Option<RemoteVoiceReadiness> {
        self.editor.readiness(character)
    }
    #[cfg(test)]
    pub fn revision(&self) -> Option<u64> {
        self.editor.revision()
    }
    pub fn pending(&self) -> bool {
        self.editor.pending()
    }
    pub fn busy(&self) -> bool {
        self.editor.busy()
    }
    pub fn status(&self) -> &str {
        self.editor.status()
    }
    #[cfg(test)]
    pub fn pending_ticket(&self) -> Option<uuid::Uuid> {
        self.editor.pending_ticket()
    }
    pub fn picker(&self, picker: Picker) -> &ScopedComboboxState {
        match picker {
            Picker::Profile => &self.profile_combo,
            Picker::Model => &self.model_combo,
        }
    }
    fn picker_mut(&mut self, picker: Picker) -> &mut ScopedComboboxState {
        match picker {
            Picker::Profile => &mut self.profile_combo,
            Picker::Model => &mut self.model_combo,
        }
    }
    fn retire_pickers(&mut self) {
        self.profile_combo.retire();
        self.model_combo.retire();
    }
    pub fn close_popups(&mut self) {
        self.surface_epoch = self
            .surface_epoch
            .checked_add(1)
            .expect("cloud voice surface epoch exhausted");
        self.retire_pickers();
        self.editor.retire_surface();
        self.portraits.retire();
    }
    pub fn interrupted(&mut self, error: &str) {
        self.editor.interrupted(error);
        self.close_popups();
    }
    pub fn observe(&mut self, snapshot: RemoteVoiceConfiguration) -> bool {
        let status = crate::desktop_common::cloud_tasks::remote_message(&snapshot.phase);
        let changed = self.editor.observe(snapshot, status);
        if changed && (self.busy() || self.pending() || self.editor.draft().is_none()) {
            self.retire_pickers();
        }
        changed
    }
    pub fn observe_remote(&mut self, config: RemoteVoiceConfig) {
        self.observe(RemoteVoiceConfiguration {
            revision: 0,
            config,
            phase: "idle".into(),
            busy: false,
        });
    }
    pub fn finish(&mut self, ticket: uuid::Uuid, result: Result<(), String>) -> bool {
        self.editor.finish(ticket, result)
    }
    #[cfg(test)]
    pub fn select_character(&mut self, character: Option<CharacterId>) {
        if let Some(scope) = self.editor.scope() {
            self.editor.select_at(scope, character);
        }
    }
}

impl State {
    pub(super) fn cloud_read(&self) -> CloudVoiceRead<'_> {
        let ui = &self.cloud_voice_ui;
        let portraits = ui.portraits.read();
        CloudVoiceRead {
            profile: ui.editor.profile_read(),
            profiles: ui.editor.profiles().collect(),
            name: ui.editor.text(TextField::Name),
            voice_id: ui.editor.text(TextField::VoiceId),
            sample: ui.editor.text(TextField::Sample),
            key: ui.editor.key(),
            character: ui.editor.character(),
            profile_picker: ui.picker(Picker::Profile),
            model_picker: ui.picker(Picker::Model),
            portraits,
            portrait_binding: self.cloud_surface_scope().map(|surface| PortraitBinding {
                surface,
                revision: portraits.revision,
            }),
            busy: ui.busy(),
            pending: ui.pending(),
            status: ui.status(),
        }
    }
    fn cloud_portrait_current(&self, binding: Option<PortraitBinding>) -> Option<PortraitBinding> {
        binding.filter(|b| {
            self.cloud_surface_scope() == Some(b.surface)
                && self.cloud_voice_ui.portraits.read().revision == b.revision
        })
    }
    pub(super) fn cloud_portrait_move(
        &mut self,
        binding: Option<PortraitBinding>,
        target: usize,
        animate: bool,
        tx: &mut rune::Tx,
    ) -> bool {
        let Some(binding) = self.cloud_portrait_current(binding) else {
            tx.live_only();
            return false;
        };
        let changed =
            self.cloud_voice_ui
                .portraits
                .move_at(binding.revision, target, animate, tx.clock());
        if self.cloud_voice_ui.portraits.read().moving {
            tx.wake_after(std::time::Duration::ZERO);
        }
        changed
    }
    pub(super) fn cloud_character(&self) -> Option<CharacterId> {
        self.cloud_voice_ui.editor.character()
    }
    pub(super) fn cloud_portrait_select(
        &mut self,
        binding: Option<PortraitBinding>,
        scope: Option<CloudScope>,
        index: usize,
        character: Option<CharacterId>,
        slots: usize,
    ) -> bool {
        let Some(binding) = self.cloud_portrait_current(binding) else {
            return false;
        };
        if !self.cloud_scope_active(scope)
            || !self
                .cloud_voice_ui
                .portraits
                .visible_at(binding.revision, index, slots)
        {
            return false;
        }
        self.select_cloud_character(scope, character);
        true
    }
    pub(super) fn cloud_portrait_hover(
        &mut self,
        binding: Option<PortraitBinding>,
        index: usize,
        over: bool,
        fallback_slots: usize,
    ) {
        if let Some(binding) = self.cloud_portrait_current(binding) {
            self.cloud_voice_ui
                .portraits
                .hover_at(binding.revision, index, over, fallback_slots);
        }
    }
    pub(super) fn cloud_portrait_layout(
        &mut self,
        binding: Option<PortraitBinding>,
        slots: usize,
        fallback_slots: usize,
        target: usize,
        tx: &mut rune::Tx,
    ) {
        let Some(binding) = self.cloud_portrait_current(binding) else {
            tx.live_only();
            return;
        };
        if !self.cloud_voice_ui.portraits.layout_at(
            binding.revision,
            slots,
            fallback_slots,
            target,
            tx.clock(),
        ) {
            tx.live_only();
        }
    }
    pub(super) fn cloud_surface_scope(&self) -> Option<u64> {
        (self.mount().settings() == Some(super::settings_state::Tab::Section(SettingsArea::Voice))
            && self
                .settings
                .as_ref()
                .is_some_and(|s| s.values.speech.tts.backend == TtsBackend::Api))
        .then_some(self.cloud_voice_ui.surface_epoch)
    }
    pub(super) fn cloud_scope(&self) -> Option<CloudScope> {
        self.cloud_surface_scope()?;
        if self.settings_locked() {
            return None;
        }
        self.cloud_voice_ui.editor.scope()
    }
    pub(super) fn cloud_scope_active(&self, scope: Option<CloudScope>) -> bool {
        scope.is_some_and(|scope| {
            self.cloud_scope() == Some(scope) && self.cloud_voice_ui.editor.active(scope)
        })
    }
    pub(super) fn cloud_editable(&self, scope: Option<CloudScope>) -> bool {
        scope.is_some_and(|scope| {
            self.cloud_scope() == Some(scope) && self.cloud_voice_ui.editor.editable(scope)
        })
    }
    pub(super) fn cloud_text_at(
        &mut self,
        scope: Option<CloudScope>,
        field: TextField,
    ) -> Option<&mut TextEdit> {
        let scope = scope.filter(|scope| self.cloud_scope() == Some(*scope))?;
        self.cloud_voice_ui.editor.text_at(scope, field)
    }
    pub(super) fn cloud_key_at(&mut self, scope: Option<CloudScope>) -> Option<&mut SecretInput> {
        let scope = scope.filter(|scope| self.cloud_scope() == Some(*scope))?;
        self.cloud_voice_ui.editor.key_at(scope)
    }
    pub(super) fn cloud_picker_at(
        &mut self,
        scope: Option<CloudScope>,
        picker: Picker,
    ) -> Option<&mut ScopedComboboxState> {
        if !self.cloud_editable(scope) || matches!(picker, Picker::Profile) && !self.engine_live() {
            return None;
        }
        Some(self.cloud_voice_ui.picker_mut(picker))
    }
    pub(super) fn select_cloud_character(
        &mut self,
        scope: Option<CloudScope>,
        character: Option<CharacterId>,
    ) {
        if let Some(scope) = scope.filter(|scope| self.cloud_scope() == Some(*scope))
            && self.cloud_voice_ui.editor.select_at(scope, character)
        {
            self.cloud_voice_ui.retire_pickers();
        }
    }
    pub(super) fn choose_cloud_model(&mut self, scope: Option<CloudScope>, id: &str) {
        let Some(current) = scope.filter(|scope| self.cloud_scope() == Some(*scope)) else {
            return;
        };
        if self.cloud_voice_ui.editor.model_at(current, id) {
            self.save_remote(scope);
        }
    }
    pub(super) fn change_cloud_speed(
        &mut self,
        scope: Option<CloudScope>,
        expected: u16,
        delta: i32,
    ) {
        let Some(current) = scope.filter(|scope| self.cloud_scope() == Some(*scope)) else {
            return;
        };
        if self
            .cloud_voice_ui
            .editor
            .speed_at(current, expected, delta)
        {
            self.save_remote(scope);
        }
    }
    pub(super) fn remote_action(&mut self, scope: Option<CloudScope>, intent: Intent) {
        if !self.engine_live() {
            return;
        }
        let Some(scope) = scope.filter(|scope| self.cloud_scope() == Some(*scope)) else {
            return;
        };
        let Some((revision, request)) = self.cloud_voice_ui.editor.plan(scope, intent) else {
            return;
        };
        let action = match request {
            Request::Add => RemoteVoiceAction::Add,
            Request::Delete => RemoteVoiceAction::Delete,
            Request::SelectWithSave(id, preset) => RemoteVoiceAction::SelectWithSave(id, preset),
            Request::Save(preset) => RemoteVoiceAction::Save(preset),
            Request::Preview(text, character, preset) => {
                RemoteVoiceAction::Preview(text, character, preset)
            }
            Request::Cancel => RemoteVoiceAction::Cancel,
        };
        let ticket = uuid::Uuid::new_v4();
        if self.dispatch(Command::RemoteVoiceRequest(ticket, revision, action)) {
            let admitted = self.cloud_voice_ui.editor.admitted(scope, ticket);
            debug_assert!(admitted);
            self.cloud_voice_ui.retire_pickers();
        }
    }
    pub(super) fn save_remote(&mut self, scope: Option<CloudScope>) {
        self.remote_action(scope, Intent::Save);
    }
}
