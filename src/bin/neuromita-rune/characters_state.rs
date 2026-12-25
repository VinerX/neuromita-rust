//! Character workspace composition; the profile owner is independent of State and Rune.
pub use super::features::character_profile::Choice;
use super::features::character_profile::{CharacterProfile, ProfileEpoch};
use super::state::{Connection, State};
use crate::desktop_common::contracts::Command;
use neuromita::{
    character::CharacterId,
    generation::PresetId,
    presentation::{CharacterDebugField, ConversationHistoryPage},
    prompts::PromptSetInfo,
    settings::{PresetSelection, SettingsArea},
};
use rune::TextEdit;

#[cfg(test)]
pub(super) use super::features::history::HistoryPending;
use super::features::history::{HistoryEditor, HistoryRequest};

#[path = "character_global.rs"]
pub(super) mod global;

pub struct CharactersUi {
    pub(super) global: global::GlobalUi,
    profile: CharacterProfile,
    pub search: TextEdit,
    pub sidebar_ratio: f32,
    visited: bool,
    pub debug: Option<(CharacterId, Vec<CharacterDebugField>, Option<String>)>,
    pub(super) data: super::character_data::DataDialog,
    pub graph_reindex: bool,
    history_ticket: u64,
    data_entry_generation: u64,
}
impl Default for CharactersUi {
    fn default() -> Self {
        Self {
            global: Default::default(),
            profile: Default::default(),
            search: TextEdit::new(""),
            sidebar_ratio: 0.25,
            visited: false,
            debug: None,
            data: Default::default(),
            graph_reindex: false,
            history_ticket: 0,
            data_entry_generation: 0,
        }
    }
}
impl CharactersUi {
    pub fn profile(&self) -> &CharacterProfile {
        &self.profile
    }
    #[cfg(test)]
    pub fn profile_fixture(&mut self) -> &mut CharacterProfile {
        &mut self.profile
    }
    pub fn observe(
        &mut self,
        snapshot: &neuromita::presentation::PresetsView,
        sets: Vec<PromptSetInfo>,
    ) -> bool {
        self.profile.observe(snapshot, sets)
    }
    pub fn receipt(
        &mut self,
        ticket: uuid::Uuid,
        character: CharacterId,
        result: Result<u64, String>,
        snapshot: Option<&neuromita::presentation::PresetsView>,
    ) -> bool {
        self.profile.receipt(ticket, character, result, snapshot)
    }
    pub fn close_popups(&mut self) {
        self.global.dismiss();
        self.profile.retire_surface();
        self.data = Default::default();
    }
    pub fn interrupted(&mut self) {
        self.global = Default::default();
        self.graph_reindex = false;
        self.profile.interrupted();
        self.close_popups();
    }
    pub fn debug_result(
        &mut self,
        character: CharacterId,
        fields: Vec<CharacterDebugField>,
        error: Option<String>,
    ) -> bool {
        if self.profile.selected() != character {
            return false;
        }
        let result = Some((character, fields, error));
        if self.debug == result {
            return false;
        }
        self.debug = result;
        true
    }
    pub fn history_result(
        &mut self,
        ticket: u64,
        character: CharacterId,
        result: Result<Box<ConversationHistoryPage>, String>,
    ) -> bool {
        if self.profile.selected() != character {
            return false;
        }
        self.data
            .history_mut()
            .is_some_and(|history| history.read_result(ticket, character, result))
    }
}
#[derive(Clone, Copy)]
pub(super) struct CharacterDataBinding {
    profile: (u64, ProfileEpoch),
    generation: u64,
    section: super::shell_route::SectionLease,
}

