use super::State;
use crate::desktop::features::dataset::{BrowserChange, BrowserField, DatasetFeature};
use crate::desktop_common::contracts::{
    Command,
    dataset::{Action as DatasetAction, Query},
};
use neuromita::finetune::{Rating, SampleId};

impl State {
    pub fn dataset(&self) -> &DatasetFeature {
        &self.dataset_ui
    }
    pub fn dataset_scope(&self) -> u64 {
        self.dataset_ui.epoch()
    }
    fn dataset_scope_current(&self, scope: u64) -> bool {
        self.engine_live()
            && self.mount().settings()
                == Some(crate::desktop::settings_state::Tab::Section(
                    neuromita::settings::SettingsArea::Datasets,
                ))
            && self.dataset_ui.admits(scope)
    }
    pub fn dataset_admits(&self, scope: u64) -> bool {
        self.dataset_scope_current(scope) && self.dataset_ui.browser().is_none()
    }
    pub fn dataset_browser_admits(&self, scope: u64) -> bool {
        self.dataset_scope_current(scope) && self.dataset_ui.browser().is_some()
    }
    pub fn dataset_draft_edit(&mut self, scope: u64, limit: bool) -> Option<&mut rune::TextEdit> {
        if !self.dataset_admits(scope) {
            return None;
        }
        self.dataset_ui.edit_draft(scope, limit)
    }
    pub fn toggle_dataset_draft(&mut self, scope: u64, limit: bool) {
        if self.dataset_admits(scope) {
            self.dataset_ui.toggle_draft(scope, limit);
        }
    }
    pub fn reset_dataset_draft(&mut self, scope: u64) {
        if self.dataset_admits(scope) {
            self.dataset_ui.reset_draft(scope);
        }
    }
    pub fn dataset_browser_edit(
        &mut self,
        scope: u64,
        field: BrowserField,
    ) -> Option<&mut rune::TextEdit> {
        if !self.dataset_browser_admits(scope) {
            return None;
        }
        self.dataset_ui.edit_browser(scope, field)
    }
    pub fn change_dataset_browser(&mut self, scope: u64, change: BrowserChange) {
        if self.dataset_browser_admits(scope) && self.dataset_ui.change_browser(scope, change) {
            self.dataset_rating_combo.retire();
        }
    }
    pub fn close_dataset_browser(&mut self, session: uuid::Uuid) {
        if self.dataset_ui.close_browser(session) {
            self.dataset_rating_combo.retire();
        }
    }
    pub fn reset_dataset_browser(&mut self, scope: u64) {
        if self.dataset_browser_admits(scope) && self.dataset_ui.reset_browser(scope) {
            self.dataset_rating_combo.retire();
            self.apply_dataset_filters();
        }
    }
    pub fn dataset_rating_state(
        &self,
    ) -> &crate::desktop::components::scoped_combobox::ScopedComboboxState {
        &self.dataset_rating_combo
    }
    pub fn dataset_rating_access(
        &mut self,
        scope: u64,
    ) -> Option<&mut crate::desktop::components::scoped_combobox::ScopedComboboxState> {
        if !self.dataset_browser_admits(scope) || !self.dataset_ui.browser_editable() {
            return None;
        }
        Some(&mut self.dataset_rating_combo)
    }
    pub fn dataset_page(&mut self, scope: u64, query: Query) {
        if self.dataset_browser_admits(scope)
            && self.dataset_ui.browser_applied()
            && self
                .dataset_active()
                .is_some_and(|v| v.query.filters == query.filters)
        {
            self.dataset_query(DatasetAction::Refresh, query);
        }
    }
    pub fn rate_dataset_sample(&mut self, scope: u64, id: SampleId, rating: Rating) {
        if !self.dataset_browser_admits(scope) || !self.dataset_ui.sample_allowed(id) {
            return;
        }
        let Some(directory) = self.dataset_active().map(|v| v.directory.clone()) else {
            return;
        };
        self.dataset_action(DatasetAction::Rate {
            directory,
            id,
            rating,
        });
    }
    pub fn review_dataset_delete(&mut self, scope: u64, id: SampleId) {
        if self.dataset_browser_admits(scope)
            && self.dataset_ui.sample_allowed(id)
            && self.dataset_ui.clear_allowed()
        {
            self.change_dataset_browser(scope, BrowserChange::ReviewDelete(id));
        }
    }
    pub fn confirm_dataset_delete(&mut self, scope: u64, id: SampleId) {
        if !self.dataset_browser_admits(scope)
            || !self.dataset_ui.clear_allowed()
            || !self
                .dataset_ui
                .browser()
                .is_some_and(|b| b.delete == Some(id) && b.preview.is_none())
        {
            return;
        }
        let Some(v) = self
            .dataset_active()
            .filter(|v| v.samples.rows.iter().any(|r| r.id == id))
        else {
            return;
        };
        self.dataset_action(DatasetAction::Delete {
            directory: v.directory.clone(),
            id,
        });
    }
    pub fn cancel_dataset_clear(&mut self, scope: u64) {
        if self.dataset_admits(scope) {
            self.dataset_ui.cancel_clear(scope);
        }
    }
    pub fn begin_dataset_export_dialog(&mut self, scope: u64) -> Option<uuid::Uuid> {
        if !self.dataset_browser_admits(scope) {
            return None;
        }
        self.dataset_ui.begin_export_dialog()
    }
    pub fn finish_dataset_export_dialog(
        &mut self,
        ticket: uuid::Uuid,
        result: Result<Option<std::path::PathBuf>, String>,
    ) {
        let Some(format) = self.dataset_ui.finish_export_dialog(ticket) else {
            return;
        };
        match result {
            Ok(Some(path)) => self.export_dataset(format, path),
            Ok(None) => {}
            Err(e) => self.dataset_ui.export_dialog_error(e),
        }
    }

