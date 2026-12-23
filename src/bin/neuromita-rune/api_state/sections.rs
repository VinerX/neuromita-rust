//! Connection sub-surfaces: read-only native drafts and checked semantic intents.
use super::State;
use crate::desktop::{
    features::presets::{
        resilience::ResilienceDraft,
        routing::{self, RoutingDraft},
    },
    shell_route::SectionLease,
};
use neuromita::generation::PresetId;
use rune::{SecretInput, TextEdit};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::desktop) enum ApiSection {
    Reserve,
    Fallback,
    Routing,
}
impl ApiSection {
    fn key(self) -> &'static str {
        match self {
            Self::Reserve => "api-reserve-keys",
            Self::Fallback => "api-fallbacks",
            Self::Routing => "api-routing",
        }
    }
}
#[derive(Clone, Copy)]
pub(in crate::desktop) struct ApiSectionBinding {
    section: ApiSection,
    lease: SectionLease,
    navigation: u64,
    draft: u64,
}

pub(in crate::desktop) enum ReserveIntent {
    Distribute(bool),
    Add,
    Remove(u64),
    Reveal(u64, bool),
    RevealAll(bool),
}
pub(in crate::desktop) enum FallbackIntent {
    Toggle(u64, u64),
    Close(u64, u64),
    Choose(u64, u64, PresetId),
    Add(PresetId),
    Remove(u64),
    Move(u64, u64, isize),
}
pub(in crate::desktop) enum RoutingIntent {
    Toggle(routing::Flag, bool),
    Open(routing::Choice, u64),
    Close(routing::Choice, u64),
    Choose(routing::Choice, u64, usize),
}

impl State {
    pub(in crate::desktop) fn api_section_binding(
        &self,
        section: ApiSection,
    ) -> Option<ApiSectionBinding> {
        let lease = self.settings_section_read(section.key(), false).binding?;
        Some(ApiSectionBinding {
            section,
            lease,
            navigation: self.navigation_epoch(),
            draft: self.api_ui.draft.epoch(),
        })
    }
    fn api_section_admits(&self, binding: Option<ApiSectionBinding>, section: ApiSection) -> bool {
        binding.is_some_and(|b| {
            b.section == section
                && b.lease.open
                && self.admits_section(b.lease)
                && self.api_connection_edit_scope(b.navigation, b.draft)
                && (section != ApiSection::Routing || self.api_ui.draft.template == "openrouter")
        })
    }
    pub(in crate::desktop) fn api_routing_read(&self) -> &RoutingDraft {
        &self.api_ui.draft.routing
    }
    pub(in crate::desktop) fn api_routing_field_at(
        &mut self,
        binding: Option<ApiSectionBinding>,
        field: routing::Field,
    ) -> Option<&mut TextEdit> {
        if !self.api_section_admits(binding, ApiSection::Routing) {
            return None;
        }
        self.api_ui.draft.routing.field_mut(field)
    }
    pub(in crate::desktop) fn api_routing_intent(
        &mut self,
        binding: Option<ApiSectionBinding>,
        intent: RoutingIntent,
    ) {
        if !self.api_section_admits(binding, ApiSection::Routing) {
            return;
        }
        let draft = &mut self.api_ui.draft.routing;
        match intent {
            RoutingIntent::Toggle(flag, observed) if draft.flag(flag) == observed => {
                draft.toggle(flag)
            }
            RoutingIntent::Open(choice, epoch) => draft.picker_mut(choice).toggle_at(epoch),
            RoutingIntent::Close(choice, epoch) => draft.picker_mut(choice).close_at(epoch),
            RoutingIntent::Choose(choice, epoch, index) => draft.choose_at(choice, epoch, index),
            _ => {}
        }
    }
    pub(in crate::desktop) fn api_resilience_read(&self) -> &ResilienceDraft {
        &self.api_ui.draft.resilience
    }
    pub(in crate::desktop) fn api_reserve_dirty(&self) -> bool {
        self.api_ui
            .record()
            .is_some_and(|r| self.api_ui.draft.resilience.keys_dirty(r))
    }
    pub(in crate::desktop) fn api_reserve_key_at(
        &mut self,
        binding: Option<ApiSectionBinding>,
        id: u64,
    ) -> Option<&mut SecretInput> {
        if !self.api_section_admits(binding, ApiSection::Reserve) {
            return None;
        }
        self.api_ui
            .draft
            .resilience
            .key_mut(id)
            .map(|row| &mut row.value)
    }
    pub(in crate::desktop) fn api_reserve_intent(
        &mut self,
        binding: Option<ApiSectionBinding>,
        intent: ReserveIntent,
    ) {
        if !self.api_section_admits(binding, ApiSection::Reserve) {
            return;
        }
        let draft = &mut self.api_ui.draft.resilience;
        match intent {
            ReserveIntent::Distribute(observed) => draft.toggle_distribute(observed),
            ReserveIntent::Add => draft.push_key(None),
            ReserveIntent::Remove(id) => draft.remove_key(id),
            ReserveIntent::Reveal(id, observed) => {
                if let Some(key) = draft.key_mut(id)
                    && key.value.is_revealed() == observed
                {
                    key.value.toggle_visibility();
                }
            }
            ReserveIntent::RevealAll(observed) => {
                if !draft.keys().is_empty()
                    && draft.keys().iter().all(|row| row.value.is_revealed()) == observed
                {
                    draft.toggle_reveal_all();
                }
            }
        }
    }
    pub(in crate::desktop) fn api_fallback_choices(
        &self,
        row: Option<u64>,
    ) -> impl Iterator<Item = (PresetId, &str, bool)> {
        let ui = &self.api_ui;
        ui.catalog
            .iter()
            .flat_map(|catalog| catalog.records.iter())
            .map(move |record| {
                (
                    record.id,
                    record.name.as_str(),
                    ui.draft
                        .resilience
                        .fallback_available(record, ui.selected, row),
                )
            })
    }
    pub(in crate::desktop) fn api_fallback_intent(
        &mut self,
        binding: Option<ApiSectionBinding>,
        intent: FallbackIntent,
    ) {
        if !self.api_section_admits(binding, ApiSection::Fallback) {
            return;
        }
        let ui = &mut self.api_ui;
        let records = ui
            .catalog
            .as_ref()
            .map(|c| c.records.as_slice())
            .unwrap_or_default();
        let draft = &mut ui.draft.resilience;
        match intent {
            FallbackIntent::Toggle(epoch, id) => draft.toggle_popup(epoch, id),
            FallbackIntent::Close(epoch, id) => draft.close_popup(epoch, id),
            FallbackIntent::Choose(epoch, row, id) => {
                draft.choose_fallback(epoch, row, id, ui.selected, records)
            }
            FallbackIntent::Add(id) => draft.add_fallback(id, ui.selected, records),
            FallbackIntent::Remove(id) => draft.remove_fallback(id),
            FallbackIntent::Move(id, neighbour, step) => {
                if let Some(i) = draft.fallbacks().iter().position(|row| row.id == id)
                    && i.checked_add_signed(step)
                        .and_then(|next| draft.fallbacks().get(next))
                        .is_some_and(|row| row.id == neighbour)
                {
                    draft.move_fallback(id, step);
                }
            }
        }
    }
}
