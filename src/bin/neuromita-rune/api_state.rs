//! Local editor drafts; catalog ownership and persistence stay in PresetsPresenter.
use super::{state::State, strings as tr};
use crate::desktop_common::contracts::{
    Command, PresetEditorAction as Action, PresetEditorOutcome,
};
use neuromita::generation::preset_probe::{PresetProbe, ProbeModel, model_catalog_url};
use neuromita::{
    generation::{PresetConnectionEdit, PresetId, SecretKey},
    presentation::{PresetView, PresetsPresenter, PresetsView, ProviderOption},
};
use rune::TextEdit;

mod dialogs;
mod sections;
mod workspace;
pub(super) use dialogs::{ParameterIntent, PipelineIntent, SchemaEditorIntent};
pub(super) use sections::{ApiSection, FallbackIntent, ReserveIntent, RoutingIntent};
pub(super) use workspace::{PresetCardRead, ProviderIntent};

use super::features::presets::connection::ConnectionDraft;
pub use super::features::presets::connection::{Field, Flag};
pub use super::features::presets::operations::Target;
use super::features::presets::operations::{Mutation, PresetOperations};

pub(super) struct PresetCompletion {
    pub follow_up: Option<Target>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct ApiActionScope {
    navigation: u64,
    draft: u64,
    parameters: u64,
    actions: u64,
}
#[derive(Clone, Copy)]
pub(super) enum PresetMenuAction {
    Activate,
    Vision(u64),
    Move(i32),
    RequestDelete,
}

pub struct ApiUi {
    pub catalog: Option<PresetsView>,
    pub selected: Option<PresetId>,
    pub search: TextEdit,
    pub(crate) draft: ConnectionDraft,
    revision: u64,
    pub generation: bool,
    pub sidebar_ratio: f32,
    menu: Option<PresetId>,
    delete: Option<PresetId>,
    confirmed_delete: Option<neuromita::settings::PresetDeletion>,
    target: Option<Target>,
    action_epoch: u64,
    pub error: Option<String>,
    operations: PresetOperations,
    pub models_ui: super::api_models::ModelsUi,
}
impl Default for ApiUi {
    fn default() -> Self {
        Self {
            catalog: None,
            selected: None,
            search: TextEdit::new(""),
            draft: Default::default(),
            revision: 0,
            generation: false,
            sidebar_ratio: 1.0 / 3.0,
            menu: None,
            delete: None,
            confirmed_delete: None,
            target: None,
            action_epoch: 0,
            error: None,
            operations: Default::default(),
            models_ui: Default::default(),
        }
    }
}
impl ApiUi {
    pub fn menu(&self) -> Option<PresetId> {
        self.menu
    }
    pub fn delete(&self) -> Option<PresetId> {
        self.delete
    }
    pub fn delete_checked(&self) -> bool {
        self.confirmed_delete.is_some()
    }
    pub fn target(&self) -> Option<Target> {
        self.target
    }
    fn retire_actions(&mut self) {
        self.action_epoch = self
            .action_epoch
            .checked_add(1)
            .expect("preset action epoch exhausted");
    }
    fn set_menu(&mut self, menu: Option<PresetId>) {
        if self.menu != menu {
            self.menu = menu;
            self.retire_actions();
        }
    }
    pub(super) fn preview_active_deletion(&mut self) {
        let mut catalog = fixture();
        let id = catalog.records[0].id;
        catalog.assignments.active = Some(id);
        catalog.revision = self.catalog.as_ref().map_or(1, |c| c.revision + 1);
        self.observe(catalog);
        self.select(id);
        self.set_delete(Some(id));
    }

