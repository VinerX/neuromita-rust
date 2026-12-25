//! Deterministic profile comparison through Core. Documents, vectors and CE scores are synthetic.
#![cfg(feature = "sqlite-system")]

use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroUsize,
    sync::{Arc, OnceLock},
    time::Duration,
};

use neuromita::{
    api::{CharacterApi, ChatApi},
    app::{ApplicationConfig, ApplicationLifecycle, RuntimeLimits},
    character::CharacterId,
    generation::{
        GenerationInput, GenerationPreset, GenerationProvider, ProviderFuture, ProviderKind,
        ProviderTemplate, ResponseGenerator, StructuredResponse,
        gemini::{GeminiTemplate, GenerationSettings},
    },
    knowledge::{
        KnowledgeRetrieval,
        embedding::{
            Embedding, EmbeddingFuture, EmbeddingProvider, EmbeddingPurpose, EmbeddingSpace,
        },
        history_selection::{Decision, HistoryRoute, HistorySelection},
        reranking::{RerankFuture, RerankPolicy, RerankProvider},
        retrieval_fusion::FusionMode,
        semantic_memory::SemanticMemoryRetriever,
    },
    memory::{MemoryCommand, MemoryId, MemoryKind, MemoryPriority, MemoryRecord, MemoryRelation},
    request::{
        DiagnosticScope, ReplyRequest, RequestOutcome, RequestSource, RequestState, UserInput,
    },
    settings::{HistoryGenerationMode, HistoryGenerationSettings, HistoryQueryTail, SettingsApi},
};
use serde::Deserialize;
use tokio::time::timeout;
use uuid::Uuid;

const OWNER: CharacterId = CharacterId::Kind;
const OTHER: CharacterId = CharacterId::Crazy;

#[derive(Deserialize)]
struct Corpus {
    query: String,
    synthetic_query_vector: [f32; 2],
    max_results: u8,
    two_stage_fallback_union: bool,
    documents: Vec<Document>,
    graph_hit: [String; 3],
    graph_miss: [String; 3],
    foreign_memory: String,
    foreign_history: String,
    profiles: [Profile; 4],
}

#[derive(Deserialize)]
struct Document {
    id: String,
    source: Source,
    text: String,
    synthetic_vector: [f32; 2],
    synthetic_ce: f64,
    expected_after_ce: f64,
    keyword: Option<usize>,
    fts: Option<usize>,
    vector: usize,
}

#[derive(Deserialize, PartialEq)]
enum Source {
    Memory,
    History,
}

#[derive(Deserialize)]
struct Profile {
    name: String,
    keyword: bool,
    fts: bool,
    vector: bool,
    graph: bool,
    inline: bool,
    rrf: bool,
    combine_mode: FusionMode,
    rerank: Option<CrossEncoder>,
    expected_initial: Vec<String>,
    expected_final: Vec<String>,
    python_top: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct CrossEncoder {
    top_k: usize,
    alpha: f64,
}

struct SyntheticModels {
    space: EmbeddingSpace,
    corpus: Arc<Corpus>,
    ce_input: OnceLock<Vec<String>>,
}

impl SyntheticModels {
    fn document(&self, text: &str) -> &Document {
        self.corpus
            .documents
            .iter()
            .find(|doc| doc.text == text)
            .unwrap_or_else(|| panic!("out-of-scope model input: {text}"))
    }
}

impl EmbeddingProvider for SyntheticModels {
    fn space(&self) -> &EmbeddingSpace {
        &self.space
    }

    fn embed(&self, purpose: EmbeddingPurpose, text: String) -> EmbeddingFuture<'_, Embedding> {
        Box::pin(async move {
            let vector = match purpose {
                EmbeddingPurpose::Query => {
                    assert_eq!(text, self.corpus.query);
                    self.corpus.synthetic_query_vector
                }
                EmbeddingPurpose::Document => self.document(&text).synthetic_vector,
            };
            Embedding::new(vector.to_vec(), &self.space)
        })
    }
}

impl RerankProvider for SyntheticModels {
    fn score<'a>(&'a self, query: &'a str, texts: &'a [String]) -> RerankFuture<'a> {
        Box::pin(async move {
            assert_eq!(query, self.corpus.query.as_str());
            let rows = texts.iter().map(|text| self.document(text));
            self.ce_input
                .set(rows.clone().map(|doc| doc.id.clone()).collect())
                .unwrap();
            Ok(rows.map(|doc| doc.synthetic_ce).collect())
        })
    }
}

