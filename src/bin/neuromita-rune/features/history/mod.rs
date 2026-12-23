//! Dialog-scoped history projection and edit/confirmation owner. Timeline mutations remain in Core.
use super::session::SessionSlot;
use neuromita::{
    character::CharacterId,
    export_publication::ExportPublication,
    presentation::{ConversationChange, ConversationChangePreview, ConversationHistoryPage},
    request::TimelineFence,
    timeline::EventId,
};
use rune::TextEdit;
use std::path::PathBuf;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HistoryEpoch(Uuid, u64);
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryPending {
    Read(u64),
    Preview(u64),
    Apply(u64),
    Export(u64),
}
pub enum HistoryRequest {
    Read(u64, Option<TimelineFence>, usize),
    Preview(u64, TimelineFence, ConversationChange),
    Apply(u64),
    Export(u64),
}
impl HistoryRequest {
    fn pending(&self) -> HistoryPending {
        match self {
            Self::Read(t, ..) => HistoryPending::Read(*t),
            Self::Preview(t, ..) => HistoryPending::Preview(*t),
            Self::Apply(t) => HistoryPending::Apply(*t),
            Self::Export(t) => HistoryPending::Export(*t),
        }
    }
}
fn same_change(a: &ConversationChange, b: &ConversationChange) -> bool {
    match (a, b) {
        (ConversationChange::ClearMessages, ConversationChange::ClearMessages)
        | (ConversationChange::ResetContext, ConversationChange::ResetContext) => true,
        (ConversationChange::HideMessage(a), ConversationChange::HideMessage(b)) => a == b,
        (ConversationChange::ReviseMessage(a, x), ConversationChange::ReviseMessage(b, y)) => {
            a == b && x == y
        }
        _ => false,
    }
}
pub enum HistoryIntent {
    Preview(TimelineFence, ConversationChange),
    Apply(Box<ConversationChangePreview>),
    Export(TimelineFence, PathBuf),
}
pub enum HistoryReceipt {
    Preview(Box<ConversationChangePreview>),
    Applied(Result<Box<ConversationHistoryPage>, String>),
    Exported(ExportPublication),
}
struct EditDraft {
    id: EventId,
    original: String,
    content: TextEdit,
    can_revise: bool,
}
impl EditDraft {
    fn dirty(&self) -> bool {
        self.original != self.content.text
    }
}

