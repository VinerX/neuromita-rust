use std::collections::BTreeSet;

use super::{
    FusedHit, FusionMode, GenerationFusionError, GenerationRetrieval, VectorCandidates,
    active_retrieval_facts, history_retrieval, tokens, vector_candidates,
};
use crate::knowledge::{
    embedding::{EmbeddingError, EmbeddingPurpose},
    history_selection::{RetrievalStage, timed},
    runtime::KnowledgeRuntime,
};

pub(super) async fn select(
    trace: &mut super::HistorySelection,
    progress: impl Fn(RetrievalStage),
    runtime: &KnowledgeRuntime,
    retrieval: GenerationRetrieval<'_>,
    fusion: bool,
) -> Result<Vec<FusedHit>, GenerationFusionError> {
    let GenerationRetrieval {
        character,
        memories,
        view,
        window,
        query,
        bounds,
        ..
    } = retrieval;
    history_retrieval::validate(character, view, query, bounds)?;
    let messages =
        history_retrieval::scoped_candidates(view, bounds.max_content_chars, Some(window))?;
    let admitted = active_retrieval_facts(memories)
        .cloned()
        .collect::<Vec<_>>();
    if messages.is_empty() && admitted.is_empty() {
        return Ok(Vec::new());
    }
    if admitted.len() + messages.len() > super::MAX_JOINT_SOURCES {
        trace.outcome = super::Selection::Capacity;
        return Ok(Vec::new());
    }
    let documents = admitted
        .iter()
        .map(|record| record.content.as_str())
        .chain(messages.iter().map(|message| message.content.as_str()));
    let mut waiting = None;
    let native = runtime
        .private_models(|| {
            waiting = Some(std::time::Instant::now());
            progress(RetrievalStage::WaitingForModels);
        })
        .await;
    trace.timing.model_wait_us =
        waiting.map(|start| start.elapsed().as_micros().try_into().unwrap_or(u64::MAX));
    let native = native?;
    trace.native_vectors = native.is_some();
    let mut scores = if let Some(models) = &native {
        let encoder = models.encoder();
        let space = encoder.space().clone();
        progress(RetrievalStage::EmbeddingQuery);
        let vector = timed(
            &mut trace.timing.query_us,
            encoder.embed(EmbeddingPurpose::Query, query.to_owned()),
        )
        .await?;
        vector.ensure_space(&space)?;
        progress(RetrievalStage::EmbeddingDocuments);
        let vectors = timed(
            &mut trace.timing.documents_us,
            encoder.embed_documents(documents.map(str::to_owned).collect()),
        )
        .await?;
        if vectors.len() != admitted.len() + messages.len() || encoder.space() != &space {
            return Err(GenerationFusionError::InvalidEvidence);
        }
        vectors
            .into_iter()
            .map(|document| {
                document.ensure_space(&space)?;
                Ok(vector.similarity(&document))
            })
            .collect::<Result<Vec<_>, EmbeddingError>>()?
    } else {
        let query = features(query);
        let mut scores = Vec::with_capacity(admitted.len() + messages.len());
        for text in documents {
            let document = features(text);
            let norm = ((query.len() * document.len()) as f64).sqrt();
            scores.push(if norm == 0.0 {
                0.0
            } else {
                query.intersection(&document).count() as f64 / norm
            });
            tokio::task::yield_now().await;
        }
        scores
    };
    let history_scores = scores.split_off(admitted.len());
    let reranker = native
        .as_ref()
        .filter(|_| retrieval.policy.use_reranker)
        .and_then(|models| models.reranker());
    let mut combined = vector_candidates(
        retrieval,
        VectorCandidates {
            admitted: &admitted,
            messages: &messages,
            memory_scores: scores,
            history_scores,
            memory_mode: native.as_ref().map_or_else(
                || {
                    if fusion {
                        FusionMode::Union
                    } else {
                        FusionMode::VectorOnly
                    }
                },
                |models| models.fusion,
            ),
            history_fusion: fusion,
            include_fts: trace.mode.fts(),
            minimum_cosine: Some(0.0),
            limit: bounds
                .limit
                .max(reranker.map_or(0, |(_, policy)| policy.limit)),
        },
    )?;
    trace.capture(&combined);
    if let Some((model, policy)) = reranker.filter(|_| !combined.is_empty()) {
        let count = policy.limit.min(combined.len());
        progress(RetrievalStage::Reranking);
        timed(
            &mut trace.timing.rerank_us,
            crate::knowledge::reranking::rerank_prefix(model, query, &mut combined, policy),
        )
        .await?;
        trace.reranked = count;
        trace.reordered(&combined);
        tracing::info!(
            target: "neuromita::diagnostics::retrieval",
            candidates = count, limit = bounds.limit, "private history reranked"
        );
    }
    combined.truncate(bounds.limit);
    Ok(combined)
}

// Binary character trigrams keep inflections comparable without a model or a shared vocabulary.
fn features(text: &str) -> BTreeSet<[char; 3]> {
    let mut result = BTreeSet::new();
    for token in tokens(text) {
        let chars = token.chars().collect::<Vec<_>>();
        if chars.len() == 2 {
            result.insert([chars[0], chars[1], '\0']);
        }
        result.extend(chars.windows(3).map(|w| [w[0], w[1], w[2]]));
    }
    result
}