#[derive(Default)]
struct Capture {
    evidence: OnceLock<String>,
    inline: OnceLock<bool>,
}

impl GenerationProvider for Capture {
    fn kind(&self) -> ProviderKind {
        ProviderKind::Gemini
    }

    fn generate(&self, input: GenerationInput, _: ProviderTemplate) -> ProviderFuture<'_> {
        Box::pin(async move {
            let inline = input
                .text_prompt()
                .iter()
                .any(|m| m.text.contains("N|subject|predicate|object"));
            self.inline.set(inline).unwrap();
            self.evidence
                .set(input.prepared_knowledge.unwrap_or_default())
                .unwrap();
            Ok(StructuredResponse::spoken("OK"))
        })
    }
}

fn config(
    profile: &Profile,
    models: Arc<SyntheticModels>,
    capture: Arc<Capture>,
) -> ApplicationConfig {
    let template = GeminiTemplate::new(
        "http://127.0.0.1/",
        "fixture",
        "unused",
        GenerationSettings::new(0.0, 128, Duration::from_secs(5)).unwrap(),
    )
    .unwrap();
    let size = NonZeroUsize::new(8).unwrap();
    let mut cfg = ApplicationConfig::minimal(
        GenerationPreset::new(ProviderTemplate::Gemini(template)),
        ResponseGenerator::new([capture as Arc<dyn GenerationProvider>]).unwrap(),
        RuntimeLimits {
            request_queue: size,
            discovery_buffer: size,
            character_commands: size,
            presenter_updates: size,
            retained_finished: size,
        },
        "127.0.0.1:0".parse().unwrap(),
    );
    if profile.vector {
        let mut retrieval = SemanticMemoryRetriever::new(models.clone(), 32).unwrap();
        if let Some(ce) = &profile.rerank {
            retrieval = retrieval
                .with_reranker(
                    models.clone(),
                    RerankPolicy {
                        limit: ce.top_k,
                        alpha: ce.alpha,
                    },
                )
                .unwrap();
        }
        let mode = match profile.combine_mode {
            FusionMode::TwoStage if models.corpus.two_stage_fallback_union => {
                FusionMode::TwoStageOrUnion
            }
            FusionMode::TwoStage => FusionMode::TwoStage,
            FusionMode::Union => FusionMode::Union,
            other => panic!("unexpected profile mode: {other:?}"),
        };
        cfg.knowledge = KnowledgeRetrieval::semantic_fusion(Arc::new(retrieval), mode).unwrap();
    }
    cfg
}

fn publish(owner: CharacterId, text: &str) -> Uuid {
    ChatApi::publish_message(owner, UserInput::new(text.into()).unwrap())
        .unwrap()
        .0
}

async fn seed(corpus: &Corpus) -> BTreeMap<Uuid, &Document> {
    let other = CharacterApi::get(OTHER).unwrap();
    other
        .edit_memories(
            other.memories().await.unwrap(),
            vec![MemoryCommand::Add {
                priority: MemoryPriority::Critical,
                content: corpus.foreign_memory.clone(),
            }],
        )
        .await
        .unwrap();
    publish(OTHER, &corpus.foreign_history);

    let mut index = BTreeMap::new();
    let mut commands = Vec::new();
    for doc in &corpus.documents {
        let id = match doc.source {
            Source::Memory => {
                let mut record =
                    MemoryRecord::fact(MemoryId::new(), MemoryPriority::Normal, doc.text.as_str());
                record.kind = MemoryKind::RagOnly;
                let id = record.id.0;
                commands.push(MemoryCommand::ImportRecord { record });
                id
            }
            Source::History => publish(OWNER, &doc.text),
        };
        assert!(index.insert(id, doc).is_none());
    }
    for [subject, predicate, object] in [&corpus.graph_hit, &corpus.graph_miss] {
        commands.push(MemoryCommand::LinkEntities(MemoryRelation {
            subject: subject.clone(),
            predicate: predicate.clone(),
            object: object.clone(),
        }));
    }
    let owner = CharacterApi::get(OWNER).unwrap();
    owner
        .edit_memories(owner.memories().await.unwrap(), commands)
        .await
        .unwrap();
    index
}

