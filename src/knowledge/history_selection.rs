//! Content-free evidence captured from one scoped retrieval. Never re-query a live branch.
use super::retrieval_fusion::{FusedHit, RetrievalMethod, RetrievalSource};
use crate::settings::{HistoryGenerationMode, HistoryGenerationSettings};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RetrievalStage {
    WaitingForModels,
    EmbeddingQuery,
    EmbeddingDocuments,
    Reranking,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RetrievalTiming {
    pub total_us: Option<u64>,
    pub model_wait_us: Option<u64>,
    pub query_us: Option<u64>,
    pub documents_us: Option<u64>,
    pub rerank_us: Option<u64>,
}

pub(crate) struct RetrievalMonitor<'a> {
    pub timing: &'a mut RetrievalTiming,
    pub progress: &'a (dyn Fn(RetrievalStage) + Sync),
}

impl RetrievalMonitor<'_> {
    pub async fn measure<T>(&mut self, stage: RetrievalStage, work: impl Future<Output = T>) -> T {
        (self.progress)(stage);
        let slot = match stage {
            RetrievalStage::WaitingForModels => &mut self.timing.model_wait_us,
            RetrievalStage::EmbeddingQuery => &mut self.timing.query_us,
            RetrievalStage::EmbeddingDocuments => &mut self.timing.documents_us,
            RetrievalStage::Reranking => &mut self.timing.rerank_us,
        };
        timed(slot, work).await
    }
}

