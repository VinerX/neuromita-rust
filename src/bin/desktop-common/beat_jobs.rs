use super::contracts::Update;
use neuromita::{
    game_link::{BeatCacheView, GameLinkHandle},
    music::batch::BatchSummary,
};
use tokio::{sync::watch, task::JoinHandle};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

type Progress = Option<BatchSummary>;
type Outcome = (
    Option<Result<BatchSummary, String>>,
    Result<BeatCacheView, String>,
);

struct ActiveBeat {
    ticket: Uuid,
    index: bool,
    cancel: CancellationToken,
    progress: watch::Receiver<Progress>,
    task: JoinHandle<Outcome>,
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

    fn rejection(ticket: Uuid, index: bool, error: String) -> Update {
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
        let task = tokio::task::spawn_blocking({
            let cancel = cancel.clone();
            move || work(cancel, send)
        });
        self.active = Some(ActiveBeat {
            ticket,
            index,
            cancel,
            progress,
            task,
        });
    }

    pub(super) fn cancel(&self, ticket: Uuid) {
        if let Some(active) = &self.active {
            if active.ticket == ticket {
                active.cancel.cancel();
            }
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
                (&mut active.task).await
            }
            result = &mut active.task => result,
        };
        let active = self.active.take().expect("admitted beat operation");
        Some(match result {
            Ok((result, view)) => Update::BeatFinished(active.ticket, result, view),
            Err(error) => Self::rejection(active.ticket, active.index, error.to_string()),
        })
    }

    pub(super) async fn shutdown(&mut self) {
        self.stop.cancel();
        if let Some(active) = self.active.take() {
            let _ = active.task.await;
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
        jobs.shutdown().await;
        assert!(receive.try_recv().is_ok());
        assert!(!jobs.busy());
        assert!(!stop.is_cancelled());
    }
}
