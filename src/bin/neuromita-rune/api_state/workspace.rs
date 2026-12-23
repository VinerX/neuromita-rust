//! Read projection and native editor bindings for the API workspace.
use super::{ApiActionScope, ApiUi, Field, Flag, State, Target};
use neuromita::{
    generation::PresetId,
    presentation::{PresetParameterOption, PresetsPresenter, ProviderOption},
};
use rune::{Key, KeyEvent, SecretInput, TextEdit, Tx};

#[derive(Clone, Copy)]
pub(in crate::desktop) struct PresetCardRead<'a> {
    pub id: PresetId,
    pub name: &'a str,
    pub model: &'a str,
    pub endpoint: &'a str,
    pub provider: &'static str,
    pub icon: &'static str,
    pub configured: bool,
}

pub(in crate::desktop) struct ApiWorkspaceRead<'a> {
    ui: &'a ApiUi,
    pub selected: Option<PresetId>,
    pub active: Option<PresetId>,
    pub busy: bool,
    pub live: bool,
    pub generation: bool,
    pub draft_epoch: u64,
    pub template: &'a str,
    pub provider: Option<&'a ProviderOption>,
    pub providers: &'a [ProviderOption],
    pub parameters: &'a [PresetParameterOption],
    pub search: &'a TextEdit,
    pub sidebar_ratio: f32,
    pub key: &'a SecretInput,
    pub provider_open: bool,
    pub provider_epoch: u64,
    pub pipeline_count: usize,
    pub credential_error: bool,
    pub catalog_present: bool,
}
impl<'a> ApiWorkspaceRead<'a> {
    pub fn field(&self, field: Field) -> &'a TextEdit {
        self.ui.field(field)
    }
    pub fn field_dirty(&self, field: Field) -> bool {
        self.ui.field_dirty(field)
    }
    pub fn flag(&self, flag: Flag) -> bool {
        self.ui.flag(flag)
    }
    pub fn display_url(&self) -> String {
        self.ui.display_url()
    }
    pub fn dirty(&self) -> bool {
        self.ui.dirty()
    }
    pub fn checking(&self) -> Option<u64> {
        self.ui.checking()
    }
    pub fn can_check(&self) -> bool {
        self.ui.can_check()
    }
    pub fn can_save(&self) -> bool {
        !self.ui.conflict() && self.ui.edit().is_ok()
    }
    pub fn vision_route(&self) -> Option<(u64, Option<PresetId>)> {
        self.ui
            .catalog
            .as_ref()
            .map(|catalog| (catalog.revision, catalog.assignments.vision))
    }
    pub fn menu(&self) -> Option<PresetId> {
        self.ui.menu()
    }
    pub fn delete(&self) -> Option<PresetId> {
        self.ui.delete()
    }
    pub fn delete_checked(&self) -> bool {
        self.ui.delete_checked()
    }
    pub fn target(&self) -> Option<Target> {
        self.ui.target()
    }
    pub fn preset_cards(&self) -> impl ExactSizeIterator<Item = PresetCardRead<'a>> + 'a {
        let records = self
            .ui
            .catalog
            .as_ref()
            .map(|catalog| catalog.records.as_slice())
            .unwrap_or_default();
        let providers = self.providers;
        records.iter().map(move |record| PresetCardRead {
            id: record.id,
            name: &record.name,
            model: &record.model,
            endpoint: &record.endpoint,
            provider: record.provider,
            configured: record.configured,
            icon: providers
                .iter()
                .find(|provider| provider.id == record.template_id)
                .map(|provider| provider.icon)
                .unwrap_or(record.provider),
        })
    }
}

pub(in crate::desktop) enum ProviderIntent<'a> {
    Toggle,
    Close,
    Choose(&'a str),
}

