use super::{
    contracts::{Command, GlobalReceipt, ProfileResult, Update},
    receipt_task::{ReceiptKey, TicketTasks},
};
#[cfg(feature = "rune-ui")]
use neuromita::timeline::EventId;
use std::{future::Future, time::Duration};
use uuid::Uuid;

#[derive(Clone, Copy, PartialEq, Eq)]
enum BackgroundKey {
    GlobalMaintenance(Uuid),
    Profile(Uuid),
    #[cfg(feature = "rune-ui")]
    ReplyText(Uuid, EventId),
    #[cfg(feature = "rune-ui")]
    ArchiveCopyRemoved(Uuid),
    #[cfg(feature = "rune-ui")]
    VoiceReplay(Uuid, super::contracts::ChatOrigin),
}

impl ReceiptKey for BackgroundKey {
    fn failed(self, error: String) -> Update {
        match self {
            Self::GlobalMaintenance(ticket) => Update::GlobalMaintenance(ticket, Err(error)),
            Self::Profile(ticket) => Update::Profile(ticket, Err(error)),
            #[cfg(feature = "rune-ui")]
            Self::ReplyText(ticket, event) => Update::ReplyText(ticket, event, None),
            #[cfg(feature = "rune-ui")]
            Self::ArchiveCopyRemoved(ticket) => Update::ArchiveCopyRemoved(ticket, false),
            #[cfg(feature = "rune-ui")]
            Self::VoiceReplay(ticket, origin) => {
                Update::VoiceReplayFinished(ticket, origin, Err(error))
            }
        }
    }
}

#[derive(Default)]
pub(super) struct BackgroundJobs {
    tasks: TicketTasks<BackgroundKey, Update>,
}

impl BackgroundJobs {
    pub(super) fn global_maintenance(
        &mut self,
        ticket: Uuid,
        work: impl FnOnce() -> Result<GlobalReceipt, String> + Send + 'static,
    ) {
        self.tasks
            .start_blocking(BackgroundKey::GlobalMaintenance(ticket), move || {
                Ok(Update::GlobalMaintenance(ticket, work()))
            });
    }

    pub(super) fn profile(
        &mut self,
        ticket: Uuid,
        work: impl Future<Output = Result<ProfileResult, String>> + Send + 'static,
    ) {
        self.tasks
            .start(BackgroundKey::Profile(ticket), async move {
                Ok(Update::Profile(ticket, work.await))
            });
    }

    #[cfg(feature = "rune-ui")]
    pub(super) fn reply_text(
        &mut self,
        ticket: Uuid,
        event: EventId,
        work: impl Future<Output = Option<String>> + Send + 'static,
    ) {
        self.tasks
            .start(BackgroundKey::ReplyText(ticket, event), async move {
                Ok(Update::ReplyText(ticket, event, work.await))
            });
    }

    #[cfg(feature = "rune-ui")]
    pub(super) fn remove_archive_copy(
        &mut self,
        ticket: Uuid,
        work: impl Future<Output = bool> + Send + 'static,
    ) {
        self.tasks
            .start(BackgroundKey::ArchiveCopyRemoved(ticket), async move {
                Ok(Update::ArchiveCopyRemoved(ticket, work.await))
            });
    }

    #[cfg(feature = "rune-ui")]
    pub(super) fn replay_voice(
        &mut self,
        ticket: Uuid,
        origin: super::contracts::ChatOrigin,
        work: impl Future<Output = Result<(), String>> + Send + 'static,
    ) {
        self.tasks
            .start(BackgroundKey::VoiceReplay(ticket, origin), async move {
                Ok(Update::VoiceReplayFinished(ticket, origin, work.await))
            });
    }

    pub(super) async fn next(&mut self) -> Option<Update> {
        let (key, result) = self.tasks.complete().await?;
        Some(result.unwrap_or_else(|error| key.failed(error)))
    }

    pub(super) fn reject_queued(command: Command) -> Option<Update> {
        let key = match command {
            Command::GlobalMaintenance(id, _) => BackgroundKey::GlobalMaintenance(id),
            Command::Profile(id, _) => BackgroundKey::Profile(id),
            #[cfg(feature = "rune-ui")]
            Command::ReadReplyText(id, _, event, ..) => BackgroundKey::ReplyText(id, event),
            #[cfg(feature = "rune-ui")]
            Command::RemoveArchiveCopy(id, _) => BackgroundKey::ArchiveCopyRemoved(id),
            #[cfg(feature = "rune-ui")]
            Command::ReplayVoice(id, origin, ..) => BackgroundKey::VoiceReplay(id, origin),
            _ => return None,
        };
        Some(key.failed("Desktop stopped".into()))
    }

    pub(super) async fn shutdown(&mut self, grace: Duration, publish: &impl Fn(Update)) {
        self.tasks.abort_all();
        self.tasks
            .drain(grace, |key, result| {
                publish(result.unwrap_or_else(|error| key.failed(error)))
            })
            .await;
    }
}

