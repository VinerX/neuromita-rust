//! Semantic publication identity for Sandbox popups, independent of renderer events.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InspectorTab {
    #[default]
    Session,
    State,
    Debug,
    Actions,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InspectorView {
    pub open: bool,
    pub tab: InspectorTab,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Publication<T> {
    value: T,
    generation: u64,
}

impl<T: Copy> Publication<T> {
    pub fn value(self) -> T {
        self.value
    }
    pub fn generation(self) -> u64 {
        self.generation
    }
}

#[derive(Clone, Default)]
pub struct Disclosure<T> {
    value: T,
    generation: u64,
}

impl<T: Copy + PartialEq> Disclosure<T> {
    pub fn view(&self) -> T {
        self.value
    }
    pub fn publication(&self) -> Publication<T> {
        Publication {
            value: self.value,
            generation: self.generation,
        }
    }
    pub fn admits(&self, publication: Publication<T>) -> bool {
        self.publication() == publication
    }
    pub fn set(&mut self, value: T) -> bool {
        if self.value == value {
            return false;
        }
        self.value = value;
        self.retire();
        true
    }
    pub fn retire(&mut self) {
        self.generation = self
            .generation
            .checked_add(1)
            .expect("Sandbox disclosure generation exhausted");
    }
}

use neuromita::{character::CharacterId, presentation::ChatRoster};

#[derive(Default)]
pub struct RosterMenu {
    disclosure: Disclosure<bool>,
    draft: Option<Vec<CharacterId>>,
}

impl RosterMenu {
    pub fn open(&self) -> bool {
        self.disclosure.view()
    }
    pub fn draft(&self) -> Option<&[CharacterId]> {
        self.draft.as_deref()
    }
    pub fn publication(&self) -> Publication<bool> {
        self.disclosure.publication()
    }
    pub fn admits(&self, binding: Publication<bool>) -> bool {
        self.disclosure.admits(binding)
    }
    pub fn begin(&mut self, binding: Publication<bool>, roster: ChatRoster) -> bool {
        if !self.admits(binding) || self.open() {
            return false;
        }
        self.draft = roster.is_group().then(|| roster.members().collect());
        self.disclosure.set(true);
        true
    }
    pub fn dismiss(&mut self) {
        self.disclosure.set(false);
        self.draft = None;
    }
    pub fn finish(
        &mut self,
        binding: Publication<bool>,
        fallback: CharacterId,
    ) -> Option<ChatRoster> {
        if !self.admits(binding) || !self.open() {
            return None;
        }
        let roster = self
            .draft
            .take()
            .and_then(|members| ChatRoster::new(members).ok())
            .unwrap_or_else(|| ChatRoster::single(fallback));
        self.dismiss();
        Some(roster)
    }
    pub fn select(&mut self, binding: Publication<bool>, id: CharacterId) -> Option<ChatRoster> {
        if !self.admits(binding) || !self.open() || self.draft.is_some() {
            return None;
        }
        self.dismiss();
        Some(ChatRoster::single(id))
    }
    pub fn toggle_member(
        &mut self,
        binding: Publication<bool>,
        id: CharacterId,
        expected: bool,
    ) -> bool {
        if !self.admits(binding) || !self.open() {
            return false;
        }
        let Some(members) = self.draft.as_mut() else {
            return false;
        };
        if members.contains(&id) != expected || (expected && members.len() == 1) {
            return false;
        }
        if expected {
            members.retain(|member| *member != id);
        } else {
            members.push(id);
        }
        self.disclosure.retire();
        true
    }
    pub fn toggle_group(
        &mut self,
        binding: Publication<bool>,
        expected: bool,
        current: ChatRoster,
    ) -> bool {
        if !self.admits(binding) || !self.open() || self.draft.is_some() != expected {
            return false;
        }
        self.draft = if expected {
            None
        } else {
            Some(current.members().collect())
        };
        self.disclosure.retire();
        true
    }
}