async fn search(query: &str) -> HistorySelection {
    let target = ChatApi::publish_message(OWNER, UserInput::new(query.into()).unwrap()).unwrap();
    let scope = DiagnosticScope::owner(OWNER, RequestSource::Presenter);
    let diagnostics = ChatApi::diagnostics_for(scope).unwrap();
    let request =
        ChatApi::reply(ReplyRequest::new(OWNER, target, RequestSource::Presenter)).unwrap();
    let done = timeout(Duration::from_secs(10), request.wait())
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(
            done.state,
            RequestState::Finished(RequestOutcome::Success(_))
        ),
        "{done:?}"
    );
    let context = diagnostics
        .request(request.id())
        .unwrap()
        .trace
        .view()
        .context
        .unwrap();
    assert_eq!(context.history_route, Some(HistoryRoute::Joint));
    context.history_selection.unwrap()
}

fn rank(value: Option<usize>) -> String {
    value.map_or_else(|| "-".into(), |n| n.to_string())
}

fn compare_python(profile: &Profile, corpus: &Corpus, included: &[&str], graph: bool) {
    let Some(python) = &profile.python_top else {
        println!("Python top: unmeasured");
        return;
    };
    assert!(python.len() <= usize::from(corpus.max_results));
    assert_eq!(python.iter().collect::<BTreeSet<_>>().len(), python.len());
    assert!(
        python
            .iter()
            .all(|id| id == "G1" || corpus.documents.iter().any(|d| d.id == *id))
    );
    println!("| ID | Python | Rust | Rust - Python |");
    println!("|---|---:|---:|---:|");
    let mut shared = 0;
    for doc in &corpus.documents {
        let py = python.iter().position(|id| id == &doc.id).map(|i| i + 1);
        let rs = included
            .iter()
            .position(|id| *id == doc.id.as_str())
            .map(|i| i + 1);
        let delta = match (rs, py) {
            (Some(r), Some(p)) => {
                shared += 1;
                (r as isize - p as isize).to_string()
            }
            _ => "-".into(),
        };
        println!("| {} | {} | {} | {delta} |", doc.id, rank(py), rank(rs));
    }
    let py_graph = python.iter().position(|id| id == "G1").map(|i| i + 1);
    println!(
        "Shared documents: {shared}, G1 Python rank: {}, Rust graph present: {graph}",
        rank(py_graph)
    );
}

fn check(
    profile: &Profile,
    corpus: &Corpus,
    index: &BTreeMap<Uuid, &Document>,
    trace: &HistorySelection,
    evidence: &str,
) {
    assert_eq!(trace.archived, 3);
    assert_eq!(trace.active_limit, 1);
    assert_eq!(trace.limit, usize::from(corpus.max_results));
    assert_eq!(trace.native_vectors, profile.vector);
    assert_eq!(
        trace.reranked,
        if profile.rerank.is_some() {
            corpus.documents.len()
        } else {
            0
        }
    );
    assert_eq!(trace.candidates.len(), profile.expected_initial.len());
    let mut included = Vec::new();
    let mut initial = vec![""; trace.candidates.len()];
    let edge = corpus.graph_hit.join(" -> ");
    let graph = evidence.contains(edge.as_str());
    assert_eq!(
        evidence
            .lines()
            .filter(|line| line.contains(" -> "))
            .count(),
        usize::from(profile.graph)
    );
    assert_eq!(graph, profile.graph, "{evidence}");
    assert!(!evidence.contains(&corpus.graph_miss[2]));
    assert!(!evidence.contains(&corpus.foreign_memory));
    assert!(!evidence.contains(&corpus.foreign_history));

    println!(
        "\n{} (synthetic vectors and CE), G1={graph}, CE pool={}",
        profile.name, trace.reranked
    );
    println!("| ID | Keyword | FTS | Vector | Initial | Score | Final | Score | Decision |");
    println!("|---|---:|---:|---:|---:|---:|---:|---:|---|");
    for (pos, row) in trace.candidates.iter().enumerate() {
        let doc = *index.get(&row.id).expect("foreign or active candidate");
        assert_eq!(row.history, doc.source == Source::History);
        assert_eq!(
            (row.keyword, row.fts, row.vector),
            (doc.keyword, doc.fts, profile.vector.then_some(doc.vector)),
            "{}",
            doc.id
        );
        initial[row.initial_rank - 1] = doc.id.as_str();
        let expected = match profile.combine_mode {
            FusionMode::Union => [row.keyword, row.fts, row.vector]
                .into_iter()
                .flatten()
                .map(|n| 1.0 / n as f64)
                .sum::<f64>(),
            FusionMode::TwoStage => 1.0 / doc.vector as f64,
            mode => panic!("unexpected fusion {mode:?}"),
        };
        assert!((row.initial_score - expected).abs() < 1e-9, "{row:?}");
        let final_score = if profile.rerank.is_some() {
            doc.expected_after_ce
        } else {
            expected
        };
        assert!((row.final_score - final_score).abs() < 1e-9, "{row:?}");
        let decision = if pos < trace.limit {
            included.push(doc.id.as_str());
            Decision::Included
        } else {
            Decision::Limit
        };
        assert_eq!(row.decision, decision);
        println!(
            "| {} | {} | {} | {} | {} | {:.6} | {} | {:.6} | {:?} |",
            doc.id,
            rank(row.keyword),
            rank(row.fts),
            rank(row.vector),
            row.initial_rank,
            row.initial_score,
            pos + 1,
            row.final_score,
            row.decision
        );
    }
    assert_eq!(initial, profile.expected_initial);
    assert_eq!(included, profile.expected_final);
    for (id, doc) in index {
        let selected = included.contains(&doc.id.as_str());
        assert_eq!(evidence.contains(&id.to_string()), selected, "{}", doc.id);
        assert_eq!(evidence.contains(&doc.text), selected, "{}", doc.id);
    }
    compare_python(profile, corpus, &included, graph);
}