    fn set_delete(&mut self, delete: Option<PresetId>) {
        if self.delete != delete {
            self.delete = delete;
            self.confirmed_delete = None;
            self.retire_actions();
        }
    }
    fn set_target(&mut self, target: Option<Target>) {
        if self.target != target {
            self.target = target;
            self.retire_actions();
        }
    }
    fn contains(&self, id: PresetId) -> bool {
        self.catalog
            .as_ref()
            .is_some_and(|c| c.records.iter().any(|r| r.id == id))
    }
    fn can_delete(&self, id: PresetId) -> bool {
        self.catalog
            .as_ref()
            .is_some_and(|c| c.assignments.vision != Some(id))
            && self.contains(id)
            && !(self.selected == Some(id) && self.dirty())
    }
    fn can_move(&self, id: PresetId, step: i32) -> bool {
        self.catalog.as_ref().is_some_and(|c| {
            c.records
                .iter()
                .position(|r| r.id == id)
                .is_some_and(|i| match step {
                    -1 => i > 0,
                    1 => i + 1 < c.records.len(),
                    _ => false,
                })
        })
    }
    pub fn field(&self, f: Field) -> &TextEdit {
        self.draft.field(f)
    }
    pub fn field_mut(&mut self, f: Field) -> &mut TextEdit {
        self.draft.field_mut(f)
    }
    fn value(&self, f: Field) -> &str {
        self.draft.value(f)
    }
    fn set(&mut self, f: Field, value: impl Into<String>) {
        self.draft.set(f, value)
    }
    pub fn endpoint(&self) -> Option<String> {
        self.draft.endpoint()
    }
    pub fn display_url(&self) -> String {
        self.draft.display_url()
    }
    pub fn normalize_local_paste(&mut self) {
        self.draft.normalize_local_paste()
    }
    pub fn provider(&self) -> Option<&ProviderOption> {
        self.catalog
            .as_ref()?
            .providers
            .iter()
            .find(|p| p.id == self.draft.template)
    }
    pub fn record(&self) -> Option<&PresetView> {
        self.draft.record()
    }
    pub fn busy(&self) -> bool {
        self.operations.busy()
    }
    pub fn can_check(&self) -> bool {
        !self.busy()
            && self.selected.is_some()
            && self.provider().is_some_and(|p| p.supported)
            && self.endpoint().is_some_and(|endpoint| {
                PresetsPresenter::template(&self.draft.template)
                    .is_ok_and(|t| model_catalog_url(t.protocol, &endpoint).is_ok())
            })
    }
    fn probe(&self) -> Option<PresetProbe> {
        if !self.can_check() {
            return None;
        }
        let t = PresetsPresenter::template(&self.draft.template).ok()?;
        let key = if self.field_dirty(Field::Key)
            || self
                .draft
                .record()
                .is_none_or(|r| r.template_id != self.draft.template || !r.configured)
        {
            Some(self.draft.key.expose_secret(|value| SecretKey::new(value)))
        } else {
            None
        };
        Some(PresetProbe {
            protocol: t.protocol,
            endpoint: self.endpoint()?,
            key,
        })
    }
    pub fn checking(&self) -> Option<u64> {
        self.operations.checking()
    }
    pub fn probe_result(&self) -> Option<&Result<Vec<ProbeModel>, String>> {
        self.operations.probe_result()
    }
    pub(super) fn probe_epoch(&self) -> u64 {
        self.operations.probe_epoch()
    }
    pub fn close_probe(&mut self) {
        if self.operations.probe_result().is_some() {
            self.close_popups();
        }
        self.operations.close_probe();
        self.models_ui = Default::default();
    }
    pub(super) fn show_probe(&mut self, result: Result<Vec<ProbeModel>, String>) {
        self.close_popups();
        self.operations.show_probe(result);
        self.models_ui = Default::default();
        self.refresh_model_table();
    }
    fn begin_check(&mut self, id: PresetId) -> Option<u64> {
        let ticket = self.operations.begin_probe(id)?;
        self.close_popups();
        self.models_ui = Default::default();
        self.error = None;
        Some(ticket)
    }
    #[cfg(test)]
    pub(super) fn test_begin_check(&mut self) -> u64 {
        self.begin_check(self.selected.expect("test preset"))
            .expect("idle test editor")
    }
    fn cancel_check(&mut self) -> Option<u64> {
        if self.operations.checking().is_some() || self.operations.probe_result().is_some() {
            self.close_popups();
        }
        let ticket = self.operations.cancel_probe();
        self.models_ui = Default::default();
        ticket
    }
    #[cfg(test)]
    pub(super) fn test_end_check(&mut self) {
        self.cancel_check();
    }
    pub fn finish_check(&mut self, ticket: u64, result: Result<Vec<ProbeModel>, String>) -> bool {
        let Some(id) = self.operations.take_probe(ticket) else {
            return false;
        };
        if Some(id) != self.selected {
            return true;
        }
        if let Some(c) = &self.catalog {
            let current = c.records.iter().find(|r| Some(r.id) == self.selected);
            if self.draft.record() == current {
                self.revision = c.revision;
            } else if !self.dirty() {
                self.load(current.cloned(), c.revision);
                return true;
            }
        }
        self.show_probe(result);
        true
    }
    pub fn refresh_model_table(&mut self) {
        if let Some(Ok(models)) = self.operations.probe_result() {
            self.models_ui.rebuild(models);
        }
    }
    pub(super) fn sort_model_table(&mut self, key: &str, dir: rune_kit::SortDir) {
        if let Some(Ok(models)) = self.operations.probe_result() {
            self.models_ui.sort(models, key, dir);
        }
    }
    pub(super) fn select_probe_model(&mut self, row: &str) -> bool {
        self.operations
            .probe_result()
            .and_then(|r| r.as_ref().ok())
            .is_some_and(|models| self.models_ui.select_row(models, row))
    }
    pub fn choose_checked_model(&mut self) {
        if let Some(id) = self
            .operations
            .probe_result()
            .and_then(|r| r.as_ref().ok())
            .and_then(|models| self.models_ui.selected(models))
            .map(str::to_owned)
        {
            self.set(Field::Model, id);
            self.model_changed();
            self.close_probe();
        }
    }
    pub fn close_popups(&mut self) {
        self.draft.retire();
        self.menu = None;
        self.confirmed_delete = None;
        self.retire_actions();
    }
    pub fn open_pipeline(&mut self) {
        if !self.busy() && self.selected.is_some() {
            self.draft.open_pipeline();
            if self.draft.pipeline_dialog.is_some() {
                self.set_menu(None);
            }
        }
    }
    pub fn reset_pipeline(&mut self) {
        self.draft.reset_pipeline()
    }
    pub fn accept_pipeline(&mut self) {
        self.draft.accept_pipeline()
    }
    pub fn flag(&self, _: Flag) -> bool {
        self.draft.flag(Flag::Stream)
    }
    pub fn toggle(&mut self, _: Flag) {
        if !self.busy() {
            self.draft.stream = !self.draft.stream;
        }
    }