impl State {
    pub(in crate::desktop) fn api_workspace_read(&self) -> ApiWorkspaceRead<'_> {
        let ui = &self.api_ui;
        ApiWorkspaceRead {
            ui,
            selected: ui.selected,
            active: self.character_active_preset(),
            busy: ui.busy(),
            live: self.api_live(),
            generation: ui.generation,
            draft_epoch: ui.draft.epoch(),
            template: &ui.draft.template,
            provider: ui.provider(),
            providers: ui
                .catalog
                .as_ref()
                .map(|c| c.providers.as_slice())
                .unwrap_or_default(),
            parameters: ui
                .catalog
                .as_ref()
                .map(|c| c.parameters.as_slice())
                .unwrap_or_default(),
            search: &ui.search,
            sidebar_ratio: ui.sidebar_ratio,
            key: &ui.draft.key,
            provider_open: ui.draft.provider_select.is_open(),
            provider_epoch: ui.draft.provider_select.epoch(),
            pipeline_count: ui.draft.transforms.len(),
            credential_error: ui.record().is_some_and(|p| p.credential_error.is_some()),
            catalog_present: ui.catalog.is_some(),
        }
    }
    pub(in crate::desktop) fn api_search_at(
        &mut self,
        scope: ApiActionScope,
    ) -> Option<&mut TextEdit> {
        self.api_action_current(scope)
            .then_some(&mut self.api_ui.search)
    }
    pub(in crate::desktop) fn api_resize_at(&mut self, navigation: u64, ratio: f32) {
        if self.api_visible_scope(navigation) && ratio.is_finite() {
            self.api_ui.sidebar_ratio = ratio;
        }
    }
    pub(in crate::desktop) fn api_discard_at(&mut self, scope: ApiActionScope) {
        if self.api_action_current(scope) {
            self.api_ui.discard();
        }
    }
    pub(in crate::desktop) fn api_switch_at(
        &mut self,
        scope: ApiActionScope,
        target: Target,
        save: bool,
    ) {
        if self.api_action_current(scope) && self.api_ui.target() == Some(target) {
            if save {
                self.api_save();
            } else {
                self.api_discard_switch();
            }
        }
    }
    pub(in crate::desktop) fn api_secret_at(
        &mut self,
        nav: u64,
        draft: u64,
    ) -> Option<&mut SecretInput> {
        self.api_connection_edit_scope(nav, draft)
            .then_some(&mut self.api_ui.draft.key)
    }
    pub(in crate::desktop) fn api_reveal_at(&mut self, nav: u64, draft: u64, observed: bool) {
        if let Some(key) = self.api_secret_at(nav, draft)
            && key.is_revealed() == observed
        {
            key.toggle_visibility();
        }
    }
    pub(in crate::desktop) fn api_model_changed_at(&mut self, nav: u64, draft: u64) {
        if self.api_connection_edit_scope(nav, draft) {
            self.api_ui.model_changed();
        }
    }
    pub(in crate::desktop) fn api_provider_intent(
        &mut self,
        nav: u64,
        draft: u64,
        popup: u64,
        intent: ProviderIntent<'_>,
    ) {
        if !self.api_draft_scope(nav, draft)
            || self.api_ui.generation
            || self.api_ui.draft.pipeline_dialog.is_some()
            || self.api_ui.draft.parameters.dialog.is_some()
        {
            return;
        }
        match intent {
            ProviderIntent::Toggle => self.api_ui.draft.provider_select.toggle_at(popup),
            ProviderIntent::Close => self.api_ui.draft.provider_select.close_at(popup),
            ProviderIntent::Choose(id) => {
                if (id == "none"
                    || self
                        .api_ui
                        .catalog
                        .as_ref()
                        .is_some_and(|c| c.providers.iter().any(|p| p.id == id && p.supported)))
                    && self.api_ui.draft.provider_select.accept(popup)
                {
                    self.api_ui
                        .choose_template(if id == "none" { "" } else { id });
                }
            }
        }
    }
    fn api_local_endpoint_scope(&self, nav: u64, draft: u64) -> bool {
        self.api_connection_edit_scope(nav, draft)
            && PresetsPresenter::local_request_path(&self.api_ui.draft.template).is_some()
    }
    pub(in crate::desktop) fn api_endpoint_paste_at(
        &mut self,
        nav: u64,
        draft: u64,
        content: &str,
        tx: &mut Tx,
    ) -> bool {
        if !self.api_local_endpoint_scope(nav, draft) {
            return false;
        }
        let Some((secure, address)) =
            PresetsPresenter::local_endpoint_parts(&self.api_ui.draft.template, content.trim())
        else {
            return false;
        };
        self.api_ui
            .field_mut(Field::Scheme)
            .replace_text(if secure { "s" } else { "" });
        let edit = self.api_ui.field_mut(Field::Endpoint);
        edit.replace_text(address);
        let end = edit.text.len();
        edit.set_selection(end, end);
        tx.focus("api-url-address", true);
        true
    }
    pub(in crate::desktop) fn api_endpoint_key_at(
        &mut self,
        nav: u64,
        draft: u64,
        field: Field,
        event: &KeyEvent,
        tx: &mut Tx,
    ) -> bool {
        if !self.api_local_endpoint_scope(nav, draft)
            || !matches!(field, Field::Scheme | Field::Endpoint)
        {
            return false;
        }
        let edit = self.api_ui.field(field);
        if edit.anchor != edit.focus {
            return false;
        }
        if event.is_command('c') {
            if let Some(endpoint) = self.api_ui.endpoint() {
                tx.copy(endpoint);
            }
            return true;
        }
        if event.mods.cmd || event.mods.shift || event.mods.alt {
            return false;
        }
        if field == Field::Endpoint
            && edit.focus == 0
            && matches!(event.key, Key::Left | Key::Backspace)
        {
            let edit = self.api_ui.field_mut(Field::Scheme);
            if matches!(event.key, Key::Backspace) {
                edit.replace_text("");
            }
            let end = edit.text.len();
            edit.set_selection(end, end);
            tx.focus("api-url-scheme", true);
            return true;
        }
        if field == Field::Scheme
            && edit.focus == edit.text.len()
            && matches!(event.key, Key::Right)
        {
            self.api_ui.field_mut(Field::Endpoint).set_selection(0, 0);
            tx.focus("api-url-address", true);
            return true;
        }
        false
    }
    pub(in crate::desktop) fn api_endpoint_changed_at(
        &mut self,
        nav: u64,
        draft: u64,
        field: Field,
        tx: &mut Tx,
    ) {
        if !self.api_local_endpoint_scope(nav, draft) {
            return;
        }
        match field {
            Field::Endpoint => self.api_ui.normalize_local_paste(),
            Field::Scheme => {
                let secure = self.api_ui.field(Field::Scheme).text.contains('s');
                self.api_ui
                    .field_mut(Field::Scheme)
                    .replace_text(if secure { "s" } else { "" });
                if secure {
                    self.api_ui.field_mut(Field::Endpoint).set_selection(0, 0);
                    tx.focus("api-url-address", true);
                }
            }
            _ => {}
        }
    }
    pub(in crate::desktop) fn api_pipeline_open_at(&mut self, nav: u64, draft: u64) {
        if self.api_section_scope(nav, draft, "api-advanced")
            && PresetsPresenter::pipeline_editable(&self.api_ui.draft.template)
        {
            self.api_ui.open_pipeline();
        }
    }
    pub(in crate::desktop) fn api_flag_at(
        &mut self,
        nav: u64,
        draft: u64,
        flag: Flag,
        observed: bool,
    ) {
        if self.api_draft_scope(nav, draft)
            && self.api_ui.generation
            && self.api_ui.draft.parameters.dialog.is_none()
            && self.api_ui.flag(flag) == observed
        {
            self.api_ui.toggle(flag);
        }
    }
}
