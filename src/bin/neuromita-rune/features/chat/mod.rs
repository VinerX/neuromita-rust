mod composer;
pub(in crate::desktop) mod disclosure;
pub(in crate::desktop) mod media;
pub(in crate::desktop) mod message_session;
mod operations;
mod projection;

use crate::desktop_common::contracts::ChatOrigin;
use composer::ComposerUi;
use neuromita::presentation::ConversationSnapshot;
pub(in crate::desktop) use operations::{
    ChangeFlow, ChangeKind, ChangePhase, SubmissionKind, SubmissionReceiptKind,
};
use operations::{ChatOperations, SentSubmission};
pub(in crate::desktop) use projection::{
    ConversationObservation, ConversationUi, HistoryRowKind, HistoryRows, RequestPhase,
    RequestVisual,
};
use uuid::Uuid;

#[derive(Default)]
pub(in crate::desktop) struct ChatFeature {
    composer: ComposerUi,
    operations: ChatOperations,
    conversation: ConversationUi,
}

impl ChatFeature {
    pub fn draft_generation(&self) -> u64 {
        self.composer.generation()
    }
    pub fn composer(&self) -> &ComposerUi {
        &self.composer
    }
    pub fn composer_mut(&mut self) -> &mut ComposerUi {
        &mut self.composer
    }
    pub fn operations(&self) -> &ChatOperations {
        &self.operations
    }
    pub fn operations_mut(&mut self) -> &mut ChatOperations {
        &mut self.operations
    }
    pub fn conversation(&self) -> &ConversationUi {
        &self.conversation
    }
    #[cfg(test)]
    pub fn conversation_fixture(&mut self) -> &mut ConversationUi {
        &mut self.conversation
    }
    pub fn observe(&mut self, next: Box<ConversationSnapshot>) -> ConversationObservation {
        let mut observation = self.conversation.observe(next);
        let was_pending = self.operations.observe_selection();
        observation.changed |= was_pending;
        observation.stream_text_only &= !was_pending;
        observation
    }
    pub fn record_submission(
        &mut self,
        ticket: Uuid,
        origin: ChatOrigin,
        text: String,
        kind: SubmissionKind,
    ) {
        self.operations
            .record_submission(ticket, origin, text, kind, self.composer.generation());
    }
    pub fn matches_submission(
        &self,
        ticket: Uuid,
        origin: ChatOrigin,
        receipt: SubmissionReceiptKind,
    ) -> bool {
        self.operations.matches_submission(ticket, origin, receipt)
    }
    #[cfg(test)]
    pub fn fixture_observe_selection(&mut self) {
        self.operations.observe_selection();
    }
    pub fn finish_submission(
        &mut self,
        ticket: Uuid,
        origin: ChatOrigin,
        receipt: SubmissionReceiptKind,
        result: Result<(), String>,
    ) -> Option<Result<SentSubmission, String>> {
        let result = self
            .operations
            .finish_submission(ticket, origin, receipt, result)?;
        if let Ok(sent) = &result {
            self.composer.clear_sent(&sent.text, sent.draft_generation);
        }
        Some(result)
    }
    pub fn observe_group_error(
        &mut self,
        attempt: neuromita::presentation::GroupAttemptId,
        error: String,
    ) -> bool {
        self.conversation.observe_group_error(attempt, error)
    }
    pub fn selection_changed(&mut self) {
        self.conversation.clear_group_error();
        self.operations.selection_changed();
        self.composer.reset_selection();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use neuromita::{
        character::CharacterId,
        presentation::{ChatSelection, ConversationChange, SpeechDraftSnapshot},
        timeline::EventId,
    };

    fn origin(revision: u64) -> ChatOrigin {
        ChatOrigin {
            character: CharacterId::Crazy,
            selection_revision: revision,
        }
    }
    fn draft(revision: u64, text: &str) -> SpeechDraftSnapshot {
        SpeechDraftSnapshot {
            selection: ChatSelection {
                character: CharacterId::Crazy,
                revision: 1,
            },
            revision,
            draft: text.into(),
        }
    }
    fn text(chat: &mut ChatFeature, value: &str) {
        chat.composer_mut().editor_mut().replace_text(value);
        chat.composer_mut().begin();
    }

    #[test]
    fn submission_receipt_is_one_shot_and_only_clears_the_sent_draft() {
        let mut chat = ChatFeature::default();
        let ticket = Uuid::new_v4();
        text(&mut chat, "hello");
        chat.record_submission(ticket, origin(1), "hello".into(), SubmissionKind::Text);
        assert!(
            chat.finish_submission(ticket, origin(2), SubmissionReceiptKind::Chat, Ok(()))
                .is_none()
        );
        assert!(
            chat.finish_submission(ticket, origin(1), SubmissionReceiptKind::Capture, Ok(()))
                .is_none()
        );
        assert!(
            chat.finish_submission(
                Uuid::new_v4(),
                origin(1),
                SubmissionReceiptKind::Chat,
                Ok(())
            )
            .is_none()
        );
        assert!(chat.operations().message_pending());
        assert_eq!(chat.composer().editor().text, "hello");
        assert!(
            chat.finish_submission(ticket, origin(1), SubmissionReceiptKind::Chat, Ok(()))
                .unwrap()
                .is_ok()
        );
        assert!(chat.composer().editor().text.is_empty());
        assert!(!chat.operations().message_pending());
        assert!(
            chat.finish_submission(ticket, origin(1), SubmissionReceiptKind::Chat, Ok(()))
                .is_none()
        );
    }

    #[test]
    fn equal_text_after_local_or_observed_aba_is_not_the_sent_draft() {
        let mut chat = ChatFeature::default();
        let first = Uuid::new_v4();
        text(&mut chat, "same");
        chat.record_submission(first, origin(1), "same".into(), SubmissionKind::Text);
        text(&mut chat, "different");
        text(&mut chat, "same");
        assert!(
            chat.finish_submission(first, origin(1), SubmissionReceiptKind::Chat, Ok(()))
                .unwrap()
                .is_ok()
        );
        assert_eq!(chat.composer().editor().text, "same");

        let mut chat = ChatFeature::default();
        chat.composer_mut().observe(draft(1, "same"));
        let second = Uuid::new_v4();
        chat.record_submission(
            second,
            origin(1),
            "same".into(),
            SubmissionKind::Capture(Uuid::new_v4()),
        );
        chat.composer_mut().observe(draft(2, ""));
        chat.composer_mut().observe(draft(3, "same"));
        assert!(
            chat.finish_submission(second, origin(1), SubmissionReceiptKind::Capture, Ok(()))
                .unwrap()
                .is_ok()
        );
        assert_eq!(chat.composer().editor().text, "same");
    }

    #[test]
    fn failed_submission_preserves_draft_and_selection_retires_pending_operations() {
        let mut chat = ChatFeature::default();
        text(&mut chat, "keep");
        let first = Uuid::new_v4();
        chat.record_submission(
            first,
            origin(1),
            "keep".into(),
            SubmissionKind::File {
                id: Uuid::new_v4(),
                path: "a.jpg".into(),
            },
        );
        assert_eq!(
            chat.finish_submission(
                first,
                origin(1),
                SubmissionReceiptKind::Chat,
                Err("failed".into())
            ),
            Some(Err("failed".into()))
        );
        assert_eq!(chat.composer().editor().text, "keep");
        let next = Uuid::new_v4();
        chat.record_submission(next, origin(1), "keep".into(), SubmissionKind::Text);
        chat.selection_changed();
        assert!(!chat.operations().selection_ready());
        assert!(!chat.operations().message_pending());
        assert!(
            chat.finish_submission(next, origin(1), SubmissionReceiptKind::Chat, Ok(()))
                .is_none()
        );
        chat.composer_mut().clear_selection_editor();
        assert!(chat.composer().editor().text.is_empty());
        chat.fixture_observe_selection();
        assert!(chat.operations().selection_ready());
    }

    #[test]
    fn roster_receipt_must_match_origin_and_real_change_waits_for_observation() {
        let mut chat = ChatFeature::default();
        let ticket = Uuid::new_v4();
        let same = ChatSelection {
            character: origin(1).character,
            revision: 1,
        };
        chat.operations_mut().record_roster(ticket, origin(1));
        assert!(!chat.operations().selection_ready());
        assert!(
            !chat
                .operations_mut()
                .finish_roster(ticket, origin(2), &Err("foreign".into()))
        );
        assert!(
            !chat
                .operations_mut()
                .finish_roster(Uuid::new_v4(), origin(1), &Ok(same))
        );
        assert!(!chat.operations_mut().finish_roster(
            ticket,
            origin(1),
            &Ok(ChatSelection {
                revision: 2,
                ..same
            })
        ));
        assert!(!chat.operations().selection_ready());
        chat.selection_changed();
        chat.fixture_observe_selection();
        assert!(chat.operations().selection_ready());
        assert!(
            !chat
                .operations_mut()
                .finish_roster(ticket, origin(1), &Ok(same))
        );
        let second = Uuid::new_v4();
        chat.operations_mut().record_roster(second, origin(2));
        assert!(
            chat.operations_mut()
                .finish_roster(second, origin(2), &Err("rejected".into()))
        );
        assert!(chat.operations().selection_ready());
    }

    #[test]
    fn confirmation_fences_kind_phase_and_origin_and_handles_cancellation() {
        let mut chat = ChatFeature::default();
        let ticket = Uuid::new_v4();
        let event = EventId(Uuid::new_v4());
        use neuromita::timeline::{ContextAnchor, domain::BranchId, selection::TimelineSelection};
        let branch_id = Uuid::new_v4();
        let fence = neuromita::request::TimelineFence {
            at: ContextAnchor {
                branch_id,
                through: 1,
            },
            selection: TimelineSelection {
                branch_id: BranchId(branch_id),
                generation: 1,
            },
        };
        chat.operations_mut()
            .begin_change(ticket, origin(1), fence, ChangeKind::Revise(event));
        let preview = chat.operations().change().unwrap();
        assert!(!chat.operations().can_decide(preview, true));
        assert!(chat.operations().can_decide(preview, false));
        assert!(
            chat.operations_mut()
                .finish_preview(
                    ticket,
                    origin(1),
                    Ok((ConversationChange::HideMessage(event), 1))
                )
                .is_none()
        );
        assert!(
            chat.operations_mut()
                .finish_preview(
                    ticket,
                    origin(2),
                    Ok((ConversationChange::ReviseMessage(event, "new".into()), 1))
                )
                .is_none()
        );
        assert_eq!(
            chat.operations_mut().finish_preview(
                ticket,
                origin(1),
                Ok((ConversationChange::ReviseMessage(event, "new".into()), 1))
            ),
            Some(Ok(()))
        );
        let confirm = chat.operations().change().unwrap();
        assert_eq!(confirm.phase, ChangePhase::Confirm(1));
        assert!(!chat.operations().can_decide(preview, false));
        chat.operations_mut().record_decision(confirm, true);
        assert!(
            chat.operations_mut()
                .finish_change(ticket, origin(2), Ok(()))
                .is_none()
        );
        assert_eq!(
            chat.operations_mut()
                .finish_change(ticket, origin(1), Ok(())),
            Some(Ok(true))
        );
        assert!(
            chat.operations_mut()
                .finish_change(ticket, origin(1), Ok(()))
                .is_none()
        );

        let second = Uuid::new_v4();
        chat.operations_mut()
            .begin_change(second, origin(1), fence, ChangeKind::Reset);
        let flow = chat.operations().change().unwrap();
        chat.operations_mut().record_decision(flow, false);
        assert!(
            chat.operations_mut()
                .finish_preview(second, origin(1), Ok((ConversationChange::ResetContext, 2)))
                .is_none()
        );
        assert_eq!(
            chat.operations_mut()
                .finish_change(second, origin(1), Ok(())),
            Some(Ok(false))
        );
        assert!(chat.operations().change().is_none());
    }
}