#[cfg(test)]
mod tests {
    use super::super::receipt_task::UNKNOWN_OUTCOME;
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn background_jobs_rejects_queued_profile_with_original_ticket() {
        let id = Uuid::new_v4();
        let action = super::super::contracts::ProfileAction::Preview("fixture".into());
        assert!(matches!(
            BackgroundJobs::reject_queued(Command::Profile(id, action)),
            Some(Update::Profile(ticket, Err(_))) if ticket == id
        ));
    }

    #[tokio::test]
    async fn background_jobs_stalled_blocking_work_resolves_once_without_claiming_cancellation() {
        let mut jobs = BackgroundJobs::default();
        let ticket = Uuid::new_v4();
        let (started, ready) = tokio::sync::oneshot::channel();
        let (release, wait) = std::sync::mpsc::channel::<()>();
        jobs.global_maintenance(ticket, move || {
            started.send(()).unwrap();
            let _ = wait.recv_timeout(Duration::from_secs(3));
            Ok(GlobalReceipt::Applied(None))
        });
        ready.await.unwrap();
        let receipts = RefCell::new(Vec::new());
        let publish = |update| receipts.borrow_mut().push(update);
        jobs.shutdown(Duration::ZERO, &publish).await;
        drop(release);
        jobs.shutdown(Duration::ZERO, &publish).await;
        assert!(matches!(
            receipts.borrow().as_slice(),
            [Update::GlobalMaintenance(id, Err(error))] if *id == ticket && error == UNKNOWN_OUTCOME
        ));
    }

    #[tokio::test]
    async fn background_jobs_panics_preserve_kind_and_concurrent_tickets() {
        let mut jobs = BackgroundJobs::default();
        let global = Uuid::new_v4();
        let profile = Uuid::new_v4();
        let success = Uuid::new_v4();
        jobs.global_maintenance(global, || panic!("global panic"));
        jobs.profile(profile, async { panic!("profile panic") });
        jobs.profile(success, async { Ok(ProfileResult::Exported) });

        let mut seen = Vec::new();
        while let Some(update) = jobs.next().await {
            match update {
                Update::GlobalMaintenance(id, Err(error)) if id == global => {
                    assert!(error.contains("global panic"));
                    seen.push(id);
                }
                Update::Profile(id, Err(error)) if id == profile => {
                    assert!(error.contains("profile panic"));
                    seen.push(id);
                }
                Update::Profile(id, Ok(ProfileResult::Exported)) if id == success => seen.push(id),
                _ => panic!("unexpected background receipt"),
            }
        }
        assert_eq!(seen.len(), 3);
        assert!(
            [global, profile, success]
                .iter()
                .all(|id| seen.contains(id))
        );
    }

    #[tokio::test]
    async fn background_jobs_shutdown_keeps_started_blocking_result() {
        let mut jobs = BackgroundJobs::default();
        let ticket = Uuid::new_v4();
        let (started, ready) = tokio::sync::oneshot::channel();
        jobs.global_maintenance(ticket, move || {
            started.send(()).unwrap();
            Ok(GlobalReceipt::Applied(None))
        });
        ready.await.unwrap();

        let seen = RefCell::new(Vec::new());
        jobs.shutdown(Duration::from_secs(3), &|update| {
            seen.borrow_mut().push(update)
        })
        .await;
        assert!(matches!(
            seen.into_inner().as_slice(),
            [Update::GlobalMaintenance(id, Ok(GlobalReceipt::Applied(None)))] if *id == ticket
        ));
    }

    #[tokio::test]
    async fn background_jobs_shutdown_resolves_each_cancelled_ticket_once() {
        let mut jobs = BackgroundJobs::default();
        let tickets = [Uuid::new_v4(), Uuid::new_v4()];
        for ticket in tickets {
            jobs.profile(ticket, std::future::pending());
        }
        let seen = RefCell::new(Vec::new());
        jobs.shutdown(Duration::from_secs(3), &|update| match update {
            Update::Profile(id, Err(error)) if error.contains("cancelled") => {
                seen.borrow_mut().push(id);
            }
            _ => panic!("missing profile cancellation"),
        })
        .await;
        let seen = seen.into_inner();
        assert_eq!(seen.len(), tickets.len());
        assert!(tickets.iter().all(|id| seen.contains(id)));
        assert!(jobs.next().await.is_none());
    }

    #[cfg(feature = "rune-ui")]
    #[tokio::test]
    async fn background_jobs_archive_failures_preserve_ticket_and_event() {
        let mut jobs = BackgroundJobs::default();
        let read = Uuid::new_v4();
        let event = EventId(Uuid::new_v4());
        let remove = Uuid::new_v4();
        jobs.reply_text(read, event, async { panic!("archive panic") });
        jobs.remove_archive_copy(remove, std::future::pending());
        assert!(matches!(
            jobs.next().await,
            Some(Update::ReplyText(id, target, None)) if id == read && target == event
        ));
        let seen = RefCell::new(Vec::new());
        jobs.shutdown(Duration::from_secs(3), &|update| {
            seen.borrow_mut().push(update)
        })
        .await;
        assert!(matches!(
            seen.into_inner().as_slice(),
            [Update::ArchiveCopyRemoved(id, false)] if *id == remove
        ));
    }
}
