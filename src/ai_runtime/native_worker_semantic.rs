use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{Mutex, watch};

use crate::knowledge::{
    embedding::{
        Embedding, EmbeddingError, EmbeddingFuture, EmbeddingProvider, EmbeddingPurpose,
        EmbeddingSpace,
    },
    reranking::{RerankFuture, RerankProvider},
};

use super::{
    native_model::NativeModelSnapshot,
    native_worker_package::IndexedWorkerSession,
    service_workers::{ServiceModel, WorkerClaim},
};

const MAX_BATCH: usize = 32;
const EMBEDDING_PROTOCOL: &str = "local-transformers-v1";

pub(super) struct IndexedSemanticWorker {
    worker: Mutex<Option<IndexedWorkerSession>>,
    identity: ServiceModel,
    observed: watch::Sender<Option<NativeModelSnapshot>>,
    changed: watch::Sender<()>,
    _claim: WorkerClaim,
}

impl IndexedSemanticWorker {
    pub fn new(
        worker: IndexedWorkerSession,
        identity: ServiceModel,
        claim: WorkerClaim,
        changed: watch::Sender<()>,
    ) -> Self {
        Self {
            observed: watch::channel(Some(worker.snapshot())).0,
            worker: Mutex::new(Some(worker)),
            identity,
            changed,
            _claim: claim,
        }
    }

    fn publish(&self, next: Option<NativeModelSnapshot>) {
        if self.observed.send_if_modified(|old| {
            if *old == next {
                false
            } else {
                *old = next;
                true
            }
        }) {
            self.changed.send_replace(());
        }
    }

    pub fn observed(&self) -> (&ServiceModel, Option<NativeModelSnapshot>) {
        if let Ok(mut guard) = self.worker.try_lock()
            && let Some(worker) = guard.as_mut()
        {
            self.publish(Some(worker.poll_liveness()));
        }
        (&self.identity, self.observed.borrow().clone())
    }

    async fn infer(&self, payload: Value) -> Result<Value, EmbeddingError> {
        let mut guard = self.worker.lock().await;
        let worker = guard
            .as_mut()
            .ok_or_else(|| EmbeddingError::Transport("semantic worker is stopped".into()))?;
        let result = worker
            .infer(payload)
            .await
            .map_err(EmbeddingError::Transport);
        self.publish(Some(worker.snapshot()));
        result
    }

    pub async fn stop(&self) -> Result<(), String> {
        if let Some(worker) = self.worker.lock().await.take() {
            self.publish(None);
            worker.stop().await.map_err(|error| error.to_string())?;
        }
        Ok(())
    }
}

#[derive(Deserialize)]
struct EmbeddingReply {
    model: String,
    protocol: String,
    dimensions: usize,
    vectors: Vec<Vec<f32>>,
}

impl EmbeddingReply {
    fn read(model_id: &str, count: usize, value: Value) -> Result<Self, EmbeddingError> {
        let reply: Self = serde_json::from_value(value)
            .map_err(|error| EmbeddingError::Response(error.to_string()))?;
        if reply.model != model_id
            || reply.protocol != EMBEDDING_PROTOCOL
            || reply.vectors.len() != count
        {
            return Err(EmbeddingError::Response(
                "invalid embedding identity or vector count".into(),
            ));
        }
        Ok(reply)
    }
}

pub(super) struct IndexedEmbeddingProvider {
    worker: Arc<IndexedSemanticWorker>,
    space: EmbeddingSpace,
}

impl IndexedEmbeddingProvider {
    pub async fn open(
        worker: Arc<IndexedSemanticWorker>,
        model_id: &str,
        revision: &str,
        backend: &str,
    ) -> Result<Self, EmbeddingError> {
        let result = worker
            .infer(json!({"texts":["embedding space"],"purpose":"document"}))
            .await?;
        let reply = EmbeddingReply::read(model_id, 1, result)?;
        let space = EmbeddingSpace::new(
            &format!("rust/{backend}"),
            model_id,
            &format!("{EMBEDDING_PROTOCOL}@{revision}"),
            reply.dimensions,
        )?;
        Embedding::new(
            reply.vectors.into_iter().next().expect("one vector"),
            &space,
        )?;
        Ok(Self { worker, space })
    }

    async fn embed_batch(
        &self,
        purpose: EmbeddingPurpose,
        texts: &[String],
    ) -> Result<Vec<Embedding>, EmbeddingError> {
        let purpose = match purpose {
            EmbeddingPurpose::Query => "query",
            EmbeddingPurpose::Document => "document",
        };
        let result = self
            .worker
            .infer(json!({"texts":texts,"purpose":purpose}))
            .await?;
        let reply = EmbeddingReply::read(&self.space.model, texts.len(), result)?;
        if reply.dimensions != self.space.dimensions {
            return Err(EmbeddingError::Response(
                "semantic worker changed embedding dimensions".into(),
            ));
        }
        reply
            .vectors
            .into_iter()
            .map(|vector| Embedding::new(vector, &self.space))
            .collect()
    }
}

impl EmbeddingProvider for IndexedEmbeddingProvider {
    fn space(&self) -> &EmbeddingSpace {
        &self.space
    }
    fn document_request_count(&self, document_count: usize) -> usize {
        document_count.div_ceil(MAX_BATCH)
    }
    fn embed(&self, purpose: EmbeddingPurpose, text: String) -> EmbeddingFuture<'_, Embedding> {
        Box::pin(async move {
            Ok(self
                .embed_batch(purpose, &[text])
                .await?
                .pop()
                .expect("one vector"))
        })
    }
    fn embed_documents(&self, texts: Vec<String>) -> EmbeddingFuture<'_, Vec<Embedding>> {
        Box::pin(async move {
            let mut result = Vec::with_capacity(texts.len());
            for batch in texts.chunks(MAX_BATCH) {
                result.extend(self.embed_batch(EmbeddingPurpose::Document, batch).await?);
            }
            Ok(result)
        })
    }
}

pub(super) struct IndexedRerankProvider {
    pub worker: Arc<IndexedSemanticWorker>,
    pub model_id: String,
}

impl RerankProvider for IndexedRerankProvider {
    fn score<'a>(&'a self, query: &'a str, candidates: &'a [String]) -> RerankFuture<'a> {
        Box::pin(async move {
            #[derive(Deserialize)]
            struct Reply {
                model: String,
                protocol: String,
                scores: Vec<f64>,
            }
            let result = self
                .worker
                .infer(json!({"query":query,"candidates":candidates}))
                .await?;
            let reply: Reply = serde_json::from_value(result)
                .map_err(|error| EmbeddingError::Response(error.to_string()))?;
            if reply.model != self.model_id
                || !matches!(
                    reply.protocol.as_str(),
                    "local-cross-encoder-v1" | "local-lm-reranker-v1"
                )
                || reply.scores.len() != candidates.len()
                || reply
                    .scores
                    .iter()
                    .any(|score| !(0.0..=1.0).contains(score))
            {
                return Err(EmbeddingError::Response(
                    "invalid indexed reranker result".into(),
                ));
            }
            Ok(reply.scores)
        })
    }
}
