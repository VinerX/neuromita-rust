use crate::desktop_common::contracts::ChatOrigin;
use neuromita::{
    presentation::{ChatSelection, ConversationChange},
    timeline::EventId,
};
use uuid::Uuid;

#[derive(Debug, PartialEq, Eq)]
pub(in crate::desktop) enum SubmissionKind {
    Text,
    File { id: Uuid, path: String },
    Capture(Uuid),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::desktop) enum SubmissionReceiptKind {
    Chat,
    Capture,
}

#[derive(Debug, PartialEq, Eq)]
struct Pending {
    ticket: Uuid,
    origin: ChatOrigin,
    text: String,
    kind: SubmissionKind,
    draft_generation: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::desktop) enum ChangeKind {
    Reset,
    Hide(EventId),
    Revise(EventId),
}

impl ChangeKind {
    pub fn command(self) -> Option<ConversationChange> {
        match self {
            Self::Reset => Some(ConversationChange::ResetContext),
            _ => None,
        }
    }

    fn matches(self, operation: &ConversationChange) -> bool {
        match (self, operation) {
            (Self::Reset, ConversationChange::ResetContext) => true,
            (Self::Hide(id), ConversationChange::HideMessage(other))
            | (Self::Revise(id), ConversationChange::ReviseMessage(other, _)) => id == *other,
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::desktop) enum ChangePhase {
    Preview,
    Confirm(usize),
    Finishing { confirm: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::desktop) struct ChangeFlow {
    pub ticket: Uuid,
    pub origin: ChatOrigin,
    pub fence: neuromita::request::TimelineFence,
    pub kind: ChangeKind,
    pub phase: ChangePhase,
}

#[derive(Debug, PartialEq, Eq)]
pub(in crate::desktop) struct SentSubmission {
    pub text: String,
    pub kind: SubmissionKind,
    pub draft_generation: u64,
}

/// Selection-scoped admission and receipt identity. No transport or surface resources.
#[derive(Default)]
pub(in crate::desktop) struct ChatOperations {
    pending: Option<Pending>,
    roster_pending: Option<(Uuid, ChatOrigin)>,
    scope_pending: bool,
    change: Option<ChangeFlow>,
}

impl ChatOperations {
    pub fn message_pending(&self) -> bool {
        self.pending.is_some()
    }
    pub fn selection_ready(&self) -> bool {
        !self.scope_pending && self.roster_pending.is_none()
    }
    pub(super) fn observe_selection(&mut self) -> bool {
        std::mem::take(&mut self.scope_pending)
    }
    pub fn change(&self) -> Option<ChangeFlow> {
        self.change
    }
    pub(super) fn record_submission(
        &mut self,
        ticket: Uuid,
        origin: ChatOrigin,
        text: String,
        kind: SubmissionKind,
        draft_generation: u64,
    ) {
        debug_assert!(self.pending.is_none());
        self.pending = Some(Pending {
            ticket,
            origin,
            text,
            kind,
            draft_generation,
        });
    }
    pub(super) fn matches_submission(
        &self,
        ticket: Uuid,
        origin: ChatOrigin,
        receipt: SubmissionReceiptKind,
    ) -> bool {
        self.pending.as_ref().is_some_and(|p| {
            p.ticket == ticket
                && p.origin == origin
                && matches!(p.kind, SubmissionKind::Capture(_))
                    == (receipt == SubmissionReceiptKind::Capture)
        })
    }
    pub(super) fn finish_submission(
        &mut self,
        ticket: Uuid,
        origin: ChatOrigin,
        receipt: SubmissionReceiptKind,
        result: Result<(), String>,
    ) -> Option<Result<SentSubmission, String>> {
        if !self.matches_submission(ticket, origin, receipt) {
            return None;
        }
        let pending = self.pending.take().expect("matching submission");
        Some(result.map(|()| SentSubmission {
            text: pending.text,
            kind: pending.kind,
            draft_generation: pending.draft_generation,
        }))
    }
    pub fn record_roster(&mut self, ticket: Uuid, origin: ChatOrigin) {
        debug_assert!(self.roster_pending.is_none());
        self.roster_pending = Some((ticket, origin));
    }
    pub fn finish_roster(
        &mut self,
        ticket: Uuid,
        origin: ChatOrigin,
        result: &Result<ChatSelection, String>,
    ) -> bool {
        if self.roster_pending != Some((ticket, origin)) {
            return false;
        }
        if result.as_ref().is_ok_and(|selected| {
            selected.revision != origin.selection_revision || selected.character != origin.character
        }) {
            // A real change is settled by the canonical selection observation.
            return false;
        }
        self.roster_pending = None;
        true
    }
    pub fn begin_change(
        &mut self,
        ticket: Uuid,
        origin: ChatOrigin,
        fence: neuromita::request::TimelineFence,
        kind: ChangeKind,
    ) {
        debug_assert!(self.change.is_none());
        self.change = Some(ChangeFlow {
            ticket,
            origin,
            fence,
            kind,
            phase: ChangePhase::Preview,
        });
    }
    pub fn can_decide(&self, flow: ChangeFlow, confirm: bool) -> bool {
        self.change == Some(flow)
            && !matches!(flow.phase, ChangePhase::Finishing { .. })
            && (!confirm || matches!(flow.phase, ChangePhase::Confirm(_)))
    }
    pub fn record_decision(&mut self, flow: ChangeFlow, confirm: bool) {
        if self.can_decide(flow, confirm) {
            self.change = Some(ChangeFlow {
                phase: ChangePhase::Finishing { confirm },
                ..flow
            });
        }
    }
    pub fn finish_preview(
        &mut self,
        ticket: Uuid,
        origin: ChatOrigin,
        result: Result<(ConversationChange, usize), String>,
    ) -> Option<Result<(), String>> {
        let flow = self.change.as_mut().filter(|flow| {
            flow.ticket == ticket && flow.origin == origin && flow.phase == ChangePhase::Preview
        })?;
        match result {
            Ok((operation, count)) if flow.kind.matches(&operation) => {
                flow.phase = ChangePhase::Confirm(count);
                Some(Ok(()))
            }
            Ok(_) => None,
            Err(error) => {
                self.change = None;
                Some(Err(error))
            }
        }
    }
    /// A successful confirmed revision tells the surface to close its local editor.
    pub fn finish_change(
        &mut self,
        ticket: Uuid,
        origin: ChatOrigin,
        result: Result<(), String>,
    ) -> Option<Result<bool, String>> {
        let flow = self
            .change
            .filter(|flow| flow.ticket == ticket && flow.origin == origin)?;
        let ChangePhase::Finishing { confirm } = flow.phase else {
            return None;
        };
        self.change = None;
        Some(result.map(|()| confirm && matches!(flow.kind, ChangeKind::Revise(_))))
    }
    pub(super) fn selection_changed(&mut self) {
        *self = Self {
            scope_pending: true,
            ..Self::default()
        };
    }
}
