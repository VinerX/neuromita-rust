use std::{collections::HashMap, future::Future};
use tokio::task::JoinSet;
use uuid::Uuid;

use super::contracts::{
    DatasetOperation, NativeUpdateOperation, Update, VoiceSetUpdate, WorkerBrowserUpdate,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PresetProbeOperation(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct WorkerOperation(pub Uuid);

impl WorkerOperation {
    pub(super) fn finish(self, result: Result<WorkerBrowserUpdate, String>) -> Update {
        #[cfg(feature = "rune-ui")]
        {
            Update::WorkerBrowserAt(self.0, result)
        }
        #[cfg(not(feature = "rune-ui"))]
        {
            Update::WorkerBrowser(result)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct VoiceSetOperation(pub Uuid);

impl VoiceSetOperation {
    pub(super) fn finish(self, result: Result<VoiceSetUpdate, String>) -> Update {
        #[cfg(feature = "rune-ui")]
        {
            Update::VoiceSetAt(self.0, result)
        }
        #[cfg(not(feature = "rune-ui"))]
        {
            Update::VoiceSet(result)
        }
    }
}

pub(super) const UNKNOWN_OUTCOME: &str = "Desktop shutdown timed out. Operation outcome unknown";

pub(super) trait ReceiptKey: Copy + Eq {
    fn failed(self, error: String) -> Update;
}

impl ReceiptKey for PresetProbeOperation {
    fn failed(self, error: String) -> Update {
        Update::PresetChecked(self.0, Err(error))
    }
}

impl ReceiptKey for WorkerOperation {
    fn failed(self, error: String) -> Update {
        self.finish(Err(error))
    }
}

impl ReceiptKey for VoiceSetOperation {
    fn failed(self, error: String) -> Update {
        self.finish(Err(error))
    }
}

impl ReceiptKey for DatasetOperation {
    fn failed(self, error: String) -> Update {
        match self {
            Self::Query(ticket) => Update::Dataset(ticket, Err(error)),
            Self::Export(ticket) => Update::DatasetExported(ticket, Err(error)),
        }
    }
}

impl ReceiptKey for NativeUpdateOperation {
    fn failed(self, error: String) -> Update {
        match self {
            Self::Check(ticket) => Update::NativeUpdateChecked(ticket, Err(error)),
            Self::Download(ticket) => Update::NativeUpdateDownloaded(ticket, Err(error)),
            #[cfg(feature = "rune-ui")]
            Self::Prepare(ticket) => Update::NativeUpdatePrepared(ticket, Err(error)),
        }
    }
}

/// One admitted task and its exact receipt identity. The JoinSet aborts the task on owner drop.
/// Join errors and admission conflicts must resolve the corresponding UI operation, not vanish.
pub(super) struct ReceiptTask<K> {
    active: Option<K>,
    tasks: JoinSet<Update>,
}

impl<K: ReceiptKey> ReceiptTask<K> {
    pub(super) fn new() -> Self {
        Self {
            active: None,
            tasks: JoinSet::new(),
        }
    }

    pub(super) fn busy(&self) -> bool {
        self.active.is_some()
    }

    pub(super) fn active(&self) -> Option<K> {
        self.active
    }

    pub(super) fn blocking(key: K, work: impl FnOnce() -> Update + Send + 'static) -> Self {
        let mut tasks = JoinSet::new();
        tasks.spawn_blocking(work);
        Self {
            active: Some(key),
            tasks,
        }
    }

    pub(super) async fn shutdown(&mut self, grace: std::time::Duration, publish: &impl Fn(Update)) {
        let Some(key) = self.active else { return };
        match tokio::time::timeout(grace, self.complete()).await {
            Ok(Some(update)) => publish(update),
            Ok(None) => {}
            Err(_) => {
                // A running blocking write may still finish. Retire its receiver exactly once.
                *self = Self::new();
                publish(key.failed(UNKNOWN_OUTCOME.into()));
            }
        }
    }

    /// Returns an immediate terminal receipt for a conflicting command. An identical in-flight
    /// command has already been admitted and must not prematurely complete its original receipt.
    pub(super) fn start(
        &mut self,
        key: K,
        work: impl Future<Output = Update> + Send + 'static,
    ) -> Option<Update> {
        if let Some(active) = self.active {
            return (active != key).then(|| key.failed("Operation already in progress".into()));
        }
        self.tasks.spawn(work);
        self.active = Some(key);
        None
    }

    /// Cancel-safe in select: the identity is taken only after JoinSet yields a completion.
    pub(super) async fn complete(&mut self) -> Option<Update> {
        let result = self.tasks.join_next().await;
        let key = self.active.take()?;
        Some(match result {
            Some(Ok(update)) => update,
            Some(Err(error)) => key.failed(error.to_string()),
            None => key.failed("Operation worker stopped".into()),
        })
    }
}

/// Latest-wins work is only appropriate for replaceable reads (e.g. API probes).
/// Retired joins must never resolve the replacement's receipt, including cancelled joins.
pub(super) struct LatestTask<K> {
    active: Option<(K, tokio::task::Id)>,
    tasks: JoinSet<Update>,
}

impl<K: ReceiptKey> LatestTask<K> {
    pub(super) fn new() -> Self {
        Self {
            active: None,
            tasks: JoinSet::new(),
        }
    }

    pub(super) fn busy(&self) -> bool {
        !self.tasks.is_empty()
    }

    pub(super) fn start(&mut self, key: K, work: impl Future<Output = Update> + Send + 'static) {
        if self.active.is_some_and(|(active, _)| active == key) {
            return;
        }
        self.tasks.abort_all();
        let task = self.tasks.spawn(work);
        self.active = Some((key, task.id()));
    }

    pub(super) fn cancel(&mut self, key: K) {
        if self.active.is_some_and(|(active, _)| active == key) {
            self.active = None;
            self.tasks.abort_all();
        }
    }

    pub(super) async fn complete(&mut self) -> Option<Update> {
        self.complete_with_key().await.map(|(_, update)| update)
    }

    pub(super) fn stop(&mut self) -> Option<Update> {
        self.tasks.abort_all();
        let (key, _) = self.active.take()?;
        Some(key.failed("Desktop stopped".into()))
    }

    pub(super) async fn complete_with_key(&mut self) -> Option<(K, Update)> {
        let result = self.tasks.join_next_with_id().await?;
        let id = match &result {
            Ok((id, _)) => *id,
            Err(error) => error.id(),
        };
        let (key, active) = self.active?;
        if id != active {
            return None;
        }
        self.active = None;
        Some((
            key,
            match result {
                Ok((_, update)) => update,
                Err(error) => key.failed(error.to_string()),
            },
        ))
    }
}

/// Concurrent admitted work; completion carries the exact key registered at spawn.
/// Dropping the owner aborts outstanding async tasks through JoinSet.
pub(super) struct TicketTasks<K, T> {
    tasks: JoinSet<Result<T, String>>,
    keys: HashMap<tokio::task::Id, K>,
}
impl<K, T: Send + 'static> Default for TicketTasks<K, T> {
    fn default() -> Self {
        Self {
            tasks: JoinSet::new(),
            keys: HashMap::new(),
        }
    }
}
impl<K, T: Send + 'static> TicketTasks<K, T> {
    pub(super) fn keys(&self) -> impl Iterator<Item = &K> {
        self.keys.values()
    }
    pub(super) fn busy(&self) -> bool {
        !self.tasks.is_empty()
    }
    pub(super) fn start(
        &mut self,
        key: K,
        work: impl Future<Output = Result<T, String>> + Send + 'static,
    ) {
        let id = self.tasks.spawn(work).id();
        self.register(id, key);
    }
    pub(super) fn start_blocking(
        &mut self,
        key: K,
        work: impl FnOnce() -> Result<T, String> + Send + 'static,
    ) {
        let id = self.tasks.spawn_blocking(work).id();
        self.register(id, key);
    }
    fn register(&mut self, id: tokio::task::Id, key: K) {
        assert!(self.keys.insert(id, key).is_none(), "live task ID reused");
    }
    pub(super) fn abort_all(&mut self) {
        self.tasks.abort_all();
    }
    pub(super) async fn drain(
        &mut self,
        grace: std::time::Duration,
        mut publish: impl FnMut(K, Result<T, String>),
    ) {
        let deadline = tokio::time::Instant::now() + grace;
        while let Ok(Some((key, result))) = tokio::time::timeout_at(deadline, self.complete()).await
        {
            publish(key, result);
        }
        for key in std::mem::take(self).keys.into_values() {
            publish(key, Err(UNKNOWN_OUTCOME.into()));
        }
    }
    pub(super) async fn complete(&mut self) -> Option<(K, Result<T, String>)> {
        let (id, result) = match self.tasks.join_next_with_id().await? {
            Ok((id, result)) => (id, result),
            Err(error) => (error.id(), Err(error.to_string())),
        };
        let key = self
            .keys
            .remove(&id)
            .expect("owned task must have an exact receipt key");
        Some((key, result))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn receipt_task_conflicting_and_duplicate_commands_do_not_steal_active_ticket() {
        let mut slot = ReceiptTask::new();
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let (send, receive) = tokio::sync::oneshot::channel();
        assert!(
            slot.start(DatasetOperation::Query(first), async move {
                receive.await.unwrap();
                Update::Dataset(first, Err("actual completion".into()))
            })
            .is_none()
        );
        assert!(
            slot.start(DatasetOperation::Query(first), async {
                panic!("duplicate must not run")
            })
            .is_none()
        );
        assert!(
            matches!(slot.start(DatasetOperation::Export(second), async {
            panic!("conflict must not run")
        }), Some(Update::DatasetExported(ticket, Err(_))) if ticket == second)
        );
        assert!(slot.busy());
        send.send(()).unwrap();
        assert!(
            matches!(slot.complete().await, Some(Update::Dataset(ticket, Err(e))) if ticket == first && e == "actual completion")
        );
        assert!(!slot.busy());
        assert!(
            slot.start(DatasetOperation::Export(second), async move {
                Update::DatasetExported(second, Err("next operation".into()))
            })
            .is_none()
        );
        assert!(
            matches!(slot.complete().await, Some(Update::DatasetExported(ticket, Err(e))) if ticket == second && e == "next operation")
        );
    }

    #[tokio::test]
    async fn receipt_task_stalled_blocking_write_finishes_only_once_at_shutdown() {
        let ticket = Uuid::new_v4();
        let (entered, started) = tokio::sync::oneshot::channel();
        let (release, stalled) = std::sync::mpsc::channel();
        let (done, ended) = tokio::sync::oneshot::channel();
        let mut task = ReceiptTask::blocking(DatasetOperation::Export(ticket), move || {
            entered.send(()).unwrap();
            let _ = stalled.recv_timeout(std::time::Duration::from_secs(5));
            done.send(()).unwrap();
            Update::DatasetExported(ticket, Err("late".into()))
        });
        started.await.unwrap();
        let updates = std::cell::RefCell::new(Vec::new());
        let publish = |update| updates.borrow_mut().push(update);
        task.shutdown(std::time::Duration::ZERO, &publish).await;
        assert!(!task.busy());
        release.send(()).unwrap();
        ended.await.unwrap();
        task.shutdown(std::time::Duration::ZERO, &publish).await;
        assert!(task.complete().await.is_none());
        assert!(matches!(updates.borrow().as_slice(),
            [Update::DatasetExported(id, Err(error))] if *id == ticket && error == UNKNOWN_OUTCOME));
    }

    #[tokio::test]
    async fn receipt_task_panic_and_cancellation_produce_matching_terminal_receipt() {
        let mut slot = ReceiptTask::new();
        let first = Uuid::new_v4();
        assert!(
            slot.start(NativeUpdateOperation::Check(first), async {
                panic!("worker panicked")
            })
            .is_none()
        );
        assert!(
            matches!(slot.complete().await, Some(Update::NativeUpdateChecked(ticket, Err(e))) if ticket == first && e.contains("panicked"))
        );
        assert!(!slot.busy());
        let second = Uuid::new_v4();
        assert!(
            slot.start(
                NativeUpdateOperation::Download(second),
                std::future::pending()
            )
            .is_none()
        );
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(1), slot.complete())
                .await
                .is_err()
        );
        assert!(slot.busy());
        slot.tasks.abort_all();
        assert!(
            matches!(slot.complete().await, Some(Update::NativeUpdateDownloaded(ticket, Err(e))) if ticket == second && e.contains("cancelled"))
        );
        assert!(!slot.busy());
    }
    #[tokio::test]
    async fn latest_probe_ignores_retired_joins_and_stale_cancel_and_resolves_panic() {
        let mut slot = LatestTask::new();
        slot.start(PresetProbeOperation(1), std::future::pending());
        slot.start(PresetProbeOperation(2), async {
            panic!("current probe panicked")
        });
        slot.cancel(PresetProbeOperation(1));
        let mut terminal = 0;
        while slot.busy() {
            if let Some(update) = slot.complete().await {
                assert!(
                    matches!(update, Update::PresetChecked(2, Err(error)) if error.contains("panicked"))
                );
                terminal += 1;
            }
        }
        assert_eq!(terminal, 1);
        slot.start(PresetProbeOperation(3), std::future::pending());
        slot.cancel(PresetProbeOperation(3));
        while slot.busy() {
            assert!(slot.complete().await.is_none());
        }
        slot.start(PresetProbeOperation(4), async {
            Update::PresetChecked(4, Ok(vec![]))
        });
        assert!(matches!(
            slot.complete().await,
            Some(Update::PresetChecked(4, Ok(_)))
        ));
    }

    #[cfg(feature = "rune-ui")]
    #[tokio::test]
    async fn hub_receipt_tasks_preserve_identity_across_conflict_and_worker_panic() {
        let mut worker = ReceiptTask::new();
        let mut voice = ReceiptTask::new();
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let c = Uuid::new_v4();
        assert!(
            worker
                .start(WorkerOperation(a), async { panic!("worker panicked") })
                .is_none()
        );
        assert!(
            matches!(worker.start(WorkerOperation(b), std::future::pending()), Some(Update::WorkerBrowserAt(ticket, Err(_))) if ticket == b)
        );
        assert!(
            voice
                .start(VoiceSetOperation(c), async { panic!("voice panicked") })
                .is_none()
        );
        assert!(
            matches!(worker.complete().await, Some(Update::WorkerBrowserAt(ticket, Err(e))) if ticket == a && e.contains("panicked"))
        );
        assert!(
            matches!(voice.complete().await, Some(Update::VoiceSetAt(ticket, Err(e))) if ticket == c && e.contains("panicked"))
        );
        assert!(!worker.busy() && !voice.busy());
    }
}
