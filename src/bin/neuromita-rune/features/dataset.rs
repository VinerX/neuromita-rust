use crate::desktop_common::contracts::dataset::{ActiveDataset, DatasetView, Query};
use neuromita::finetune::{ExportFormat, SampleId};
use rune::TextEdit;
use uuid::Uuid;

#[derive(Clone, Copy, PartialEq, Eq)]
enum DatasetOperation {
    Query(Uuid),
    Export(Uuid),
}

pub(in crate::desktop) struct DatasetDraft {
    pub base: Option<Option<neuromita::finetune::FineTuneSettings>>,
    pub directory: TextEdit,
    pub max_records: TextEdit,
    pub enabled: bool,
    pub limited: bool,
    pub conflict: bool,
}
impl Default for DatasetDraft {
    fn default() -> Self {
        Self {
            base: None,
            directory: TextEdit::new(""),
            max_records: TextEdit::new("10000"),
            enabled: false,
            limited: false,
            conflict: false,
        }
    }
}
impl DatasetDraft {
    pub fn value(&self) -> Result<neuromita::finetune::FineTuneSettings, String> {
        use neuromita::finetune::{FineTuneSettings, Retention};
        let retention = if self.limited {
            Retention::limited(
                self.max_records
                    .text
                    .trim()
                    .parse()
                    .map_err(|_| "Invalid retention limit")?,
            )
            .map_err(|e| e.to_string())?
        } else {
            Retention::Unlimited
        };
        FineTuneSettings::new(self.directory.text.trim().into(), self.enabled, retention)
            .map_err(|e| e.to_string())
    }
    pub fn dirty(&self) -> bool {
        self.base
            .as_ref()
            .is_some_and(|base| self.value().ok().as_ref() != base.as_ref())
    }
    pub fn load(&mut self, view: &DatasetView) {
        self.base = Some(view.config.clone());
        let config = view.config.as_ref();
        self.enabled = config.is_some_and(|v| v.enabled);
        self.directory.replace_text(
            config
                .map_or(&view.default_directory, |v| &v.data_dir)
                .to_string_lossy(),
        );
        let limit = config.and_then(|v| v.retention.max_records());
        self.limited = limit.is_some();
        self.max_records
            .replace_text(limit.unwrap_or(10000).to_string());
        self.conflict = false;
    }
    pub fn observe(&mut self, view: &DatasetView) {
        if self.base.as_ref() == Some(&view.config) {
            return;
        }
        if self.base.is_none() || !self.dirty() || self.value().ok() == view.config {
            self.load(view)
        } else {
            self.conflict = true;
        }
    }
}

#[derive(Clone, Copy)]
pub(in crate::desktop) enum BrowserField {
    Start,
    End,
    Model,
}
pub(in crate::desktop) enum BrowserChange {
    ToggleCharacter(String),
    Rating(neuromita::finetune::RatingFilter),
    Outcome(neuromita::finetune::OutcomeFilter),
    Format(ExportFormat),
    ReviewDelete(SampleId),
    DismissDetails,
}

