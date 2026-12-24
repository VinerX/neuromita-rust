use std::sync::Arc;

use tokio::sync::{RwLock, RwLockReadGuard, RwLockWriteGuard, watch};

use super::{KnowledgeRetrieval, embedding::EmbeddingError, semantic_memory::DispatchAuthority};
use crate::settings::NativeKnowledgeSelection;

/// A generation pins one retrieval instance across all of its semantic reads.
/// A writer drains those leases before releasing the corresponding workers.
pub(crate) struct KnowledgeRuntime {
    state: RwLock<KnowledgeRuntimeState>,
    authority: Option<Arc<DispatchAuthority>>,
    failure_view: watch::Sender<Option<(NativeKnowledgeSelection, String)>>,
}

pub(super) struct PrivateModels<'a> {
    models: RwLockReadGuard<'a, super::semantic_memory::SemanticMemoryRetriever>,
    pub(super) fusion: crate::retrieval_contract::FusionMode,
}

impl PrivateModels<'_> {
    pub(super) fn encoder(&self) -> &dyn super::embedding::EmbeddingProvider {
        self.models.embedding_provider()
    }

    pub(super) fn reranker(
        &self,
    ) -> Option<(
        &dyn super::reranking::RerankProvider,
        super::reranking::RerankPolicy,
    )> {
        self.models.reranker()
    }
}

type DeferredLoad =
    std::pin::Pin<Box<dyn Future<Output = Result<KnowledgeRetrieval, EmbeddingError>> + Send>>;

pub(crate) struct KnowledgeRuntimeState {
    deferred: Option<tokio::sync::Mutex<DeferredLoad>>,
    pub(crate) current: Option<Arc<KnowledgeRetrieval>>,
    pub(crate) selection: Option<NativeKnowledgeSelection>,
    pub(crate) failure: Option<String>,
}

impl KnowledgeRuntime {
    pub(crate) fn new(
        initial: Result<KnowledgeRetrieval, EmbeddingError>,
        selection: Option<NativeKnowledgeSelection>,
        authority: Arc<DispatchAuthority>,
    ) -> Result<Self, EmbeddingError> {
        let (current, failure) = match initial {
            Ok(retrieval) => {
                retrieval.bind_dispatch_authority(authority.clone())?;
                (Some(Arc::new(retrieval)), None)
            }
            Err(error) => (None, Some(error.to_string())),
        };
        let failure_view = watch::channel(selection.clone().zip(failure.clone())).0;
        Ok(Self {
            state: RwLock::new(KnowledgeRuntimeState {
                deferred: None,
                current,
                selection,
                failure,
            }),
            authority: Some(authority),
            failure_view,
        })
    }

    pub(crate) fn pending(
        selection: NativeKnowledgeSelection,
        authority: Arc<DispatchAuthority>,
    ) -> Self {
        Self {
            state: RwLock::new(KnowledgeRuntimeState {
                deferred: None,
                current: None,
                selection: Some(selection),
                failure: None,
            }),
            authority: Some(authority),
            failure_view: watch::channel(None).0,
        }
    }

    pub(crate) async fn defer_loading(
        &self,
        load: impl Future<Output = Result<KnowledgeRetrieval, EmbeddingError>> + Send + 'static,
    ) {
        self.state.write().await.deferred = Some(tokio::sync::Mutex::new(Box::pin(load)));
    }

