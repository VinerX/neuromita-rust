use super::contracts::Update;
use super::receipt_task::{LatestTask, ReceiptKey};
use neuromita::{
    character::CharacterId, presentation::ConversationError, timeline::selection::TimelineSelection,
};
use std::future::Future;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ReadTicket {
    History(u64, CharacterId),
    #[cfg(feature = "rune-ui")]
    Inspector(uuid::Uuid, CharacterId),
}

impl ReceiptKey for ReadTicket {
    fn failed(self, reason: String) -> Update {
        match self {
            Self::History(id, character) => Update::CharacterHistory(id, character, Err(reason)),
            #[cfg(feature = "rune-ui")]
            Self::Inspector(id, character) => {
                Update::CharacterInspector(id, character, Err(reason))
            }
        }
    }
}

/// One replaceable read per viewer. Writes and exports must never enter these slots.
pub(super) struct CharacterReads {
    history: LatestTask<(ReadTicket, TimelineSelection)>,
    inspector: LatestTask<(ReadTicket, TimelineSelection)>,
}

impl ReceiptKey for (ReadTicket, TimelineSelection) {
    fn failed(self, reason: String) -> Update {
        self.0.failed(reason)
    }
}

impl CharacterReads {
    pub(super) fn new() -> Self {
        Self {
            history: LatestTask::new(),
            inspector: LatestTask::new(),
        }
    }

    pub(super) fn start(
        &mut self,
        ticket: ReadTicket,
        selection: TimelineSelection,
        work: impl Future<Output = Update> + Send + 'static,
    ) {
        let slot = match ticket {
            ReadTicket::History(..) => &mut self.history,
            #[cfg(feature = "rune-ui")]
            ReadTicket::Inspector(..) => &mut self.inspector,
        };
        slot.start((ticket, selection), work);
    }

    pub(super) fn shutdown(&mut self, publish: &impl Fn(Update)) {
        for slot in [&mut self.history, &mut self.inspector] {
            if let Some(update) = slot.stop() {
                publish(update);
            }
        }
    }

    pub(super) async fn next(
        &mut self,
        current: &tokio::sync::watch::Receiver<TimelineSelection>,
    ) -> Option<Update> {
        let ((ticket, admitted), update) = tokio::select! {
            result = self.history.complete_with_key(), if self.history.busy() => result,
            result = self.inspector.complete_with_key(), if self.inspector.busy() => result,
            else => return std::future::pending().await,
        }?;
        Some(if *current.borrow() == admitted {
            update
        } else {
            ticket.failed(ConversationError::StalePreview.to_string())
        })
    }
}

#[cfg(all(test, feature = "rune-ui"))]
mod tests {
    use super::*;
    use tokio::sync::{oneshot, watch};

    #[tokio::test]
    async fn character_reads_isolate_viewers_and_reject_late_selection() {
        let selection = TimelineSelection {
            branch_id: neuromita::timeline::domain::BranchId(uuid::Uuid::new_v4()),
            generation: 1,
        };
        let (change, current) = watch::channel(selection);
        let mut jobs = CharacterReads::new();
        let (release, wait) = oneshot::channel();
        let history = ReadTicket::History(42, CharacterId::Kind);
        jobs.start(history, selection, async move {
            wait.await.unwrap();
            history.failed("old result".into())
        });
        let id = uuid::Uuid::new_v4();
        let inspector = ReadTicket::Inspector(id, CharacterId::Crazy);
        jobs.start(inspector, selection, async move {
            Update::CharacterInspector(
                id,
                CharacterId::Crazy,
                Ok(super::super::contracts::InspectorOutcome::Image(vec![3])),
            )
        });
        assert!(
            matches!(jobs.next(&current).await, Some(Update::CharacterInspector(ticket, CharacterId::Crazy, Ok(_))) if ticket == id)
        );
        jobs.start(inspector, selection, std::future::pending());
        change.send_replace(TimelineSelection {
            generation: 2,
            ..selection
        });
        release.send(()).unwrap();
        assert!(
            matches!(jobs.next(&current).await, Some(Update::CharacterHistory(42, CharacterId::Kind, Err(e))) if e == ConversationError::StalePreview.to_string())
        );
        let stopped = std::cell::RefCell::new(Vec::new());
        let publish = |update| stopped.borrow_mut().push(update);
        jobs.shutdown(&publish);
        jobs.shutdown(&publish);
        assert!(matches!(
            stopped.borrow().as_slice(),
            [Update::CharacterInspector(ticket, CharacterId::Crazy, Err(_))] if *ticket == id
        ));
    }
}
