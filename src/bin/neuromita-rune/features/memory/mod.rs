//! One dialog-scoped memory projection and editor. Core owns all persisted mutations.
use super::session::SessionSlot;
use crate::desktop_common::contracts::MemoryMaintenancePlan as Plan;
use neuromita::{
    character::CharacterId,
    export_publication::ExportPublication,
    knowledge::memory_transfer::MemoryImportPreview,
    memory::{MemoryCommand, MemoryId, MemoryKind, MemoryPriority, MemoryRecord, MemoryState},
    presentation::{MemoryListPage, MemoryListQuery},
};
use rune::TextEdit;
use std::path::PathBuf;
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryEpoch(Uuid, u64);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MemoryReceiptKind {
    Page,
    ImportPreview,
    MaintenancePreview,
    Exported,
}

pub enum MemoryFileIntent {
    Import(PathBuf),
    Export(PathBuf),
}

pub enum MemoryReceipt {
    Page(Box<MemoryListPage>),
    ImportPreview(Box<MemoryImportPreview>),
    MaintenancePreview(Box<Plan>),
    Exported(ExportPublication),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryObservation {
    Ignored,
    Changed,
    Page,
}

#[derive(Clone, Copy)]
struct MemoryPending {
    ticket: Uuid,
    kind: MemoryReceiptKind,
}

pub struct Draft {
    id: Option<MemoryId>,
    original: String,
    content: TextEdit,
    delete_confirm: bool,
    recall_query: TextEdit,
    recall_pending: Option<Uuid>,
    recall_result: Option<Result<Option<String>, String>>,
}
impl Draft {
    pub fn id(&self) -> Option<MemoryId> {
        self.id
    }
    pub fn content(&self) -> &TextEdit {
        &self.content
    }
    pub fn delete_confirm(&self) -> bool {
        self.delete_confirm
    }
    pub fn recall_query(&self) -> &TextEdit {
        &self.recall_query
    }
    pub fn recall_pending(&self) -> Option<Uuid> {
        self.recall_pending
    }
    pub fn recall_result(&self) -> Option<&Result<Option<String>, String>> {
        self.recall_result.as_ref()
    }
    fn new(record: Option<&MemoryRecord>) -> Self {
        let original = record.map(|r| r.content.clone()).unwrap_or_default();
        Self {
            id: record.map(|r| r.id),
            content: TextEdit::new(&original),
            original,
            delete_confirm: false,
            recall_query: TextEdit::new(""),
            recall_pending: None,
            recall_result: None,
        }
    }
    pub fn dirty(&self) -> bool {
        self.content.text != self.original
    }
}

pub struct MemoryEditor {
    session: Uuid,
    generation: u64,
    character: CharacterId,
    page: Option<Box<MemoryListPage>>,
    pending: Option<MemoryPending>,
    file_picker: SessionSlot<(MemoryEpoch, bool)>,
    error: Option<String>,
    exported: bool,
    offset: usize,
    search: TextEdit,
    query: String,
    draft: Option<Draft>,
    import: Option<Box<MemoryImportPreview>>,
    maintenance: Option<Box<Plan>>,
    maintenance_open: bool,
    capacity: TextEdit,
}
impl MemoryEditor {
    pub fn new(character: CharacterId) -> Self {
        Self {
            session: Uuid::new_v4(),
            generation: 0,
            character,
            page: None,
            pending: None,
            file_picker: Default::default(),
            error: None,
            exported: false,
            offset: 0,
            search: TextEdit::new(""),
            query: String::new(),
            draft: None,
            import: None,
            maintenance: None,
            maintenance_open: false,
            capacity: TextEdit::new(neuromita::memory::MAX_ACTIVE_FACTS.to_string()),
        }
    }
    pub fn character(&self) -> CharacterId {
        self.character
    }
    pub fn epoch(&self) -> MemoryEpoch {
        MemoryEpoch(self.session, self.generation)
    }
    pub fn retire_scope(&mut self) {
        self.file_picker.clear();
        self.generation = self
            .generation
            .checked_add(1)
            .expect("memory editor generation exhausted");
    }
    pub fn file_picker_pending(&self) -> bool {
        !self.file_picker.is_none()
    }
    pub fn begin_file(&mut self, export: bool) -> Option<Uuid> {
        if !self.browse() || self.page.is_none() || self.file_picker_pending() {
            return None;
        }
        self.retire_scope();
        self.file_picker.try_open((self.epoch(), export))
    }
    pub fn finish_file(
        &mut self,
        ticket: Uuid,
        result: Result<Option<PathBuf>, String>,
    ) -> Option<MemoryFileIntent> {
        let (epoch, export) = self.file_picker.take(ticket)?;
        if self.epoch() != epoch || !self.browse() || self.page.is_none() {
            return None;
        }
        self.retire_scope();
        match result {
            Ok(Some(path)) => Some(if export {
                MemoryFileIntent::Export(path)
            } else {
                MemoryFileIntent::Import(path)
            }),
            Ok(None) => None,
            Err(error) => {
                self.error = Some(error);
                None
            }
        }
    }
    pub fn page(&self) -> Option<&MemoryListPage> {
        self.page.as_deref()
    }
    pub fn pending(&self) -> bool {
        self.pending.is_some()
    }
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
    pub fn exported(&self) -> bool {
        self.exported
    }
    pub fn offset(&self) -> usize {
        self.offset
    }
    pub fn search(&self) -> &TextEdit {
        &self.search
    }
    pub fn draft(&self) -> Option<&Draft> {
        self.draft.as_ref()
    }
    pub fn import(&self) -> Option<&MemoryImportPreview> {
        self.import.as_deref()
    }
    pub fn maintenance(&self) -> Option<&Plan> {
        self.maintenance.as_deref()
    }
    pub fn maintenance_open(&self) -> bool {
        self.maintenance_open
    }
    pub fn capacity(&self) -> &TextEdit {
        &self.capacity
    }
    pub fn content_editable(&self) -> bool {
        self.idle()
            && self.draft.is_some()
            && self.record().is_none_or(|r| {
                r.kind == MemoryKind::Fact && r.state == MemoryState::Active && !r.protected
            })
    }
    pub fn content_mut(&mut self) -> Option<&mut TextEdit> {
        if !self.content_editable() {
            return None;
        }
        Some(&mut self.draft.as_mut()?.content)
    }
    pub fn recall_query_mut(&mut self) -> Option<&mut TextEdit> {
        if !self.idle()
            || !self
                .record()
                .is_some_and(|r| r.kind == MemoryKind::Fact && r.state == MemoryState::Forgotten)
        {
            return None;
        }
        let draft = self.draft.as_mut()?;
        draft
            .recall_pending
            .is_none()
            .then_some(&mut draft.recall_query)
    }
    pub fn search_mut(&mut self) -> Option<&mut TextEdit> {
        (self.browse() && self.page.is_some()).then_some(&mut self.search)
    }
    pub fn capacity_mut(&mut self) -> Option<&mut TextEdit> {
        (self.browse() && self.maintenance_open && self.page.is_some())
            .then_some(&mut self.capacity)
    }
    pub fn capacity_limit(&self, revision: u64) -> Option<usize> {
        if !self.browse()
            || !self.maintenance_open
            || self.page.is_none()
            || self.capacity.content_revision() != revision
        {
            return None;
        }
        self.capacity
            .text
            .trim()
            .parse::<usize>()
            .ok()
            .filter(|n| (1..=neuromita::memory::MAX_ACTIVE_FACTS).contains(n))
    }
    pub fn discard(&mut self, revision: u64) {
        if self
            .draft
            .as_ref()
            .is_none_or(|d| d.content.content_revision() != revision)
        {
            return;
        }
        if self.idle() && self.draft.is_some() {
            self.draft = None;
            self.error = None;
            self.retire_scope();
        }
    }
    pub fn cancel_delete(&mut self) {
        if self.idle()
            && let Some(draft) = &mut self.draft
        {
            draft.delete_confirm = false;
            self.retire_scope();
        }
    }
    pub fn toggle_maintenance(&mut self) {
        if self.browse() && self.page.is_some() {
            self.maintenance_open = !self.maintenance_open;
            self.retire_scope();
        }
    }
    pub fn open_maintenance(&mut self) {
        self.maintenance_open = true;
        self.retire_scope();
    }
    pub fn cancel_import(&mut self) {
        if !self.pending() && self.import.take().is_some() {
            self.retire_scope();
        }
    }
    pub fn cancel_maintenance(&mut self) {
        if !self.pending() && self.maintenance.take().is_some() {
            self.retire_scope();
        }
    }
    pub fn take_import(&mut self) -> Option<Box<MemoryImportPreview>> {
        if self.pending() || self.dirty() {
            return None;
        }
        let result = self.import.take()?;
        self.retire_scope();
        Some(result)
    }
    pub fn take_maintenance(&mut self) -> Option<Box<Plan>> {
        if self.pending() || self.dirty() {
            return None;
        }
        let result = self.maintenance.take()?;
        self.retire_scope();
        Some(result)
    }
    pub fn record_request(
        &mut self,
        ticket: Uuid,
        kind: MemoryReceiptKind,
        sent: Result<(), String>,
    ) {
        if self.pending() {
            return;
        }
        match sent {
            Ok(()) => {
                self.pending = Some(MemoryPending { ticket, kind });
                self.error = None;
            }
            Err(error) => self.error = Some(error),
        }
        self.exported = false;
        self.retire_scope();
    }
    pub fn finish_request(
        &mut self,
        ticket: Uuid,
        character: CharacterId,
        result: Result<MemoryReceipt, String>,
    ) -> MemoryObservation {
        if character != self.character || self.pending.is_none_or(|p| p.ticket != ticket) {
            return MemoryObservation::Ignored;
        }
        let pending = self.pending.take().expect("admitted memory result");
        self.retire_scope();
        match (pending.kind, result) {
            (MemoryReceiptKind::Page, Ok(MemoryReceipt::Page(page)))
                if page.snapshot().character() == character =>
            {
                self.accept_page(page);
                return MemoryObservation::Page;
            }
            (MemoryReceiptKind::ImportPreview, Ok(MemoryReceipt::ImportPreview(plan)))
                if plan.target_character() == character =>
            {
                self.import = Some(plan)
            }
            (
                MemoryReceiptKind::MaintenancePreview,
                Ok(MemoryReceipt::MaintenancePreview(plan)),
            ) if match plan.as_ref() {
                Plan::Capacity(p) => p.snapshot().character() == character,
                Plan::Graph(p) => p.character() == character,
            } =>
            {
                self.maintenance = Some(plan)
            }
            (MemoryReceiptKind::Exported, Ok(MemoryReceipt::Exported(publication))) => {
                self.exported = true;
                if let ExportPublication::PublishedDurabilityUnconfirmed(warning) = publication {
                    self.error = Some(format!(
                        "Export published; durability unconfirmed: {warning}"
                    ));
                }
            }
            (_, Ok(_)) => self.error = Some("Memory result identity mismatch".into()),
            (_, Err(error)) => self.error = Some(error),
        }
        MemoryObservation::Changed
    }
    pub fn recall_intent(&self, revision: u64) -> Option<(MemoryId, String)> {
        if !self.browse() {
            return None;
        }
        let record = self
            .record()
            .filter(|r| r.kind == MemoryKind::Fact && r.state == MemoryState::Forgotten)?;
        let draft = self.draft.as_ref()?;
        let query = draft.recall_query.text.trim();
        if draft.recall_query.content_revision() != revision
            || query.is_empty()
            || query.chars().count() > 4096
            || draft.recall_pending.is_some()
        {
            return None;
        }
        Some((record.id, query.to_owned()))
    }
    pub fn record_recall(&mut self, ticket: Uuid, sent: Result<(), String>) {
        let Some(draft) = self.draft.as_mut() else {
            return;
        };
        match sent {
            Ok(()) => draft.recall_pending = Some(ticket),
            Err(error) => self.error = Some(error),
        }
        draft.recall_result = None;
        self.retire_scope();
    }
    pub fn finish_recall(&mut self, ticket: Uuid, result: Result<Option<String>, String>) -> bool {
        let Some(draft) = self
            .draft
            .as_mut()
            .filter(|d| d.recall_pending == Some(ticket))
        else {
            return false;
        };
        draft.recall_pending = None;
        draft.recall_result = Some(result);
        self.retire_scope();
        true
    }
    pub fn dirty(&self) -> bool {
        self.draft.as_ref().is_some_and(Draft::dirty)
    }
    pub fn idle(&self) -> bool {
        self.pending.is_none() && self.import.is_none() && self.maintenance.is_none()
    }
    pub fn browse(&self) -> bool {
        self.idle() && !self.dirty()
    }
    pub fn record(&self) -> Option<&MemoryRecord> {
        let id = self.draft.as_ref()?.id?;
        self.page
            .as_ref()?
            .snapshot()
            .records()
            .iter()
            .find(|r| r.id == id)
    }
    pub fn select(&mut self, id: Option<MemoryId>) {
        if !self.browse() || self.page.is_none() {
            return;
        }
        let record = id.and_then(|id| {
            self.page
                .as_ref()?
                .snapshot()
                .records()
                .iter()
                .find(|r| r.id == id)
        });
        if id.is_some() && record.is_none() {
            return;
        }
        self.draft = Some(Draft::new(record));
        self.error = None;
        self.retire_scope();
    }
    pub fn paginate(&mut self, offset: usize, search: Option<u64>) {
        if search.is_some_and(|r| self.search.content_revision() != r) {
            return;
        }
        if !self.browse() {
            return;
        }
        let Some(page) = &self.page else {
            return;
        };
        let query = if search.is_some() {
            self.search.text.trim().to_owned()
        } else {
            self.query.clone()
        };
        match MemoryListPage::from_snapshot(
            page.snapshot().clone(),
            MemoryListQuery {
                text: Some(query.clone()),
                offset,
                ..Default::default()
            },
        ) {
            Ok(page) => {
                self.page = Some(Box::new(page));
                self.offset = offset;
                self.query = query;
                self.draft = None;
                self.error = None;
                self.retire_scope();
            }
            Err(e) => self.error = Some(e.to_string()),
        }
    }
    fn accept_page(&mut self, page: Box<MemoryListPage>) {
        self.page = Some(page);
        self.offset = 0;
        self.query.clear();
        self.search.replace_text("");
        self.draft = None;
        self.import = None;
        self.maintenance = None;
    }
    pub fn request_delete(&mut self) {
        if self.browse()
            && self
                .record()
                .is_some_and(|r| !r.protected && r.state != MemoryState::Deleted)
        {
            self.draft.as_mut().unwrap().delete_confirm = true;
            self.retire_scope();
        }
    }
    pub fn command(&self, op: Operation, revision: u64) -> Option<MemoryCommand> {
        if !self.idle() {
            return None;
        }
        let draft = self.draft.as_ref()?;
        if draft.content.content_revision() != revision {
            return None;
        }
        if op == Operation::Save {
            let content = draft.content.text.trim();
            if content.is_empty() || content.chars().count() > 2000 || !draft.dirty() {
                return None;
            }
            return if let Some(record) = self.record() {
                (record.kind == MemoryKind::Fact
                    && record.state == MemoryState::Active
                    && !record.protected)
                    .then(|| MemoryCommand::Update {
                        id: record.id,
                        priority: None,
                        content: content.into(),
                    })
            } else if draft.id.is_none() {
                Some(MemoryCommand::Add {
                    priority: MemoryPriority::Normal,
                    content: content.into(),
                })
            } else {
                None
            };
        }
        if draft.dirty() {
            return None;
        }
        let r = self.record()?;
        match op {
            Operation::Forget if r.state == MemoryState::Active && !r.protected => {
                Some(MemoryCommand::Forget { id: r.id })
            }
            Operation::Restore if r.state != MemoryState::Active => {
                Some(MemoryCommand::Restore { id: r.id })
            }
            Operation::Protect if r.state != MemoryState::Deleted => {
                Some(MemoryCommand::SetProtection {
                    id: r.id,
                    protected: !r.protected,
                })
            }
            Operation::Delete
                if r.state != MemoryState::Deleted && !r.protected && draft.delete_confirm =>
            {
                Some(MemoryCommand::SoftDelete { id: r.id })
            }
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Save,
    Forget,
    Restore,
    Protect,
    Delete,
}
