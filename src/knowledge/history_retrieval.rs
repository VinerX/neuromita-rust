//! Explicit retrieval over one immutable, character-scoped Timeline view.
//! History membership, visibility and revisions come exclusively from MitaView.

use std::collections::BTreeMap;

#[cfg(feature = "sqlite-system")]
use super::scoped_fts::{ScopedFtsError, rank as rank_scoped_fts};

use crate::{
    identity::CharacterId,
    timeline::{
        domain::{EventKind, MessageRole, ProjectedMessage, ProjectedWorldEvent},
        view::MitaView,
    },
};

use super::{
    embedding::{EmbeddingError, EmbeddingSpace},
    history_window::HistoryWindow,
    memory_context::tokens,
    retrieval_fusion::{
        FusedHit, FusionConfig, FusionError, FusionMode, RetrievalBucket, RetrievalHit,
        RetrievalKey, RetrievalMethod, RetrievalSource, fuse,
    },
    semantic_memory::{RetrievalCost, SemanticMemoryRetriever},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HistorySearchConfig {
    pub limit: usize,
    pub max_content_chars: usize,
}

impl HistorySearchConfig {
    pub(crate) fn lexical_candidates(self) -> Self {
        Self {
            limit: self.limit.max(32),
            ..self
        }
    }
}

impl Default for HistorySearchConfig {
    fn default() -> Self {
        Self {
            limit: 5,
            max_content_chars: 1200,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SemanticHistorySearchConfig {
    pub bounds: HistorySearchConfig,
    pub mode: FusionMode,
    pub minimum_cosine: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistorySearchStatus {
    EmptyCorpus,
    NoMatches,
    Selected,
}

#[derive(Debug)]
pub struct HistorySearchResult {
    pub status: HistorySearchStatus,
    pub hits: Vec<FusedHit>,
    pub branch: crate::timeline::domain::BranchId,
    pub through: u64,
    /// None for lexical-only retrieval; explicit for every semantic result.
    pub embedding_space: Option<EmbeddingSpace>,
    pub cost: Option<RetrievalCost>,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum HistorySearchError {
    #[error("history window does not match the selected Timeline prefix")]
    StaleWindow,
    #[error("history view belongs to a different character")]
    WrongCharacter,
    #[error("invalid history search: {0}")]
    Configuration(&'static str),
    #[error("semantic history retrieval is not configured")]
    BackendUnavailable,
    #[error("SQLite FTS5 backend is not available")]
    FtsUnavailable,
    #[error("SQLite FTS5 derived retrieval failed: {0}")]
    FtsFailure(&'static str),
    #[error("history corpus contains {found} candidates; maximum is {maximum}")]
    CorpusLimit { found: usize, maximum: usize },
    #[error("history retrieval evidence rejected: {0}")]
    Fusion(#[from] FusionError),
    #[error("semantic history provider failed: {0}")]
    Embedding(#[from] EmbeddingError),
}

pub(crate) fn validate(
    character: CharacterId,
    view: &MitaView,
    query: &str,
    config: HistorySearchConfig,
) -> Result<(), HistorySearchError> {
    if view.character() != character {
        return Err(HistorySearchError::WrongCharacter);
    }
    if !crate::settings::HistoryGenerationSettings::valid_limit(config.limit)
        || !(1..=4000).contains(&config.max_content_chars)
    {
        return Err(HistorySearchError::Configuration("invalid result budget"));
    }
    if query.trim().is_empty() || query.chars().count() > 2048 {
        return Err(HistorySearchError::Configuration("invalid query"));
    }
    if tokens(query).is_empty() {
        return Err(HistorySearchError::Configuration(
            "query has no searchable terms",
        ));
    }
    Ok(())
}

pub(crate) fn activity_text(event: &ProjectedWorldEvent) -> Option<String> {
    if !super::history_window::is_activity(event) {
        return None;
    }
    let data = &event.payload["unity_activity"];
    let mut parts = vec![data.get("kind")?.as_str()?.to_owned()];
    if let (Some(day), Some(min)) = (data["game_day"].as_u64(), data["minute"].as_u64()) {
        parts.push(format!("day {day} {:02}:{:02}", min / 60, min % 60));
    }
    for key in ["location", "series", "route"] {
        if let Some(value) = data[key].as_str() {
            parts.push(value.to_owned());
        }
    }
    let text = event.payload["text"].as_str()?;
    Some(crate::prompt_text::neutralize(&format!(
        "[{}] {text}",
        parts.join(", ")
    )))
}

// A search projection only. Activities remain world events in the canonical Timeline.
fn activity_document(event: ProjectedWorldEvent) -> Option<ProjectedMessage> {
    let content = activity_text(&event)?;
    Some(ProjectedMessage {
        event_id: event.event_id,
        kind: event.kind,
        message_id: format!("unity:{}", event.event_id.0),
        sequence: event.sequence,
        learned_at: event.learned_at,
        occurred_at_unix_ms: event.occurred_at_unix_ms,
        role: MessageRole::System,
        content,
        fields: Default::default(),
        request_id: None,
        diagnostic_request_id: None,
        external_message_id: None,
        speaker: None,
    })
}

pub(crate) fn candidates(view: &MitaView, max_content_chars: usize) -> Vec<ProjectedMessage> {
    view.messages()
        .into_iter()
        .filter(|message| {
            matches!(message.role, MessageRole::User | MessageRole::Assistant)
                && message.unity_action_receipt().is_none()
        })
        .chain(
            view.world_events()
                .into_iter()
                .filter_map(activity_document),
        )
        .filter_map(|mut message| {
            message.content = message.content.chars().take(max_content_chars).collect();
            (!message.content.trim().is_empty()).then_some(message)
        })
        .collect()
}

pub(crate) fn scoped_candidates(
    view: &MitaView,
    max_content_chars: usize,
    window: Option<&HistoryWindow>,
) -> Result<Vec<ProjectedMessage>, HistorySearchError> {
    if let Some(window) = window
        && !window.matches(view)
    {
        return Err(HistorySearchError::StaleWindow);
    }
    Ok(candidates(view, max_content_chars)
        .into_iter()
        .filter(|message| window.is_none_or(|window| window.is_archived(message.event_id)))
        .collect())
}

pub(crate) fn hit(
    character: CharacterId,
    view: &MitaView,
    message: &ProjectedMessage,
    score: f64,
) -> RetrievalHit {
    let mut metadata = BTreeMap::new();
    metadata.insert("message_id".into(), message.message_id.clone());
    metadata.insert("sequence".into(), message.sequence.to_string());
    metadata.insert("learned_at".into(), message.learned_at.to_string());
    metadata.insert("branch_id".into(), view.branch.0.to_string());
    metadata.insert("through".into(), view.through.to_string());
    metadata.insert(
        "role".into(),
        match message.role {
            MessageRole::User => "user",
            MessageRole::Assistant => "assistant",
            MessageRole::System if message.kind == EventKind::UnityEvent => "unity_activity",
            MessageRole::System => unreachable!(),
        }
        .into(),
    );
    RetrievalHit {
        key: RetrievalKey {
            character,
            source: RetrievalSource::History,
            id: message.event_id.0.to_string(),
        },
        content: message.content.clone(),
        raw_score: Some(score),
        metadata,
    }
}

pub(crate) fn lexical_bucket(
    character: CharacterId,
    view: &MitaView,
    messages: &[ProjectedMessage],
    query: &str,
) -> RetrievalBucket {
    let terms = tokens(query);
    let mut ranked = messages
        .iter()
        .filter_map(|message| {
            let overlap = tokens(&message.content).intersection(&terms).count();
            (overlap > 0).then_some((overlap, message))
        })
        .collect::<Vec<_>>();
    ranked.sort_by(|(left_overlap, left), (right_overlap, right)| {
        right_overlap
            .cmp(left_overlap)
            .then_with(|| right.learned_at.cmp(&left.learned_at))
            .then_with(|| left.event_id.cmp(&right.event_id))
    });
    RetrievalBucket {
        method: RetrievalMethod::Keyword,
        hits: ranked
            .into_iter()
            .take(1024)
            .map(|(overlap, message)| hit(character, view, message, overlap as f64))
            .collect(),
    }
}

fn finish(
    view: &MitaView,
    corpus_empty: bool,
    hits: Vec<FusedHit>,
    embedding_space: Option<EmbeddingSpace>,
    cost: Option<RetrievalCost>,
) -> HistorySearchResult {
    let status = if corpus_empty {
        HistorySearchStatus::EmptyCorpus
    } else if hits.is_empty() {
        HistorySearchStatus::NoMatches
    } else {
        HistorySearchStatus::Selected
    };
    HistorySearchResult {
        status,
        hits,
        branch: view.branch,
        through: view.through,
        embedding_space,
        cost,
    }
}

/// Explicit local keyword selection; does not invoke embeddings or change memory.
pub fn search_history(
    character: CharacterId,
    view: &MitaView,
    query: &str,
    config: HistorySearchConfig,
) -> Result<HistorySearchResult, HistorySearchError> {
    search_history_with_window(character, view, query, config, None)
}

pub fn search_archived_history(
    character: CharacterId,
    view: &MitaView,
    window: &HistoryWindow,
    query: &str,
    config: HistorySearchConfig,
) -> Result<HistorySearchResult, HistorySearchError> {
    search_history_with_window(character, view, query, config, Some(window))
}

fn search_history_with_window(
    character: CharacterId,
    view: &MitaView,
    query: &str,
    config: HistorySearchConfig,
    window: Option<&HistoryWindow>,
) -> Result<HistorySearchResult, HistorySearchError> {
    validate(character, view, query, config)?;
    let messages = scoped_candidates(view, config.max_content_chars, window)?;
    let hits = fuse(
        character,
        &[lexical_bucket(character, view, &messages, query)],
        FusionConfig {
            mode: FusionMode::Union,
            limit: config.limit,
            minimum_graph: 0,
        },
    )?;
    Ok(finish(view, messages.is_empty(), hits, None, None))
}

/// Ephemeral FTS5 source over one already-authorized MitaView. This index is
/// populated from the canonical Timeline projection for this read, and is
/// never persisted. SQLite FTS5 is required: there is no keyword fallback.
pub fn search_history_fts(
    character: CharacterId,
    view: &MitaView,
    query: &str,
    config: HistorySearchConfig,
) -> Result<HistorySearchResult, HistorySearchError> {
    search_history_fts_with_window(character, view, query, config, None)
}

pub fn search_archived_history_fts(
    character: CharacterId,
    view: &MitaView,
    window: &HistoryWindow,
    query: &str,
    config: HistorySearchConfig,
) -> Result<HistorySearchResult, HistorySearchError> {
    search_history_fts_with_window(character, view, query, config, Some(window))
}

fn search_history_fts_with_window(
    character: CharacterId,
    view: &MitaView,
    query: &str,
    config: HistorySearchConfig,
    window: Option<&HistoryWindow>,
) -> Result<HistorySearchResult, HistorySearchError> {
    validate(character, view, query, config)?;
    let messages = scoped_candidates(view, config.max_content_chars, window)?;
    if messages.len() > 1024 {
        return Err(HistorySearchError::CorpusLimit {
            found: messages.len(),
            maximum: 1024,
        });
    }
    #[cfg(not(feature = "sqlite-system"))]
    {
        let _ = messages;
        Err(HistorySearchError::FtsUnavailable)
    }
    #[cfg(feature = "sqlite-system")]
    {
        search_history_fts_sqlite(character, view, query, config, &messages)
    }
}

#[cfg(feature = "sqlite-system")]
fn search_history_fts_sqlite(
    character: CharacterId,
    view: &MitaView,
    query: &str,
    config: HistorySearchConfig,
    messages: &[ProjectedMessage],
) -> Result<HistorySearchResult, HistorySearchError> {
    let documents = messages
        .iter()
        .map(|item| item.content.as_str())
        .collect::<Vec<_>>();
    let scores = rank_scoped_fts(query, &documents).map_err(|error| match error {
        ScopedFtsError::Unavailable => HistorySearchError::FtsUnavailable,
        ScopedFtsError::CorpusLimit => HistorySearchError::CorpusLimit {
            found: documents.len(),
            maximum: 1024,
        },
        ScopedFtsError::Failure(message) => HistorySearchError::FtsFailure(message),
    })?;
    let hits = scores
        .into_iter()
        .map(|(index, score)| hit(character, view, &messages[index], score))
        .collect::<Vec<_>>();
    let ranked = fuse(
        character,
        &[RetrievalBucket {
            method: RetrievalMethod::Fts,
            hits,
        }],
        FusionConfig {
            mode: FusionMode::Union,
            limit: config.limit,
            minimum_graph: 0,
        },
    )?;
    Ok(finish(view, messages.is_empty(), ranked, None, None))
}

/// Opt-in semantic and lexical/vector-fusion selection over the very same visible
/// Timeline projection. Embeddings reuse the existing semantic-memory provider and
/// derived, model-space-scoped cache, not a parallel history index. Absent index
/// entries are computed; provider failure is returned, never downgraded to lexical.
pub async fn search_history_semantic(
    retriever: &SemanticMemoryRetriever,
    character: CharacterId,
    view: &MitaView,
    query: &str,
    config: HistorySearchConfig,
    mode: FusionMode,
    minimum_cosine: Option<f64>,
) -> Result<HistorySearchResult, HistorySearchError> {
    search_history_semantic_with_window(
        retriever,
        character,
        view,
        query,
        SemanticHistorySearchConfig {
            bounds: config,
            mode,
            minimum_cosine,
        },
        None,
        None,
    )
    .await
}

pub async fn search_archived_history_semantic(
    retriever: &SemanticMemoryRetriever,
    character: CharacterId,
    view: &MitaView,
    window: &HistoryWindow,
    query: &str,
    config: SemanticHistorySearchConfig,
) -> Result<HistorySearchResult, HistorySearchError> {
    search_history_semantic_with_window(
        retriever,
        character,
        view,
        query,
        config,
        Some(window),
        None,
    )
    .await
}

pub(crate) async fn search_archived_history_semantic_at(
    retriever: &SemanticMemoryRetriever,
    character: CharacterId,
    view: &MitaView,
    window: &HistoryWindow,
    query: &str,
    config: SemanticHistorySearchConfig,
    turn: crate::timeline::selection::TimelineTurn,
) -> Result<HistorySearchResult, HistorySearchError> {
    search_history_semantic_with_window(
        retriever,
        character,
        view,
        query,
        config,
        Some(window),
        Some(turn),
    )
    .await
}

async fn search_history_semantic_with_window(
    retriever: &SemanticMemoryRetriever,
    character: CharacterId,
    view: &MitaView,
    query: &str,
    config: SemanticHistorySearchConfig,
    window: Option<&HistoryWindow>,
    turn: Option<crate::timeline::selection::TimelineTurn>,
) -> Result<HistorySearchResult, HistorySearchError> {
    let SemanticHistorySearchConfig {
        bounds: config,
        mode,
        minimum_cosine,
    } = config;
    validate(character, view, query, config)?;
    if minimum_cosine.is_some_and(|value| !value.is_finite() || !(-1.0..=1.0).contains(&value)) {
        return Err(HistorySearchError::Configuration(
            "invalid cosine threshold",
        ));
    }
    let fusion = FusionConfig {
        mode,
        limit: config.limit.max(retriever.rerank_candidate_limit()),
        minimum_graph: 0,
    };
    fuse(character, &[], fusion)?;
    let messages = scoped_candidates(view, config.max_content_chars, window)?;
    if messages.len() > 1024 {
        return Err(HistorySearchError::CorpusLimit {
            found: messages.len(),
            maximum: 1024,
        });
    }
    let (space, similarities, cost) = retriever
        .score_history_messages(character, &messages, query, turn)
        .await?;
    let mut ranked = messages.iter().zip(similarities).collect::<Vec<_>>();
    ranked.sort_by(|(left, left_score), (right, right_score)| {
        right_score
            .total_cmp(left_score)
            .then_with(|| right.learned_at.cmp(&left.learned_at))
            .then_with(|| left.event_id.cmp(&right.event_id))
    });
    let vectors = ranked
        .into_iter()
        .filter(|(_, score)| minimum_cosine.is_none_or(|minimum| *score >= minimum))
        .map(|(message, score)| hit(character, view, message, score))
        .collect();
    let mut buckets = vec![RetrievalBucket {
        method: RetrievalMethod::Vector,
        hits: vectors,
    }];
    if !matches!(mode, FusionMode::VectorOnly) {
        buckets.push(lexical_bucket(character, view, &messages, query));
    }
    let mut hits = fuse(character, &buckets, fusion)?;
    retriever.rerank_fused(query, &mut hits, turn).await?;
    hits.truncate(config.limit);
    Ok(finish(
        view,
        messages.is_empty(),
        hits,
        Some(space),
        Some(cost),
    ))
}
