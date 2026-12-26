//! Generation-only composition of immutable, character-scoped retrieval sources.
//! Neither the candidate selection nor the rendered context owns canonical facts.

use std::collections::BTreeMap;

use thiserror::Error;

use crate::{
    identity::CharacterId,
    memory::{MemoryKind, MemoryRelation, MemoryState},
    timeline::{domain::MemoryRecord, view::MitaView},
};

use super::{
    embedding::{EmbeddingError, EmbeddingSpace},
    history_generation::{HistoryEvidenceError, render_archived_history_evidence},
    history_retrieval::{
        self, HistorySearchConfig, HistorySearchError, HistorySearchResult, HistorySearchStatus,
    },
    history_window::HistoryWindow,
    memory_context::{
        RelationSelection, priority_rank, render_memory_islands,
        render_ranked_memory_context_scoped, tokens,
    },
    retrieval_fusion::{
        FusedHit, FusionConfig, FusionError, FusionMode, RetrievalBucket, RetrievalHit,
        RetrievalKey, RetrievalMethod, RetrievalSource, fuse_weighted,
    },
    scoped_fts::{ScopedFtsError, rank as rank_scoped_fts},
    semantic_memory::{RetrievalCost, SemanticMemoryRetriever},
};

#[derive(Debug, Error)]
pub enum GenerationFusionError {
    #[error("generation retrieval no longer matches the admitted Timeline view")]
    StaleSelection,
    #[error("generation retrieval has invalid source evidence")]
    InvalidEvidence,
    #[error(transparent)]
    Fusion(#[from] FusionError),
    #[error(transparent)]
    History(#[from] HistoryEvidenceError),
    #[error(transparent)]
    HistorySearch(#[from] HistorySearchError),
    #[error(transparent)]
    Embedding(#[from] EmbeddingError),
    #[error(transparent)]
    Fts(#[from] ScopedFtsError),
}

pub(super) fn active_retrieval_facts(
    memories: &[MemoryRecord],
) -> impl Iterator<Item = &MemoryRecord> {
    memories.iter().filter(|record| {
        record.state == MemoryState::Active
            && matches!(record.kind, MemoryKind::Fact | MemoryKind::RagOnly)
    })
}

/// Query-matched, source-owned fact admission for generation-only Keyword buckets.
/// Ordinary Off-mode lexical memory selection keeps its separate Fact-only contract.
fn keyword_generation_facts<'a>(
    memories: &'a [MemoryRecord],
    query: &str,
) -> Vec<&'a MemoryRecord> {
    let bound_query = super::memory_names::player_query(query);
    let query = bound_query.as_ref();
    let terms = tokens(query);
    let names = super::memory_names::MemoryNames::from_query(query);
    let mut ranked = active_retrieval_facts(memories)
        .filter_map(|record| {
            let overlap = tokens(&names.document(&record.content, &record.entities))
                .intersection(&terms)
                .count();
            (overlap > 0).then_some((record, overlap))
        })
        .collect::<Vec<_>>();
    ranked.sort_by(|(a, a_overlap), (b, b_overlap)| {
        b_overlap
            .cmp(a_overlap)
            .then_with(|| priority_rank(b.priority).cmp(&priority_rank(a.priority)))
            .then_with(|| a.id.cmp(&b.id))
    });
    ranked.into_iter().map(|(record, _)| record).collect()
}

#[derive(Clone, Copy)]
pub(crate) struct GenerationRetrieval<'a> {
    pub character: CharacterId,
    pub memories: &'a [MemoryRecord],
    pub islands: &'a [MemoryRecord],
    pub relations: &'a [MemoryRelation],
    pub view: &'a MitaView,
    pub window: &'a HistoryWindow,
    pub query: &'a str,
    pub bounds: HistorySearchConfig,
    pub policy: crate::settings::HistoryGenerationSettings,
}

impl<'a> GenerationRetrieval<'a> {
    pub(crate) fn new(
        context: &'a crate::character::CharacterContext,
        window: &'a HistoryWindow,
        query: &'a str,
        policy: crate::settings::HistoryGenerationSettings,
    ) -> Self {
        Self {
            character: context.character_id,
            memories: if policy.search_memory {
                &context.memories
            } else {
                &[]
            },
            islands: &context.memory_islands,
            relations: if policy.use_relations {
                &context.memory_relations
            } else {
                &[]
            },
            policy,
            view: &context.view,
            window,
            query,
            bounds: HistorySearchConfig {
                limit: usize::from(policy.max_results),
                max_content_chars: usize::from(policy.max_content_chars),
            },
        }
    }
}

/// Choose one bounded set of source-qualified candidates *before* rendering
/// Memory and archived History. This operation is used only for lexical
/// Keyword/FTS generation; semantic modes have a separate candidate pipeline.
pub(crate) fn select_lexical_generation(
    retrieval: GenerationRetrieval<'_>,
    history: &HistorySearchResult,
    history_method: RetrievalMethod,
    topic: Option<&mut super::continuity::Topic>,
    trace: &mut HistorySelection,
) -> Result<RenderedSelection, GenerationFusionError> {
    let combined = lexical_candidates(
        retrieval,
        history,
        history_method,
        trace.mode == crate::settings::HistoryGenerationMode::KeywordFts,
    )?;
    trace.capture(&combined);
    render_generation_selection(retrieval, combined, topic, None, Some(trace))
}

#[path = "private_vectors.rs"]
mod private_vectors;

use super::history_selection::{HistorySelection, Selection};

pub(crate) struct RenderedSelection {
    pub reservation: super::memory_context::MemoryReservation,
    pub text: Option<String>,
    pub uses_archive: bool,
}

pub(crate) async fn select_private_generation(
    trace: &mut HistorySelection,
    progress: impl Fn(super::history_selection::RetrievalStage),
    runtime: &super::runtime::KnowledgeRuntime,
    context: &crate::character::CharacterContext,
    window: &HistoryWindow,
    query: &str,
    policy: crate::settings::HistoryGenerationSettings,
    topic: Option<&mut super::continuity::Topic>,
) -> Result<RenderedSelection, GenerationFusionError> {
    use crate::settings::HistoryGenerationMode;

    let retrieval = GenerationRetrieval::new(context, window, query, policy);
    let empty_archive = window.archived_count() == 0;
    if empty_archive {
        trace.outcome = Selection::EmptyArchive;
    }
    if tokens(query).is_empty()
        || (empty_archive
            && retrieval.relations.is_empty()
            && active_retrieval_facts(retrieval.memories).next().is_none())
    {
        if !empty_archive {
            trace.outcome = Selection::EmptyQuery;
        }
        return Ok(RenderedSelection {
            reservation: Default::default(),
            text: render_memory_islands(&context.memory_islands),
            uses_archive: false,
        });
    }
    let combined = match policy.mode {
        HistoryGenerationMode::Vector
        | HistoryGenerationMode::Fusion
        | HistoryGenerationMode::VectorFts
        | HistoryGenerationMode::VectorKeywordFts => {
            private_vectors::select(trace, progress, runtime, retrieval, policy.mode.keyword())
                .await?
        }
        HistoryGenerationMode::Keyword
        | HistoryGenerationMode::Fts
        | HistoryGenerationMode::KeywordFts => {
            let hits = private_lexical(trace, retrieval, policy.mode)?;
            trace.capture(&hits);
            hits
        }
        HistoryGenerationMode::Off => return Err(GenerationFusionError::InvalidEvidence),
    };
    render_generation_selection(retrieval, combined, topic, None, Some(trace))
}

fn private_lexical(
    trace: &mut HistorySelection,
    retrieval: GenerationRetrieval<'_>,
    mode: crate::settings::HistoryGenerationMode,
) -> Result<Vec<FusedHit>, GenerationFusionError> {
    use crate::settings::HistoryGenerationMode;
    let GenerationRetrieval {
        character,
        view,
        window,
        query,
        bounds,
        memories,
        ..
    } = retrieval;
    if mode.fts()
        && (window.archived_count() > super::scoped_fts::MAX_SCOPED_FTS_ROWS
            || active_retrieval_facts(memories).count() > super::scoped_fts::MAX_SCOPED_FTS_ROWS)
    {
        trace.outcome = Selection::Capacity;
        return Ok(Vec::new());
    }
    let candidates = bounds.lexical_candidates();
    let (history, method) = match mode {
        HistoryGenerationMode::Keyword | HistoryGenerationMode::KeywordFts => (
            history_retrieval::search_archived_history(character, view, window, query, candidates)?,
            RetrievalMethod::Keyword,
        ),
        HistoryGenerationMode::Fts => (
            history_retrieval::search_archived_history_fts(
                character, view, window, query, candidates,
            )?,
            RetrievalMethod::Fts,
        ),
        _ => return Ok(Vec::new()),
    };
    lexical_candidates(
        retrieval,
        &history,
        method,
        mode == HistoryGenerationMode::KeywordFts,
    )
}

fn lexical_candidates(
    retrieval: GenerationRetrieval<'_>,
    history: &HistorySearchResult,
    history_method: RetrievalMethod,
    include_fts: bool,
) -> Result<Vec<FusedHit>, GenerationFusionError> {
    let GenerationRetrieval {
        character,
        memories,
        view,
        window,
        query,
        bounds: config,
        ..
    } = retrieval;
    if view.character() != character
        || !window.matches(view)
        || history.branch != view.branch
        || history.through != view.through
    {
        return Err(GenerationFusionError::StaleSelection);
    }
    if !matches!(
        history_method,
        RetrievalMethod::Keyword | RetrievalMethod::Fts
    ) || !crate::settings::HistoryGenerationSettings::valid_limit(config.limit)
        || !(64..=1200).contains(&config.max_content_chars)
    {
        return Err(GenerationFusionError::InvalidEvidence);
    }

    let memory_hits = match history_method {
        RetrievalMethod::Keyword => keyword_generation_facts(memories, query)
            .into_iter()
            .map(|record| RetrievalHit {
                key: RetrievalKey {
                    character,
                    source: RetrievalSource::Memory,
                    id: record.id.0.to_string(),
                },
                content: record.content.clone(),
                raw_score: None,
                metadata: BTreeMap::new(),
            })
            .collect::<Vec<_>>(),
        RetrievalMethod::Fts => fts_facts(character, memories, query)?,
        _ => return Err(GenerationFusionError::InvalidEvidence),
    };
    let history_hits = history
        .hits
        .iter()
        .map(|hit| {
            if hit.key.character != character
                || hit.key.source != RetrievalSource::History
                || hit.evidence.len() != 1
                || hit.evidence[0].method != history_method
            {
                return Err(GenerationFusionError::InvalidEvidence);
            }
            Ok(RetrievalHit {
                key: hit.key.clone(),
                content: hit.content.clone(),
                raw_score: hit.evidence[0].raw_score,
                metadata: hit.metadata.clone(),
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut buckets = vec![
        RetrievalBucket {
            method: history_method,
            hits: memory_hits,
        },
        RetrievalBucket {
            method: history_method,
            hits: history_hits,
        },
    ];
    if include_fts {
        add_fts(retrieval, &mut buckets)?;
    }
    let nonempty = buckets
        .into_iter()
        .filter(|bucket| !bucket.hits.is_empty())
        .collect::<Vec<_>>();
    let combined = fuse_weighted(
        character,
        &nonempty,
        FusionConfig {
            mode: if retrieval.policy.use_rrf {
                FusionMode::Rrf { k: 60 }
            } else {
                FusionMode::Union
            },
            limit: config.limit,
            minimum_graph: 0,
        },
        retrieval.policy.method_weights,
    )?;

    Ok(combined)
}

fn fts_facts(
    character: CharacterId,
    memories: &[MemoryRecord],
    query: &str,
) -> Result<Vec<RetrievalHit>, GenerationFusionError> {
    let bound_query = super::memory_names::player_query(query);
    let query = bound_query.as_ref();
    let result = {
        let scoped = active_retrieval_facts(memories).collect::<Vec<_>>();
        let names = super::memory_names::MemoryNames::from_query(query);
        let indexed = scoped
            .iter()
            .map(|record| names.document(&record.content, &record.entities))
            .collect::<Vec<_>>();
        let content = indexed
            .iter()
            .map(|doc| doc.as_ref())
            .collect::<Vec<&str>>();
        rank_scoped_fts(query, &content)?
            .into_iter()
            .map(|(index, score)| {
                let record = scoped[index];
                RetrievalHit {
                    key: RetrievalKey {
                        character,
                        source: RetrievalSource::Memory,
                        id: record.id.0.to_string(),
                    },
                    content: record.content.clone(),
                    raw_score: Some(score),
                    metadata: BTreeMap::new(),
                }
            })
            .collect::<Vec<_>>()
    };
    Ok(result)
}

fn add_fts(
    retrieval: GenerationRetrieval<'_>,
    buckets: &mut Vec<RetrievalBucket>,
) -> Result<(), GenerationFusionError> {
    let GenerationRetrieval {
        character,
        memories,
        view,
        window,
        query,
        bounds,
        ..
    } = retrieval;
    let result = history_retrieval::search_archived_history_fts(
        character,
        view,
        window,
        query,
        bounds.lexical_candidates(),
    )?;
    let history = result
        .hits
        .into_iter()
        .map(|hit| RetrievalHit {
            key: hit.key,
            content: hit.content,
            metadata: hit.metadata,
            raw_score: hit.evidence.first().and_then(|e| e.raw_score),
        })
        .collect();
    buckets.push(RetrievalBucket {
        method: RetrievalMethod::Fts,
        hits: fts_facts(character, memories, query)?,
    });
    buckets.push(RetrievalBucket {
        method: RetrievalMethod::Fts,
        hits: history,
    });
    Ok(())
}

const MAX_JOINT_SOURCES: usize = 1024;

/// Single semantic admission: one embedding query, one cross-source RRF, and one
/// reranker. Only snapshot-owned Memory facts and archived Timeline messages may
/// enter; subsequent rendering independently validates exact event provenance.
pub(crate) async fn select_semantic_generation(
    retriever: &SemanticMemoryRetriever,
    memory_mode: FusionMode,
    retrieval: GenerationRetrieval<'_>,
    history_fusion: bool,
    topic: Option<&mut super::continuity::Topic>,
    turn: crate::timeline::selection::TimelineTurn,
    trace: &mut HistorySelection,
    progress: &(dyn Fn(super::history_selection::RetrievalStage) + Sync),
) -> Result<RenderedSelection, GenerationFusionError> {
    let GenerationRetrieval {
        character,
        memories,
        view,
        window,
        query,
        bounds: config,
        ..
    } = retrieval;
    if view.character() != character || !window.matches(view) {
        return Err(GenerationFusionError::StaleSelection);
    }
    history_retrieval::validate(character, view, query, config)?;
    if !crate::settings::HistoryGenerationSettings::valid_limit(config.limit)
        || config.max_content_chars > 1200
    {
        return Err(GenerationFusionError::InvalidEvidence);
    }
    let facts = active_retrieval_facts(memories).collect::<Vec<_>>();
    let messages =
        history_retrieval::scoped_candidates(view, config.max_content_chars, Some(window))?;
    if facts.len() + messages.len() > MAX_JOINT_SOURCES {
        return Err(GenerationFusionError::Embedding(
            EmbeddingError::Configuration(
                "combined semantic source exceeds bounded per-query capacity".into(),
            ),
        ));
    }
    let admitted = facts
        .iter()
        .map(|record| (*record).clone())
        .collect::<Vec<_>>();
    let (space, memory_scores, history_scores, cost) = retriever
        .score_joint_generation(
            character,
            &admitted,
            &messages,
            query,
            turn,
            &mut super::history_selection::RetrievalMonitor {
                timing: &mut trace.timing,
                progress,
            },
        )
        .await?;
    let rerank_limit = if retrieval.policy.use_reranker {
        retriever.rerank_candidate_limit()
    } else {
        0
    };
    let mut combined = vector_candidates(
        retrieval,
        VectorCandidates {
            admitted: &admitted,
            messages: &messages,
            memory_scores,
            history_scores,
            memory_mode,
            history_fusion,
            include_fts: trace.mode.fts(),
            minimum_cosine: None,
            limit: config.limit.max(rerank_limit),
        },
    )?;
    trace.native_vectors = true;
    trace.capture(&combined);
    let count = combined.len().min(rerank_limit);
    if count > 0 {
        let rerank = retriever.rerank_fused(query, &mut combined, Some(turn));
        progress(super::history_selection::RetrievalStage::Reranking);
        super::history_selection::timed(&mut trace.timing.rerank_us, rerank).await?;
        trace.reranked = count;
        trace.reordered(&combined);
    }
    combined.truncate(config.limit);
    render_generation_selection(retrieval, combined, topic, Some((space, cost)), Some(trace))
}

struct VectorCandidates<'a> {
    admitted: &'a [MemoryRecord],
    messages: &'a [crate::timeline::domain::ProjectedMessage],
    memory_scores: Vec<f64>,
    history_scores: Vec<f64>,
    memory_mode: FusionMode,
    history_fusion: bool,
    include_fts: bool,
    minimum_cosine: Option<f64>,
    limit: usize,
}

fn vector_candidates(
    retrieval: GenerationRetrieval<'_>,
    candidates: VectorCandidates<'_>,
) -> Result<Vec<FusedHit>, GenerationFusionError> {
    let GenerationRetrieval {
        character,
        view,
        query,
        ..
    } = retrieval;
    let VectorCandidates {
        admitted,
        messages,
        memory_scores,
        history_scores,
        memory_mode,
        history_fusion,
        include_fts,
        minimum_cosine,
        limit,
    } = candidates;
    let memory_mode = if include_fts {
        if history_fusion {
            FusionMode::Union
        } else {
            FusionMode::VectorOnly
        }
    } else {
        memory_mode
    };
    let mut ranked_facts = admitted.iter().zip(memory_scores).collect::<Vec<_>>();
    ranked_facts.sort_by(|(a, a_score), (b, b_score)| {
        b_score
            .total_cmp(a_score)
            .then_with(|| priority_rank(b.priority).cmp(&priority_rank(a.priority)))
            .then_with(|| a.id.cmp(&b.id))
    });
    let lexical = keyword_generation_facts(admitted, query)
        .into_iter()
        .map(|record| RetrievalHit {
            key: RetrievalKey {
                character,
                source: RetrievalSource::Memory,
                id: record.id.0.to_string(),
            },
            content: record.content.clone(),
            raw_score: None,
            metadata: BTreeMap::new(),
        })
        .collect::<Vec<_>>();
    let matched = lexical
        .iter()
        .map(|hit| hit.key.id.as_str())
        .collect::<std::collections::BTreeSet<_>>();
    let memory_vectors = ranked_facts
        .iter()
        .filter(|(_, score)| minimum_cosine.is_none_or(|min| *score > min))
        .filter(|(record, _)| match memory_mode {
            FusionMode::Intersect { min_methods, .. } if min_methods >= 3 => false,
            FusionMode::Intersect { min_methods: 2, .. } => {
                let id = record.id.0.to_string();
                matched.contains(id.as_str())
            }
            _ => true,
        })
        .map(|(record, score)| RetrievalHit {
            key: RetrievalKey {
                character,
                source: RetrievalSource::Memory,
                id: record.id.0.to_string(),
            },
            content: record.content.clone(),
            raw_score: Some(*score),
            metadata: BTreeMap::new(),
        })
        .collect::<Vec<_>>();
    let mut ranked_history = messages.iter().zip(history_scores).collect::<Vec<_>>();
    ranked_history.sort_by(|(a, a_score), (b, b_score)| {
        b_score
            .total_cmp(a_score)
            .then_with(|| b.learned_at.cmp(&a.learned_at))
            .then_with(|| a.event_id.cmp(&b.event_id))
    });
    let history_vectors = ranked_history
        .iter()
        .filter(|(_, score)| minimum_cosine.is_none_or(|min| *score > min))
        .map(|(message, score)| history_retrieval::hit(character, view, message, *score))
        .collect::<Vec<_>>();
    let mut buckets = vec![
        RetrievalBucket {
            method: RetrievalMethod::Vector,
            hits: memory_vectors,
        },
        RetrievalBucket {
            method: RetrievalMethod::Vector,
            hits: history_vectors,
        },
    ];
    if matches!(
        memory_mode,
        FusionMode::Union | FusionMode::Rrf { .. } | FusionMode::Intersect { .. }
    ) || (history_fusion
        && matches!(
            memory_mode,
            FusionMode::TwoStage | FusionMode::TwoStageOrUnion
        ))
    {
        let lexical = if matches!(
            memory_mode,
            FusionMode::Intersect {
                min_methods: 3..,
                ..
            }
        ) {
            Vec::new()
        } else {
            lexical
        };
        buckets.push(RetrievalBucket {
            method: RetrievalMethod::Keyword,
            hits: lexical,
        });
    }
    if include_fts {
        add_fts(retrieval, &mut buckets)?;
    }
    if history_fusion {
        buckets.push(history_retrieval::lexical_bucket(
            character, view, messages, query,
        ));
    }
    let nonempty = buckets
        .into_iter()
        .filter(|bucket| !bucket.hits.is_empty())
        .collect::<Vec<_>>();
    Ok(fuse_weighted(
        character,
        &nonempty,
        FusionConfig {
            mode: if retrieval.policy.use_rrf {
                FusionMode::Rrf {
                    k: match candidates.memory_mode {
                        FusionMode::Rrf { k } => k,
                        _ => 60,
                    },
                }
            } else if matches!(
                candidates.memory_mode,
                FusionMode::TwoStage | FusionMode::TwoStageOrUnion
            ) {
                candidates.memory_mode
            } else {
                FusionMode::Union
            },
            limit,
            minimum_graph: 0,
        },
        retrieval.policy.method_weights,
    )?)
}

fn render_generation_selection(
    retrieval: GenerationRetrieval<'_>,
    mut selected: Vec<FusedHit>,
    topic: Option<&mut super::continuity::Topic>,
    semantic: Option<(EmbeddingSpace, RetrievalCost)>,
    mut trace: Option<&mut HistorySelection>,
) -> Result<RenderedSelection, GenerationFusionError> {
    let GenerationRetrieval {
        character,
        memories,
        islands,
        relations,
        view,
        window,
        query,
        bounds: config,
        ..
    } = retrieval;
    if view.character() != character || !window.matches(view) {
        return Err(GenerationFusionError::StaleSelection);
    }
    if selected.len() > config.limit
        || !crate::settings::HistoryGenerationSettings::valid_limit(config.limit)
        || config.max_content_chars > 1200
    {
        return Err(GenerationFusionError::InvalidEvidence);
    }
    let mut links = RelationSelection::new(relations, query);
    if let Some(topic) = topic {
        let fresh = selected.len();
        topic.supplement(retrieval, &mut selected, &mut links)?;
        if let Some(trace) = trace.as_deref_mut() {
            trace.append_retained(&selected[fresh..]);
        }
    }
    let mut chosen_memory = Vec::new();
    let mut chosen_history = Vec::new();
    for hit in selected {
        if hit.key.character != character {
            return Err(GenerationFusionError::InvalidEvidence);
        }
        match hit.key.source {
            RetrievalSource::Memory => {
                let Some(record) = memories.iter().find(|record| {
                    record.id.0.to_string() == hit.key.id
                        && record.content == hit.content
                        && matches!(record.kind, MemoryKind::Fact | MemoryKind::RagOnly)
                        && record.state == MemoryState::Active
                }) else {
                    return Err(GenerationFusionError::InvalidEvidence);
                };
                chosen_memory.push(record);
            }
            RetrievalSource::History => chosen_history.push(hit),
            _ => return Err(GenerationFusionError::InvalidEvidence),
        }
    }
    let (memory_text, rendered_ids) =
        render_ranked_memory_context_scoped(chosen_memory.into_iter(), false);
    let (space, cost) = match semantic {
        Some((space, cost)) => (Some(space), Some(cost)),
        None => (None, None),
    };
    let history = HistorySearchResult {
        status: if chosen_history.is_empty() {
            HistorySearchStatus::NoMatches
        } else {
            HistorySearchStatus::Selected
        },
        hits: chosen_history,
        branch: view.branch,
        through: view.through,
        embedding_space: space,
        cost,
    };
    let history_text = render_archived_history_evidence(
        character,
        view,
        window,
        &history,
        config.limit,
        config.max_content_chars,
    )?;
    if let Some(trace) = trace {
        trace.finish(&rendered_ids);
    }
    let reservation =
        super::memory_context::MemoryReservation::new(rendered_ids, memory_text.as_deref());
    let sections = [
        render_memory_islands(islands),
        memory_text,
        links.render(),
        history_text,
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>();
    Ok(RenderedSelection {
        reservation,
        text: (!sections.is_empty()).then(|| sections.join("\n")),
        uses_archive: !history.hits.is_empty(),
    })
}

#[cfg(all(test, feature = "sqlite-system"))]
mod personal_lore_tests {
    use super::*;
    use crate::{
        memory::{MemoryId, MemoryPriority},
        prompts::{PromptCatalog, PromptInitializationDeclaration},
    };

    #[test]
    fn stock_lore_reaches_keyword_and_fts_buckets_in_character_scope() {
        let catalog =
            PromptCatalog::new(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Prompts"));
        for (actor, query, expected) in [
            (
                CharacterId::Crazy,
                "Исследователь Ядра",
                "картридж остался в Ядре",
            ),
            (
                CharacterId::Kind,
                "клетке подвала кольцо",
                "В логах описано",
            ),
            (
                CharacterId::Cappie,
                "Добрая кольцо игра",
                "Эту встречу я помню сама",
            ),
            (CharacterId::ShortHair, "арсенал Кепочка", "Со слов других"),
            (
                CharacterId::Mila,
                "Добрая убила Безумная",
                "лишь со слов Доброй",
            ),
            (
                CharacterId::Sleepy,
                "ручки одновременно",
                "Вдвоём мы справились",
            ),
            (
                CharacterId::Creepy,
                "пуговицу пальцы",
                "Я разжала ей пальцы",
            ),
            (
                CharacterId::Ghost,
                "шесть кусочков",
                "разбросаны по комнате",
            ),
            (
                CharacterId::Crazy,
                "Игрок №1 экране телефона",
                "Игрок с интересным именем",
            ),
            (CharacterId::TwoD, "смяла окошко", "мнутся слова"),
        ] {
            let rendered = catalog
                .render(
                    actor,
                    Some("Default"),
                    BTreeMap::from([("SEED_CHARACTER_MEMORIES".into(), serde_json::json!(true))]),
                    "main_template.txt",
                )
                .unwrap();
            let records: Vec<_> = rendered
                .initialization
                .into_iter()
                .filter_map(|decl| {
                    let PromptInitializationDeclaration::Memory {
                        content,
                        entities,
                        rag_only: true,
                        ..
                    } = decl
                    else {
                        return None;
                    };
                    let mut record =
                        MemoryRecord::fact(MemoryId::new(), MemoryPriority::Normal, content);
                    record.kind = MemoryKind::RagOnly;
                    record.entities = entities;
                    Some(record)
                })
                .collect();
            let hits = fts_facts(actor, &records, query).unwrap();
            assert!(
                hits.iter()
                    .take(5)
                    .any(|hit| hit.content.contains(expected)),
                "FTS {actor}"
            );
            assert!(
                keyword_generation_facts(&records, query)
                    .iter()
                    .take(5)
                    .any(|record| record.content.contains(expected)),
                "keyword {actor}"
            );
            if actor != CharacterId::Crazy {
                assert!(
                    fts_facts(actor, &records, "Исследователем")
                        .unwrap()
                        .iter()
                        .all(|hit| !hit.content.contains("Исследователем Ядра"))
                );
            }
        }
    }
}
