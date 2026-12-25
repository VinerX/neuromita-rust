use super::{
    contracts::{Command, InspectorOutcome, Update},
    receipt_task::{ReceiptKey, ReceiptTask, UNKNOWN_OUTCOME},
};
use neuromita::character::CharacterId;
use std::{future::Future, time::Duration};
use tokio::sync::mpsc;
use uuid::Uuid;

#[derive(Clone, Copy, PartialEq, Eq)]
struct InspectorTicket(Uuid, CharacterId);

impl ReceiptKey for InspectorTicket {
    fn failed(self, reason: String) -> Update {
        Update::CharacterInspector(self.0, self.1, Err(reason))
    }
}

pub(super) struct InspectorJobs<'a> {
    inbox: &'a mut mpsc::Receiver<Command>,
    write: ReceiptTask<InspectorTicket>,
}

impl<'a> InspectorJobs<'a> {
    pub(super) fn new(inbox: &'a mut mpsc::Receiver<Command>) -> Self {
        Self {
            inbox,
            write: ReceiptTask::new(),
        }
    }

    pub(super) fn start_write(
        &mut self,
        ticket: Uuid,
        character: CharacterId,
        work: impl Future<Output = Result<InspectorOutcome, String>> + Send + 'static,
    ) -> Option<Update> {
        self.write
            .start(InspectorTicket(ticket, character), async move {
                Update::CharacterInspector(ticket, character, work.await)
            })
    }

    // Leave later inspector commands in their bounded FIFO until the write receipt is published.
    pub(super) async fn recv(
        &mut self,
        input: &mut mpsc::Receiver<Command>,
        publish: &impl Fn(Update),
    ) -> Option<Command> {
        if self.write.busy() {
            tokio::select! {
                biased;
                Some(update) = self.write.complete() => publish(update),
                Some(command) = input.recv() => return Some(command),
            }
        }
        tokio::select! {
            Some(command) = self.inbox.recv() => Some(command),
            Some(command) = input.recv() => Some(command),
            else => None,
        }
    }