    pub fn field_dirty(&self, f: Field) -> bool {
        self.draft.field_dirty(f)
    }
    pub fn conflict(&self) -> bool {
        self.dirty()
            && self
                .catalog
                .as_ref()
                .is_some_and(|c| c.revision != self.revision)
    }
    pub fn dirty(&self) -> bool {
        self.draft.dirty()
    }
    fn load(&mut self, record: Option<PresetView>, revision: u64) {
        self.retire_actions();
        self.menu = None;
        self.close_probe();
        self.delete = None;
        self.selected = record.as_ref().map(|r| r.id);
        self.revision = revision;
        self.draft.load(record);
    }
    pub fn select(&mut self, id: PresetId) {
        if let Some(c) = &self.catalog
            && let Some(r) = c.records.iter().find(|r| r.id == id)
        {
            self.load(Some(r.clone()), c.revision);
            self.error = None;
        }
    }
    pub fn discard(&mut self) {
        self.set_target(None);
        if let Some(id) = self.selected {
            if self
                .catalog
                .as_ref()
                .is_some_and(|c| c.records.iter().any(|r| r.id == id))
            {
                self.select(id);
                return;
            }
        }
        if let Some(c) = &self.catalog {
            self.load(c.records.first().cloned(), c.revision);
        }
        self.error = None;
    }
    pub fn observe(&mut self, catalog: PresetsView) -> bool {
        let active = catalog.assignments.active;
        if self
            .catalog
            .as_ref()
            .is_some_and(|c| c.revision >= catalog.revision)
        {
            return false;
        }
        let current = self
            .selected
            .and_then(|id| catalog.records.iter().find(|r| r.id == id));
        if !self.busy() {
            if !self.dirty()
                && self.draft.pipeline_dialog.is_none()
                && self.draft.parameters.dialog.is_none()
            {
                let next = current
                    .or_else(|| catalog.records.iter().find(|r| Some(r.id) == active))
                    .or_else(|| catalog.records.first());
                if self.draft.record() != next {
                    self.load(next.cloned(), catalog.revision);
                } else {
                    self.revision = catalog.revision;
                }
            } else if current == self.draft.record() {
                self.revision = catalog.revision;
            }
        }
        self.catalog = Some(catalog);
        self.confirmed_delete = None;
        self.retire_actions();
        if self.menu.is_some_and(|id| !self.contains(id)) {
            self.menu = None;
        }
        if self.delete.is_some_and(|id| !self.contains(id)) {
            self.delete = None;
        }
        true
    }
    pub fn model_changed(&mut self) {
        self.draft.model_changed()
    }
    pub fn choose_template(&mut self, id: &str) {
        if self.busy() || id == self.draft.template {
            return;
        }
        let model = self
            .catalog
            .as_ref()
            .and_then(|c| c.providers.iter().find(|p| p.id == id))
            .map(|p| p.default_model);
        self.draft.choose_template(id, model);
        self.set_menu(None);
    }
    pub fn edit(&self) -> Result<PresetConnectionEdit, &'static str> {
        self.draft.edit(
            self.selected,
            self.catalog.as_ref().map(|c| c.records.as_slice()),
        )
    }
    fn begin(&mut self, kind: Mutation) -> Option<u64> {
        let ticket = self.operations.begin_mutation(kind)?;
        self.error = None;
        self.models_ui = Default::default();
        self.close_popups();
        Some(ticket)
    }
    pub fn interrupted(&mut self) {
        self.operations.interrupt();
        self.target = None;
        self.delete = None;
        self.close_popups();
        self.models_ui = Default::default();
    }
    pub fn complete(
        &mut self,
        ticket: u64,
        result: Result<Box<PresetEditorOutcome>, String>,
    ) -> Option<PresetCompletion> {
        let kind = self.operations.take_mutation(
            ticket,
            result.as_ref().map(|out| out.selected).map_err(|_| ()),
        )?;
        self.retire_actions();
        let follow_up = match result {
            Err(e) => {
                self.error = Some(e);
                None
            }
            Ok(out) => {
                let target = if let Mutation::Save { follow_up, .. } = kind {
                    self.target = None;
                    follow_up
                } else {
                    None
                };
                if self
                    .catalog
                    .as_ref()
                    .is_none_or(|c| c.revision <= out.catalog.revision)
                {
                    self.catalog = Some(out.catalog);
                }
                if let Some(id) = out.selected {
                    self.select(id);
                } else if !self.dirty() {
                    self.discard();
                } else if let Some(c) = &self.catalog
                    && c.records.iter().find(|r| Some(r.id) == self.selected) == self.draft.record()
                {
                    self.revision = c.revision;
                }
                self.delete = None;
                self.error = None;
                target
            }
        };
        Some(PresetCompletion { follow_up })
    }
}
impl State {
    fn api_visible_scope(&self, epoch: u64) -> bool {
        self.mount().settings()
            == Some(super::settings_state::Tab::Section(
                neuromita::settings::SettingsArea::Api,
            ))
            && self.navigation_epoch() == epoch
    }
    pub(super) fn api_scope(&self, epoch: u64) -> bool {
        self.api_visible_scope(epoch) && !self.api_ui.busy() && self.api_ui.probe_result().is_none()
    }
    pub(super) fn api_action_scope(&self) -> ApiActionScope {
        ApiActionScope {
            navigation: self.navigation_epoch(),
            draft: self.api_ui.draft.epoch(),
            parameters: self.api_ui.draft.parameters.epoch(),
            actions: self.api_ui.action_epoch,
        }
    }
    pub(super) fn api_action_current(&self, scope: ApiActionScope) -> bool {
        self.api_scope(scope.navigation)
            && self.api_ui.draft.epoch() == scope.draft
            && self.api_ui.draft.parameters.epoch() == scope.parameters
            && self.api_ui.action_epoch == scope.actions
            && self.api_ui.draft.pipeline_dialog.is_none()
            && self.api_ui.draft.parameters.dialog.is_none()
    }
    pub(super) fn api_probe_scope(&self, nav: u64, epoch: u64) -> bool {
        self.api_visible_scope(nav)
            && !self.api_ui.busy()
            && self.api_ui.probe_epoch() == epoch
            && self.api_ui.probe_result().is_some()
    }
    pub(super) fn api_probe_table_scope(&self, nav: u64, epoch: u64, table: u64) -> bool {
        self.api_probe_scope(nav, epoch) && self.api_ui.models_ui.epoch() == table
    }
    fn api_live(&self) -> bool {
        !self.preview
            && !self.api_ui.busy()
            && matches!(self.connection, super::state::Connection::Connected(_))
    }
    pub(super) fn api_open_menu(&mut self, scope: ApiActionScope, id: PresetId) {
        if self.api_action_current(scope) && self.api_ui.contains(id) {
            self.api_ui.set_menu(Some(id));
        }
    }
    pub(super) fn api_close_menu(&mut self, scope: ApiActionScope, id: PresetId) {
        if self.api_action_current(scope) && self.api_ui.menu() == Some(id) {
            self.api_ui.set_menu(None);
        }
    }
    pub(super) fn api_menu_choose(
        &mut self,
        scope: ApiActionScope,
        id: PresetId,
        action: PresetMenuAction,
    ) {
        if !self.api_action_current(scope) || !self.api_live() || self.api_ui.menu() != Some(id) {
            return;
        }
        self.api_ui.set_menu(None);
        match action {
            PresetMenuAction::Vision(revision) => {
                if let Some(catalog) = self.api_ui.catalog.as_ref()
                    && catalog.revision == revision
                    && !self.api_ui.dirty()
                    && catalog.records.iter().any(|r| r.id == id && r.configured)
                {
                    let next = (catalog.assignments.vision != Some(id)).then_some(id);
                    self.api_mutate(Action::Vision(revision, next));
                }
            }
            PresetMenuAction::Activate => {
                let active = self.character_active_preset();
                if active != Some(id)
                    && self
                        .api_ui
                        .catalog
                        .as_ref()
                        .is_some_and(|c| c.records.iter().any(|r| r.id == id && r.configured))
                {
                    self.api_mutate(Action::Activate(id));
                }
            }
            PresetMenuAction::Move(step) if self.api_ui.can_move(id, step) => {
                self.api_mutate(Action::Move(id, step))
            }
            PresetMenuAction::RequestDelete if self.api_ui.can_delete(id) => {
                self.api_ui.set_delete(Some(id))
            }
            _ => {}
        }
    }
    pub(super) fn api_deletion_details(&self, id: PresetId) -> Option<String> {
        use neuromita::character::character_definition;
        let catalog = self.api_ui.catalog.as_ref()?;
        let impact = catalog.deletion_impact(id);
        let mut lines = Vec::new();
        if impact.global {
            lines.push(self.t(tr::api_deletion_default()));
        }
        let roles = [
            tr::api_deletion_reply(),
            tr::api_deletion_reaction(),
            tr::api_deletion_initiative(),
        ];
        for (group, assignments) in [
            (tr::api_deletion_direct(), &impact.direct),
            (tr::api_deletion_inherited(), &impact.inherited),
        ] {
            let group = self.t(group);
            for (i, people) in assignments.iter().enumerate() {
                if people.is_empty() || assignments[..i].contains(people) {
                    continue;
                }
                let responsibilities = roles
                    .iter()
                    .zip(assignments)
                    .filter(|(_, other)| *other == people)
                    .map(|(role, _)| self.t(role.clone()))
                    .collect::<Vec<_>>()
                    .join(", ");
                let names = people
                    .iter()
                    .map(|id| self.t(character_definition(*id).name))
                    .collect::<Vec<_>>()
                    .join(", ");
                lines.push(format!("{responsibilities} ({group}) — {names}"));
            }
        }
        if !impact.fallback_sources.is_empty() {
            lines.push(format!(
                "{} — {}",
                self.t(tr::api_deletion_fallbacks()),
                impact.fallback_sources.join(", ")
            ));
        }
        if impact.has_assignments() {
            let plan = catalog.deletion(id)?;
            let notice = match plan.replacement {
                Some(next) => {
                    let preset = catalog.records.iter().find(|p| p.id == next)?;
                    format!(
                        "{} «{}» (#{})",
                        self.t(tr::api_deletion_move()),
                        preset.name,
                        next.0
                    )
                }
                None => self.t(tr::api_deletion_clear()),
            };
            lines.push(notice);
        }
        if impact.last {
            lines.push(self.t(tr::api_deletion_last()));
        }
        Some(lines.join("\n\n"))
    }

