use std::collections::BTreeSet;

use super::{
    FusedHit, FusionMode, GenerationFusionError, GenerationRetrieval, VectorCandidates,
    active_retrieval_facts, history_retrieval, tokens, vector_candidates,
};
use crate::knowledge::{
    embedding::{EmbeddingError, EmbeddingPurpose},
    runtime::KnowledgeRuntime,
};

pub(super) async fn select(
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
    if messages.is_empty() || admitted.len() + messages.len() > super::MAX_JOINT_SOURCES {
        return Ok(Vec::new());
    }
    let documents = admitted
        .iter()
        .map(|record| record.content.as_str())
        .chain(messages.iter().map(|message| message.content.as_str()));
    let mut scores = if let Some(encoder) = runtime.private_encoder().await? {
        let space = encoder.space().clone();
        let vector = encoder
            .embed(EmbeddingPurpose::Query, query.to_owned())
            .await?;
        vector.ensure_space(&space)?;
        let vectors = encoder
            .embed_documents(documents.map(str::to_owned).collect())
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
    vector_candidates(
        retrieval,
        VectorCandidates {
            admitted: &admitted,
            messages: &messages,
            memory_scores: scores,
            history_scores,
            memory_mode: if fusion {
                FusionMode::Union
            } else {
                FusionMode::VectorOnly
            },
            history_fusion: fusion,
            minimum_cosine: Some(0.0),
            limit: bounds.limit,
        },
    )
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
