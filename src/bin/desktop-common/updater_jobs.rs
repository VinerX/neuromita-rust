use super::{
    contracts::{NativeUpdateOperation, Update},
    receipt_task::ReceiptTask,
};
use neuromita::updater::application::ApplicationUpdater;
#[cfg(feature = "rune-ui")]
use neuromita::updater::check::NativeDownloadResult;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub(super) struct UpdaterJobs {
    tasks: ReceiptTask<NativeUpdateOperation>,
    owner: Option<ApplicationUpdater>,
    stop: CancellationToken,
}

impl UpdaterJobs {
    pub(super) fn new(owner: Option<ApplicationUpdater>, stop: &CancellationToken) -> Self {
        Self {
            tasks: ReceiptTask::new(),
            owner,
            stop: stop.child_token(),
        }
    }

    pub(super) fn busy(&self) -> bool {
        self.tasks.busy()
    }

    pub(super) async fn complete(&mut self) -> Option<Update> {
        self.tasks.complete().await
    }

    pub(super) fn check(&mut self, ticket: Uuid) -> Option<Update> {
        let owner = self.owner.clone();
        let cancel = self.stop.child_token();
        self.tasks
            .start(NativeUpdateOperation::Check(ticket), async move {
                let result = match owner {
                    Some(owner) => owner.check(&cancel).await.map_err(|e| e.to_string()),
                    None => Err("Application updater is unavailable".into()),
                };
                Update::NativeUpdateChecked(ticket, result)
            })
    }

    pub(super) fn download(&mut self, ticket: Uuid) -> Option<Update> {
        let owner = self.owner.clone();
        let cancel = self.stop.child_token();
        self.tasks
            .start(NativeUpdateOperation::Download(ticket), async move {
                let result = match owner {
                    Some(owner) => owner.download(&cancel).await.map_err(|e| e.to_string()),
                    None => Err("Application updater is unavailable".into()),
                };
                Update::NativeUpdateDownloaded(ticket, result)
            })
    }

    #[cfg(feature = "rune-ui")]
    pub(super) fn prepare(&mut self, ticket: Uuid, review: NativeDownloadResult) -> Option<Update> {
        let owner = self.owner.clone();
        let cancel = self.stop.child_token();
        self.tasks
            .start(NativeUpdateOperation::Prepare(ticket), async move {
                let result = match owner {
                    Some(owner) => owner
                        .prepare(&review, &cancel)
                        .await
                        .map_err(|e| e.to_string()),
                    None => Err("Application updater is unavailable".into()),
                };
                Update::NativeUpdatePrepared(ticket, result)
            })
    }

    pub(super) async fn shutdown(&mut self, grace: std::time::Duration, publish: &impl Fn(Update)) {
        self.stop.cancel();
        self.tasks.shutdown(grace, publish).await;
    }
}

impl Drop for UpdaterJobs {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn updater_shares_admission_and_preserves_receipt_kind() {
        let stop = CancellationToken::new();
        let mut jobs = UpdaterJobs::new(None, &stop);
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let (send, receive) = tokio::sync::oneshot::channel();
        assert!(
            jobs.tasks
                .start(NativeUpdateOperation::Check(first), async move {
                    receive.await.unwrap();
                    Update::NativeUpdateChecked(first, Err("fixture".into()))
                })
                .is_none()
        );
        assert!(jobs.check(first).is_none());
        assert!(
            matches!(jobs.download(second), Some(Update::NativeUpdateDownloaded(id, Err(_))) if id == second)
        );
        assert!(jobs.busy());
        send.send(()).unwrap();
        assert!(
            matches!(jobs.complete().await, Some(Update::NativeUpdateChecked(id, Err(error))) if id == first && error == "fixture")
        );
        assert!(!jobs.busy());
        assert!(jobs.download(second).is_none());
        assert!(
            matches!(jobs.complete().await, Some(Update::NativeUpdateDownloaded(id, Err(error))) if id == second && error.contains("unavailable"))
        );
        let token = jobs.stop.child_token();
        let task_stop = token.clone();
        assert!(
            jobs.tasks
                .start(NativeUpdateOperation::Check(first), async move {
                    task_stop.cancelled().await;
                    Update::NativeUpdateChecked(first, Err("cancelled".into()))
                })
                .is_none()
        );
        let receipts = std::cell::RefCell::new(Vec::new());
        jobs.shutdown(std::time::Duration::from_secs(5), &|u| {
            receipts.borrow_mut().push(u)
        })
        .await;
        assert!(matches!(receipts.borrow().as_slice(),
            [Update::NativeUpdateChecked(id, Err(error))] if *id == first && error == "cancelled"));
        assert!(!jobs.busy());
        drop(jobs);
        assert!(token.is_cancelled());
        assert!(!stop.is_cancelled());
    }
}