#[tokio::test]
async fn compare_four_python_presets_on_joint_retrieval() {
    let corpus = Arc::new(
        serde_json::from_str::<Corpus>(include_str!("fixtures/rag_profile_corpus/corpus.json"))
            .unwrap(),
    );
    assert_eq!(corpus.max_results, 5);
    assert!(corpus.two_stage_fallback_union);
    assert_eq!(
        corpus.profiles.each_ref().map(|p| p.name.as_str()),
        [
            "Keyword+FTS only",
            "Keyword+FTS+Inline Graph",
            "Vector+FTS (Qwen3 0.6B)",
            "Vector+FTS+Reranker (Qwen3)",
        ]
    );
    for (i, profile) in corpus.profiles.iter().enumerate() {
        assert!(profile.keyword && profile.fts && !profile.rrf);
        assert_eq!(
            profile.combine_mode,
            if i == 3 {
                FusionMode::TwoStage
            } else {
                FusionMode::Union
            }
        );
        assert_eq!(
            (profile.graph, profile.inline, profile.vector),
            (i == 1, i == 1, i >= 2)
        );
        assert_eq!(
            profile.rerank.as_ref().map(|ce| (ce.top_k, ce.alpha)),
            (i == 3).then_some((75, 0.68))
        );
        let models = Arc::new(SyntheticModels {
            space: EmbeddingSpace::new("synthetic", "profile-corpus", "v1", 2).unwrap(),
            corpus: corpus.clone(),
            ce_input: OnceLock::new(),
        });
        let capture = Arc::new(Capture::default());
        let app = ApplicationLifecycle::start(config(profile, models.clone(), capture.clone()))
            .await
            .unwrap();
        let mode =
            HistoryGenerationMode::from_sources(profile.keyword, profile.fts, profile.vector);
        SettingsApi::edit::<HistoryGenerationSettings>(|s| {
            s.mode = mode;
            s.active_messages = 1;
            s.query_tail = Some(HistoryQueryTail {
                messages: 0,
                ..Default::default()
            });
            s.continuity.enabled = false;
            s.max_results = corpus.max_results;
            s.search_memory = true;
            s.search_history = true;
            s.use_relations = profile.graph;
            s.inline_graph = profile.inline;
            s.use_rrf = profile.rrf;
            s.use_reranker = profile.rerank.is_some();
            s.method_weights = Default::default();
        })
        .unwrap();
        let index = seed(&corpus).await;
        let trace = search(&corpus.query).await;
        app.shutdown().await.unwrap();

        assert_eq!(trace.mode, mode);
        assert_eq!(capture.inline.get(), Some(&profile.inline));
        assert_eq!(
            models.ce_input.get(),
            profile.rerank.as_ref().map(|_| &profile.expected_initial)
        );
        check(
            profile,
            &corpus,
            &index,
            &trace,
            capture.evidence.get().unwrap(),
        );
    }
}
