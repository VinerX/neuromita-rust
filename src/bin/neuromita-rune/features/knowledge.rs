use neuromita::{
    ai_runtime::AiService,
    settings::{HistoryGenerationMode, HistoryGenerationSettings},
};

#[derive(Default)]
pub struct KnowledgeFeature {
    last_mode: Option<HistoryGenerationMode>,
}

impl KnowledgeFeature {
    pub fn observe(&mut self, mode: HistoryGenerationMode) {
        if mode != HistoryGenerationMode::Off {
            self.last_mode = Some(mode);
        }
    }
    pub fn restore(&self) -> HistoryGenerationMode {
        self.last_mode.unwrap_or(HistoryGenerationMode::Keyword)
    }
    pub fn interrupt(&mut self) {
        self.last_mode = None;
    }
    pub fn joint_search(mode: HistoryGenerationMode, has_embedding: bool) -> bool {
        match mode {
            HistoryGenerationMode::Off => false,
            HistoryGenerationMode::KeywordFts => true,
            HistoryGenerationMode::Keyword | HistoryGenerationMode::Fts => !has_embedding,
            HistoryGenerationMode::Vector
            | HistoryGenerationMode::Fusion
            | HistoryGenerationMode::VectorFts
            | HistoryGenerationMode::VectorKeywordFts => has_embedding,
        }
    }
    pub fn mode_available(
        mode: HistoryGenerationMode,
        current: HistoryGenerationMode,
        has_embedding: bool,
    ) -> bool {
        !mode.vector() || has_embedding || mode == current
    }
    pub fn change_mode(
        current: HistoryGenerationSettings,
        mode: HistoryGenerationMode,
        has_embedding: bool,
    ) -> Option<HistoryGenerationSettings> {
        if !Self::mode_available(mode, current.mode, has_embedding) || current.mode == mode {
            return None;
        }
        Some(HistoryGenerationSettings { mode, ..current })
    }
    pub fn service_available(service: AiService, has_embedding: bool) -> bool {
        service == AiService::Embedding || (service == AiService::Reranker && has_embedding)
    }
}
