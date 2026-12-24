use std::{collections::BTreeMap, sync::Arc};

use neuromita::{
    character::CharacterId,
    knowledge::{
        embedding::EmbeddingError,
        reranking::{RerankFuture, RerankPolicy, RerankProvider, rerank_prefix},
        retrieval_fusion::{
            FusedHit, FusionConfig, FusionMode, RetrievalBucket, RetrievalHit, RetrievalKey,
            RetrievalMethod, RetrievalSource, fuse,
        },
    },
};

struct FixedScores(Result<Vec<f64>, EmbeddingError>);

impl RerankProvider for FixedScores {
    fn score<'a>(&'a self, _query: &'a str, _candidates: &'a [String]) -> RerankFuture<'a> {
        Box::pin(async { self.0.clone() })
    }
}

fn hit(id: &str, score: f64) -> FusedHit {
    FusedHit {
        key: RetrievalKey {
            character: CharacterId::Crazy,
            source: RetrievalSource::Memory,
            id: id.to_string(),
        },
        content: format!("Memory {id}"),
        score,
        evidence: vec![],
        metadata: BTreeMap::new(),
    }
}

#[tokio::test]
async fn reranker_can_promote_a_different_source_without_losing_method_provenance() {
    let make = |source, content: &str| RetrievalHit {
        key: RetrievalKey {
            character: CharacterId::Crazy,
            source,
            id: "same-id".into(),
        },
        content: content.into(),
        raw_score: Some(1.0),
        metadata: BTreeMap::new(),
    };
    let buckets = [
        RetrievalBucket {
            method: RetrievalMethod::Keyword,
            hits: vec![make(RetrievalSource::Memory, "canonical tea fact")],
        },
        RetrievalBucket {
            method: RetrievalMethod::Keyword,
            hits: vec![make(RetrievalSource::History, "archived tea message")],
        },
    ];
    let selected = fuse(
        CharacterId::Crazy,
        &buckets,
        FusionConfig {
            mode: FusionMode::Rrf { k: 60 },
            limit: 2,
            minimum_graph: 0,
        },
    )
    .unwrap();
    assert_eq!(selected[0].key.source, RetrievalSource::Memory);
    assert_eq!(selected[1].key.source, RetrievalSource::History);
    assert_eq!(selected[0].key.id, selected[1].key.id);

    let mut reranked = selected.clone();
    rerank_prefix(
        &FixedScores(Ok(vec![0.1, 0.9])),
        "tea",
        &mut reranked,
        RerankPolicy {
            alpha: 1.0,
            limit: 2,
        },
    )
    .await
    .unwrap();
    assert_eq!(reranked[0].key.source, RetrievalSource::History);
    assert_eq!(reranked[1].key.source, RetrievalSource::Memory);
    assert!(
        reranked.iter().all(
            |hit| hit.evidence.len() == 1 && hit.evidence[0].method == RetrievalMethod::Keyword
        )
    );
    assert_eq!(reranked[0].content, "archived tea message");

    let mut failure = selected.clone();
    assert!(
        rerank_prefix(
            &FixedScores(Err(EmbeddingError::Transport("unavailable".into()))),
            "tea",
            &mut failure,
            RerankPolicy {
                alpha: 1.0,
                limit: 2,
            },
        )
        .await
        .is_err()
    );
    assert_eq!(failure, selected);
}

#[tokio::test]
async fn reranker_reorders_only_the_selected_prefix_without_losing_evidence() {
    let provider = Arc::new(FixedScores(Ok(vec![0.1, 0.9])));
    let mut hits = vec![hit("first", 0.9), hit("second", 0.8), hit("tail", 0.7)];
    rerank_prefix(
        provider.as_ref(),
        "query",
        &mut hits,
        RerankPolicy {
            alpha: 1.0,
            limit: 2,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        hits.iter()
            .map(|hit| hit.key.id.as_str())
            .collect::<Vec<_>>(),
        vec!["second", "first", "tail"]
    );
    assert_eq!(hits[0].key.character, CharacterId::Crazy);
    assert_eq!(hits[2].score, 0.7);
}

#[tokio::test]
async fn reranking_is_fail_closed_for_provider_and_score_errors() {
    let hits = vec![hit("first", 0.9), hit("second", 0.8)];
    for response in [
        Err(EmbeddingError::Transport("unavailable".into())),
        Ok(vec![0.9]),
        Ok(vec![0.9, f64::NAN]),
        Ok(vec![0.9, 1.1]),
    ] {
        let mut attempt = hits.clone();
        assert!(
            rerank_prefix(
                &FixedScores(response),
                "query",
                &mut attempt,
                RerankPolicy {
                    alpha: 1.0,
                    limit: 2
                }
            )
            .await
            .is_err()
        );
        assert_eq!(
            attempt
                .iter()
                .map(|hit| hit.key.id.as_str())
                .collect::<Vec<_>>(),
            vec!["first", "second"]
        );
    }
    for policy in [
        RerankPolicy {
            alpha: -0.1,
            limit: 1,
        },
        RerankPolicy {
            alpha: f64::NAN,
            limit: 1,
        },
        RerankPolicy {
            alpha: 0.5,
            limit: 0,
        },
        RerankPolicy {
            alpha: 0.5,
            limit: RerankPolicy::MAX_CANDIDATES + 1,
        },
    ] {
        assert!(policy.validate().is_err());
    }
}

#[tokio::test]
async fn python_reranker_pool_is_global_and_a_late_failure_preserves_every_hit() {
    struct BatchScores {
        sizes: std::sync::Mutex<Vec<usize>>,
        fail_last: bool,
    }
    impl RerankProvider for BatchScores {
        fn score<'a>(&'a self, query: &'a str, candidates: &'a [String]) -> RerankFuture<'a> {
            Box::pin(async move {
                assert_eq!(query, "probe");
                self.sizes.lock().unwrap().push(candidates.len());
                if self.fail_last && candidates.len() == 11 {
                    return Ok(vec![0.4; 10]);
                }
                Ok(candidates
                    .iter()
                    .map(|text| if text == "Memory 74" { 1.0 } else { 0.0 })
                    .collect())
            })
        }
    }
    let initial: Vec<_> = (0..80)
        .map(|i| hit(&i.to_string(), (80 - i) as f64))
        .collect();
    for fail_last in [false, true] {
        let scorer = BatchScores {
            sizes: Default::default(),
            fail_last,
        };
        let mut hits = initial.clone();
        let result = rerank_prefix(
            &scorer,
            "probe",
            &mut hits,
            RerankPolicy {
                alpha: 0.68,
                limit: 75,
            },
        )
        .await;
        assert_eq!(*scorer.sizes.lock().unwrap(), [32, 32, 11]);
        if fail_last {
            assert!(result.is_err());
            assert_eq!(hits, initial);
        } else {
            result.unwrap();
            assert_eq!(hits[0].key.id, "74");
            assert_eq!(hits[0].score, 0.68);
            assert_eq!(hits[1].key.id, "0");
            assert_eq!(&hits[75..], &initial[75..]);
        }
    }
}