pub(crate) async fn timed<T>(slot: &mut Option<u64>, work: impl Future<Output = T>) -> T {
    let start = std::time::Instant::now();
    let result = work.await;
    *slot = Some(start.elapsed().as_micros().try_into().unwrap_or(u64::MAX));
    result
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HistoryRoute {
    KnowledgeDisabled,
    HistoryDisabled,
    Private,
    Joint,
    Separate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Selection {
    EmptyArchive,
    EmptyQuery,
    Capacity,
    NoMatch,
    NoHistory,
    Selected,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Decision {
    Included,
    Limit,
    TextBudget,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Candidate {
    pub id: Uuid,
    pub history: bool,
    pub vector: Option<usize>,
    pub keyword: Option<usize>,
    pub fts: Option<usize>,
    pub initial_rank: usize,
    pub initial_score: f64,
    pub final_score: f64,
    pub decision: Decision,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct QueryExclusions {
    pub outside_window: usize,
    pub current: usize,
    pub non_dialogue: usize,
    pub wrong_role: usize,
    pub empty: usize,
    pub over_slots: usize,
}

/// Character counts for the archive query, including its separators in `used`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct HistoryQueryBudget {
    pub limit: usize,
    pub used: usize,
    pub input: usize,
    pub reaction: usize,
    pub focus: usize,
    pub event: usize,
    pub history: usize,
    pub description: usize,
    /// None means the dialogue tail was disabled, not that every row passed.
    pub exclusions: Option<QueryExclusions>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HistorySelection {
    pub mode: HistoryGenerationMode,
    pub active_limit: u8,
    pub archived: usize,
    pub limit: usize,
    pub native_vectors: bool,
    pub reranked: usize,
    pub outcome: Selection,
    pub candidates: Vec<Candidate>,
    #[serde(default)]
    pub timing: RetrievalTiming,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query_budget: Option<Box<HistoryQueryBudget>>,
}

impl HistorySelection {
    pub(crate) fn new(policy: HistoryGenerationSettings, archived: usize) -> Self {
        Self {
            mode: policy.mode,
            active_limit: policy.active_messages,
            archived,
            limit: policy.max_results.into(),
            native_vectors: false,
            reranked: 0,
            outcome: Selection::NoMatch,
            candidates: Vec::new(),
            timing: RetrievalTiming::default(),
            query_budget: None,
        }
    }

    pub(crate) fn separate_history(
        &mut self,
        result: &super::history_retrieval::HistorySearchResult,
    ) {
        self.capture(&result.hits);
        self.finish(&[]);
    }

    pub(super) fn capture(&mut self, hits: &[FusedHit]) {
        self.candidates = hits
            .iter()
            .enumerate()
            .filter_map(|(pos, hit)| {
                let rank = |method| {
                    hit.evidence
                        .iter()
                        .find(|e| e.method == method)
                        .map(|e| e.rank + 1)
                };
                Some(Candidate {
                    id: hit.key.id.parse().ok()?,
                    history: hit.key.source == RetrievalSource::History,
                    vector: rank(RetrievalMethod::Vector),
                    keyword: rank(RetrievalMethod::Keyword),
                    fts: rank(RetrievalMethod::Fts),
                    initial_rank: pos + 1,
                    initial_score: hit.score,
                    final_score: hit.score,
                    decision: Decision::Limit,
                })
            })
            .collect();
    }

    pub(super) fn append_retained(&mut self, hits: &[FusedHit]) {
        if hits.is_empty() {
            return;
        }
        let mut fresh = std::mem::take(&mut self.candidates);
        self.capture(hits);
        for row in &mut self.candidates {
            row.initial_rank += fresh.len();
            row.vector = None;
            row.keyword = None;
            row.fts = None;
        }
        fresh.append(&mut self.candidates);
        self.candidates = fresh;
    }

    pub(super) fn reordered(&mut self, hits: &[FusedHit]) {
        let mut original = std::mem::take(&mut self.candidates)
            .into_iter()
            .map(|row| ((row.history, row.id), row))
            .collect::<std::collections::BTreeMap<_, _>>();
        self.candidates = hits
            .iter()
            .filter_map(|hit| {
                let history = hit.key.source == RetrievalSource::History;
                let mut row = original.remove(&(history, hit.key.id.parse().ok()?))?;
                row.final_score = hit.score;
                Some(row)
            })
            .collect();
    }

    pub(super) fn finish(&mut self, memory_ids: &[crate::memory::MemoryId]) {
        if self.candidates.is_empty() {
            return;
        }
        self.outcome = if self
            .candidates
            .iter()
            .take(self.limit)
            .any(|row| row.history)
        {
            Selection::Selected
        } else {
            Selection::NoHistory
        };
        for row in self.candidates.iter_mut().take(self.limit) {
            row.decision = if row.history || memory_ids.iter().any(|id| id.0 == row.id) {
                Decision::Included
            } else {
                Decision::TextBudget
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::knowledge::retrieval_fusion::{RetrievalEvidence, RetrievalKey};

    #[test]
    fn reorder_tracks_source_and_id_then_accounts_for_render_limits() {
        let id = Uuid::new_v4();
        let hit = |source, id: Uuid| FusedHit {
            key: RetrievalKey {
                character: crate::identity::CharacterId::Kind,
                source,
                id: id.to_string(),
            },
            content: "private content".into(),
            score: 0.125,
            evidence: vec![RetrievalEvidence {
                method: RetrievalMethod::Vector,
                rank: 2,
                raw_score: None,
            }],
            metadata: Default::default(),
        };
        let mut hits = [
            hit(RetrievalSource::Memory, id),
            hit(RetrievalSource::History, id),
            hit(RetrievalSource::History, Uuid::new_v4()),
        ];
        let mut trace = HistorySelection::new(
            HistoryGenerationSettings {
                max_results: 2,
                ..Default::default()
            },
            12,
        );
        trace.capture(&hits);
        hits.swap(0, 1);
        hits[0].score = 0.9;
        trace.reordered(&hits);
        trace.finish(&[]);
        let [first, second, third] = trace.candidates.as_slice() else {
            panic!()
        };
        assert_eq!(
            (first.history, first.initial_rank, first.vector),
            (true, 2, Some(3))
        );
        assert_eq!((first.initial_score, first.final_score), (0.125, 0.9));
        assert_eq!(first.decision, Decision::Included);
        assert_eq!(second.decision, Decision::TextBudget);
        assert_eq!(third.decision, Decision::Limit);
        let wire = serde_json::to_string(&trace).unwrap();
        assert!(!wire.contains("private content"));
        let mut restored: HistorySelection = serde_json::from_str(&wire).unwrap();
        restored.candidates.retain(|row| !row.history);
        restored.finish(&[crate::memory::MemoryId(id)]);
        assert_eq!(restored.outcome, Selection::NoHistory);
        assert_eq!(restored.candidates[0].decision, Decision::Included);
    }
}