pub struct HistoryEditor {
    character: CharacterId,
    session: Uuid,
    generation: u64,
    page: Option<Box<ConversationHistoryPage>>,
    draft: Option<EditDraft>,
    pub filter: TextEdit,
    pub detailed: bool,
    preview: Option<Box<ConversationChangePreview>>,
    exported: bool,
    pending: Option<HistoryRequest>,
    export_picker: SessionSlot<(HistoryEpoch, TimelineFence)>,
    error: Option<String>,
}
impl HistoryEditor {
    pub fn new(character: CharacterId) -> Self {
        Self {
            character,
            session: Uuid::new_v4(),
            generation: 0,
            page: None,
            draft: None,
            filter: TextEdit::default(),
            detailed: false,
            preview: None,
            exported: false,
            pending: None,
            export_picker: Default::default(),
            error: None,
        }
    }
    pub fn character(&self) -> CharacterId {
        self.character
    }
    pub fn epoch(&self) -> HistoryEpoch {
        HistoryEpoch(self.session, self.generation)
    }
    pub fn retire_actions(&mut self) {
        self.export_picker.clear();
        self.generation = self
            .generation
            .checked_add(1)
            .expect("history generation exhausted");
    }
    pub fn page(&self) -> Option<&ConversationHistoryPage> {
        self.page.as_deref()
    }
    pub fn fence(&self) -> Option<TimelineFence> {
        self.page().map(|p| TimelineFence {
            at: p.at,
            selection: p.selection,
        })
    }
    pub fn pending(&self) -> Option<HistoryPending> {
        self.pending.as_ref().map(HistoryRequest::pending)
    }
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
    pub fn dirty(&self) -> bool {
        self.draft.as_ref().is_some_and(EditDraft::dirty)
    }
    pub fn browse(&self) -> bool {
        self.pending.is_none() && self.preview.is_none() && !self.dirty()
    }
    pub fn toggle_details(&mut self) {
        if !self.browse() {
            return;
        }
        self.detailed = !self.detailed;
        self.filter = TextEdit::default();
        self.draft = None;
        self.retire_actions();
    }
    pub fn selected(&self, id: EventId) -> bool {
        self.draft.as_ref().is_some_and(|d| d.id == id)
    }
    pub fn content(&self) -> Option<&TextEdit> {
        self.draft.as_ref().map(|d| &d.content)
    }
    pub fn can_revise(&self) -> bool {
        !self.detailed
            && self.pending.is_none()
            && self.preview.is_none()
            && self.draft.as_ref().is_some_and(|d| d.can_revise)
    }
    pub fn content_mut(&mut self, epoch: HistoryEpoch) -> Option<&mut TextEdit> {
        if self.epoch() != epoch || !self.can_revise() {
            return None;
        }
        self.draft.as_mut().map(|d| &mut d.content)
    }
    pub fn preview(&self) -> Option<&ConversationChangePreview> {
        self.preview.as_deref()
    }
    pub fn exported(&self) -> bool {
        self.exported
    }
    pub fn select(&mut self, id: EventId) {
        if !self.browse() {
            return;
        }
        let Some(m) = self
            .page
            .as_ref()
            .and_then(|p| p.messages.iter().find(|m| m.event_id == id))
        else {
            return;
        };
        self.draft = Some(EditDraft {
            id,
            original: m.content.clone(),
            content: TextEdit::new(&m.content),
            can_revise: m
                .fields
                .get("content")
                .is_some_and(serde_json::Value::is_string),
        });
        self.error = None;
        self.retire_actions();
    }
    pub fn discard(&mut self, revision: u64) {
        if self
            .content()
            .is_none_or(|c| c.content_revision() != revision)
        {
            return;
        }
        if self.pending.is_none() && self.preview.is_none() && self.draft.take().is_some() {
            self.retire_actions();
        }
    }
    pub fn cancel_preview(&mut self) {
        if self.pending.is_none() && self.preview.take().is_some() {
            self.retire_actions();
        }
    }
    pub fn revise_intent(&self, revision: u64) -> Option<HistoryIntent> {
        let d = self.draft.as_ref()?;
        if d.content.content_revision() != revision
            || !self.can_revise()
            || !d.dirty()
            || d.content.text.trim().is_empty()
        {
            return None;
        }
        Some(HistoryIntent::Preview(
            self.fence()?,
            ConversationChange::ReviseMessage(d.id, d.content.text.clone()),
        ))
    }
    pub fn hide_intent(&self) -> Option<HistoryIntent> {
        if self.detailed || !self.browse() {
            return None;
        }
        Some(HistoryIntent::Preview(
            self.fence()?,
            ConversationChange::HideMessage(self.draft.as_ref()?.id),
        ))
    }
    pub fn clear_intent(&self) -> Option<HistoryIntent> {
        if self.detailed || !self.browse() || self.page()?.total == 0 {
            return None;
        }
        Some(HistoryIntent::Preview(
            self.fence()?,
            ConversationChange::ClearMessages,
        ))
    }
    pub fn confirm_intent(&mut self) -> Option<HistoryIntent> {
        if self.pending.is_some() {
            return None;
        }
        let plan = self.preview.take()?;
        self.retire_actions();
        Some(HistoryIntent::Apply(plan))
    }
    pub fn export_picker_pending(&self) -> bool {
        !self.export_picker.is_none()
    }
    pub fn begin_export(&mut self) -> Option<Uuid> {
        if !self.browse() || self.export_picker_pending() {
            return None;
        }
        let fence = self.fence()?;
        self.retire_actions();
        self.export_picker.try_open((self.epoch(), fence))
    }
    pub fn finish_export(
        &mut self,
        ticket: Uuid,
        result: Result<Option<PathBuf>, String>,
    ) -> Option<HistoryIntent> {
        let (epoch, fence) = self.export_picker.take(ticket)?;
        if self.epoch() != epoch || !self.browse() || self.fence() != Some(fence) {
            return None;
        }
        self.retire_actions();
        match result {
            Ok(Some(path)) => Some(HistoryIntent::Export(fence, path)),
            Ok(None) => None,
            Err(error) => {
                self.error = Some(error);
                None
            }
        }
    }
    pub fn record_request(&mut self, request: HistoryRequest, sent: Result<(), String>) {
        if self.pending.is_some() {
            return;
        }
        self.retire_actions();
        if !matches!(request, HistoryRequest::Read(..)) {
            self.exported = false;
        }
        self.pending = sent.as_ref().ok().map(|_| request);
        self.error = sent.err();
    }
    fn reset_edit(&mut self) {
        self.draft = None;
        self.preview = None;
        self.exported = false;
    }
    pub fn read_result(
        &mut self,
        ticket: u64,
        character: CharacterId,
        result: Result<Box<ConversationHistoryPage>, String>,
    ) -> bool {
        let Some(HistoryRequest::Read(expected, fence, offset)) = self.pending.as_ref() else {
            return false;
        };
        if self.character != character || *expected != ticket {
            return false;
        }
        let (fence, offset) = (*fence, *offset);
        self.pending = None;
        self.retire_actions();
        match result {
            Ok(page)
                if page.character == character
                    && page.offset == offset
                    && fence.is_none_or(|f| f.at == page.at && f.selection == page.selection) =>
            {
                self.page = Some(page);
                self.reset_edit();
                self.error = None;
            }
            Ok(_) => self.error = Some("History identity mismatch".into()),
            Err(e) => self.error = Some(e),
        }
        true
    }
    pub fn action_result(
        &mut self,
        ticket: u64,
        character: CharacterId,
        result: Result<HistoryReceipt, String>,
    ) -> bool {
        if self.character != character
            || !matches!(self.pending(), Some(HistoryPending::Preview(t) | HistoryPending::Apply(t) | HistoryPending::Export(t)) if t == ticket)
        {
            return false;
        }
        let pending = self.pending.take();
        self.retire_actions();
        match (pending, result) {
            (Some(HistoryRequest::Preview(_, fence, change)), Ok(HistoryReceipt::Preview(p)))
                if p.character() == character
                    && p.timeline_fence() == fence
                    && self.fence() == Some(fence)
                    && same_change(&change, &p.operation()) =>
            {
                self.preview = Some(p)
            }
            (Some(HistoryRequest::Apply(_)), Ok(HistoryReceipt::Applied(refresh))) => {
                self.reset_edit();
                self.page = None;
                match refresh {
                    Ok(p) if p.character == character && p.offset == 0 => self.page = Some(p),
                    Ok(_) => {
                        self.error =
                            Some("History change committed; refresh identity mismatch".into())
                    }
                    Err(e) => {
                        self.error = Some(format!("History change committed; refresh failed: {e}"))
                    }
                }
            }
            (Some(HistoryRequest::Export(_)), Ok(HistoryReceipt::Exported(publication))) => {
                self.exported = true;
                if let ExportPublication::PublishedDurabilityUnconfirmed(warning) = publication {
                    self.error = Some(format!(
                        "Export published; durability unconfirmed: {warning}"
                    ));
                }
            }
            (_, Ok(_)) => self.error = Some("History result identity mismatch".into()),
            (_, Err(e)) => self.error = Some(e),
        }
        true
    }
}