    pub(super) fn api_delete_requires_consent(&self, id: PresetId) -> bool {
        self.api_ui
            .catalog
            .as_ref()
            .is_none_or(|catalog| catalog.deletion_impact(id).requires_consent())
    }

    pub(super) fn api_deletion_plan(
        &self,
        id: PresetId,
    ) -> Option<neuromita::settings::PresetDeletion> {
        self.api_ui.catalog.as_ref()?.deletion(id)
    }

    pub(super) fn api_toggle_delete_confirmation(
        &mut self,
        scope: ApiActionScope,
        id: PresetId,
        observed: bool,
    ) {
        if self.api_action_current(scope)
            && self.api_live()
            && self.api_ui.delete() == Some(id)
            && self.api_delete_requires_consent(id)
            && self.api_ui.delete_checked() == observed
            && self.api_ui.can_delete(id)
        {
            self.api_ui.confirmed_delete = if observed {
                None
            } else {
                self.api_deletion_plan(id)
            };
            self.api_ui.retire_actions();
        }
    }
    pub(super) fn api_confirm_delete(&mut self, scope: ApiActionScope, id: PresetId) {
        if self.api_action_current(scope)
            && self.api_live()
            && self.api_ui.delete() == Some(id)
            && self.api_ui.can_delete(id)
            && let Some(plan) = self.api_deletion_plan(id)
            && (!self.api_delete_requires_consent(id) || self.api_ui.confirmed_delete == Some(plan))
        {
            self.api_mutate(Action::Delete(plan));
        }
    }
    pub(super) fn api_cancel_delete(&mut self, scope: ApiActionScope, id: PresetId) {
        if self.api_action_current(scope) && self.api_ui.delete() == Some(id) {
            self.api_ui.set_delete(None);
        }
    }
    pub(super) fn api_cancel_switch(&mut self, scope: ApiActionScope, target: Target) {
        if self.api_action_current(scope) && self.api_ui.target() == Some(target) {
            self.api_ui.set_target(None);
        }
    }
    pub(super) fn api_cancel_check_at(&mut self, nav: u64, ticket: u64) {
        if self.api_visible_scope(nav) && self.api_ui.checking() == Some(ticket) {
            self.api_cancel_check();
        }
    }
    pub(super) fn api_draft_scope(&self, nav: u64, draft: u64) -> bool {
        self.api_scope(nav) && self.api_ui.selected.is_some() && self.api_ui.draft.epoch() == draft
    }
    pub(super) fn api_field_edit(
        &mut self,
        nav: u64,
        draft: u64,
        field: Field,
    ) -> Option<&mut TextEdit> {
        if !self.api_draft_scope(nav, draft)
            || field == Field::Key
            || self.api_ui.draft.pipeline_dialog.is_some()
            || self.api_ui.draft.parameters.dialog.is_some()
        {
            return None;
        }
        let generation = matches!(field, Field::Timeout | Field::Retries);
        if self.api_ui.generation != generation
            || (field != Field::Name && self.api_ui.draft.template.is_empty())
        {
            return None;
        }
        self.api_ui.draft.field_edit(draft, field)
    }
    pub(super) fn api_connection_edit_scope(&self, nav: u64, draft: u64) -> bool {
        self.api_draft_scope(nav, draft)
            && !self.api_ui.generation
            && !self.api_ui.draft.template.is_empty()
            && self.api_ui.draft.pipeline_dialog.is_none()
            && self.api_ui.draft.parameters.dialog.is_none()
    }
    pub(super) fn api_select_editor_tab(&mut self, scope: ApiActionScope, generation: bool) {
        if self.api_visible_scope(scope.navigation)
            && self.api_action_scope() == scope
            && self.api_ui.probe_result().is_none()
            && self.api_ui.draft.pipeline_dialog.is_none()
            && self.api_ui.draft.parameters.dialog.is_none()
            && self.api_ui.generation != generation
        {
            self.api_ui.generation = generation;
            self.api_ui.close_popups();
        }
    }
    pub(super) fn api_provider_link_at(
        &mut self,
        scope: ApiActionScope,
        url: &'static str,
        tx: &mut rune::Tx,
    ) {
        if !self.api_action_current(scope)
            || self.api_ui.generation
            || !url.starts_with("https://")
            || !self.api_ui.provider().is_some_and(|p| {
                p.models_url == url || p.credentials_url == url || p.documentation == url
            })
        {
            return;
        }
        if tx.open_url(url).is_err() {
            self.api_ui.error = Some(self.t(tr::api_unavailable()));
        }
    }
    pub(super) fn api_section_scope(&self, nav: u64, draft: u64, key: &'static str) -> bool {
        self.api_connection_edit_scope(nav, draft)
            && self.settings_ui.expanded.get(key).copied().unwrap_or(false)
    }
    pub(super) fn api_pipeline_scope(&self, nav: u64, draft: u64, row: u64) -> bool {
        self.api_draft_scope(nav, draft)
            && !self.api_ui.generation
            && self
                .api_ui
                .draft
                .pipeline_dialog
                .as_ref()
                .is_some_and(|d| d.epoch() == row)
    }
    pub fn api_check(&mut self) {
        if self.preview || !matches!(self.connection, super::state::Connection::Connected(_)) {
            return;
        }
        let (Some(id), Some(probe)) = (self.api_ui.selected, self.api_ui.probe()) else {
            return;
        };
        let Some(ticket) = self.api_ui.begin_check(id) else {
            return;
        };
        if !self.dispatch(Command::CheckPreset(ticket, id, probe)) {
            self.api_ui.operations.reject_dispatch(ticket);
        }
    }
    pub fn api_cancel_check(&mut self) {
        if let Some(ticket) = self.api_ui.cancel_check() {
            self.dispatch(Command::CancelPresetCheck(ticket));
        }
    }
    pub fn api_mutate(&mut self, action: Action) {
        if !self.api_live() {
            return;
        }
        let kind = match &action {
            Action::Save(id, ..) => Mutation::Save {
                id: *id,
                follow_up: self.api_ui.target,
            },
            Action::Create => Mutation::Create,
            Action::Delete(plan) => Mutation::Delete(plan.id),
            Action::Move(id, step) => Mutation::Move(*id, *step),
            Action::Activate(id) => Mutation::Activate(*id),
            Action::Vision(..) => Mutation::Vision,
        };
        let Some(ticket) = self.api_ui.begin(kind) else {
            return;
        };
        if !self.dispatch(Command::PresetEditor(ticket, action)) {
            self.api_ui.operations.reject_dispatch(ticket);
        }
    }
    pub fn api_request_target(&mut self, target: Target) {
        if self.api_ui.busy()
            || matches!(target, Target::Select(id) if self.api_ui.selected == Some(id))
        {
            return;
        }
        match target {
            Target::Select(id) if !self.api_ui.contains(id) => return,
            Target::Create if !self.api_live() => return,
            _ => {}
        }
        if self.api_ui.dirty() {
            self.api_ui.set_target(Some(target));
            return;
        }
        self.api_apply_target(target);
    }
    fn api_apply_target(&mut self, target: Target) {
        match target {
            Target::Select(id) => self.api_ui.select(id),
            Target::Create => self.api_mutate(Action::Create),
        }
    }
    pub fn api_discard_switch(&mut self) {
        let Some(target) = self.api_ui.target() else {
            return;
        };
        if self.api_ui.busy() {
            return;
        }
        if matches!(target, Target::Select(id) if !self.api_ui.contains(id))
            || (matches!(target, Target::Create) && !self.api_live())
        {
            self.api_ui.set_target(None);
            return;
        }
        self.api_ui.discard();
        self.api_apply_target(target);
    }
    pub fn api_save(&mut self) {
        if self.preview || !matches!(self.connection, super::state::Connection::Connected(_)) {
            return;
        }
        if !self.api_ui.dirty() || self.api_ui.busy() || self.api_ui.conflict() {
            return;
        }
        if let Some(id) = self.api_ui.selected {
            match self.api_ui.edit() {
                Ok(edit) => self.api_mutate(Action::Save(id, self.api_ui.revision, edit)),
                Err(_) => self.api_ui.error = Some(self.t(tr::api_invalid())),
            }
        }
    }
}