    async fn loaded_state(
        &self,
        waiting: impl FnOnce(),
    ) -> RwLockReadGuard<'_, KnowledgeRuntimeState> {
        let mut notify = Some(waiting);
        let state = match self.state.try_read() {
            Ok(state) => state,
            Err(_) => {
                if let Some(waiting) = notify.take() {
                    waiting();
                }
                self.state.read().await
            }
        };
        if state.deferred.is_none() {
            return state;
        }
        drop(state);
        if let Some(waiting) = notify {
            waiting();
        }
        let mut state = self.transition().await;
        // The future stays in the runtime if the first reader is cancelled.
        if let Some(load) = state.deferred.as_mut() {
            let result = load.get_mut().as_mut().await;
            state.deferred = None;
            match result.and_then(|retrieval| self.bind(retrieval)) {
                Ok(retrieval) => state.current = Some(retrieval),
                Err(error) => state.failure = Some(error.to_string()),
            }
        }
        drop(state);
        self.state.read().await
    }

    /// Hand off the write lease before publishing Core. Only retrieval consumers
    /// wait for the models, including a request admitted during cold startup.
    pub(crate) async fn start_loading(
        self: &Arc<Self>,
        load: impl Future<Output = Result<KnowledgeRetrieval, EmbeddingError>> + Send + 'static,
    ) -> tokio::task::JoinHandle<()> {
        let runtime = self.clone();
        let (locked, acquired) = tokio::sync::oneshot::channel();
        let worker = tokio::spawn(async move {
            let mut state = runtime.transition().await;
            if locked.send(()).is_err() {
                return;
            }
            match load.await.and_then(|retrieval| runtime.bind(retrieval)) {
                Ok(retrieval) => state.current = Some(retrieval),
                Err(error) => {
                    tracing::warn!(%error, "selected native knowledge unavailable at startup");
                    state.failure = Some(error.to_string());
                }
            }
        });
        let _ = acquired.await;
        worker
    }

    #[cfg(test)]
    pub(crate) fn for_test(initial: Arc<KnowledgeRetrieval>) -> Self {
        Self {
            state: RwLock::new(KnowledgeRuntimeState {
                deferred: None,
                current: Some(initial),
                selection: None,
                failure: None,
            }),
            authority: None,
            failure_view: watch::channel(None).0,
        }
    }

    pub(crate) async fn read(
        &self,
    ) -> Result<RwLockReadGuard<'_, KnowledgeRetrieval>, EmbeddingError> {
        let guard = self.loaded_state(|| {}).await;
        RwLockReadGuard::try_map(guard, |state| state.current.as_deref()).map_err(|state| {
            EmbeddingError::Configuration(
                state
                    .failure
                    .clone()
                    .unwrap_or_else(|| "Knowledge runtime unavailable".into()),
            )
        })
    }

    /// Only a live native selection owns an indexed local worker. An injected
    /// provider (including a remote adapter) never qualifies by model name.
    pub(super) async fn private_models(
        &self,
        waiting: impl FnOnce(),
    ) -> Result<Option<PrivateModels<'_>>, EmbeddingError> {
        let state = self.loaded_state(waiting).await;
        if state.selection.is_none() {
            return Ok(None);
        }
        let Some(super::KnowledgeMode::Semantic { fusion, .. }) =
            state.current.as_ref().map(|current| &current.mode)
        else {
            return Err(EmbeddingError::StaleKnowledge);
        };
        let fusion = *fusion;
        let models = RwLockReadGuard::map(state, |state| {
            match &state
                .current
                .as_ref()
                .expect("pinned native selection")
                .mode
            {
                super::KnowledgeMode::Semantic { retriever, .. } => retriever.as_ref(),
                super::KnowledgeMode::Lexical => unreachable!("pinned native selection"),
            }
        });
        Ok(Some(PrivateModels { models, fusion }))
    }

    pub(crate) fn try_read(&self) -> Option<RwLockReadGuard<'_, KnowledgeRetrieval>> {
        RwLockReadGuard::try_map(self.state.try_read().ok()?, |state| {
            state.current.as_deref()
        })
        .ok()
    }

    pub(crate) fn preview_cache(&self) -> Option<super::semantic_memory::EmbeddingCachePreview> {
        self.try_read()?.preview_embedding_cache_clear()
    }

    pub(crate) fn native_failure(&self) -> Option<(NativeKnowledgeSelection, String)> {
        self.failure_view.borrow().clone()
    }

    pub(crate) fn observe_native_failure(
        &self,
    ) -> watch::Receiver<Option<(NativeKnowledgeSelection, String)>> {
        self.failure_view.subscribe()
    }

    pub(crate) async fn transition(&self) -> KnowledgeTransition<'_> {
        KnowledgeTransition {
            owner: self,
            state: self.state.write().await,
        }
    }

    pub(crate) fn bind(
        &self,
        retrieval: KnowledgeRetrieval,
    ) -> Result<Arc<KnowledgeRetrieval>, EmbeddingError> {
        if let Some(authority) = &self.authority {
            retrieval.bind_dispatch_authority(authority.clone())?;
        }
        Ok(Arc::new(retrieval))
    }
}