pub(in crate::desktop) struct DatasetBrowser {
    pub session: uuid::Uuid,
    pub start: TextEdit,
    pub end: TextEdit,
    pub model: TextEdit,
    pub characters: std::collections::BTreeSet<String>,
    pub rating: neuromita::finetune::RatingFilter,
    pub outcome: neuromita::finetune::OutcomeFilter,
    pub format: neuromita::finetune::ExportFormat,
    pub delete: Option<neuromita::finetune::SampleId>,
    pub preview: Option<neuromita::finetune::SampleId>,
}
impl DatasetBrowser {
    pub fn new(filters: &neuromita::finetune::SampleFilters) -> Self {
        let date = |v: Option<neuromita::finetune::UtcTimestamp>| {
            v.map(|v| v.to_rfc3339()[..10].to_owned())
                .unwrap_or_default()
        };
        Self {
            session: uuid::Uuid::new_v4(),
            start: TextEdit::new(date(filters.range.start)),
            end: TextEdit::new(date(filters.range.end)),
            model: TextEdit::new(filters.models.first().cloned().unwrap_or_default()),
            characters: filters.characters.iter().cloned().collect(),
            rating: filters.rating,
            outcome: filters.outcome,
            format: neuromita::finetune::ExportFormat::RawJsonl,
            delete: None,
            preview: None,
        }
    }
    pub fn filters(&self) -> Result<neuromita::finetune::SampleFilters, String> {
        use neuromita::finetune::{SampleFilters, TimeRange, UtcTimestamp};
        let parse = |text: &str, end: bool| {
            let text = text.trim();
            if text.is_empty() {
                Ok(None)
            } else {
                UtcTimestamp::parse(&format!(
                    "{text}T{}Z",
                    if end {
                        "23:59:59.999999999"
                    } else {
                        "00:00:00"
                    }
                ))
                .map(Some)
            }
        };
        let range = TimeRange::new(
            parse(&self.start.text, false).map_err(|e| e.to_string())?,
            parse(&self.end.text, true).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        Ok(SampleFilters {
            range,
            characters: self.characters.iter().cloned().collect(),
            models: (!self.model.text.trim().is_empty())
                .then(|| self.model.text.trim().to_owned())
                .into_iter()
                .collect(),
            rating: self.rating,
            outcome: self.outcome,
        })
    }
}

#[derive(PartialEq, Eq)]
struct FolderDraft {
    base: Option<Option<neuromita::finetune::FineTuneSettings>>,
    directory: String,
    max_records: String,
    enabled: bool,
    limited: bool,
    conflict: bool,
    revisions: (u64, u64),
}
impl From<&DatasetDraft> for FolderDraft {
    fn from(draft: &DatasetDraft) -> Self {
        Self {
            base: draft.base.clone(),
            directory: draft.directory.text.clone(),
            max_records: draft.max_records.text.clone(),
            enabled: draft.enabled,
            limited: draft.limited,
            conflict: draft.conflict,
            revisions: (
                draft.directory.content_revision(),
                draft.max_records.content_revision(),
            ),
        }
    }
}
struct FolderIntent {
    ticket: Uuid,
    epoch: u64,
    draft: FolderDraft,
}

#[derive(PartialEq, Eq)]
struct ExportSource {
    session: Uuid,
    format: ExportFormat,
    directory: std::path::PathBuf,
    query: Query,
    revisions: (u64, u64, u64),
}
struct ExportIntent {
    ticket: Uuid,
    epoch: u64,
    source: ExportSource,
}

#[derive(Default)]
pub(in crate::desktop) struct DatasetFeature {
    operation: Option<DatasetOperation>,
    folder: Option<FolderIntent>,
    export_dialog: Option<ExportIntent>,
    epoch: u64,
    browser: Option<DatasetBrowser>,
    view: Option<Result<Box<DatasetView>, String>>,
    draft: DatasetDraft,
    clear: bool,
    export: Option<Result<neuromita::finetune::ExportReport, String>>,
}
impl DatasetFeature {
    pub fn browser(&self) -> Option<&DatasetBrowser> {
        self.browser.as_ref()
    }
    pub fn view(&self) -> Option<&Result<Box<DatasetView>, String>> {
        self.view.as_ref()
    }
    pub fn draft(&self) -> &DatasetDraft {
        &self.draft
    }
    pub fn clear(&self) -> bool {
        self.clear
    }
    pub fn export(&self) -> Option<&Result<neuromita::finetune::ExportReport, String>> {
        self.export.as_ref()
    }
    pub fn busy(&self) -> bool {
        self.operation.is_some()
    }
    pub fn exporting(&self) -> bool {
        matches!(self.operation, Some(DatasetOperation::Export(_)))
    }
    pub fn folder_pending(&self) -> bool {
        self.folder.is_some()
    }
    pub fn begin_folder(&mut self) -> Option<uuid::Uuid> {
        if self.busy()
            || self.folder_pending()
            || self.browser.is_some()
            || self.draft.conflict
            || self.draft.base.is_none()
        {
            return None;
        }
        let ticket = uuid::Uuid::new_v4();
        self.folder = Some(FolderIntent {
            ticket,
            epoch: self.epoch,
            draft: FolderDraft::from(&self.draft),
        });
        Some(ticket)
    }
    pub fn finish_folder(&mut self, ticket: uuid::Uuid, path: Option<std::path::PathBuf>) -> bool {
        if self
            .folder
            .as_ref()
            .is_none_or(|intent| intent.ticket != ticket)
        {
            return false;
        }
        let intent = self.folder.take().expect("matching folder intent");
        if !self.busy()
            && self.epoch == intent.epoch
            && FolderDraft::from(&self.draft) == intent.draft
            && let Some(path) = path
        {
            self.draft.directory.replace_text(path.to_string_lossy());
            self.advance();
        }
        true // Matching dialog completion releases the disabled trigger, even if cancelled or stale draft.
    }
    pub fn begin_query(&mut self, ticket: uuid::Uuid) -> bool {
        if self.busy() {
            return false;
        }
        self.advance();
        self.export_dialog = None;
        self.operation = Some(DatasetOperation::Query(ticket));
        self.folder = None;
        self.clear = false;
        if let Some(browser) = &mut self.browser {
            browser.delete = None;
            browser.preview = None;
        }
        true
    }
    pub fn begin_export(&mut self, ticket: uuid::Uuid) -> bool {
        if self.busy() {
            return false;
        }
        self.advance();
        self.export_dialog = None;
        self.operation = Some(DatasetOperation::Export(ticket));
        self.folder = None;
        self.export = None;
        true
    }
    pub fn observe_query(
        &mut self,
        ticket: uuid::Uuid,
        result: Result<Box<DatasetView>, String>,
    ) -> bool {
        if self.operation != Some(DatasetOperation::Query(ticket)) {
            return false;
        }
        self.operation = None;
        self.advance();
        self.clear = self.clear
            && result.as_ref().is_ok_and(|v| {
                v.active
                    .as_ref()
                    .is_some_and(|a| a.clear_revision.is_some())
            });
        if let Ok(view) = &result {
            self.draft.observe(view);
        }
        self.view = Some(result);
        true
    }
    pub fn observe_export(
        &mut self,
        ticket: uuid::Uuid,
        result: Result<neuromita::finetune::ExportReport, String>,
    ) -> bool {
        if self.operation != Some(DatasetOperation::Export(ticket)) {
            return false;
        }
        self.operation = None;
        self.advance();
        self.export = Some(result);
        true
    }
    pub fn epoch(&self) -> u64 {
        self.epoch
    }
    fn advance(&mut self) {
        self.epoch = self.epoch.checked_add(1).expect("dataset epoch exhausted");
    }
    pub fn admits(&self, epoch: u64) -> bool {
        self.epoch == epoch && !self.busy()
    }
    pub fn active(&self) -> Option<&ActiveDataset> {
        self.view.as_ref()?.as_ref().ok()?.active.as_ref()
    }
    pub fn clear_allowed(&self) -> bool {
        self.active()
            .is_some_and(|v| !v.enabled && v.delivery.pending == 0 && v.stats.total > 0)
    }
    pub fn browser_editable(&self) -> bool {
        self.browser
            .as_ref()
            .is_some_and(|b| b.delete.is_none() && b.preview.is_none())
    }
    pub fn browser_applied(&self) -> bool {
        self.browser_editable()
            && self
                .browser
                .as_ref()
                .zip(self.active())
                .is_some_and(|(b, v)| b.filters().as_ref() == Ok(&v.query.filters))
    }
    pub fn sample_allowed(&self, id: SampleId) -> bool {
        self.browser_applied()
            && self
                .active()
                .is_some_and(|v| v.samples.rows.iter().any(|r| r.id == id))
    }
    pub fn open_browser(&mut self) -> bool {
        if self.busy() || self.browser.is_some() {
            return false;
        }
        let Some(active) = self.active() else {
            return false;
        };
        self.browser = Some(DatasetBrowser::new(&active.query.filters));
        self.folder = None;
        self.clear = false;
        self.advance();
        true
    }
    pub fn close_browser(&mut self, session: Uuid) -> bool {
        if self.browser.as_ref().is_none_or(|b| b.session != session) {
            return false;
        }
        self.browser = None;
        self.export_dialog = None;
        self.advance();
        true
    }
    pub fn reset_browser(&mut self, epoch: u64) -> bool {
        if !self.admits(epoch) || !self.browser_editable() {
            return false;
        }
        self.browser = Some(DatasetBrowser::new(&Default::default()));
        self.export_dialog = None;
        self.advance();
        true
    }
    pub fn edit_draft(&mut self, epoch: u64, limit: bool) -> Option<&mut TextEdit> {
        if !self.admits(epoch) || self.draft.conflict || self.draft.base.is_none() {
            return None;
        }
        if limit {
            self.draft.limited = true;
            Some(&mut self.draft.max_records)
        } else {
            Some(&mut self.draft.directory)
        }
    }
    pub fn toggle_draft(&mut self, epoch: u64, limit: bool) {
        if !self.admits(epoch) || self.draft.conflict || self.draft.base.is_none() {
            return;
        }
        if limit {
            self.draft.limited = !self.draft.limited;
        } else {
            self.draft.enabled = !self.draft.enabled;
        }
        self.advance();
    }
    pub fn reset_draft(&mut self, epoch: u64) {
        if self.admits(epoch)
            && let Some(Ok(v)) = &self.view
        {
            self.draft.load(v);
            self.advance();
        }
    }
    pub fn edit_browser(&mut self, epoch: u64, field: BrowserField) -> Option<&mut TextEdit> {
        if !self.admits(epoch) || !self.browser_editable() {
            return None;
        }
        let b = self.browser.as_mut()?;
        Some(match field {
            BrowserField::Start => &mut b.start,
            BrowserField::End => &mut b.end,
            BrowserField::Model => &mut b.model,
        })
    }
    pub fn change_browser(&mut self, epoch: u64, change: BrowserChange) -> bool {
        if !self.admits(epoch) {
            return false;
        }
        if let BrowserChange::ReviewDelete(id) = &change {
            if !self.sample_allowed(*id) || !self.clear_allowed() {
                return false;
            }
        } else if !matches!(change, BrowserChange::DismissDetails) && !self.browser_editable() {
            return false;
        }
        let Some(b) = &mut self.browser else {
            return false;
        };
        b.delete = None;
        b.preview = None;
        match change {
            BrowserChange::ToggleCharacter(id) => {
                if !b.characters.remove(&id) {
                    b.characters.insert(id);
                }
            }
            BrowserChange::Rating(r) => b.rating = r,
            BrowserChange::Outcome(r) => b.outcome = r,
            BrowserChange::Format(f) => b.format = f,
            BrowserChange::ReviewDelete(id) => b.delete = Some(id),
            BrowserChange::DismissDetails => {}
        }
        self.advance();
        true
    }
    pub fn cancel_clear(&mut self, epoch: u64) {
        if self.admits(epoch) && self.clear {
            self.clear = false;
            self.advance();
        }
    }
    pub fn mark_clear_review(&mut self) {
        self.clear = true;
    }
    pub fn mark_preview(&mut self, id: SampleId) {
        if let Some(b) = &mut self.browser {
            b.preview = Some(id);
        }
    }
    pub fn export_dialog_error(&mut self, error: String) {
        self.export = Some(Err(error));
    }
    pub fn export_dialog_pending(&self) -> bool {
        self.export_dialog.is_some()
    }
    fn export_source(&self) -> Option<ExportSource> {
        if !self.browser_applied() {
            return None;
        }
        let b = self.browser.as_ref()?;
        let v = self.active()?;
        if v.samples.matched == 0 {
            return None;
        }
        Some(ExportSource {
            session: b.session,
            format: b.format,
            directory: v.directory.clone(),
            query: v.query.clone(),
            revisions: (
                b.start.content_revision(),
                b.end.content_revision(),
                b.model.content_revision(),
            ),
        })
    }
    pub fn begin_export_dialog(&mut self) -> Option<Uuid> {
        if self.busy() || self.export_dialog_pending() || self.folder_pending() {
            return None;
        }
        let source = self.export_source()?;
        let ticket = Uuid::new_v4();
        self.export_dialog = Some(ExportIntent {
            ticket,
            epoch: self.epoch,
            source,
        });
        Some(ticket)
    }
    pub fn finish_export_dialog(&mut self, ticket: Uuid) -> Option<ExportFormat> {
        if self.export_dialog.as_ref()?.ticket != ticket {
            return None;
        }
        let intent = self.export_dialog.take()?;
        (!self.busy()
            && self.epoch == intent.epoch
            && self.export_source().as_ref() == Some(&intent.source))
        .then_some(intent.source.format)
    }
    pub fn close_popups(&mut self) {
        self.clear = false;
        self.browser = None;
        self.folder = None;
        self.export_dialog = None;
        self.advance();
    }
    pub fn interrupted(&mut self, error: &str) {
        match self.operation.take() {
            None => {}
            Some(DatasetOperation::Query(_)) => self.view = Some(Err(error.into())),
            Some(DatasetOperation::Export(_)) => self.export = Some(Err(error.into())),
        }
        self.close_popups();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dataset_receipts_require_matching_ticket_and_operation() {
        let mut ui = DatasetFeature::default();
        let first = uuid::Uuid::new_v4();
        let export = uuid::Uuid::new_v4();
        let next = uuid::Uuid::new_v4();
        ui.begin_query(first);
        assert!(ui.observe_query(
            first,
            Ok(Box::new(DatasetView {
                config: None,
                default_directory: "original".into(),
                active: None
            }))
        ));
        ui.begin_export(export);
        assert!(!ui.observe_query(first, Err("late query".into())));
        assert!(!ui.observe_export(first, Err("wrong ticket".into())));
        assert!(ui.busy());
        ui.interrupted("connection lost");
        assert!(!ui.busy());
        assert!(ui.view.as_ref().unwrap().is_ok());
        assert!(matches!(&ui.export,Some(Err(e)) if e=="connection lost"));
        assert!(!ui.observe_export(export, Err("late export".into())));
        ui.begin_query(next);
        assert!(!ui.observe_export(next, Err("wrong kind".into())));
        assert!(!ui.observe_query(first, Err("late same-kind query".into())));
        assert!(ui.busy());
        ui.interrupted("query lost");
        assert!(matches!(&ui.view,Some(Err(e)) if e=="query lost"));
        assert!(!ui.observe_query(next, Err("late after interruption".into())));
        let retry = uuid::Uuid::new_v4();
        ui.begin_query(retry);
        assert!(!ui.observe_query(next, Err("late same-kind query after interruption".into())));
        assert!(ui.observe_query(retry, Err("actual rejection".into())));
        assert!(!ui.busy());
        assert!(matches!(&ui.view,Some(Err(e)) if e=="actual rejection"));
    }

    fn observed() -> DatasetFeature {
        use neuromita::finetune::{ListOutcome, SampleSummary, Stats, UtcTimestamp};
        let mut ui = DatasetFeature::default();
        let ticket = Uuid::new_v4();
        assert!(ui.begin_query(ticket));
        let id = SampleId::new();
        let view = DatasetView {
            config: None,
            default_directory: "original".into(),
            active: Some(ActiveDataset {
                query: Query::default(),
                preview: None,
                enabled: false,
                directory: "dataset".into(),
                stats: Stats {
                    total: 1,
                    ..Default::default()
                },
                clear_revision: None,
                delivery: Default::default(),
                samples: ListOutcome {
                    rows: vec![SampleSummary {
                        id,
                        timestamp: UtcTimestamp::parse("2026-12-01T00:00:00Z").unwrap(),
                        character_id: "fixture".into(),
                        model: None,
                        rating: None,
                        request_id: None,
                        outcome: None,
                    }],
                    matched: 1,
                    unreadable_lines: 0,
                    unreadable_outcomes: 0,
                },
            }),
        };
        assert!(ui.observe_query(ticket, Ok(Box::new(view))));
        ui
    }

    #[test]
    fn editing_record_limit_enables_retention_and_allows_opting_out() {
        let mut ui = observed();
        let epoch = ui.epoch();
        ui.edit_draft(epoch, false)
            .unwrap()
            .replace_text(std::env::temp_dir().display().to_string());
        ui.edit_draft(epoch, true).unwrap().replace_text("2500");
        assert_eq!(
            ui.draft()
                .value()
                .unwrap()
                .retention
                .max_records()
                .unwrap()
                .to_string(),
            "2500"
        );
        ui.toggle_draft(epoch, true);
        assert!(
            ui.draft()
                .value()
                .unwrap()
                .retention
                .max_records()
                .is_none()
        );
    }

    #[test]
    fn folder_lease_rejects_text_and_toggle_aba_and_duplicate_receipts() {
        let mut ui = observed();
        let first = ui.begin_folder().unwrap();
        assert!(ui.begin_folder().is_none());
        let scope = ui.epoch();
        let edit = ui.edit_draft(scope, false).unwrap();
        edit.replace_text("different");
        edit.replace_text("original");
        assert!(ui.finish_folder(first, Some("stale".into())));
        assert_eq!(ui.draft().directory.text, "original");
        let second = ui.begin_folder().unwrap();
        assert!(!ui.finish_folder(first, Some("duplicate".into())));
        assert!(ui.folder_pending());
        ui.toggle_draft(ui.epoch(), false);
        ui.toggle_draft(ui.epoch(), false);
        assert!(ui.finish_folder(second, Some("stale toggle".into())));
        assert_eq!(ui.draft().directory.text, "original");
        let third = ui.begin_folder().unwrap();
        assert!(ui.finish_folder(third, Some("chosen".into())));
        assert_eq!(ui.draft().directory.text, "chosen");
    }

    #[test]
    fn browser_sessions_and_confirmation_epochs_do_not_reactivate() {
        let mut ui = observed();
        assert!(ui.open_browser());
        let first = ui.browser().unwrap().session;
        let old = ui.epoch();
        let id = ui.active().unwrap().samples.rows[0].id;
        assert!(ui.change_browser(old, BrowserChange::ReviewDelete(id)));
        let confirmation = ui.epoch();
        assert_ne!(old, confirmation);
        assert!(ui.change_browser(confirmation, BrowserChange::DismissDetails));
        assert!(ui.change_browser(ui.epoch(), BrowserChange::ReviewDelete(id)));
        assert!(!ui.admits(confirmation));
        assert!(!ui.change_browser(confirmation, BrowserChange::DismissDetails));
        assert_eq!(ui.browser().unwrap().delete, Some(id));
        assert!(ui.close_browser(first));
        assert!(ui.open_browser());
        assert!(!ui.close_browser(first));
        assert!(ui.edit_browser(old, BrowserField::Model).is_none());
        assert!(ui.browser().is_some());
    }

    #[test]
    fn export_dialog_has_its_own_ticket_and_exact_source() {
        let mut ui = observed();
        assert!(ui.open_browser());
        let first = ui.begin_export_dialog().unwrap();
        assert!(ui.begin_export_dialog().is_none());
        let scope = ui.epoch();
        let field = ui.edit_browser(scope, BrowserField::Model).unwrap();
        field.replace_text("other");
        field.replace_text("");
        assert!(ui.finish_export_dialog(first).is_none());
        assert!(!ui.export_dialog_pending());
        let second = ui.begin_export_dialog().unwrap();
        assert!(ui.finish_export_dialog(first).is_none());
        assert!(ui.export_dialog_pending());
        assert!(ui.change_browser(ui.epoch(), BrowserChange::Format(ExportFormat::ChatMl)));
        assert!(ui.change_browser(ui.epoch(), BrowserChange::Format(ExportFormat::RawJsonl)));
        assert!(ui.finish_export_dialog(second).is_none());
        let third = ui.begin_export_dialog().unwrap();
        assert_eq!(ui.finish_export_dialog(third), Some(ExportFormat::RawJsonl));
        assert!(ui.finish_export_dialog(third).is_none());
    }

    #[test]
    fn closing_presentation_preserves_admitted_operation_but_retires_file_dialogs() {
        let mut ui = observed();
        assert!(ui.open_browser());
        let lease = ui.begin_export_dialog().unwrap();
        let session = ui.browser().unwrap().session;
        assert!(ui.close_browser(session));
        assert!(ui.open_browser());
        let current = ui.begin_export_dialog().unwrap();
        assert!(ui.finish_export_dialog(lease).is_none());
        assert_eq!(
            ui.finish_export_dialog(current),
            Some(ExportFormat::RawJsonl)
        );
        let ticket = Uuid::new_v4();
        assert!(ui.begin_export(ticket));
        let other = Uuid::new_v4();
        assert!(!ui.begin_query(other));
        ui.close_popups();
        assert!(ui.busy());
        assert!(ui.browser().is_none());
        assert!(!ui.observe_query(ticket, Err("wrong kind".into())));
        assert!(ui.observe_export(ticket, Err("export completed with error".into())));
        assert!(!ui.busy());
        assert!(ui.browser().is_none());
        assert!(ui.active().is_some());
    }
}
