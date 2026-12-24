//! Retrieval configuration and provider error contracts. No index or runtime owner.
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EmbeddingSpace {
    pub backend: String,
    pub model: String,
    pub protocol: String,
    pub dimensions: usize,
}

impl EmbeddingSpace {
    pub fn new(
        backend: &str,
        model: &str,
        protocol: &str,
        dimensions: usize,
    ) -> Result<Self, EmbeddingError> {
        if [backend, model, protocol]
            .iter()
            .any(|s| s.trim().is_empty())
            || !(1..=3072).contains(&dimensions)
        {
            return Err(EmbeddingError::Configuration(
                "invalid embedding space".into(),
            ));
        }
        Ok(Self {
            backend: backend.into(),
            model: model.into(),
            protocol: protocol.into(),
            dimensions,
        })
    }
}

#[derive(Debug, Clone, Error, PartialEq, Eq)]
pub enum EmbeddingError {
    #[error("invalid embedding configuration: {0}")]
    Configuration(String),
    #[error("embedding transport failure: {0}")]
    Transport(String),
    #[error("embedding provider HTTP {0}")]
    Http(u16),
    #[error("invalid embedding result: {0}")]
    Response(String),
    #[error("embedding model space mismatch: expected {expected:?}, received {actual:?}")]
    ModelSpaceMismatch {
        expected: Box<EmbeddingSpace>,
        actual: Box<EmbeddingSpace>,
    },
    #[error("semantic retrieval context has been superseded")]
    StaleKnowledge,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RankWeights {
    pub keyword: u16,
    pub fts: u16,
    pub vector: u16,
}

impl Default for RankWeights {
    fn default() -> Self {
        Self {
            keyword: 100,
            fts: 100,
            vector: 100,
        }
    }
}

impl RankWeights {
    pub fn valid(self) -> bool {
        [self.keyword, self.fts, self.vector]
            .into_iter()
            .all(|n| (1..=200).contains(&n))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FusionMode {
    Union,
    VectorOnly,
    Intersect {
        min_methods: usize,
        require_vector: bool,
    },
    TwoStage,
    TwoStageOrUnion,
    Rrf {
        k: usize,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RerankPolicy {
    pub alpha: f64,
    pub limit: usize,
}

impl RerankPolicy {
    /// Maximum candidate prefix before the final result cutoff.
    pub const MAX_CANDIDATES: usize = 75;
    /// The scoring worker accepts at most this many pairs per request.
    pub const MAX_BATCH: usize = 32;

    pub fn validate(self) -> Result<Self, EmbeddingError> {
        if !self.alpha.is_finite() || !(0.0..=1.0).contains(&self.alpha) {
            return Err(EmbeddingError::Configuration(
                "reranking alpha must be in [0,1]".into(),
            ));
        }
        if !(1..=Self::MAX_CANDIDATES).contains(&self.limit) {
            return Err(EmbeddingError::Configuration(format!(
                "reranking limit must be within 1..={}",
                Self::MAX_CANDIDATES
            )));
        }
        Ok(self)
    }
}