    pub fn choose_dataset_folder(&mut self, tx: &mut rune::Tx) {
        use super::super::settings_state::Tab;
        if !self.engine_live()
            || self.mount().settings()
                != Some(Tab::Section(neuromita::settings::SettingsArea::Datasets))
            || self.dataset_ui.browser().is_some()
        {
            tx.live_only();
            return;
        }
        let Some(ticket) = self.dataset_ui.begin_folder() else {
            tx.live_only();
            return;
        };
        tx.open_folder(
            rune::FileDialogOptions::default(),
            move |s: &mut State, result, tx| {
                // Cancel/error retains the original draft, as before. Navigation and intervening edits fence the answer.
                if !s.dataset_ui.finish_folder(ticket, result.ok().flatten()) {
                    tx.live_only();
                }
            },
        );
    }
    pub fn dataset_active(
        &self,
    ) -> Option<&crate::desktop_common::contracts::dataset::ActiveDataset> {
        self.dataset_ui.active()
    }
    pub fn dataset_query(
        &mut self,
        action: DatasetAction,
        query: crate::desktop_common::contracts::dataset::Query,
    ) {
        let ticket = uuid::Uuid::new_v4();
        if self.engine_live()
            && !self.dataset_ui.busy()
            && self.dispatch(Command::Dataset(ticket, action, query))
        {
            self.dataset_ui.begin_query(ticket);
            self.dataset_rating_combo.retire();
        }
    }
    pub fn dataset_action(&mut self, action: DatasetAction) {
        let query = self
            .dataset_active()
            .map(|v| v.query.clone())
            .unwrap_or_default();
        self.dataset_query(action, query);
    }
    pub fn review_dataset_clear(&mut self) {
        if self.dataset_ui.busy() || !self.dataset_ui.clear_allowed() {
            return;
        }
        let Some(active) = self.dataset_active() else {
            return;
        };
        self.dataset_action(DatasetAction::ReviewClear {
            directory: active.directory.clone(),
        });
        if self.dataset_ui.busy() {
            self.dataset_ui.mark_clear_review();
        }
    }
    pub fn confirm_dataset_clear(
        &mut self,
        directory: &std::path::Path,
        revision: &neuromita::finetune::DatasetRevision,
    ) {
        if !self.dataset_ui.clear() || self.dataset_ui.busy() || !self.dataset_ui.clear_allowed() {
            return;
        }
        if !self.dataset_active().is_some_and(|active| {
            active.directory == directory && active.clear_revision.as_ref() == Some(revision)
        }) {
            return;
        }
        self.dataset_action(DatasetAction::Clear {
            directory: directory.to_owned(),
            revision: revision.clone(),
        });
    }
    pub fn refresh_dataset(&mut self) {
        self.dataset_action(DatasetAction::Refresh);
    }
    pub fn save_dataset(&mut self) {
        let draft = self.dataset_ui.draft();
        if draft.conflict || !draft.dirty() {
            return;
        }
        if let (Some(expected), Ok(next)) = (draft.base.clone(), draft.value()) {
            self.dataset_action(DatasetAction::Save { expected, next });
        }
    }
    pub fn open_dataset_browser(&mut self) {
        if self.engine_live() && self.dataset_ui.open_browser() {
            self.dataset_rating_combo.retire();
        }
    }
    pub fn inspect_dataset_sample(&mut self, id: neuromita::finetune::SampleId) {
        if self.dataset_ui.busy() || !self.dataset_ui.sample_allowed(id) {
            return;
        }
        let Some(active) = self
            .dataset_active()
            .filter(|v| v.samples.rows.iter().any(|r| r.id == id))
        else {
            return;
        };
        self.dataset_action(DatasetAction::Inspect {
            directory: active.directory.clone(),
            id,
        });
        if self.dataset_ui.busy() {
            self.dataset_ui.mark_preview(id);
        }
    }
    pub fn apply_dataset_filters(&mut self) {
        if (self.dataset_ui.browser_editable() || self.dataset_active().is_none())
            && let Some(filters) = self.dataset_ui.browser().and_then(|b| b.filters().ok())
        {
            self.dataset_query(
                DatasetAction::Refresh,
                crate::desktop_common::contracts::dataset::Query { filters, offset: 0 },
            );
        }
    }
    pub fn export_dataset(
        &mut self,
        format: neuromita::finetune::ExportFormat,
        path: std::path::PathBuf,
    ) {
        if !self.engine_live() || self.dataset_ui.busy() || !self.dataset_ui.browser_applied() {
            return;
        }
        let Some(active) = self.dataset_active() else {
            return;
        };
        let ticket = uuid::Uuid::new_v4();
        if self.dispatch(Command::ExportDataset(
            ticket,
            format,
            path,
            active.directory.clone(),
            active.query.filters.clone(),
        )) {
            self.dataset_ui.begin_export(ticket);
            self.dataset_rating_combo.retire();
        }
    }
}