    pub(super) async fn shutdown(&mut self, grace: Duration, publish: &impl Fn(Update)) {
        self.inbox.close();
        match tokio::time::timeout(grace, self.write.complete()).await {
            Ok(Some(update)) => publish(update),
            Ok(None) => {}
            Err(_) => {
                let pending = std::mem::replace(&mut self.write, ReceiptTask::new());
                if let Some(ticket) = pending.active() {
                    publish(ticket.failed(UNKNOWN_OUTCOME.into()));
                }
            }
        }
        while let Ok(command) = self.inbox.try_recv() {
            if let Command::CharacterInspector(ticket, character, _) = command {
                publish(InspectorTicket(ticket, character).failed("Desktop stopped".into()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        command_bus::DesktopCommands,
        contracts::{InspectorAction, SpeechHold},
    };
    use super::*;
    use std::cell::RefCell;
    use tokio::sync::oneshot;

    fn export(ticket: Uuid) -> Command {
        Command::CharacterInspector(
            ticket,
            CharacterId::Kind,
            InspectorAction::Export("fixture".into(), vec![]),
        )
    }

    #[tokio::test]
    async fn inspector_jobs_blocked_export_keeps_input_and_release_live_in_fifo_order() {
        tokio::time::timeout(std::time::Duration::from_secs(3), blocked_export())
            .await
            .expect("blocked inspector stalled input or the next receipt");
    }

    async fn blocked_export() {
        let (send, mut inboxes) = DesktopCommands::split();
        let mut jobs = InspectorJobs::new(&mut inboxes.inspector);
        let updates = RefCell::new(Vec::new());
        let publish = |update| updates.borrow_mut().push(update);
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let read = Uuid::new_v4();
        send.try_send(export(first)).unwrap();
        assert!(matches!(
            jobs.recv(&mut inboxes.input, &publish).await,
            Some(Command::CharacterInspector(id, CharacterId::Kind, InspectorAction::Export(..))) if id == first
        ));
        let (release, wait) = oneshot::channel();
        assert!(
            jobs.start_write(first, CharacterId::Kind, async move {
                wait.await.unwrap();
                Err("export failed".into())
            })
            .is_none()
        );
        send.try_send(export(second)).unwrap();
        send.try_send(Command::CharacterInspector(
            read,
            CharacterId::Crazy,
            InspectorAction::Read,
        ))
        .unwrap();
        let capacity = send.capacity();
        for _ in 2..capacity {
            send.try_send(export(Uuid::new_v4())).unwrap();
        }
        assert!(matches!(
            send.try_send(export(Uuid::new_v4())),
            Err(mpsc::error::TrySendError::Full(_))
        ));
        let permit = send.speech_input().clone().try_reserve_owned().unwrap();
        let hold = Uuid::new_v4();
        send.try_send(Command::Refresh).unwrap();
        permit.send(Command::SpeechPushToTalk(SpeechHold::End { hold }));
        assert!(matches!(
            jobs.recv(&mut inboxes.input, &publish).await,
            Some(Command::Refresh)
        ));
        assert!(matches!(
            jobs.recv(&mut inboxes.input, &publish).await,
            Some(Command::SpeechPushToTalk(SpeechHold::End { hold: id })) if id == hold
        ));
        assert!(updates.borrow().is_empty());
        drop(send);
        release.send(()).unwrap();
        assert!(matches!(
            jobs.recv(&mut inboxes.input, &publish).await,
            Some(Command::CharacterInspector(id, _, InspectorAction::Export(..))) if id == second
        ));
        assert!(matches!(
            updates.borrow().as_slice(),
            [Update::CharacterInspector(id, CharacterId::Kind, Err(error))] if *id == first && error == "export failed"
        ));
        assert!(
            jobs.start_write(second, CharacterId::Kind, async { panic!("write panic") })
                .is_none()
        );
        assert!(matches!(
            jobs.recv(&mut inboxes.input, &publish).await,
            Some(Command::CharacterInspector(id, CharacterId::Crazy, InspectorAction::Read)) if id == read
        ));
        assert!(matches!(
            updates.borrow().as_slice(),
            [_, Update::CharacterInspector(id, CharacterId::Kind, Err(error))] if *id == second && error.contains("write panic")
        ));
    }

    #[tokio::test]
    async fn inspector_jobs_stalled_write_times_out_before_queued_receipts() {
        let (send, mut inboxes) = DesktopCommands::split();
        let mut jobs = InspectorJobs::new(&mut inboxes.inspector);
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        assert!(
            jobs.start_write(first, CharacterId::Kind, std::future::pending())
                .is_none()
        );
        send.try_send(export(second)).unwrap();
        drop(send);
        let receipts = RefCell::new(Vec::new());
        let publish = |update| receipts.borrow_mut().push(update);
        jobs.shutdown(Duration::ZERO, &publish).await;
        jobs.shutdown(Duration::ZERO, &publish).await;
        assert!(matches!(
            receipts.borrow().as_slice(),
            [Update::CharacterInspector(a, CharacterId::Kind, Err(error)),
             Update::CharacterInspector(b, CharacterId::Kind, Err(_))]
                if *a == first && error == UNKNOWN_OUTCOME && *b == second
        ));
    }

    #[tokio::test]
    async fn inspector_jobs_shutdown_finishes_active_write_and_rejects_queued_commands_once() {
        let (send, mut inboxes) = DesktopCommands::split();
        let mut jobs = InspectorJobs::new(&mut inboxes.inspector);
        let active = Uuid::new_v4();
        let queued = Uuid::new_v4();
        assert!(
            jobs.start_write(active, CharacterId::Crazy, async {
                Ok(InspectorOutcome::CaptionSaved)
            })
            .is_none()
        );
        send.try_send(export(queued)).unwrap();
        let updates = RefCell::new(Vec::new());
        let publish = |update| updates.borrow_mut().push(update);
        jobs.shutdown(Duration::from_secs(3), &publish).await;
        jobs.shutdown(Duration::ZERO, &publish).await;
        assert!(matches!(
            updates.borrow().as_slice(),
            [Update::CharacterInspector(a, CharacterId::Crazy, Ok(InspectorOutcome::CaptionSaved)),
             Update::CharacterInspector(b, CharacterId::Kind, Err(_))] if *a == active && *b == queued
        ));
        assert!(matches!(
            send.try_send(export(Uuid::new_v4())),
            Err(mpsc::error::TrySendError::Closed(_))
        ));
    }
}