/// The write lease owns the transition; publish the committed failure view
/// before releasing it, including on early return or cancellation.
pub(crate) struct KnowledgeTransition<'a> {
    owner: &'a KnowledgeRuntime,
    state: RwLockWriteGuard<'a, KnowledgeRuntimeState>,
}
impl std::ops::Deref for KnowledgeTransition<'_> {
    type Target = KnowledgeRuntimeState;
    fn deref(&self) -> &Self::Target {
        &self.state
    }
}
impl std::ops::DerefMut for KnowledgeTransition<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.state
    }
}
impl Drop for KnowledgeTransition<'_> {
    fn drop(&mut self) {
        if self.state.current.is_some()
            || self.state.failure.is_some()
            || self.state.selection.is_none()
        {
            self.state.deferred = None;
        }
        let next = self.state.selection.clone().zip(self.state.failure.clone());
        self.owner.failure_view.send_if_modified(|old| {
            if *old == next {
                false
            } else {
                *old = next;
                true
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cold_start_holds_only_retrieval_and_publishes_failure_without_fallback() {
        use crate::{knowledge::retrieval_fusion::FusionMode, settings::InstalledWorkerReference};
        let selected = NativeKnowledgeSelection {
            embedding: InstalledWorkerReference {
                model_id: "missing".into(),
                package_id: "semantic".into(),
            },
            cache_entries: 128,
            fusion: FusionMode::VectorOnly,
            reranker: None,
        };
        let runtime = Arc::new(KnowledgeRuntime::pending(
            selected.clone(),
            Arc::new(|_, _| Box::pin(async { Err(EmbeddingError::StaleKnowledge) })),
        ));
        let (release, wait) = tokio::sync::oneshot::channel();
        let worker = runtime
            .start_loading(async {
                wait.await.unwrap();
                Err(EmbeddingError::Configuration("cold failure".into()))
            })
            .await;
        assert!(runtime.native_failure().is_none());
        assert!(runtime.try_read().is_none());
        let readers = runtime.clone();
        let read = tokio::spawn(async move { readers.read().await.is_err() });
        let private = runtime.clone();
        let (waiting, started) = tokio::sync::oneshot::channel();
        let private_read = tokio::spawn(async move {
            private
                .private_models(|| waiting.send(()).unwrap())
                .await
                .is_err()
        });
        tokio::time::timeout(std::time::Duration::from_secs(2), started)
            .await
            .unwrap()
            .unwrap();
        assert!(!read.is_finished() && !private_read.is_finished());
        release.send(()).unwrap();
        worker.await.unwrap();
        assert!(read.await.unwrap() && private_read.await.unwrap());
        let (failed, reason) = runtime.native_failure().unwrap();
        assert_eq!(failed, selected);
        assert!(reason.contains("cold failure"));
    }

    #[tokio::test]
    async fn deferred_start_waits_for_demand_and_preserves_a_replacement() {
        for replace in [false, true] {
            let runtime = KnowledgeRuntime::pending(
                NativeKnowledgeSelection {
                    embedding: crate::settings::InstalledWorkerReference {
                        model_id: "missing".into(),
                        package_id: "semantic".into(),
                    },
                    cache_entries: 128,
                    fusion: crate::knowledge::retrieval_fusion::FusionMode::VectorOnly,
                    reranker: None,
                },
                Arc::new(|_, _| Box::pin(async { Err(EmbeddingError::StaleKnowledge) })),
            );
            let (send, mut recv) = tokio::sync::oneshot::channel();
            runtime
                .defer_loading(async move {
                    send.send(()).unwrap();
                    Err(EmbeddingError::Configuration("on demand".into()))
                })
                .await;
            assert!(runtime.try_read().is_none());
            assert!(matches!(
                recv.try_recv(),
                Err(tokio::sync::oneshot::error::TryRecvError::Empty)
            ));
            if replace {
                let mut state = runtime.transition().await;
                state.selection = None;
                state.current = Some(Arc::new(KnowledgeRetrieval::lexical()));
                drop(state);
                assert!(runtime.read().await.unwrap().is_lexical());
                assert!(recv.await.is_err());
            } else {
                assert!(runtime.read().await.is_err());
                recv.await.unwrap();
                assert!(runtime.native_failure().unwrap().1.contains("on demand"));
                assert!(runtime.read().await.is_err());
            }
        }
    }

    #[tokio::test]
    async fn private_models_skip_wait_notification_when_ready() {
        let runtime = KnowledgeRuntime::for_test(Arc::new(KnowledgeRetrieval::lexical()));
        assert!(
            runtime
                .private_models(|| panic!("no model load"))
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn transition_waits_for_all_retrieval_leases_and_does_not_fallback() {
        let runtime = Arc::new(KnowledgeRuntime::for_test(Arc::new(
            KnowledgeRetrieval::lexical(),
        )));
        let read = runtime.read().await.unwrap();
        let runtime_for_task = runtime.clone();
        let writer = tokio::spawn(async move {
            let mut state = runtime_for_task.transition().await;
            state.current = None;
            state.failure = Some("selected embedding unavailable".into());
        });
        tokio::task::yield_now().await;
        assert!(!writer.is_finished());
        assert!(read.is_lexical());
        drop(read);
        writer.await.unwrap();
        assert!(
            matches!(runtime.read().await, Err(EmbeddingError::Configuration(reason)) if reason == "selected embedding unavailable")
        );
        assert!(runtime.try_read().is_none());
    }
}
