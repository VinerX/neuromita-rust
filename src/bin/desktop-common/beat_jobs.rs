use super::{
    contracts::Update,
    receipt_task::{ReceiptKey, ReceiptTask},
};
use neuromita::{
    game_link::{BeatCacheView, GameLinkHandle},
    music::batch::BatchSummary,
};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

type Progress = Option<BatchSummary>;
type Outcome = (
    Option<Result<BatchSummary, String>>,
    Result<BeatCacheView, String>,
);

#[derive(Clone, Copy, PartialEq, Eq)]
struct BeatOperation {
    ticket: Uuid,
    index: bool,
}

impl ReceiptKey for BeatOperation {
    fn failed(self, reason: String) -> Update {
        BeatJobs::rejection(self.ticket, self.index, reason)
    }
}

struct ActiveBeat {
    ticket: Uuid,
    cancel: CancellationToken,
    progress: watch::Receiver<Progress>,
    task: ReceiptTask<BeatOperation>,
}

pub(super) struct BeatJobs {
    active: Option<ActiveBeat>,
    stop: CancellationToken,
}

impl BeatJobs {
    pub(super) fn new(stop: &CancellationToken) -> Self {
        Self {
            active: None,
            stop: stop.child_token(),
        }
    }

    pub(super) fn busy(&self) -> bool {
        self.active.is_some()
    }

    pub(super) fn start(
        &mut self,
        ticket: Uuid,
        index: bool,
        owner: Option<GameLinkHandle>,
    ) -> Option<Update> {
        if let Some(active) = &self.active {
            return (active.ticket != ticket).then(|| {
                Self::rejection(ticket, index, "Beat operation already in progress".into())
            });
        }
        let Some(owner) = owner else {
            return Some(Self::rejection(
                ticket,
                index,
                "GameLink is unavailable".into(),
            ));
        };
        self.start_work(ticket, index, move |cancel, progress| {
            let result = index.then(|| {
                owner.index_beats(&cancel, |summary| {
                    progress.send_replace(Some(summary));
                })
            });
            (result, owner.beat_cache_view())
        });
        None
    }

    pub(super) fn rejection(ticket: Uuid, index: bool, error: String) -> Update {
        Update::BeatFinished(ticket, index.then(|| Err(error.clone())), Err(error))
    }

    fn start_work(
        &mut self,
        ticket: Uuid,
        index: bool,
        work: impl FnOnce(CancellationToken, watch::Sender<Progress>) -> Outcome + Send + 'static,
    ) {
        debug_assert!(self.active.is_none());
        let cancel = self.stop.child_token();
        let (send, progress) = watch::channel(None);
        let task = ReceiptTask::blocking(BeatOperation { ticket, index }, {
            let cancel = cancel.clone();
            move || {
                let (result, view) = work(cancel, send);
                Update::BeatFinished(ticket, result, view)
            }
        });
        self.active = Some(ActiveBeat {
            ticket,
            cancel,
            progress,
            task,
        });
    }

    pub(super) fn cancel(&self, ticket: Uuid) {
        if let Some(active) = &self.active
            && active.ticket == ticket
        {
            active.cancel.cancel();
        }
    }

    pub(super) async fn next(&mut self) -> Option<Update> {
        let active = self.active.as_mut()?;
        let result = tokio::select! {
            biased;
            changed = active.progress.changed() => {
                if changed.is_ok() {
                    if let Some(summary) = *active.progress.borrow_and_update() {
                        return Some(Update::BeatProgress(active.ticket, summary));
                    }
                    return None;
                }
                // The worker has closed its progress channel. Wait for the same task;
                // a closed watch must not starve completion in the outer select.
                active.task.complete().await
            }
            result = active.task.complete() => result,
        };
        self.active = None;
        result
    }

    pub(super) async fn shutdown(&mut self, grace: std::time::Duration, publish: &impl Fn(Update)) {
        self.stop.cancel();
        if let Some(mut active) = self.active.take() {
            active.task.shutdown(grace, publish).await;
        }
    }
}

impl Drop for BeatJobs {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn beat_jobs_reject_conflicts_and_cancel_only_matching_ticket() {
        let stop = CancellationToken::new();
        let mut jobs = BeatJobs::new(&stop);
        let first = Uuid::new_v4();
        let other = Uuid::new_v4();
        let (send, receive) = std::sync::mpsc::channel();
        jobs.start_work(first, true, move |cancel, _| {
            receive.recv().unwrap();
            assert!(cancel.is_cancelled());
            (Some(Err("cancelled".into())), Err("fixture".into()))
        });
        assert!(jobs.start(first, false, None).is_none());
        assert!(
            matches!(jobs.start(other, false, None), Some(Update::BeatFinished(id, None, Err(_))) if id == other)
        );
        jobs.cancel(other);
        assert!(!jobs.active.as_ref().unwrap().cancel.is_cancelled());
        jobs.cancel(first);
        send.send(()).unwrap();
        assert!(
            matches!(jobs.next().await, Some(Update::BeatFinished(id, Some(Err(error)), Err(_))) if id == first && error == "cancelled")
        );
        assert!(!jobs.busy());
        assert!(
            matches!(jobs.start(other, true, None), Some(Update::BeatFinished(id, Some(Err(_)), Err(_))) if id == other)
        );
        assert!(!stop.is_cancelled());
    }

    #[tokio::test]
    async fn beat_jobs_progress_is_scoped_and_precedes_completion() {
        let stop = CancellationToken::new();
        let mut jobs = BeatJobs::new(&stop);
        let ticket = Uuid::new_v4();
        let summary = BatchSummary {
            scanned: 3,
            generated: 2,
            ..Default::default()
        };
        jobs.start_work(ticket, true, move |_, progress| {
            progress.send_replace(Some(summary));
            (Some(Ok(summary)), Err("fixture".into()))
        });
        assert!(
            matches!(jobs.next().await, Some(Update::BeatProgress(id, progress)) if id == ticket && progress == summary)
        );
        assert!(
            matches!(jobs.next().await, Some(Update::BeatFinished(id, Some(Ok(result)), Err(_))) if id == ticket && result == summary)
        );
        jobs.start_work(ticket, false, |_, _| (None, Err("fixture".into())));
        assert!(
            matches!(jobs.next().await, Some(Update::BeatFinished(id, None, Err(_))) if id == ticket)
        );
    }

    #[tokio::test]
    async fn beat_jobs_panic_resolves_original_receipt_and_shutdown_drains() {
        let stop = CancellationToken::new();
        let mut jobs = BeatJobs::new(&stop);
        let first = Uuid::new_v4();
        jobs.start_work(first, true, |_, _| panic!("fixture"));
        assert!(
            matches!(jobs.next().await, Some(Update::BeatFinished(id, Some(Err(_)), Err(_))) if id == first)
        );
        assert!(!jobs.busy());
        let (send, receive) = std::sync::mpsc::channel();
        jobs.start_work(first, true, move |cancel, _| {
            while !cancel.is_cancelled() {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            send.send(()).unwrap();
            (None, Err("fixture".into()))
        });
        let receipts = std::cell::RefCell::new(Vec::new());
        jobs.shutdown(std::time::Duration::from_secs(5), &|u| {
            receipts.borrow_mut().push(u)
        })
        .await;
        assert!(
            matches!(receipts.borrow().as_slice(), [Update::BeatFinished(id, None, Err(_))] if *id == first)
        );
        assert!(receive.try_recv().is_ok());
        assert!(!jobs.busy());
        assert!(!stop.is_cancelled());
    }
}
