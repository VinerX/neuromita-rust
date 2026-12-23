//! Application-bound update operations. The desktop schedules work and presents receipts;
//! the publisher, data root, admission and cancellation belong to this capability.

use std::{
    future::Future,
    sync::{Arc, Mutex as StateMutex},
    time::Duration,
};

use thiserror::Error;
use tokio::sync::{Mutex, OwnedMutexGuard};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::portable::PortableDataRoot;

use super::{
    UpdateError,
    check::{self, NativeDownloadResult, NativeUpdateResult},
    install::{self, NativeInstallError, PreparedNativeUpdate},
};

#[derive(Debug, Error)]
pub enum ApplicationUpdateError {
    #[error("application updater stopped")]
    Stopped,
    #[error("update operation cancelled")]
    Cancelled,
    #[error("update operation timed out")]
    Timeout,
    #[error("another application update operation is in progress")]
    Busy,
    #[error("prepared update has expired")]
    PreparationExpired,
    #[error(transparent)]
    Update(#[from] UpdateError),
    #[error(transparent)]
    Install(#[from] NativeInstallError),
}

#[derive(Clone)]
pub struct ApplicationUpdater {
    root: PortableDataRoot,
    repository: Arc<str>,
    lifetime: CancellationToken,
    admission: Arc<Mutex<()>>,
    prepared: Arc<StateMutex<Option<PreparedSlot>>>,
}

struct PreparedSlot {
    id: Uuid,
    update: PreparedNativeUpdate,
    caller: CancellationToken,
}

/// One-use capability for the originating application's prepared transaction.
pub struct ApplicationPreparedUpdate {
    id: Uuid,
    prepared: Arc<StateMutex<Option<PreparedSlot>>>,
    lifetime: CancellationToken,
}

impl ApplicationPreparedUpdate {
    pub fn schedule(self) -> Result<u32, ApplicationUpdateError> {
        let mut slot = self
            .prepared
            .lock()
            .expect("prepared update state poisoned");
        if self.lifetime.is_cancelled() {
            return Err(ApplicationUpdateError::Stopped);
        }
        if !slot.as_ref().is_some_and(|entry| entry.id == self.id) {
            return Err(ApplicationUpdateError::PreparationExpired);
        }
        let entry = slot.take().expect("matching prepared update");
        if entry.caller.is_cancelled() {
            entry.update.discard()?;
            return Err(ApplicationUpdateError::Cancelled);
        }
        entry.update.schedule().map_err(Into::into)
    }
}

impl Drop for ApplicationPreparedUpdate {
    fn drop(&mut self) {
        let mut slot = self
            .prepared
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if slot.as_ref().is_some_and(|entry| entry.id == self.id) {
            drop(slot.take());
        }
    }
}

impl ApplicationUpdater {
    pub(crate) fn new(
        root: PortableDataRoot,
        repository: String,
        lifetime: CancellationToken,
    ) -> Self {
        Self {
            root,
            repository: repository.into(),
            lifetime,
            admission: Arc::new(Mutex::new(())),
            prepared: Arc::new(StateMutex::new(None)),
        }
    }

    pub(super) fn admit(
        &self,
        caller: &CancellationToken,
    ) -> Result<OwnedMutexGuard<()>, ApplicationUpdateError> {
        if self.lifetime.is_cancelled() {
            return Err(ApplicationUpdateError::Stopped);
        }
        if caller.is_cancelled() {
            return Err(ApplicationUpdateError::Cancelled);
        }
        let admission = self
            .admission
            .clone()
            .try_lock_owned()
            .map_err(|_| ApplicationUpdateError::Busy)?;
        if self.lifetime.is_cancelled() {
            return Err(ApplicationUpdateError::Stopped);
        }
        if caller.is_cancelled() {
            return Err(ApplicationUpdateError::Cancelled);
        }
        if self
            .prepared
            .lock()
            .expect("prepared update state poisoned")
            .is_some()
        {
            return Err(ApplicationUpdateError::Busy);
        }
        Ok(admission)
    }

    async fn run<T, E, F, Fut>(
        &self,
        caller: &CancellationToken,
        deadline: Duration,
        work: F,
    ) -> Result<T, ApplicationUpdateError>
    where
        E: Into<ApplicationUpdateError>,
        F: FnOnce(CancellationToken) -> Fut,
        Fut: Future<Output = Result<T, E>>,
    {
        let operation = CancellationToken::new();
        let _cancel_on_drop = operation.clone().drop_guard();
        let work = work(operation.clone());
        tokio::pin!(work);
        let interrupted = tokio::select! {
            biased;
            _ = self.lifetime.cancelled() => ApplicationUpdateError::Stopped,
            _ = caller.cancelled() => ApplicationUpdateError::Cancelled,
            _ = tokio::time::sleep(deadline) => ApplicationUpdateError::Timeout,
            result = &mut work => return result.map_err(Into::into),
        };
        // Do not drop a filesystem operation mid-publication. Let it observe
        // cancellation and release its staging/preparation guards before returning.
        operation.cancel();
        drop(work.await);
        Err(interrupted)
    }

    pub async fn check(
        &self,
        caller: &CancellationToken,
    ) -> Result<NativeUpdateResult, ApplicationUpdateError> {
        let _admission = self.admit(caller)?;
        self.run(caller, Duration::from_secs(18), |cancel| async move {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => Err(UpdateError::Cancelled),
                result = check::check_native_update(&self.repository) => result,
            }
        })
        .await
    }

    pub async fn download(
        &self,
        caller: &CancellationToken,
    ) -> Result<NativeDownloadResult, ApplicationUpdateError> {
        let _admission = self.admit(caller)?;
        self.run(caller, Duration::from_secs(180), |cancel| async move {
            check::download_native_update(&self.repository, &self.root, &cancel).await
        })
        .await
    }

    pub async fn prepare(
        &self,
        review: &NativeDownloadResult,
        caller: &CancellationToken,
    ) -> Result<ApplicationPreparedUpdate, ApplicationUpdateError> {
        let admission = self.admit(caller)?;
        let prepared = self
            .run(caller, Duration::from_secs(180), |cancel| async move {
                install::prepare_reviewed_native_update(
                    &self.repository,
                    &self.root,
                    review,
                    &cancel,
                )
                .await
            })
            .await?;
        self.register_prepared(prepared, caller, admission)
    }

    pub(super) fn register_prepared(
        &self,
        prepared: PreparedNativeUpdate,
        caller: &CancellationToken,
        _admission: OwnedMutexGuard<()>,
    ) -> Result<ApplicationPreparedUpdate, ApplicationUpdateError> {
        if self.lifetime.is_cancelled() {
            prepared.discard()?;
            return Err(ApplicationUpdateError::Stopped);
        }
        if caller.is_cancelled() {
            prepared.discard()?;
            return Err(ApplicationUpdateError::Cancelled);
        }
        let id = Uuid::new_v4();
        let mut slot = self
            .prepared
            .lock()
            .expect("prepared update state poisoned");
        debug_assert!(slot.is_none());
        *slot = Some(PreparedSlot {
            id,
            update: prepared,
            caller: caller.clone(),
        });
        Ok(ApplicationPreparedUpdate {
            id,
            prepared: self.prepared.clone(),
            lifetime: self.lifetime.clone(),
        })
    }

    pub(crate) async fn shutdown(&self) -> Result<(), ApplicationUpdateError> {
        self.lifetime.cancel();
        let _admission = self.admission.lock().await;
        let mut slot = self
            .prepared
            .lock()
            .expect("prepared update state poisoned");
        if let Some(entry) = slot.take() {
            entry.update.discard()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(stop: CancellationToken) -> ApplicationUpdater {
        let root = PortableDataRoot::resolve(Some(&std::env::temp_dir())).unwrap();
        ApplicationUpdater::new(root, "invalid repository".into(), stop)
    }

    #[tokio::test]
    async fn retained_updater_fails_closed_and_clones_share_admission() {
        let stop = CancellationToken::new();
        let owner = fixture(stop.clone());
        let caller = CancellationToken::new();
        let active = owner.admit(&caller).unwrap();
        assert!(matches!(
            owner.clone().check(&caller).await,
            Err(ApplicationUpdateError::Busy)
        ));
        drop(active);
        let cancelled = CancellationToken::new();
        cancelled.cancel();
        assert!(matches!(
            owner.download(&cancelled).await,
            Err(ApplicationUpdateError::Cancelled)
        ));
        stop.cancel();
        assert!(matches!(
            owner.check(&caller).await,
            Err(ApplicationUpdateError::Stopped)
        ));
        assert!(matches!(
            owner.download(&caller).await,
            Err(ApplicationUpdateError::Stopped)
        ));
        assert!(matches!(
            owner
                .prepare(
                    &NativeDownloadResult::NotEligible(NativeUpdateResult::NotPublished),
                    &caller
                )
                .await,
            Err(ApplicationUpdateError::Stopped)
        ));
        assert!(fixture(CancellationToken::new()).admit(&caller).is_ok());
    }

    #[tokio::test]
    async fn shutdown_waits_for_admitted_operation_cleanup() {
        let owner = fixture(CancellationToken::new());
        let caller = CancellationToken::new();
        let admission = owner.admit(&caller).unwrap();
        let retained = owner.clone();
        let task = tokio::spawn(async move { retained.shutdown().await });
        owner.lifetime.cancelled().await;
        assert!(!task.is_finished());
        assert!(matches!(
            owner.admit(&caller),
            Err(ApplicationUpdateError::Stopped)
        ));
        drop(admission);
        task.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn interrupted_operation_drains_cooperative_cleanup_before_releasing_admission() {
        use std::sync::atomic::{AtomicBool, Ordering};
        for shutdown in [true, false] {
            let stop = CancellationToken::new();
            let owner = fixture(stop.clone());
            let caller = CancellationToken::new();
            let cleaned = AtomicBool::new(false);
            let cleaned_ref = &cleaned;
            let stop_ref = &stop;
            let result = owner
                .run(&caller, Duration::from_millis(10), |cancel| async move {
                    if shutdown {
                        stop_ref.cancel();
                    }
                    cancel.cancelled().await;
                    tokio::task::yield_now().await;
                    cleaned_ref.store(true, Ordering::SeqCst);
                    Err::<(), _>(UpdateError::Cancelled)
                })
                .await;
            assert!(cleaned.load(Ordering::SeqCst));
            assert!(if shutdown {
                matches!(result, Err(ApplicationUpdateError::Stopped))
            } else {
                matches!(result, Err(ApplicationUpdateError::Timeout))
            });
        }
    }
}