pub fn fixture() -> PresetsView {
    let records = [
        (
            1,
            "Google AI Studio",
            "gemini",
            "google",
            "gemini-2.5-flash",
        ),
        (
            2,
            "OpenRouter",
            "openrouter",
            "openrouter",
            "openai/gpt-4o-mini",
        ),
        (
            3,
            "Пользовательский API",
            "compatible",
            "openai",
            "local-model",
        ),
        (4, "Ollama", "ollama", "ollama", "llama3.1"),
        (5, "LM Studio", "lmstudio", "lmstudio", "local-model"),
    ]
    .into_iter()
    .map(|(id, name, template_id, provider, model)| {
        let t = PresetsPresenter::template(template_id).expect("preview provider");
        PresetView {
            parameters: None,
            id: PresetId(id),
            configured: true,
            name: name.into(),
            model: model.into(),
            provider,
            endpoint: t.endpoint,
            credential: "none".into(),
            api_key: None,
            reserve_keys: Vec::new(),
            distribute_keys: false,
            fallbacks: Vec::new(),
            routing: (template_id == "openrouter").then(Default::default),
            credential_error: None,
            output_token_wire_key: match template_id {
                "gemini" => "maxOutputTokens",
                _ => "max_tokens",
            },
            template_id,
            send_temperature: t.send_temperature,
            send_max_output_tokens: t.send_max_output_tokens,
            temperature: t.temperature,
            max_output_tokens: t.max_output_tokens,
            timeout_ms: t.timeout_ms,
            stream: false,
            max_retries: 2,
            transforms: t.protocol.base_transforms(),
            advanced_values: Default::default(),
        }
    })
    .collect();
    PresetsView {
        assignments: Default::default(),
        revision: 1,
        records,
        providers: PresetsPresenter::providers(),
        parameters: PresetsPresenter::parameters(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use neuromita::generation::{MessageTransform, MessageTransformKind};

    fn editor() -> ApiUi {
        let mut ui = ApiUi::default();
        ui.observe(fixture());
        ui
    }

    #[test]
    fn pipeline_edits_are_transactional_and_keep_imported_parameters() {
        let mut ui = editor();
        ui.select(PresetId(4));
        ui.draft.transforms = vec![MessageTransform::EnsureLastMessageUser {
            fallback_user_text: "custom".into(),
        }];
        ui.open_pipeline();
        let dialog = ui.draft.pipeline_dialog.as_mut().unwrap();
        assert!(
            !dialog
                .available()
                .any(|k| k == MessageTransformKind::EnsureLastMessageUser)
        );
        dialog.choose(MessageTransformKind::EnsureAlternatingRoles);
        dialog.add();
        dialog.move_selected(-1);
        assert_eq!(
            dialog.items[0].kind(),
            MessageTransformKind::EnsureAlternatingRoles
        );
        ui.close_popups();
        assert_eq!(ui.draft.transforms.len(), 1);
        ui.open_pipeline();
        let dialog = ui.draft.pipeline_dialog.as_mut().unwrap();
        dialog.choose(MessageTransformKind::EnsureAlternatingRoles);
        dialog.add();
        dialog.move_selected(-1);
        ui.accept_pipeline();
        assert_eq!(
            ui.draft.transforms[1],
            MessageTransform::EnsureLastMessageUser {
                fallback_user_text: "custom".into()
            }
        );
        assert!(ui.dirty());
        assert_eq!(
            ui.edit().unwrap().connection.unwrap().transforms,
            Some(ui.draft.transforms.clone())
        );
        ui.open_pipeline();
        ui.reset_pipeline();
        ui.accept_pipeline();
        assert!(ui.draft.transforms.is_empty());
        assert!(!ui.dirty());
    }

    #[test]
    fn pipeline_draft_detects_conflicting_catalog_update() {
        let mut ui = editor();
        ui.select(PresetId(4));
        ui.open_pipeline();
        ui.draft.pipeline_dialog.as_mut().unwrap().add();
        let mut changed = fixture();
        changed.revision = 2;
        changed.records[3].transforms = vec![MessageTransform::EnsureAlternatingRoles];
        ui.observe(changed);
        assert!(ui.draft.pipeline_dialog.is_some());
        ui.accept_pipeline();
        assert!(ui.conflict());
        assert_eq!(
            ui.draft.transforms[0].kind(),
            MessageTransformKind::NormalizeSystemMessages
        );
    }

    #[test]
    fn draft_survives_unrelated_catalog_revision() {
        let mut ui = editor();
        ui.set(Field::Name, "draft");
        let mut catalog = fixture();
        catalog.revision = 2;
        catalog.records[1].name = "other".into();
        assert!(ui.observe(catalog));
        assert_eq!(ui.value(Field::Name), "draft");
        assert_eq!(ui.revision, 2);
        assert!(!ui.conflict());
    }

    #[test]
    fn conflicting_revision_preserves_draft_until_discard() {
        let mut ui = editor();
        ui.set(Field::Name, "draft");
        let mut catalog = fixture();
        catalog.revision = 2;
        catalog.records[0].name = "external".into();
        ui.observe(catalog);
        assert!(ui.conflict());
        assert_eq!(ui.value(Field::Name), "draft");
        ui.discard();
        assert_eq!(ui.value(Field::Name), "external");
        assert!(!ui.conflict());
    }

    #[test]
    fn only_matching_acknowledgement_replaces_draft() {
        let mut ui = editor();
        ui.set(Field::Name, "draft");
        let ticket = ui
            .begin(Mutation::Save {
                id: ui.selected.unwrap(),
                follow_up: None,
            })
            .unwrap();
        ui.complete(ticket + 1, Err("stale".into()));
        assert!(ui.busy());
        assert!(ui.error.is_none());
        ui.complete(ticket, Err("disk error".into()));
        assert!(!ui.busy());
        assert_eq!(ui.value(Field::Name), "draft");
        assert_eq!(ui.error.as_deref(), Some("disk error"));
    }

    #[test]
    fn unchanged_key_preserves_credential_reference() {
        let mut ui = editor();
        let mut c = fixture();
        c.revision = 2;
        c.records[0].credential = "env:TEST_API_KEY".into();
        ui.observe(c);
        ui.set(Field::Name, "rename");
        let edit = ui.edit().unwrap();
        assert!(edit.key.is_none());
        assert!(edit.connection.unwrap().credential.is_some());
        ui.set(Field::Key, "replacement");
        assert!(ui.edit().unwrap().key.is_some());
    }

    #[test]
    fn url_editor_updates_model_and_roundtrips_local_address() {
        let mut ui = editor();
        ui.set(Field::Model, "changed-model");
        assert!(
            ui.display_url()
                .ends_with("/models/changed-model:generateContent")
        );
        ui.set(Field::Model, "");
        ui.choose_template("ollama");
        assert_eq!(ui.value(Field::Model), "llama3.1");
        assert_eq!(
            ui.display_url(),
            "http://127.0.0.1:11434/v1/chat/completions"
        );
        ui.set(
            Field::Endpoint,
            "https://localhost:9000/proxy/v1/chat/completions",
        );
        ui.normalize_local_paste();
        assert_eq!(ui.value(Field::Scheme), "s");
        assert_eq!(ui.value(Field::Endpoint), "localhost:9000/proxy");
        assert_eq!(
            ui.edit().unwrap().connection.unwrap().endpoint,
            "https://localhost:9000/proxy/v1/chat/completions"
        );
    }

    #[test]
    fn new_gemini_model_selects_profile_but_explicit_schema_is_not_replaced() {
        let mut ui = editor();
        ui.select(PresetId(4));
        ui.set(Field::Model, "gemini-2.5-pro");
        ui.choose_template("gemini");
        assert_eq!(
            ui.draft.parameters.edit().unwrap().schema.id,
            "google-budget-pro"
        );
        ui.set(Field::Model, "gemini-2.5-flash-lite");
        ui.model_changed();
        assert_eq!(
            ui.draft.parameters.edit().unwrap().schema.id,
            "google-budget-lite"
        );
        let mut schema = ui.draft.parameters.edit().unwrap().schema;
        schema.revision += 1;
        ui.draft.parameters.replace(schema.clone()).unwrap();
        ui.set(Field::Model, "gemini-3.1-flash-lite");
        ui.model_changed();
        assert_eq!(ui.draft.parameters.edit().unwrap().schema, schema);
    }
    #[test]
    fn schema_draft_loads_without_marking_preset_dirty() {
        let ui = editor();
        let document = ui.draft.parameters.edit().unwrap();
        assert_eq!(document.values["top_p"], serde_json::json!(1.0));
        assert!(!document.enabled.contains("top_p"));
        assert!(!ui.dirty());
    }
}
