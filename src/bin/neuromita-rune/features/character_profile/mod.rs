//! Character profile editing and durable-save acknowledgement, independent of the UI surface.
use neuromita::{
    character::CharacterId,
    presentation::PresetsView,
    prompts::PromptSetInfo,
    settings::{CharacterSettings, OperationPresets, PresetSelection},
};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Prompt,
    Common,
    Reply,
    React,
    Initiate,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProfilePending {
    Submitting(uuid::Uuid),
    Published(u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProfileEpoch(u64);

#[derive(Clone, PartialEq)]
pub struct ProfileSave {
    pub character: CharacterId,
    pub revision: u64,
    pub draft: CharacterSettings,
    epoch: ProfileEpoch,
}

pub struct CharacterProfile {
    selected: CharacterId,
    prompt_sets: Vec<PromptSetInfo>,
    draft: CharacterSettings,
    baseline: Option<CharacterSettings>,
    revision: u64,
    pending: Option<ProfilePending>,
    retry: bool,
    conflict: bool,
    error: Option<String>,
    split: bool,
    menu: Option<Choice>,
    epoch: u64,
}

impl Default for CharacterProfile {
    fn default() -> Self {
        Self {
            selected: CharacterId::Crazy,
            prompt_sets: Vec::new(),
            draft: Default::default(),
            baseline: None,
            revision: 0,
            pending: None,
            retry: false,
            conflict: false,
            error: None,
            split: false,
            menu: None,
            epoch: 0,
        }
    }
}

impl CharacterProfile {
    pub fn selected(&self) -> CharacterId {
        self.selected
    }
    pub fn draft(&self) -> &CharacterSettings {
        &self.draft
    }
    pub fn retry(&self) -> bool {
        self.retry
    }
    pub fn conflict(&self) -> bool {
        self.conflict
    }
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
    pub fn split(&self) -> bool {
        self.split
    }
    pub fn menu(&self) -> Option<Choice> {
        self.menu
    }
    pub fn choice_visible(&self, choice: Choice) -> bool {
        match choice {
            Choice::Prompt => true,
            Choice::Common => !self.split,
            Choice::Reply | Choice::React | Choice::Initiate => self.split,
        }
    }
    pub fn epoch(&self) -> ProfileEpoch {
        ProfileEpoch(self.epoch)
    }
    fn advance(&mut self) {
        self.epoch = self.epoch.checked_add(1).expect("profile epoch exhausted");
    }

    pub fn select(&mut self, character: CharacterId, snapshot: &PresetsView) -> bool {
        if self.dirty() || self.pending() || self.selected == character {
            return false;
        }
        self.selected = character;
        self.load(snapshot);
        true
    }
    pub fn enter_initial(&mut self, character: CharacterId, snapshot: Option<&PresetsView>) {
        if self.dirty() || self.pending() {
            return;
        }
        self.selected = character;
        if let Some(snapshot) = snapshot {
            self.load(snapshot);
        } else {
            self.retire_surface();
        }
    }
    pub fn set_error(&mut self, error: String) {
        self.error = Some(error);
    }
    pub fn toggle_menu(&mut self, choice: Choice) {
        if !self.ready() || self.pending() || !self.choice_visible(choice) {
            return;
        }
        self.menu = (self.menu != Some(choice)).then_some(choice);
        self.advance();
    }
    pub fn close_menu(&mut self, choice: Choice) {
        if self.menu == Some(choice) {
            self.retire_surface();
        }
    }
    pub fn save_intent(&self, locked: bool) -> Option<ProfileSave> {
        if self.pending.is_some() || !self.dirty() || self.conflict || locked {
            return None;
        }
        Some(ProfileSave {
            character: self.selected,
            revision: self.revision,
            draft: self.draft.clone(),
            epoch: self.epoch(),
        })
    }
    pub fn admit_save(&mut self, ticket: Uuid, intent: &ProfileSave) -> bool {
        if self.save_intent(false).as_ref() != Some(intent) {
            return false;
        }
        self.pending = Some(ProfilePending::Submitting(ticket));
        self.retry = false;
        self.error = None;
        self.retire_surface();
        true
    }
    #[cfg(test)]
    pub fn fixture_prompt(&mut self, name: String) {
        self.draft.prompt_set = Some(name);
    }

    pub fn dirty(&self) -> bool {
        self.baseline.as_ref().is_some_and(|b| b != &self.draft)
    }
    pub fn pending(&self) -> bool {
        self.pending.is_some()
    }
    pub fn ready(&self) -> bool {
        self.baseline.is_some()
    }
    pub fn load(&mut self, snapshot: &PresetsView) {
        let current = snapshot.assignments.profile(self.selected);
        self.split = current.presets.reply != current.presets.react
            || current.presets.reply != current.presets.initiate;
        self.draft = current.clone();
        self.baseline = Some(current);
        self.revision = snapshot.revision;
        self.pending = None;
        self.retry = false;
        self.conflict = false;
        self.error = None;
        self.retire_surface();
    }
    pub fn observe(&mut self, snapshot: &PresetsView, sets: Vec<PromptSetInfo>) -> bool {
        let sets_changed = self.prompt_sets != sets;
        if sets_changed {
            self.prompt_sets = sets;
        }
        let current = snapshot.assignments.profile(self.selected);
        if self.pending.is_some() {
            return self.reconcile_persistence(snapshot) || sets_changed;
        }
        if self.baseline.as_ref() == Some(&current) {
            // Rebase the next command's CAS revision without resetting an unrelated local
            // editor or its open menu. This revision is not a displayed value.
            self.revision = snapshot.revision;
            let conflict_cleared = std::mem::take(&mut self.conflict);
            if conflict_cleared {
                self.advance();
            }
            return conflict_cleared || sets_changed;
        }
        if !self.dirty() {
            self.load(snapshot);
            return true;
        }
        if !self.conflict {
            self.conflict = true;
            self.advance();
            return true;
        }
        sets_changed
    }
    pub fn available_sets(&self) -> impl Iterator<Item = &PromptSetInfo> {
        self.prompt_sets
            .iter()
            .filter(|set| set.character == self.selected)
    }
    pub fn effective_prompt(&self) -> Option<&PromptSetInfo> {
        if let Some(name) = self.draft.prompt_set.as_deref() {
            self.available_sets().find(|set| set.name == name)
        } else {
            self.available_sets()
                .find(|set| set.name.eq_ignore_ascii_case("Default"))
                .or_else(|| self.available_sets().next())
        }
    }
    pub fn choose_prompt(&mut self, name: String) {
        if self.ready() && !self.pending() && self.available_sets().any(|set| set.name == name) {
            self.draft.prompt_set = Some(name);
            self.retire_surface();
            self.error = None;
        }
    }
    pub fn selection(&self, choice: Choice) -> PresetSelection {
        match choice {
            Choice::Common | Choice::Reply => self.draft.presets.reply,
            Choice::React => self.draft.presets.react,
            Choice::Initiate => self.draft.presets.initiate,
            Choice::Prompt => unreachable!(),
        }
    }
    pub fn choose_preset(&mut self, choice: Choice, value: PresetSelection) {
        if !self.ready() || self.pending() || !self.choice_visible(choice) {
            return;
        }
        match choice {
            Choice::Common => {
                self.draft.presets = OperationPresets {
                    reply: value,
                    react: value,
                    initiate: value,
                }
            }
            Choice::Reply => self.draft.presets.reply = value,
            Choice::React => self.draft.presets.react = value,
            Choice::Initiate => self.draft.presets.initiate = value,
            Choice::Prompt => return,
        }
        self.retire_surface();
        self.error = None;
    }
    pub fn toggle_split(&mut self) {
        if !self.ready() || self.pending() {
            return;
        }
        self.split = !self.split;
        if !self.split {
            self.choose_preset(Choice::Common, self.draft.presets.reply);
        } else {
            self.retire_surface();
        }
    }
    pub fn retire_surface(&mut self) {
        self.menu = None;
        self.advance();
    }
    pub fn interrupted(&mut self) {
        self.pending = None;
        self.retry = false;
        self.retire_surface();
    }
    fn reconcile_persistence(&mut self, snapshot: &PresetsView) -> bool {
        let Some(ProfilePending::Published(revision)) = self.pending else {
            return false;
        };
        if snapshot.revision < revision {
            return false;
        }
        if snapshot.assignments.profile(self.selected) == self.draft {
            self.load(snapshot);
        } else {
            self.pending = None;
            self.conflict = true;
            self.advance();
        }
        true
    }

    pub fn receipt(
        &mut self,
        ticket: Uuid,
        character: CharacterId,
        result: Result<u64, String>,
        snapshot: Option<&PresetsView>,
    ) -> bool {
        if character != self.selected
            || !matches!(self.pending, Some(ProfilePending::Submitting(id)) if id == ticket)
        {
            return false;
        }
        match result {
            Ok(revision) => {
                self.pending = Some(ProfilePending::Published(revision));
                if let Some(snapshot) = snapshot {
                    self.reconcile_persistence(snapshot);
                }
            }
            Err(error) => {
                self.pending = None;
                if let Some(snapshot) = snapshot {
                    self.observe(snapshot, self.prompt_sets.clone());
                }
                self.retry = !self.conflict;
                self.error = Some(error);
            }
        }
        self.advance();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use neuromita::generation::PresetId;
    fn fixture() -> PresetsView {
        PresetsView {
            revision: 1,
            assignments: Default::default(),
            records: vec![],
            providers: vec![],
            parameters: vec![],
        }
    }
    #[test]
    fn draft_rebases_unrelated_updates_but_never_overwrites_same_profile() {
        let mut snapshot = fixture();
        let mut ui = CharacterProfile::default();
        ui.observe(&snapshot, Vec::new());
        ui.choose_preset(Choice::Common, PresetSelection::Specific(PresetId(2)));
        snapshot.revision += 1;
        ui.observe(&snapshot, Vec::new());
        assert!(!ui.conflict);
        assert_eq!(ui.revision, snapshot.revision);
        assert!(ui.dirty());
        snapshot.revision += 1;
        snapshot
            .assignments
            .prompt_sets
            .insert(CharacterId::Crazy, "external".into());
        ui.observe(&snapshot, Vec::new());
        assert!(ui.conflict);
        assert_eq!(ui.draft.prompt_set, None);
        ui.load(&snapshot);
        assert!(!ui.conflict);
        assert!(!ui.dirty());
        assert_eq!(ui.draft.prompt_set.as_deref(), Some("external"));
    }
    #[test]
    fn unchanged_character_rebases_without_resetting_local_menu() {
        let mut snapshot = fixture();
        let mut ui = CharacterProfile::default();
        ui.load(&snapshot);
        ui.menu = Some(Choice::Prompt);
        ui.error = Some("local feedback".into());
        snapshot.revision += 1;
        assert!(!ui.observe(&snapshot, Vec::new()));
        assert_eq!(ui.revision, snapshot.revision);
        assert_eq!(ui.menu, Some(Choice::Prompt));
        assert_eq!(ui.error.as_deref(), Some("local feedback"));
        snapshot.revision += 1;
        snapshot
            .assignments
            .prompt_sets
            .insert(CharacterId::Crazy, "external".into());
        assert!(ui.observe(&snapshot, Vec::new()));
        assert!(ui.menu.is_none());
        assert_eq!(ui.draft.prompt_set.as_deref(), Some("external"));
    }
    #[test]
    fn save_waits_for_durable_revision_and_keeps_split_behavior() {
        let mut snapshot = fixture();
        let mut ui = CharacterProfile::default();
        ui.load(&snapshot);
        ui.toggle_split();
        ui.choose_preset(Choice::React, PresetSelection::Specific(PresetId(2)));
        assert!(ui.dirty());
        let ticket = uuid::Uuid::new_v4();
        ui.pending = Some(ProfilePending::Submitting(ticket));
        snapshot.revision += 1;
        snapshot
            .assignments
            .characters
            .insert(CharacterId::Crazy, ui.draft.presets);
        ui.observe(&snapshot, Vec::new());
        assert!(ui.pending());
        assert!(ui.receipt(ticket, ui.selected, Ok(snapshot.revision), Some(&snapshot)));
        assert!(!ui.pending() && !ui.dirty() && ui.split);
        ui.toggle_split();
        assert_eq!(ui.draft.presets.reply, ui.draft.presets.react);
        assert!(ui.dirty());
    }
    #[test]
    fn profile_receipt_and_durable_observation_are_independently_fenced() {
        let mut snapshot = fixture();
        let mut ui = CharacterProfile::default();
        ui.load(&snapshot);
        ui.choose_preset(Choice::Common, PresetSelection::Specific(PresetId(2)));
        let ticket = uuid::Uuid::new_v4();
        ui.pending = Some(ProfilePending::Submitting(ticket));
        snapshot.revision += 1;
        snapshot
            .assignments
            .characters
            .insert(CharacterId::Crazy, ui.draft.presets);
        ui.observe(&snapshot, vec![]);
        assert!(
            ui.pending() && ui.dirty(),
            "matching disk state does not acknowledge the command"
        );
        assert!(!ui.receipt(
            uuid::Uuid::new_v4(),
            ui.selected,
            Ok(snapshot.revision),
            Some(&snapshot)
        ));
        assert!(ui.receipt(ticket, ui.selected, Ok(snapshot.revision), Some(&snapshot)));
        assert!(!ui.pending() && !ui.dirty());
        assert!(!ui.receipt(ticket, ui.selected, Err("late".into()), Some(&snapshot)));

        ui.choose_preset(Choice::Common, PresetSelection::Specific(PresetId(3)));
        let second = uuid::Uuid::new_v4();
        ui.pending = Some(ProfilePending::Submitting(second));
        let accepted = snapshot.revision + 1;
        assert!(ui.receipt(second, ui.selected, Ok(accepted), Some(&snapshot)));
        assert!(ui.pending());
        snapshot.revision = accepted;
        snapshot
            .assignments
            .characters
            .insert(CharacterId::Crazy, ui.draft.presets);
        snapshot.revision += 1;
        snapshot
            .assignments
            .prompt_sets
            .insert(CharacterId::Crazy, "superseding edit".into());
        ui.observe(&snapshot, vec![]);
        assert!(!ui.pending() && ui.conflict && ui.dirty());
    }
    #[test]
    fn profile_interruption_retires_receipt_but_preserves_draft() {
        let snapshot = fixture();
        let mut ui = CharacterProfile::default();
        ui.load(&snapshot);
        ui.choose_preset(Choice::Common, PresetSelection::Specific(PresetId(2)));
        let ticket = uuid::Uuid::new_v4();
        ui.pending = Some(ProfilePending::Submitting(ticket));
        let draft = ui.draft.clone();
        ui.interrupted();
        assert!(!ui.pending() && ui.dirty());
        assert_eq!(ui.draft, draft);
        assert!(!ui.receipt(
            ticket,
            ui.selected,
            Ok(snapshot.revision + 1),
            Some(&snapshot)
        ));
    }

    #[test]
    fn selection_and_surface_aba_retire_callbacks_but_unrelated_observations_do_not() {
        let mut snapshot = fixture();
        let mut ui = CharacterProfile::default();
        ui.load(&snapshot);
        ui.toggle_menu(Choice::Prompt);
        let first = ui.epoch();
        snapshot.revision += 1;
        assert!(!ui.observe(&snapshot, vec![]));
        assert_eq!(first, ui.epoch());
        ui.close_menu(Choice::Prompt);
        ui.toggle_menu(Choice::Prompt);
        assert_ne!(first, ui.epoch());
        let second = ui.epoch();
        assert!(ui.select(CharacterId::Kind, &snapshot));
        assert!(ui.select(CharacterId::Crazy, &snapshot));
        assert_ne!(second, ui.epoch());
        let third = ui.epoch();
        ui.retire_surface();
        assert_ne!(third, ui.epoch());
    }
    #[test]
    fn inactive_preset_surface_cannot_open_or_mutate_the_profile() {
        let snapshot = fixture();
        let mut ui = CharacterProfile::default();
        ui.load(&snapshot);
        let draft = ui.draft.clone();
        let epoch = ui.epoch();
        ui.toggle_menu(Choice::React);
        ui.choose_preset(Choice::React, PresetSelection::Specific(PresetId(2)));
        assert_eq!(ui.epoch(), epoch);
        assert_eq!(ui.draft, draft);
        assert!(ui.menu().is_none());
        ui.toggle_split();
        let epoch = ui.epoch();
        ui.toggle_menu(Choice::Common);
        ui.choose_preset(Choice::Common, PresetSelection::Specific(PresetId(2)));
        assert_eq!(ui.epoch(), epoch);
        assert_eq!(ui.draft, draft);
        ui.toggle_menu(Choice::React);
        assert_eq!(ui.menu(), Some(Choice::React));
        ui.choose_preset(Choice::React, PresetSelection::Specific(PresetId(2)));
        assert!(ui.dirty());
        assert_eq!(
            ui.draft.presets.react,
            PresetSelection::Specific(PresetId(2))
        );
    }
    #[test]
    fn save_intent_is_bound_to_the_actual_draft_and_revision() {
        let mut snapshot = fixture();
        let mut ui = CharacterProfile::default();
        ui.load(&snapshot);
        ui.choose_preset(Choice::Common, PresetSelection::Specific(PresetId(2)));
        let first = ui.save_intent(false).unwrap();
        assert!(ui.save_intent(true).is_none());
        snapshot.revision += 1;
        ui.observe(&snapshot, vec![]);
        assert!(!ui.admit_save(Uuid::new_v4(), &first));
        let before_remount = ui.save_intent(false).unwrap();
        ui.retire_surface();
        assert!(!ui.admit_save(Uuid::new_v4(), &before_remount));
        let current = ui.save_intent(false).unwrap();
        let ticket = Uuid::new_v4();
        assert!(ui.admit_save(ticket, &current));
        assert!(ui.save_intent(false).is_none());
        assert!(!ui.select(CharacterId::Kind, &snapshot));
        ui.retire_surface();
        assert!(ui.pending());
        assert!(!ui.receipt(
            ticket,
            CharacterId::Kind,
            Ok(snapshot.revision),
            Some(&snapshot)
        ));
        assert!(ui.receipt(
            ticket,
            CharacterId::Crazy,
            Err("failed".into()),
            Some(&snapshot)
        ));
        assert!(ui.dirty());
    }
}