impl State {
    pub(super) fn character_profile_read(&self) -> &CharacterProfile {
        self.characters_ui.profile()
    }
    pub(super) fn character_search_read(&self) -> &TextEdit {
        &self.characters_ui.search
    }
    pub(super) fn character_search_at(
        &mut self,
        epoch: (u64, ProfileEpoch),
    ) -> Option<&mut TextEdit> {
        self.character_workspace_current(epoch)
            .then_some(&mut self.characters_ui.search)
    }
    pub(super) fn character_sidebar_ratio(&self) -> f32 {
        self.characters_ui.sidebar_ratio
    }
    pub(super) fn character_resize_at(&mut self, epoch: (u64, ProfileEpoch), ratio: f32) {
        if self.character_workspace_current(epoch) && ratio.is_finite() {
            self.characters_ui.sidebar_ratio = ratio;
        }
    }
    pub(super) fn character_debug_read(&self) -> Option<(&[CharacterDebugField], Option<&str>)> {
        self.characters_ui
            .debug
            .as_ref()
            .filter(|(id, _, _)| *id == self.characters_ui.profile.selected())
            .map(|(_, fields, error)| (fields.as_slice(), error.as_deref()))
    }
    pub(super) fn character_history_read(&self) -> Option<&HistoryEditor> {
        self.characters_ui.data.history()
    }
    pub(super) fn character_preset_choices(&self) -> impl Iterator<Item = (PresetId, &str, bool)> {
        self.api_ui
            .catalog
            .iter()
            .flat_map(|catalog| catalog.records.iter())
            .map(|preset| (preset.id, preset.name.as_str(), preset.configured))
    }
    pub(super) fn character_active_preset(&self) -> Option<PresetId> {
        self.api_ui
            .catalog
            .as_ref()
            .and_then(|catalog| catalog.assignments.active)
    }
    pub(super) fn character_workspace_current(&self, epoch: (u64, ProfileEpoch)) -> bool {
        self.character_surface_current(epoch) && self.characters_ui.data.is_closed()
    }
    fn character_choice_visible(&self, choice: Choice) -> bool {
        match choice {
            Choice::Prompt => self.settings_section_open("characters-prompt", true),
            _ => {
                self.settings_section_open("characters-provider", false)
                    && self.characters_ui.profile.choice_visible(choice)
            }
        }
    }
    pub(super) fn retire_character_profile_surface(&mut self) {
        self.characters_ui.profile.retire_surface();
    }
    pub(super) fn character_prompt_folder_at(&mut self, epoch: (u64, ProfileEpoch)) {
        let profile = &self.characters_ui.profile;
        if self.character_workspace_current(epoch)
            && self.character_choice_visible(Choice::Prompt)
            && self.characters_live()
            && !profile.dirty()
            && !profile.pending()
            && profile.effective_prompt().is_some()
        {
            self.dispatch(Command::OpenPromptFolder(profile.selected()));
        }
    }
    pub(super) fn character_prompt_refresh_at(&mut self, epoch: (u64, ProfileEpoch)) {
        if self.character_workspace_current(epoch)
            && self.character_choice_visible(Choice::Prompt)
            && self.characters_live()
        {
            self.dispatch(Command::RefreshPromptCatalog);
        }
    }
    pub(super) fn character_data_binding(
        &self,
        section: &'static str,
    ) -> Option<CharacterDataBinding> {
        let binding = self.settings_section_read(section, false).binding?;
        Some(CharacterDataBinding {
            profile: self.character_surface_epoch(),
            generation: self.characters_ui.data_entry_generation,
            section: binding,
        })
    }
    pub(super) fn character_data_admits(&self, binding: Option<CharacterDataBinding>) -> bool {
        binding.is_some_and(|binding| {
            self.character_workspace_current(binding.profile)
                && self.characters_live()
                && binding.generation == self.characters_ui.data_entry_generation
                && binding.section.open
                && self.admits_section(binding.section)
        })
    }
    pub fn characters_live(&self) -> bool {
        !self.preview
            && matches!(self.connection, Connection::Connected(_))
            && self.settings.as_ref().is_some_and(|s| !s.closed)
    }
    pub fn character_surface_epoch(&self) -> (u64, ProfileEpoch) {
        (self.navigation_epoch(), self.characters_ui.profile.epoch())
    }
    pub fn character_surface_current(&self, epoch: (u64, ProfileEpoch)) -> bool {
        self.mount().settings()
            == Some(super::settings_state::Tab::Section(
                SettingsArea::Characters,
            ))
            && self.character_surface_epoch() == epoch
    }
    pub(super) fn memory_maintenance_entry(&mut self, binding: Option<CharacterDataBinding>) {
        if !self.character_data_admits(binding) || !self.character_data_switch_allowed() {
            return;
        }
        self.memory_open();
        if let Some(d) = self.characters_ui.data.memory_mut() {
            d.open_maintenance();
        }
    }
    pub(super) fn character_data_entry_epoch(&self) -> Option<CharacterDataBinding> {
        self.character_data_binding("characters-history")
    }
    pub(super) fn retire_character_data_entry(&mut self) {
        self.characters_ui.profile.retire_surface();
        self.characters_ui.data_entry_generation = self
            .characters_ui
            .data_entry_generation
            .checked_add(1)
            .expect("character data entry generation exhausted");
    }
    pub(super) fn character_data_entry_current(
        &self,
        binding: Option<CharacterDataBinding>,
    ) -> bool {
        self.character_data_admits(binding)
    }
    pub fn character_profile_editable(&self, epoch: (u64, ProfileEpoch)) -> bool {
        self.character_workspace_current(epoch)
            && self.characters_ui.profile.ready()
            && !self.characters_ui.profile.pending()
            && (self.preview || self.characters_live())
    }
    pub fn character_menu_toggle(&mut self, epoch: (u64, ProfileEpoch), choice: Choice) {
        if self.character_profile_editable(epoch) && self.character_choice_visible(choice) {
            self.characters_ui.profile.toggle_menu(choice);
        }
    }
    pub fn character_menu_close(&mut self, epoch: (u64, ProfileEpoch), choice: Choice) {
        if self.character_workspace_current(epoch) && self.character_choice_visible(choice) {
            self.characters_ui.profile.close_menu(choice);
        }
    }
    pub fn character_choose_prompt(&mut self, epoch: (u64, ProfileEpoch), name: String) {
        if self.character_profile_editable(epoch)
            && self.character_choice_visible(Choice::Prompt)
            && self.characters_ui.profile.menu() == Some(Choice::Prompt)
        {
            self.characters_ui.profile.choose_prompt(name);
        }
    }
    pub fn character_choose_preset(
        &mut self,
        epoch: (u64, ProfileEpoch),
        choice: Choice,
        value: PresetSelection,
    ) {
        if choice != Choice::Prompt
            && self.character_profile_editable(epoch)
            && self.character_choice_visible(choice)
            && self.characters_ui.profile.menu() == Some(choice)
            && match value {
                PresetSelection::Active => true,
                PresetSelection::Specific(id) => self
                    .character_preset_choices()
                    .any(|(candidate, _, configured)| candidate == id && configured),
            }
        {
            self.characters_ui.profile.choose_preset(choice, value);
        }
    }
    pub fn character_toggle_split(&mut self, epoch: (u64, ProfileEpoch)) {
        if self.character_profile_editable(epoch)
            && self.settings_section_open("characters-provider", false)
        {
            self.characters_ui.profile.toggle_split();
        }
    }
    pub fn characters_enter(&mut self) {
        if !self.characters_ui.visited {
            self.characters_ui.visited = true;
            if let Some(selection) = self.selection {
                self.characters_ui
                    .profile
                    .enter_initial(selection.character, self.api_ui.catalog.as_ref());
            }
        }
        self.refresh_character_debug();
    }
    pub(super) fn refresh_character_debug(&mut self) {
        if self.character_debug_mounted() && self.characters_live() {
            self.dispatch(Command::DebugSelect(self.characters_ui.profile.selected()));
        }
    }
    pub fn character_select(&mut self, id: CharacterId) {
        if id == self.characters_ui.profile.selected() {
            return;
        }
        if self.characters_ui.profile.dirty() || self.characters_ui.profile.pending() {
            let error = self.t(neuromita::localization::i18n(
                "settings.characters.discard-first",
                "Сохраните или отмените изменения перед выбором другой Миты.",
            ));
            self.characters_ui.profile.set_error(error);
            return;
        }
        let Some(snapshot) = self.api_ui.catalog.as_ref() else {
            return;
        };
        if !self.characters_ui.profile.select(id, snapshot) {
            return;
        }
        self.characters_ui.close_popups();
        self.characters_ui.debug = None;
        self.refresh_character_debug();
    }
    pub fn character_discard(&mut self) {
        if !self.characters_ui.profile.pending()
            && let Some(snapshot) = &self.api_ui.catalog
        {
            self.characters_ui.profile.load(snapshot);
        }
    }
    pub fn character_save(&mut self) {
        if !self.characters_live() {
            return;
        }
        let Some(intent) = self
            .characters_ui
            .profile
            .save_intent(self.settings_locked())
        else {
            return;
        };
        let ticket = uuid::Uuid::new_v4();
        let command = Command::SaveCharacterProfileAt(
            ticket,
            intent.character,
            intent.revision,
            intent.draft.clone(),
        );
        if self.dispatch(command) {
            let admitted = self.characters_ui.profile.admit_save(ticket, &intent);
            debug_assert!(
                admitted,
                "profile state changed during synchronous dispatch"
            );
        }
    }
    pub fn character_history(&mut self, offset: usize, refresh: bool) {
        if !self.character_data_switch_allowed() {
            return;
        }
        let character = self.characters_ui.profile.selected();
        let fence = if refresh {
            None
        } else {
            self.characters_ui
                .data
                .history()
                .and_then(HistoryEditor::fence)
        };
        let ticket = self.next_history_ticket();
        if self.characters_ui.data.history().is_none() {
            self.retire_character_data_entry();
            self.characters_ui.data =
                super::character_data::DataDialog::History(Box::new(HistoryEditor::new(character)));
        }
        let sent = self.dispatch(Command::ReadCharacterHistory(
            ticket,
            character,
            fence.map(|f| (f.at, f.selection)),
            offset,
        ));
        let result = if sent {
            Ok(())
        } else {
            Err(self
                .error
                .clone()
                .unwrap_or_else(|| "History dispatch failed".into()))
        };
        if let Some(history) = self.characters_ui.data.history_mut() {
            history.record_request(HistoryRequest::Read(ticket, fence, offset), result);
        }
    }
    pub(super) fn next_history_ticket(&mut self) -> u64 {
        self.characters_ui.history_ticket = self
            .characters_ui
            .history_ticket
            .checked_add(1)
            .expect("history ticket exhausted");
        self.characters_ui.history_ticket
    }
}