struct EmbeddingFixture {
    space: neuromita::knowledge::embedding::EmbeddingSpace,
}

impl neuromita::knowledge::embedding::EmbeddingProvider for EmbeddingFixture {
    fn space(&self) -> &neuromita::knowledge::embedding::EmbeddingSpace {
        &self.space
    }

    fn embed(
        &self,
        purpose: neuromita::knowledge::embedding::EmbeddingPurpose,
        text: String,
    ) -> neuromita::knowledge::embedding::EmbeddingFuture<
        '_,
        neuromita::knowledge::embedding::Embedding,
    > {
        Box::pin(async move {
            let values = if purpose == neuromita::knowledge::embedding::EmbeddingPurpose::Query
                || text.contains("tea")
            {
                vec![1.0, 0.0]
            } else {
                vec![0.0, 1.0]
            };
            neuromita::knowledge::embedding::Embedding::new(values, &self.space)
        })
    }
}

#[tokio::test]
async fn reranker_reorders_authoritative_memory_selection_after_vector_fusion() {
    use neuromita::{
        knowledge::{embedding::EmbeddingSpace, semantic_memory::SemanticMemoryRetriever},
        memory::{MemoryKind, MemoryState},
        timeline::domain::{MemoryId, MemoryPriority, MemoryRecord},
    };
    use uuid::Uuid;

    let embedding = Arc::new(EmbeddingFixture {
        space: EmbeddingSpace::new("fixture", "embedding", "v1", 2).unwrap(),
    });
    let retriever = SemanticMemoryRetriever::new(embedding, 8)
        .unwrap()
        .with_reranker(
            Arc::new(FixedScores(Ok(vec![0.1, 0.9]))),
            RerankPolicy {
                alpha: 1.0,
                limit: 2,
            },
        )
        .unwrap();
    let records = [(1, "tea"), (2, "art")]
        .into_iter()
        .map(|(id, content)| MemoryRecord {
            entities: Vec::new(),
            id: MemoryId(Uuid::from_u128(id)),
            priority: MemoryPriority::Normal,
            content: content.into(),
            kind: MemoryKind::Fact,
            state: MemoryState::Active,
            protected: false,
            lore_date: None,
            origin: None,
            expires_at_unix_ms: None,
        })
        .collect::<Vec<_>>();
    let selected = retriever
        .retrieve(CharacterId::Crazy, &records, "query")
        .await
        .unwrap();
    assert_eq!(selected.selected_ids, vec![records[1].id, records[0].id]);
    assert_eq!(selected.matches[0].cosine_similarity, 0.0);
    assert_eq!(selected.matches[0].fusion_score, 0.9);
    assert_eq!(selected.matches[1].fusion_score, 0.1);
    let failed = SemanticMemoryRetriever::new(
        Arc::new(EmbeddingFixture {
            space: EmbeddingSpace::new("fixture", "embedding", "v1", 2).unwrap(),
        }),
        8,
    )
    .unwrap()
    .with_reranker(
        Arc::new(FixedScores(Err(EmbeddingError::Transport(
            "offline".into(),
        )))),
        RerankPolicy {
            alpha: 0.8,
            limit: 2,
        },
    )
    .unwrap();
    assert!(matches!(
        failed.retrieve(CharacterId::Crazy, &records, "query").await,
        Err(EmbeddingError::Transport(_))
    ));
}
