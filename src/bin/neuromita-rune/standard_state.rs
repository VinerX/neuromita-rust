//! Drafts and operation states for the smaller native settings pages.
use super::{
    components::scoped_combobox::ScopedComboboxState,
    settings_state::Edit,
    state::{Connection, State},
};
use neuromita::reminders::TimeZoneId;
use neuromita::{
    ai_runtime::AiService,
    retrieval_contract::FusionMode,
    settings::{HistoryContinuity, HistoryQueryRole, HistoryQueryTail, NativeKnowledgeSelection},
};
use neuromita::{
    presentation::StandardSettingsEdit as Section,
    settings::{AppSettings, HistoryGenerationMode, McpSettings},
};
use rune::TextEdit;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(super) enum Number {
    ChatFont,
    BubbleWidth,
    ToolDepth,
    Dedup,
    Capacity,
    PromptFacts,
    PromptChars,
    RagKeywordWeight,
    RagFtsWeight,
    RagVectorWeight,
    Results,
    Content,
    Window,
    DialogueRounds,
    DialogueChainTurns,
    DialogueContinuations,
    GameMasterRepeat,
    HistoryImageKeepRecent,
    QualityStart,
    QualityInitial,
    QualityMinimum,
    QualityStep,
    HistoryGapMinutes,
    RetryAttempts,
    RetryDelay,
    RetryMaximum,
    ScreenQuality,
    ScreenWidth,
    ScreenHeight,
    WebcamQuality,
    WebcamWidth,
    WebcamHeight,
    GameCameraFrames,
    GameCameraInterval,
    GameCameraBuffer,
    GameCameraQuality,
    RagTopicTurns,
    RagTopicRecords,
    RagTopicDecay,
    RagTailMessages,
    RagTailChars,
    RagCache,
    RagRrfK,
    RagMinMethods,
    RagRerankWeight,
    RagRerankLimit,
}

enum NumericChange {
    Standard(Section),
    Knowledge(NativeKnowledgeSelection),
}

impl Number {
    const ALL: [Self; 46] = [
        Self::ChatFont,
        Self::BubbleWidth,
        Self::ToolDepth,
        Self::Dedup,
        Self::Capacity,
        Self::PromptFacts,
        Self::PromptChars,
        Self::RagKeywordWeight,
        Self::RagFtsWeight,
        Self::RagVectorWeight,
        Self::Results,
        Self::Content,
        Self::Window,
        Self::DialogueRounds,
        Self::DialogueChainTurns,
        Self::DialogueContinuations,
        Self::GameMasterRepeat,
        Self::HistoryImageKeepRecent,
        Self::QualityStart,
        Self::QualityInitial,
        Self::QualityMinimum,
        Self::QualityStep,
        Self::HistoryGapMinutes,
        Self::RetryAttempts,
        Self::RetryDelay,
        Self::RetryMaximum,
        Self::ScreenQuality,
        Self::ScreenWidth,
        Self::ScreenHeight,
        Self::WebcamQuality,
        Self::WebcamWidth,
        Self::WebcamHeight,
        Self::GameCameraFrames,
        Self::GameCameraInterval,
        Self::GameCameraBuffer,
        Self::GameCameraQuality,
        Self::RagTopicTurns,
        Self::RagTopicRecords,
        Self::RagTopicDecay,
        Self::RagTailMessages,
        Self::RagTailChars,
        Self::RagCache,
        Self::RagRrfK,
        Self::RagMinMethods,
        Self::RagRerankWeight,
        Self::RagRerankLimit,
    ];
    pub fn key(self) -> &'static str {
        match self {
            Self::ChatFont => "chat-font",
            Self::BubbleWidth => "chat-bubble-width",
            Self::ToolDepth => "tool-depth",
            Self::Dedup => "dedup-threshold",
            Self::Capacity => "memory-capacity",
            Self::PromptFacts => "memory-prompt-limit",
            Self::PromptChars => "memory-prompt-chars",
            Self::RagKeywordWeight => "rag-weight-keyword",
            Self::RagFtsWeight => "rag-weight-fts",
            Self::RagVectorWeight => "rag-weight-vector",
            Self::Results => "rag-results",
            Self::Content => "rag-chars",
            Self::Window => "rag-window",
            Self::DialogueRounds => "dialogue-rounds",
            Self::DialogueChainTurns => "dialogue-chain-turns",
            Self::GameMasterRepeat => "game-master-repeat",
            Self::QualityStart => "image-quality-start",
            Self::QualityInitial => "image-quality-initial",
            Self::QualityMinimum => "image-quality-minimum",
            Self::QualityStep => "image-quality-step",
            Self::HistoryGapMinutes => "history-gap-minutes",
            Self::RetryAttempts => "retry-attempts",
            Self::RetryDelay => "retry-delay",
            Self::RetryMaximum => "retry-maximum",
            Self::HistoryImageKeepRecent => "history-image-keep-recent",
            Self::DialogueContinuations => "dialogue-continuations",
            Self::ScreenQuality => "screen-quality",
            Self::ScreenWidth => "screen-width",
            Self::ScreenHeight => "screen-height",
            Self::WebcamQuality => "webcam-quality",
            Self::WebcamWidth => "webcam-width",
            Self::WebcamHeight => "webcam-height",
            Self::GameCameraFrames => "game-camera-frames",
            Self::GameCameraInterval => "game-camera-interval",
            Self::GameCameraBuffer => "game-camera-buffer",
            Self::GameCameraQuality => "game-camera-quality",
            Self::RagTopicTurns => "rag-topic-turns",
            Self::RagTopicRecords => "rag-topic-records",
            Self::RagTopicDecay => "rag-topic-decay",
            Self::RagTailMessages => "rag-tail-messages",
            Self::RagTailChars => "rag-tail-chars",
            Self::RagCache => "rag-cache",
            Self::RagRrfK => "rag-rrf-k",
            Self::RagMinMethods => "rag-min-methods",
            Self::RagRerankWeight => "rag-reranker-weight",
            Self::RagRerankLimit => "rag-reranker-limit",
        }
    }
    pub fn surface(self) -> StandardSurface {
        match self {
            Self::ChatFont | Self::BubbleWidth => StandardSurface::Chat,
            Self::ToolDepth => StandardSurface::Request,
            Self::Dedup | Self::Capacity | Self::PromptFacts | Self::PromptChars => {
                StandardSurface::Memory
            }
            Self::RagKeywordWeight
            | Self::RagFtsWeight
            | Self::RagVectorWeight
            | Self::Results
            | Self::Content
            | Self::Window
            | Self::RagTopicTurns
            | Self::RagTopicRecords
            | Self::RagTopicDecay
            | Self::RagTailMessages
            | Self::RagTailChars
            | Self::RagCache
            | Self::RagRrfK
            | Self::RagMinMethods
            | Self::RagRerankWeight
            | Self::RagRerankLimit => StandardSurface::Rag,
            Self::DialogueRounds
            | Self::DialogueChainTurns
            | Self::DialogueContinuations
            | Self::GameMasterRepeat => StandardSurface::Dialogue,
            Self::HistoryImageKeepRecent
            | Self::QualityStart
            | Self::QualityInitial
            | Self::QualityMinimum
            | Self::QualityStep => StandardSurface::VisionHistory,
            Self::HistoryGapMinutes => StandardSurface::HistoryTiming,
            Self::RetryAttempts | Self::RetryDelay | Self::RetryMaximum => {
                StandardSurface::GenerationRetries
            }
            Self::ScreenQuality
            | Self::ScreenWidth
            | Self::ScreenHeight
            | Self::WebcamQuality
            | Self::WebcamWidth
            | Self::WebcamHeight
            | Self::GameCameraFrames
            | Self::GameCameraInterval
            | Self::GameCameraBuffer
            | Self::GameCameraQuality => StandardSurface::ImageOptions,
        }
    }
    pub(super) fn bounds(self) -> (u32, u32, u32) {
        match self {
            Self::RetryAttempts => (0, 5, 1),
            Self::QualityInitial | Self::QualityMinimum => (0, 100, 1),
            Self::QualityStep => (1, 100, 1),
            Self::QualityStart
            | Self::HistoryGapMinutes
            | Self::RetryDelay
            | Self::RetryMaximum => (0, u32::MAX, 1),
            Self::ChatFont => (6, 96, 1),
            Self::BubbleWidth => (0, 8192, 50),
            Self::ToolDepth => (1, 5, 1),
            Self::Dedup => (500, 1000, 10),
            Self::Capacity => {
                let range = neuromita::settings::MemorySettings::CAPACITY_RANGE;
                ((*range.start()).into(), (*range.end()).into(), 1)
            }
            Self::PromptChars => {
                use neuromita::settings::MemorySettings;
                (
                    MemorySettings::SHORTLIST_CHARS,
                    MemorySettings::MAX_PROMPT_CHARS,
                    1000,
                )
            }
            Self::PromptFacts => {
                use neuromita::settings::MemorySettings;
                (
                    MemorySettings::SHORTLIST.into(),
                    MemorySettings::MAX_PROMPT_FACTS.into(),
                    1,
                )
            }
            Self::DialogueRounds
            | Self::DialogueChainTurns
            | Self::DialogueContinuations
            | Self::GameMasterRepeat
            | Self::HistoryImageKeepRecent => {
                use neuromita::settings::DialogueSettings;
                let range = match self {
                    Self::DialogueRounds => DialogueSettings::ROUNDS,
                    Self::DialogueChainTurns => DialogueSettings::CHAIN_TURNS,
                    Self::GameMasterRepeat => DialogueSettings::GAME_MASTER_REPEAT,
                    Self::HistoryImageKeepRecent => DialogueSettings::HISTORY_IMAGE_KEEP_RECENT,
                    Self::DialogueContinuations => DialogueSettings::CONTINUATIONS,
                    _ => unreachable!(),
                };
                ((*range.start()).into(), (*range.end()).into(), 1)
            }
            Self::RagKeywordWeight => (1, 200, 5),
            Self::RagFtsWeight => (1, 200, 5),
            Self::RagVectorWeight => (1, 200, 5),
            Self::Results => (
                1,
                neuromita::settings::HistoryGenerationSettings::MAX_RESULTS.into(),
                1,
            ),
            Self::Content => (64, 1200, 16),
            Self::Window => (1, 64, 1),
            Self::ScreenQuality | Self::WebcamQuality | Self::GameCameraQuality => (1, 100, 5),
            Self::ScreenWidth | Self::ScreenHeight | Self::WebcamWidth | Self::WebcamHeight => {
                (2, 4096, 16)
            }
            Self::GameCameraFrames => (
                1,
                neuromita::settings::GameCameraSettings::MAX_FRAMES.into(),
                1,
            ),
            Self::GameCameraBuffer => (
                1,
                neuromita::settings::GameCameraSettings::MAX_BUFFER_FRAMES.into(),
                1,
            ),
            Self::GameCameraInterval => {
                let range = neuromita::settings::GameCameraSettings::INTERVAL_MS;
                (*range.start(), *range.end(), 500)
            }
            Self::RagTopicTurns => (1, HistoryContinuity::MAX_TURNS.into(), 1),
            Self::RagTopicRecords => (1, HistoryContinuity::MAX_RECORDS.into(), 1),
            Self::RagTopicDecay => (
                HistoryContinuity::MIN_DECAY.into(),
                HistoryContinuity::MAX_DECAY.into(),
                5,
            ),
            Self::RagTailMessages => (0, HistoryQueryTail::MAX_MESSAGES.into(), 1),
            Self::RagTailChars => (1, HistoryQueryTail::MAX_CHARS_PER_MESSAGE.into(), 50),
            Self::RagCache => (1, 32768, 128),
            Self::RagRrfK => (1, u32::MAX, 1),
            Self::RagMinMethods => (1, 4, 1),
            Self::RagRerankWeight => (0, 1000, 50),
            Self::RagRerankLimit => (
                1,
                neuromita::retrieval_contract::RerankPolicy::MAX_CANDIDATES as u32,
                1,
            ),
        }
    }
    pub(super) fn value(self, v: &AppSettings) -> u32 {
        match self {
            Self::ChatFont => v.interface.font_size.into(),
            Self::BubbleWidth => v.interface.chat_presentation.max_bubble_width.into(),
            Self::ToolDepth => v.tools.max_depth.into(),
            Self::DialogueRounds => v.dialogue.minimum_rounds.into(),
            Self::DialogueChainTurns => v.dialogue.maximum_chain_turns.into(),
            Self::GameMasterRepeat => v.dialogue.game_master_repeat.into(),
            Self::QualityStart => v.dialogue.image_quality.start,
            Self::QualityInitial => v.dialogue.image_quality.initial.into(),
            Self::QualityMinimum => v.dialogue.image_quality.minimum.into(),
            Self::QualityStep => v.dialogue.image_quality.step.into(),
            Self::HistoryGapMinutes => v.dialogue.timing.minimum_minutes,
            Self::RetryAttempts => u32::from(v.dialogue.retries.attempts),
            Self::RetryDelay => v.dialogue.retries.delay_ms,
            Self::RetryMaximum => v.dialogue.retries.max_delay_ms,
            Self::HistoryImageKeepRecent => v.dialogue.history_image_keep_recent.into(),
            Self::DialogueContinuations => v.dialogue.maximum_continuations.into(),
            Self::Dedup => v.memory.threshold_per_mille.into(),
            Self::Capacity => v.memory.active_capacity.into(),
            Self::PromptFacts => v.memory.prompt_fact_limit.into(),
            Self::PromptChars => v.memory.prompt_char_limit,
            Self::RagKeywordWeight => v.history_generation.method_weights.keyword.into(),
            Self::RagFtsWeight => v.history_generation.method_weights.fts.into(),
            Self::RagVectorWeight => v.history_generation.method_weights.vector.into(),
            Self::Results => v.history_generation.max_results.into(),
            Self::Content => v.history_generation.max_content_chars.into(),
            Self::Window => v.history_generation.active_messages.into(),
            Self::RagTopicTurns => v.history_generation.continuity.turns.into(),
            Self::RagTopicRecords => v.history_generation.continuity.max_records.into(),
            Self::RagTopicDecay => v.history_generation.continuity.decay_percent.into(),
            Self::RagTailMessages => v
                .history_generation
                .query_tail
                .unwrap_or_default()
                .messages
                .into(),
            Self::RagTailChars => v
                .history_generation
                .query_tail
                .unwrap_or_default()
                .max_chars_per_message
                .into(),
            Self::ScreenQuality => v.capture.jpeg_quality.into(),
            Self::ScreenWidth => v.capture.screen_size.width.into(),
            Self::ScreenHeight => v.capture.screen_size.height.into(),
            Self::WebcamQuality => v.capture.camera.jpeg_quality.into(),
            Self::WebcamWidth => v.capture.camera.size.width.into(),
            Self::WebcamHeight => v.capture.camera.size.height.into(),
            Self::GameCameraFrames => v.capture.game_camera.frames_to_send.into(),
            Self::GameCameraInterval => v.capture.game_camera.interval_ms,
            Self::GameCameraBuffer => v.capture.game_camera.max_frames.into(),
            Self::GameCameraQuality => v.capture.game_camera.jpeg_quality.into(),
            _ => self
                .knowledge_value(v.native_knowledge.0.as_ref())
                .unwrap_or_default(),
        }
    }
    fn is_knowledge(self) -> bool {
        matches!(
            self,
            Self::RagCache
                | Self::RagRrfK
                | Self::RagMinMethods
                | Self::RagRerankWeight
                | Self::RagRerankLimit
        )
    }
    fn knowledge_value(self, settings: Option<&NativeKnowledgeSelection>) -> Option<u32> {
        let settings = settings?;
        match self {
            Self::RagCache => u32::try_from(settings.cache_entries).ok(),
            Self::RagRrfK => match settings.fusion {
                FusionMode::Rrf { k } => Some(u32::try_from(k).unwrap_or(u32::MAX)),
                _ => None,
            },
            Self::RagMinMethods => match settings.fusion {
                FusionMode::Intersect { min_methods, .. } => u32::try_from(min_methods).ok(),
                _ => None,
            },
            Self::RagRerankWeight => settings
                .reranker
                .as_ref()
                .map(|rank| u32::from(rank.weight_per_mille)),
            Self::RagRerankLimit => settings
                .reranker
                .as_ref()
                .and_then(|rank| u32::try_from(rank.limit).ok()),
            _ => None,
        }
    }
    fn knowledge_edit(
        self,
        mut settings: NativeKnowledgeSelection,
        n: u32,
    ) -> Option<NativeKnowledgeSelection> {
        self.knowledge_value(Some(&settings))?;
        match self {
            Self::RagCache => settings.cache_entries = n as usize,
            Self::RagRrfK => settings.fusion = FusionMode::Rrf { k: n as usize },
            Self::RagMinMethods => {
                let FusionMode::Intersect { require_vector, .. } = settings.fusion else {
                    return None;
                };
                settings.fusion = FusionMode::Intersect {
                    min_methods: n as usize,
                    require_vector,
                };
            }
            Self::RagRerankWeight => settings.reranker.as_mut()?.weight_per_mille = n as u16,
            Self::RagRerankLimit => settings.reranker.as_mut()?.limit = n as usize,
            _ => return None,
        }
        Some(settings)
    }
    fn display(self, n: u32) -> String {
        if matches!(self, Self::Dedup | Self::RagRerankWeight) {
            format!("{}.{:03}", n / 1000, n % 1000)
        } else {
            n.to_string()
        }
    }
    fn parse(self, text: &str) -> Option<u32> {
        let t = text.trim();
        if !matches!(self, Self::Dedup | Self::RagRerankWeight) {
            return t.parse().ok();
        }
        let (whole, frac) = t.split_once('.').unwrap_or((t, ""));
        if whole.is_empty()
            || !whole.bytes().all(|b| b.is_ascii_digit())
            || frac.len() > 3
            || !frac.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        super::numeric_policy::parse_decimal(t, 3, false, false)
    }
    fn uses_dialogue_draft(self) -> bool {
        matches!(
            self.surface(),
            StandardSurface::Dialogue
                | StandardSurface::VisionHistory
                | StandardSurface::HistoryTiming
                | StandardSurface::GenerationRetries
        )
    }

    pub(super) fn has_dialogue_draft(self, text: &str, values: &AppSettings) -> bool {
        self.uses_dialogue_draft() && self.parse(text) != Some(self.value(values))
    }

    fn input_value(self, text: &str, observed: u32, step: i32) -> Option<u32> {
        let (min, max, increment) = self.bounds();
        let base = if step == 0 || self.uses_dialogue_draft() {
            self.parse(text).filter(|n| (min..=max).contains(n))?
        } else {
            observed
        };
        let next = i64::from(base) + i64::from(step) * i64::from(increment);
        Some(next.clamp(i64::from(min), i64::from(max)) as u32)
    }

    fn edit(self, v: &AppSettings, n: u32) -> Option<NumericChange> {
        if self.is_knowledge() {
            return self
                .knowledge_edit(v.native_knowledge.0.clone()?, n)
                .map(NumericChange::Knowledge);
        }
        Some(NumericChange::Standard(match self {
            Self::ChatFont => Section::InterfaceFontSize(n as u16),
            Self::BubbleWidth => {
                let mut p = v.interface.chat_presentation;
                p.max_bubble_width = n as u16;
                Section::ChatPresentation(p)
            }
            Self::ToolDepth => {
                let mut p = v.tools.clone();
                p.max_depth = n as u8;
                Section::Tools(p)
            }
            Self::DialogueRounds
            | Self::DialogueChainTurns
            | Self::DialogueContinuations
            | Self::GameMasterRepeat
            | Self::HistoryImageKeepRecent
            | Self::QualityStart
            | Self::QualityInitial
            | Self::QualityMinimum
            | Self::QualityStep
            | Self::HistoryGapMinutes
            | Self::RetryAttempts
            | Self::RetryDelay
            | Self::RetryMaximum => {
                let mut next = v.dialogue;
                match self {
                    Self::DialogueRounds => next.minimum_rounds = n as u8,
                    Self::DialogueChainTurns => next.maximum_chain_turns = n as u8,
                    Self::GameMasterRepeat => next.game_master_repeat = n as u8,
                    Self::QualityStart => next.image_quality.start = n,
                    Self::QualityInitial => next.image_quality.initial = n as u8,
                    Self::QualityMinimum => next.image_quality.minimum = n as u8,
                    Self::QualityStep => next.image_quality.step = n as u8,
                    Self::HistoryGapMinutes => next.timing.minimum_minutes = n,
                    Self::RetryAttempts => next.retries.attempts = n as u8,
                    Self::RetryDelay => next.retries.delay_ms = n,
                    Self::RetryMaximum => next.retries.max_delay_ms = n,
                    Self::HistoryImageKeepRecent => next.history_image_keep_recent = n as u8,
                    Self::DialogueContinuations => next.maximum_continuations = n as u8,
                    _ => unreachable!(),
                }
                Section::Dialogue(next)
            }
            Self::Capacity => {
                let mut next = v.memory;
                next.active_capacity = n as u16;
                Section::Memory(next)
            }
            Self::PromptChars => {
                let mut next = v.memory;
                next.prompt_char_limit = n;
                Section::Memory(next)
            }
            Self::PromptFacts => {
                let mut next = v.memory;
                next.prompt_fact_limit = n as u16;
                Section::Memory(next)
            }
            Self::Dedup => {
                let mut p = v.memory;
                p.threshold_per_mille = n as u16;
                Section::Memory(p)
            }
            Self::RagKeywordWeight
            | Self::RagFtsWeight
            | Self::RagVectorWeight
            | Self::Results
            | Self::Content
            | Self::Window
            | Self::RagTopicTurns
            | Self::RagTopicRecords
            | Self::RagTopicDecay
            | Self::RagTailMessages
            | Self::RagTailChars => {
                let mut next = v.history_generation;
                match self {
                    Self::RagKeywordWeight => next.method_weights.keyword = n as u16,
                    Self::RagFtsWeight => next.method_weights.fts = n as u16,
                    Self::RagVectorWeight => next.method_weights.vector = n as u16,
                    Self::Results => next.max_results = n as u8,
                    Self::Content => next.max_content_chars = n as u16,
                    Self::Window => next.active_messages = n as u8,
                    Self::RagTopicTurns => next.continuity.turns = n as u8,
                    Self::RagTopicRecords => next.continuity.max_records = n as u8,
                    Self::RagTopicDecay => next.continuity.decay_percent = n as u8,
                    Self::RagTailMessages => next.query_tail.as_mut()?.messages = n as u8,
                    Self::RagTailChars => {
                        next.query_tail.as_mut()?.max_chars_per_message = n as u16
                    }
                    _ => unreachable!(),
                }
                Section::History(next)
            }
            _ => {
                let mut next = v.capture.clone();
                match self {
                    Self::ScreenQuality => next.jpeg_quality = n as u8,
                    Self::ScreenWidth => next.screen_size.width = n as u16,
                    Self::ScreenHeight => next.screen_size.height = n as u16,
                    Self::WebcamQuality => next.camera.jpeg_quality = n as u8,
                    Self::WebcamWidth => next.camera.size.width = n as u16,
                    Self::WebcamHeight => next.camera.size.height = n as u16,
                    Self::GameCameraFrames => next.game_camera.frames_to_send = n as u8,
                    Self::GameCameraInterval => next.game_camera.interval_ms = n,
                    Self::GameCameraBuffer => next.game_camera.max_frames = n as u8,
                    Self::GameCameraQuality => next.game_camera.jpeg_quality = n as u8,
                    _ => unreachable!(),
                }
                Section::Capture(next)
            }
        }))
    }
}

use super::features::{
    knowledge::KnowledgeFeature,
    mcp::{Field, McpFeature},
    reminders::{PolicyEdit, ReminderFeature},
    web::{ToolToggle, WebFeature},
};

#[derive(Default)]
pub(super) struct McpUi {
    pub model: McpFeature,
    pub endpoint: TextEdit,
}
impl McpUi {
    pub fn value(&self) -> McpSettings {
        self.model.value(&self.endpoint.text)
    }
    pub fn dirty(&self) -> bool {
        self.model.dirty(&self.endpoint.text)
    }
    pub fn load(&mut self, value: &McpSettings) {
        self.model.load(value);
        self.endpoint.replace_text(&value.endpoint);
    }
    fn observe(&mut self, value: &McpSettings) {
        if self.model.observe(value, &self.endpoint.text) {
            self.endpoint.replace_text(&value.endpoint);
        }
    }
}

#[derive(Default)]
pub(super) struct WebDraft {
    pub model: WebFeature,
    pub endpoint: TextEdit,
    pub hosts: TextEdit,
}
impl WebDraft {
    pub fn dirty(&self) -> bool {
        self.model.dirty(&self.endpoint.text, &self.hosts.text)
    }
    fn reload_text(&mut self, value: &neuromita::generation::WebToolSettings) {
        self.endpoint
            .replace_text(value.search_endpoint.as_deref().unwrap_or(""));
        self.hosts
            .replace_text(value.reader_allowed_hosts.join(", "));
    }
    pub fn load(&mut self, value: &neuromita::generation::WebToolSettings) {
        self.model.load(value);
        self.reload_text(value);
    }
    fn observe(&mut self, value: &neuromita::generation::WebToolSettings) {
        if self
            .model
            .observe(value, &self.endpoint.text, &self.hosts.text)
        {
            self.reload_text(value);
        }
    }
    pub fn value(
        &self,
        current: &neuromita::generation::ToolSettings,
    ) -> Result<neuromita::generation::ToolSettings, String> {
        self.model
            .value(current, &self.endpoint.text, &self.hosts.text)
    }
}

struct NumberDraft {
    observed: u32,
    editor: TextEdit,
}

#[derive(Default)]
pub(super) struct NumberDrafts {
    fields: BTreeMap<Number, NumberDraft>,
    pending: Option<Number>,
}
impl NumberDrafts {
    pub fn get(&self, field: Number) -> Option<&TextEdit> {
        self.fields.get(&field).map(|d| &d.editor)
    }
    pub fn get_mut(&mut self, field: Number) -> Option<&mut TextEdit> {
        self.fields.get_mut(&field).map(|d| &mut d.editor)
    }
    fn observe(&mut self, values: &AppSettings) {
        for field in Number::ALL {
            let value = field.value(values);
            let draft = self.fields.entry(field).or_insert_with(|| NumberDraft {
                observed: value,
                editor: TextEdit::new(field.display(value)),
            });
            if draft.observed != value {
                draft.observed = value;
                draft.editor.replace_text(field.display(value));
            }
        }
    }
    fn submit(&mut self, field: Number, value: u32, pending: bool) {
        let Some(draft) = self.fields.get_mut(&field) else {
            return;
        };
        draft
            .editor
            .replace_text(field.display(if pending { value } else { draft.observed }));
        self.pending = pending.then_some(field);
    }
    pub(super) fn finish_if_idle(&mut self, locked: bool) {
        if !locked {
            self.reject();
        }
    }
    pub(super) fn reject(&mut self) {
        if let Some(field) = self.pending.take()
            && let Some(draft) = self.fields.get_mut(&field)
        {
            draft.editor.replace_text(field.display(draft.observed));
        }
    }
}

impl McpUi {
    pub fn status(&self) -> Option<&neuromita::mcp::McpStatus> {
        self.model.status()
    }
    pub(super) fn observe_status(&mut self, status: neuromita::mcp::McpStatus) -> bool {
        self.model.observe_status(status)
    }
}

#[derive(Clone, Copy)]
pub(super) enum RetrievalProfileAction {
    Load(neuromita::settings::HistoryGenerationSettings),
    Save,
    Remove(neuromita::settings::HistoryGenerationSettings),
}
#[derive(Default)]
pub(super) struct KnowledgeUi {
    pub profile_name: TextEdit,
    embedding_combo: ScopedComboboxState,
    reranker_combo: ScopedComboboxState,
    pub model: KnowledgeFeature,
}
impl KnowledgeUi {
    pub(super) fn close(&mut self) {
        self.embedding_combo.retire();
        self.reranker_combo.retire();
    }
    pub fn picker_open(&self) -> bool {
        self.embedding_combo.state().is_open() || self.reranker_combo.state().is_open()
    }
    pub fn picker(&self, service: AiService) -> Option<&ScopedComboboxState> {
        match service {
            AiService::Embedding => Some(&self.embedding_combo),
            AiService::Reranker => Some(&self.reranker_combo),
            _ => None,
        }
    }
    fn picker_mut(&mut self, service: AiService) -> Option<&mut ScopedComboboxState> {
        match service {
            AiService::Embedding => Some(&mut self.embedding_combo),
            AiService::Reranker => Some(&mut self.reranker_combo),
            _ => None,
        }
    }
}

#[derive(Default)]
pub(super) struct ReminderUi {
    pub zone: TextEdit,
    pub model: ReminderFeature,
}
impl ReminderUi {
    fn observe(&mut self, zone: &TimeZoneId) {
        if self.model.observe(zone, &self.zone.text) {
            self.zone.replace_text(zone.as_str());
        }
    }
    pub fn load(&mut self, zone: &TimeZoneId) {
        self.model.load(zone);
        self.zone.replace_text(zone.as_str());
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StandardSurface {
    Chat,
    Request,
    Skills,
    Memory,
    Rag,
    Web,
    Reminders,
    GameMod,
    Dialogue,
    Roleplay,
    GenerationRetries,
    HistoryTiming,
    VisionHistory,
    Minigames,
    Screen,
    Webcam,
    GameCamera,
    ImageOptions,
    Visibility,
    Privacy,
}
impl StandardSurface {
    fn section(self) -> (&'static str, bool) {
        match self {
            Self::Chat => ("chat", false),
            Self::Request => ("models-request", true),
            Self::Skills => ("models-skills", true),
            Self::Memory => ("models-memory", true),
            Self::Rag => ("models-rag", true),
            Self::Web => ("models-web", false),
            Self::Reminders => ("models-reminders", false),
            Self::GameMod => ("game-mod", true),
            Self::Dialogue => ("game-dialogues", false),
            Self::Roleplay => ("game-roleplay", false),
            Self::GenerationRetries => ("models-generation", false),
            Self::HistoryTiming => ("models-history-context", false),
            Self::VisionHistory => ("images-vision", false),
            Self::Minigames => ("game-minigames", true),
            Self::Screen => ("images-screen", true),
            Self::Webcam => ("images-camera", true),
            Self::GameCamera => ("images-mita", false),
            Self::ImageOptions => ("images-options", false),
            Self::Visibility => ("visibility", true),
            Self::Privacy => ("privacy", false),
        }
    }
    fn tab(self) -> super::settings_state::Tab {
        use super::settings_state::Tab;
        use neuromita::settings::SettingsArea;
        match self {
            Self::Chat | Self::Visibility | Self::Privacy => Tab::General,
            Self::GameMod | Self::Dialogue | Self::Roleplay | Self::Minigames => {
                Tab::Section(SettingsArea::Games)
            }
            Self::Screen
            | Self::Webcam
            | Self::GameCamera
            | Self::ImageOptions
            | Self::VisionHistory => Tab::Section(SettingsArea::Images),
            _ => Tab::Section(SettingsArea::Models),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct StandardStamp {
    surface: StandardSurface,
    navigation: u64,
    disclosure: u64,
    session: u64,
}

#[derive(Clone, Copy)]
pub(super) enum ModelsEdit {
    Tools {
        field: ToolToggle,
        observed: bool,
    },
    SkillMode {
        observed: neuromita::generation_contract::SkillLoadingMode,
        next: neuromita::generation_contract::SkillLoadingMode,
    },
    MemoryProfile(neuromita::settings::MemoryProfile),
    AutoForget {
        observed: bool,
    },
    UseRetrieval {
        observed: bool,
    },
    MemoryDedup {
        observed: bool,
    },
    LimitWithoutRetrieval {
        observed: bool,
    },
    TopicEnabled {
        observed: bool,
    },
    QueryTailEnabled {
        observed: bool,
    },
    QueryTailRole {
        observed: HistoryQueryRole,
        next: HistoryQueryRole,
    },
    Reminders(PolicyEdit),
}
impl ModelsEdit {
    pub fn surface(&self) -> StandardSurface {
        match self {
            Self::Tools {
                field: ToolToggle::LoadSkill,
                ..
            }
            | Self::SkillMode { .. } => StandardSurface::Skills,
            Self::Tools { .. } => StandardSurface::Request,
            Self::MemoryProfile(_)
            | Self::AutoForget { .. }
            | Self::UseRetrieval { .. }
            | Self::MemoryDedup { .. } => StandardSurface::Memory,
            Self::LimitWithoutRetrieval { .. }
            | Self::TopicEnabled { .. }
            | Self::QueryTailEnabled { .. }
            | Self::QueryTailRole { .. } => StandardSurface::Rag,
            Self::Reminders(_) => StandardSurface::Reminders,
        }
    }
    fn candidate(self, values: &AppSettings) -> Option<Section> {
        match self {
            Self::Tools { field, observed } => {
                field.candidate(&values.tools, observed).map(Section::Tools)
            }
            Self::SkillMode { observed, next }
                if values.tools.skill_loading_mode == observed && next != observed =>
            {
                let mut tools = values.tools.clone();
                tools.skill_loading_mode = next;
                Some(Section::Tools(tools))
            }
            Self::MemoryProfile(profile)
                if neuromita::settings::MemoryProfile::detect(values) != Some(profile) =>
            {
                Some(Section::MemoryProfile(profile))
            }
            Self::UseRetrieval { observed } if observed == values.memory.forget_use_retrieval => {
                let mut next = values.memory;
                next.forget_use_retrieval = !observed;
                Some(Section::Memory(next))
            }
            Self::AutoForget { observed } if observed == values.memory.auto_forget => {
                let mut next = values.memory;
                next.auto_forget = !observed;
                Some(Section::Memory(next))
            }
            Self::MemoryDedup { observed } if observed == values.memory.model_add_dedup_enabled => {
                let mut next = values.memory;
                next.model_add_dedup_enabled = !observed;
                Some(Section::Memory(next))
            }
            Self::LimitWithoutRetrieval { observed }
                if values.history_generation.limit_without_retrieval == observed =>
            {
                let mut history = values.history_generation;
                history.limit_without_retrieval = !observed;
                Some(Section::History(history))
            }
            Self::TopicEnabled { observed }
                if values
                    .history_generation
                    .supports_continuity(values.native_knowledge.0.is_some())
                    && values.history_generation.continuity.enabled == observed =>
            {
                let mut history = values.history_generation;
                history.continuity.enabled = !observed;
                Some(Section::History(history))
            }
            Self::QueryTailEnabled { observed }
                if values.history_generation.mode != HistoryGenerationMode::Off
                    && values.history_generation.query_tail.is_some() == observed =>
            {
                let mut history = values.history_generation;
                history.query_tail = (!observed).then(HistoryQueryTail::default);
                Some(Section::History(history))
            }
            Self::QueryTailRole { observed, next }
                if values.history_generation.mode != HistoryGenerationMode::Off =>
            {
                let mut history = values.history_generation;
                let tail = history.query_tail.as_mut()?;
                if tail.role != observed || tail.messages == 0 {
                    return None;
                }
                tail.role = next;
                Some(Section::History(history))
            }
            Self::Reminders(edit) => edit.candidate(&values.reminders).map(Section::Reminders),
            _ => None,
        }
    }
}

impl State {
    pub(super) fn observe_standard(&mut self, values: &AppSettings) {
        if self
            .settings
            .as_ref()
            .is_none_or(|s| s.values.beats != values.beats)
        {
            self.retire_beat_surface();
        }
        self.numeric_ui.observe(values);
        self.mcp_ui.observe(&values.mcp);
        self.web_ui.observe(&values.tools.web);
        self.reminders_ui.observe(&values.reminders.timezone);
        self.knowledge_ui
            .model
            .observe(values.history_generation.mode);
    }
    pub(super) fn interrupt_standard(&mut self) {
        self.numeric_ui.reject();
        self.knowledge_ui.model.interrupt();
        self.mcp_ui.model.interrupt();
        self.retire_standard_surfaces();
        self.retire_camera_surface();
        self.interrupt_beat();
    }
    pub(super) fn retire_standard_surfaces(&mut self) {
        self.settings_ui.retire_standard_session();
        self.knowledge_ui.close();
        self.mcp_ui.model.retire();
        self.web_ui.model.retire();
        self.reminders_ui.model.retire();
    }
    pub fn standard_editable(&self) -> bool {
        (self.preview || matches!(self.connection, Connection::Connected(_)))
            && !self.settings_locked()
    }
    pub fn save_standard(&mut self, edit: Section) {
        if self.standard_editable() {
            self.edit_settings(Edit::Standard(edit));
        }
    }
    pub(super) fn standard_number_enabled(&self, f: Number) -> bool {
        self.standard_editable()
            && self.settings.as_ref().is_some_and(|snapshot| {
                let v = &snapshot.values;
                match f {
                    Number::ToolDepth => {
                        v.tools.enabled || v.tools.load_skill || v.tools.max_depth == 0
                    }
                    Number::QualityStart
                    | Number::QualityInitial
                    | Number::QualityMinimum
                    | Number::QualityStep => v.dialogue.image_quality.enabled,
                    Number::GameMasterRepeat => v.dialogue.game_master_enabled,
                    Number::DialogueRounds | Number::DialogueChainTurns => v.dialogue.automatic,
                    Number::Dedup => v.memory.model_add_dedup_enabled,
                    Number::GameCameraInterval => {
                        v.capture.effective_game_camera().enabled
                            && v.capture.game_camera.continuous
                    }
                    Number::GameCameraFrames
                    | Number::GameCameraBuffer
                    | Number::GameCameraQuality => {
                        let camera = v.capture.effective_game_camera();
                        camera.enabled && (camera.on_demand || camera.continuous)
                    }
                    Number::Window => {
                        v.history_generation.mode != HistoryGenerationMode::Off
                            || v.history_generation.limit_without_retrieval
                    }
                    Number::RagKeywordWeight => v.history_generation.mode.keyword(),
                    Number::RagFtsWeight => v.history_generation.mode.fts(),
                    Number::RagVectorWeight => v.history_generation.mode.vector(),
                    Number::Results | Number::Content => {
                        v.history_generation.mode != HistoryGenerationMode::Off
                    }
                    Number::RagTopicTurns | Number::RagTopicRecords | Number::RagTopicDecay => {
                        v.history_generation
                            .supports_continuity(v.native_knowledge.0.is_some())
                            && v.history_generation.continuity.enabled
                    }
                    Number::RagTailMessages | Number::RagTailChars => {
                        v.history_generation.mode != HistoryGenerationMode::Off
                            && v.history_generation.query_tail.is_some_and(|tail| {
                                f == Number::RagTailMessages || tail.messages > 0
                            })
                    }
                    f if f.is_knowledge() => {
                        !self.hub.busy()
                            && f.knowledge_value(v.native_knowledge.0.as_ref()).is_some()
                    }
                    _ => true,
                }
            })
    }
    pub(super) fn standard_number_editor_at(
        &mut self,
        stamp: StandardStamp,
        field: Number,
    ) -> Option<&mut TextEdit> {
        if !self.standard_surface(stamp, field.surface()) || !self.standard_number_enabled(field) {
            return None;
        }
        self.numeric_ui.get_mut(field)
    }
    pub(super) fn standard_number_at(&mut self, stamp: StandardStamp, field: Number, step: i32) {
        if self.standard_surface(stamp, field.surface()) {
            self.standard_number(field, step);
        }
    }
    pub(super) fn standard_number(&mut self, f: Number, step: i32) {
        if !self.standard_number_enabled(f) {
            return;
        }
        let Some(v) = self.settings.as_ref().map(|s| &s.values) else {
            return;
        };
        let Some(edit) = self.numeric_ui.get(f) else {
            return;
        };
        let Some(n) = f.input_value(&edit.text, f.value(v), step) else {
            let (min, max, _) = f.bounds();
            self.error = Some(format!(
                "{}: {}–{}",
                f.key(),
                f.display(min),
                f.display(max)
            ));
            return;
        };
        match f.edit(v, n) {
            Some(NumericChange::Standard(action)) => {
                self.save_standard(action);
                self.numeric_ui
                    .submit(f, n, self.settings_ui.pending.is_some());
            }
            Some(NumericChange::Knowledge(selection)) => {
                let expected = v
                    .native_knowledge
                    .0
                    .clone()
                    .expect("selected knowledge model");
                self.hub_configure_knowledge(expected, selection);
                // The selected worker policy is published by Core after it commits.
                self.numeric_ui.submit(f, n, false);
            }
            None => {}
        }
    }
    pub(super) fn configure_knowledge_at(
        &mut self,
        stamp: StandardStamp,
        expected: &NativeKnowledgeSelection,
        selection: NativeKnowledgeSelection,
    ) {
        if expected != &selection && self.knowledge_selection_current(stamp, expected) {
            self.hub_configure_knowledge(expected.clone(), selection);
        }
    }

    fn knowledge_selection_current(
        &self,
        stamp: StandardStamp,
        expected: &NativeKnowledgeSelection,
    ) -> bool {
        self.standard_surface(stamp, StandardSurface::Rag)
            && !self.hub.busy()
            && self.settings.as_ref().is_some_and(|snapshot| {
                snapshot.values.native_knowledge.0.as_ref() == Some(expected)
            })
    }

    pub(super) fn restart_knowledge_at(
        &mut self,
        stamp: StandardStamp,
        expected: &NativeKnowledgeSelection,
    ) {
        if self.knowledge_selection_current(stamp, expected) {
            self.hub_configure_knowledge(expected.clone(), expected.clone());
        }
    }

    pub(super) fn knowledge_picker_enabled(
        &self,
        stamp: StandardStamp,
        service: AiService,
    ) -> bool {
        self.standard_surface(stamp, StandardSurface::Rag)
            && !self.hub.busy()
            && !super::settings_kit::worker_choices_loading(self)
            && KnowledgeFeature::service_available(
                service,
                self.settings
                    .as_ref()
                    .is_some_and(|s| s.values.native_knowledge.0.is_some()),
            )
            && self.model_catalog().has_selectable_models(service)
    }
    pub(super) fn knowledge_picker_at(
        &mut self,
        stamp: StandardStamp,
        service: AiService,
    ) -> Option<&mut ScopedComboboxState> {
        if !self.knowledge_picker_enabled(stamp, service) {
            return None;
        }
        self.knowledge_ui.picker_mut(service)
    }
    pub(super) fn reconcile_knowledge_pickers(&mut self) {
        if self.page != super::state::Page::Settings
            || self.settings_ui.tab != StandardSurface::Rag.tab()
        {
            return;
        }
        let stamp = self.standard_stamp(StandardSurface::Rag);
        for service in [AiService::Embedding, AiService::Reranker] {
            if !self.knowledge_picker_enabled(stamp, service) {
                self.knowledge_ui
                    .picker_mut(service)
                    .expect("knowledge service")
                    .retire();
            }
        }
    }
    pub(super) fn choose_knowledge_model(
        &mut self,
        stamp: StandardStamp,
        service: AiService,
        reference: &neuromita::settings::InstalledWorkerReference,
    ) {
        if !self.knowledge_picker_enabled(stamp, service) {
            return;
        }
        let receipt = self
            .model_catalog()
            .selectable_receipt(service, reference)
            .cloned();
        if let Some(receipt) = receipt {
            self.hub_select(receipt);
            self.knowledge_ui.close();
        }
    }
    pub(super) fn choose_camera(
        &mut self,
        epoch: u64,
        inventory: uuid::Uuid,
        index: Option<usize>,
    ) {
        if !self.camera_picker_enabled(epoch) {
            return;
        }
        let Some(view) = self
            .capture_view()
            .filter(|v| v.camera_inventory == inventory)
        else {
            return;
        };
        let device = match index {
            None => None,
            Some(i) => {
                let Some(device) = view.camera_ids.get(i).filter(|_| i < view.cameras.len()) else {
                    return;
                };
                Some(device.clone())
            }
        };
        let Some(values) = self.settings.as_ref() else {
            return;
        };
        let mut next = values.values.capture.clone();
        next.camera.device_id = device;
        self.save_standard(Section::Capture(next));
    }
    fn mcp_surface(&self, nav: u64, epoch: u64) -> bool {
        self.mount().settings() == Some(super::settings_state::Tab::Mcp)
            && self.navigation_epoch() == nav
            && self.standard_editable()
            && self.mcp_ui.model.epoch() == epoch
    }
    pub(super) fn standard_stamp(&self, surface: StandardSurface) -> StandardStamp {
        StandardStamp {
            surface,
            navigation: self.navigation_epoch(),
            disclosure: self.settings_ui.disclosure_epoch(surface.section().0),
            session: self.settings_ui.standard_session(),
        }
    }
    fn standard_surface(&self, stamp: StandardStamp, surface: StandardSurface) -> bool {
        let (key, default_open) = surface.section();
        self.mount().settings() == Some(surface.tab())
            && stamp == self.standard_stamp(surface)
            && self.standard_editable()
            && self.settings_section_open(key, default_open)
    }
    fn toggle_mcp_at(&mut self, nav: u64, epoch: u64, field: Field, observed: bool) {
        if self.mcp_surface(nav, epoch) {
            self.mcp_ui.model.toggle(epoch, field, observed);
        }
    }
    fn reset_mcp_at(&mut self, nav: u64, epoch: u64) {
        if self.mcp_surface(nav, epoch)
            && let Some(v) = &self.settings
        {
            self.mcp_ui.load(&v.values.mcp);
        }
    }
    fn save_mcp_at(&mut self, nav: u64, epoch: u64) {
        if !self.mcp_surface(nav, epoch) {
            return;
        }
        let Some(v) = &self.settings else {
            return;
        };
        let draft = &self.mcp_ui;
        if let Some(next) = draft
            .model
            .candidate(epoch, &draft.endpoint.text, &v.values.mcp)
        {
            self.save_standard(Section::Mcp(next));
        }
    }
    fn web_surface(&self, stamp: StandardStamp, epoch: u64) -> bool {
        self.standard_surface(stamp, StandardSurface::Web) && self.web_ui.model.epoch() == epoch
    }
    fn reset_web_at(&mut self, stamp: StandardStamp, epoch: u64) {
        if self.web_surface(stamp, epoch)
            && let Some(v) = &self.settings
        {
            self.web_ui.load(&v.values.tools.web);
        }
    }
    fn save_web_at(&mut self, stamp: StandardStamp, epoch: u64) {
        if !self.web_surface(stamp, epoch) {
            return;
        }
        let Some(v) = &self.settings else {
            return;
        };
        let draft = &self.web_ui;
        match draft.model.candidate(
            epoch,
            &v.values.tools,
            &draft.endpoint.text,
            &draft.hosts.text,
        ) {
            Ok(Some(next)) => self.save_standard(Section::Tools(next)),
            Ok(None) => {}
            Err(e) => self.error = Some(e),
        }
    }
    fn reminder_surface(&self, stamp: StandardStamp, epoch: u64) -> bool {
        self.standard_surface(stamp, StandardSurface::Reminders)
            && self.reminders_ui.model.epoch() == epoch
    }
    fn reset_reminder_at(&mut self, stamp: StandardStamp, epoch: u64) {
        if self.reminder_surface(stamp, epoch)
            && let Some(v) = &self.settings
        {
            self.reminders_ui.load(&v.values.reminders.timezone);
        }
    }
    fn system_zone_at(&mut self, stamp: StandardStamp, epoch: u64) {
        if !self.reminder_surface(stamp, epoch) || self.reminders_ui.model.conflict() {
            return;
        }
        match neuromita::reminders::system_timezone() {
            Ok(zone) => self.reminders_ui.zone.replace_text(zone.as_str()),
            Err(error) => self.error = Some(error.to_string()),
        }
    }
    fn save_reminder_at(&mut self, stamp: StandardStamp, epoch: u64) {
        if !self.reminder_surface(stamp, epoch) {
            return;
        }
        let Some(v) = &self.settings else {
            return;
        };
        match self.reminders_ui.model.candidate(
            epoch,
            &v.values.reminders,
            &self.reminders_ui.zone.text,
        ) {
            Ok(Some(next)) => self.save_standard(Section::Reminders(next)),
            Ok(None) => {}
            Err(error) => self.error = Some(error),
        }
    }
    pub(super) fn models_edit_at(&mut self, stamp: StandardStamp, edit: ModelsEdit) {
        if !self.standard_surface(stamp, edit.surface()) {
            return;
        }
        let Some(v) = self.settings.as_ref().map(|s| &s.values) else {
            return;
        };
        if let Some(next) = edit.candidate(v) {
            self.save_standard(next);
        }
    }
    pub(super) fn rag_name(&self) -> &TextEdit {
        &self.knowledge_ui.profile_name
    }

    pub(super) fn rag_name_at(&mut self, stamp: StandardStamp) -> Option<&mut TextEdit> {
        self.standard_surface(stamp, StandardSurface::Rag)
            .then_some(&mut self.knowledge_ui.profile_name)
    }
    pub(super) fn rag_profiles_at(
        &mut self,
        stamp: StandardStamp,
        expected: neuromita::settings::HistoryGenerationSettings,
        name: &str,
        action: RetrievalProfileAction,
    ) {
        if !self.standard_surface(stamp, StandardSurface::Rag) {
            return;
        }
        let Some(v) = self.settings.as_ref().map(|s| &s.values) else {
            return;
        };
        if v.history_generation != expected {
            return;
        }
        let profiles = &v.retrieval_profiles;
        let change = match action {
            RetrievalProfileAction::Save if self.rag_name().text.trim() == name => {
                let Some(next) = profiles.with_new_profile(name, expected) else {
                    return;
                };
                Section::RetrievalProfiles(next)
            }
            RetrievalProfileAction::Remove(saved) if profiles.0.get(name) == Some(&saved) => {
                let mut profiles = profiles.clone();
                profiles.0.remove(name);
                Section::RetrievalProfiles(profiles)
            }
            RetrievalProfileAction::Load(saved)
                if profiles.0.get(name) == Some(&saved)
                    && (!saved.mode.vector() || v.native_knowledge.0.is_some()) =>
            {
                Section::History(saved)
            }
            _ => return,
        };
        self.save_standard(change);
    }
    pub(super) fn knowledge_policy_at(
        &mut self,
        stamp: StandardStamp,
        expected: neuromita::settings::HistoryGenerationSettings,
        next: neuromita::settings::HistoryGenerationSettings,
    ) {
        if self.standard_surface(stamp, StandardSurface::Rag)
            && self
                .settings
                .as_ref()
                .is_some_and(|s| s.values.history_generation == expected)
        {
            self.save_standard(Section::History(next));
        }
    }

    pub(super) fn knowledge_mode_at(
        &mut self,
        stamp: StandardStamp,
        expected: HistoryGenerationMode,
        mode: HistoryGenerationMode,
    ) {
        if self.standard_surface(stamp, StandardSurface::Rag) {
            self.change_knowledge_mode(expected, mode);
        }
    }
    pub(super) fn sandbox_knowledge_mode_at(
        &mut self,
        binding: super::sandbox_state::InspectorBinding,
        expected: HistoryGenerationMode,
        mode: HistoryGenerationMode,
    ) {
        if !self.inspector_current(binding, super::sandbox_state::InspectorTab::Session)
            || !self.sandbox_live()
            || !self.standard_editable()
        {
            return;
        }
        let current_target = if expected == HistoryGenerationMode::Off {
            self.knowledge_ui.model.restore()
        } else {
            HistoryGenerationMode::Off
        };
        if mode == current_target {
            self.change_knowledge_mode(expected, mode);
        }
    }
    fn change_knowledge_mode(
        &mut self,
        expected: HistoryGenerationMode,
        mode: HistoryGenerationMode,
    ) {
        let Some(v) = self.settings.as_ref().map(|s| &s.values) else {
            return;
        };
        if v.history_generation.mode != expected {
            return;
        }
        if let Some(next) = KnowledgeFeature::change_mode(
            v.history_generation,
            mode,
            v.native_knowledge.0.is_some(),
        ) {
            self.save_standard(Section::History(next));
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum ChatVisibilityBinding {
    Settings(StandardStamp),
    Sandbox(super::sandbox_state::InspectorBinding),
}

#[derive(Clone, Copy)]
pub(super) struct McpBinding {
    navigation: u64,
    epoch: u64,
}
pub(super) struct McpRead<'a> {
    pub binding: McpBinding,
    pub endpoint: &'a TextEdit,
    pub enabled: bool,
    pub write: bool,
    pub content: bool,
    pub editable: bool,
    pub conflict: bool,
    pub valid: bool,
    pub can_reset: bool,
    pub can_save: bool,
    pub status: Option<&'a neuromita::mcp::McpStatus>,
}
pub(super) enum McpIntent {
    Reset,
    Save,
    Copy(String),
}
#[derive(Clone, Copy)]
pub(super) struct DraftBinding {
    stamp: StandardStamp,
    epoch: u64,
}
#[derive(Clone, Copy)]
pub(super) enum WebEditor {
    Endpoint,
    Hosts,
}
#[derive(Clone, Copy)]
pub(super) enum WebIntent {
    Reset,
    Save,
}
pub(super) struct WebRead<'a> {
    pub binding: DraftBinding,
    pub endpoint: &'a TextEdit,
    pub hosts: &'a TextEdit,
    pub editable: bool,
    pub conflict: bool,
    pub validation: Result<(), String>,
    pub can_reset: bool,
    pub can_save: bool,
}
#[derive(Clone, Copy)]
pub(super) enum ReminderIntent {
    Reset,
    Save,
    SystemZone,
}
pub(super) struct ReminderRead<'a> {
    pub binding: DraftBinding,
    pub zone: &'a TextEdit,
    pub editable: bool,
    pub conflict: bool,
    pub invalid: bool,
    pub can_reset: bool,
    pub can_save: bool,
}
pub(super) struct NumberRead<'a> {
    pub stamp: StandardStamp,
    pub editor: &'a TextEdit,
    pub enabled: bool,
}
pub(super) struct KnowledgePickerRead<'a> {
    pub stamp: StandardStamp,
    pub picker: &'a ScopedComboboxState,
    pub enabled: bool,
}
impl State {
    pub(super) fn mcp_read(&self) -> McpRead<'_> {
        let draft = &self.mcp_ui;
        let conflict = draft.model.conflict();
        let ready = self.standard_editable();
        let valid = draft.value().validate().is_ok();
        let dirty = draft.dirty();
        McpRead {
            binding: McpBinding {
                navigation: self.navigation_epoch(),
                epoch: draft.model.epoch(),
            },
            endpoint: &draft.endpoint,
            enabled: draft.model.checked(Field::Enabled),
            write: draft.model.checked(Field::Write),
            content: draft.model.checked(Field::Content),
            editable: ready && !conflict,
            conflict,
            valid,
            can_reset: ready && (dirty || conflict),
            can_save: ready && !conflict && valid && dirty,
            status: draft.status(),
        }
    }
    pub(super) fn mcp_editor(&mut self, binding: McpBinding) -> Option<&mut TextEdit> {
        if !self.mcp_surface(binding.navigation, binding.epoch) || self.mcp_ui.model.conflict() {
            return None;
        }
        Some(&mut self.mcp_ui.endpoint)
    }
    pub(super) fn mcp_toggle(&mut self, binding: McpBinding, field: Field, observed: bool) {
        self.toggle_mcp_at(binding.navigation, binding.epoch, field, observed);
    }
    pub(super) fn mcp_intent(&mut self, binding: McpBinding, intent: McpIntent, tx: &mut rune::Tx) {
        let McpBinding { navigation, epoch } = binding;
        match intent {
            McpIntent::Reset => self.reset_mcp_at(navigation, epoch),
            McpIntent::Save => self.save_mcp_at(navigation, epoch),
            McpIntent::Copy(expected) => {
                if self.mount().settings() == Some(super::settings_state::Tab::Mcp)
                    && self.navigation_epoch() == navigation
                    && !expected.is_empty()
                    && self
                        .mcp_ui
                        .status()
                        .is_some_and(|status| status.endpoint == expected)
                {
                    tx.copy(expected);
                }
                tx.live_only();
            }
        }
    }
    pub(super) fn web_read(&self, tools: &neuromita::generation::ToolSettings) -> WebRead<'_> {
        let draft = &self.web_ui;
        let conflict = draft.model.conflict();
        let ready = self.standard_editable();
        let dirty = draft.dirty();
        let validation = draft.value(tools).map(|_| ());
        WebRead {
            binding: DraftBinding {
                stamp: self.standard_stamp(StandardSurface::Web),
                epoch: draft.model.epoch(),
            },
            endpoint: &draft.endpoint,
            hosts: &draft.hosts,
            editable: ready && !conflict,
            conflict,
            can_reset: ready && (dirty || conflict),
            can_save: ready && !conflict && dirty && validation.is_ok(),
            validation,
        }
    }
    pub(super) fn web_editor(
        &mut self,
        binding: DraftBinding,
        editor: WebEditor,
    ) -> Option<&mut TextEdit> {
        if !self.web_surface(binding.stamp, binding.epoch) || self.web_ui.model.conflict() {
            return None;
        }
        Some(match editor {
            WebEditor::Endpoint => &mut self.web_ui.endpoint,
            WebEditor::Hosts => &mut self.web_ui.hosts,
        })
    }
    pub(super) fn web_intent(&mut self, binding: DraftBinding, intent: WebIntent) {
        match intent {
            WebIntent::Reset => self.reset_web_at(binding.stamp, binding.epoch),
            WebIntent::Save => self.save_web_at(binding.stamp, binding.epoch),
        }
    }
    pub(super) fn reminder_read(
        &self,
        values: &neuromita::settings::RemindersSettings,
    ) -> ReminderRead<'_> {
        let draft = &self.reminders_ui;
        let ready = self.standard_editable();
        let conflict = draft.model.conflict();
        let parsed = TimeZoneId::parse(&draft.zone.text);
        ReminderRead {
            binding: DraftBinding {
                stamp: self.standard_stamp(StandardSurface::Reminders),
                epoch: draft.model.epoch(),
            },
            zone: &draft.zone,
            editable: ready && !conflict,
            conflict,
            invalid: parsed.is_err(),
            can_reset: ready && conflict,
            can_save: ready && !conflict && parsed.is_ok_and(|zone| zone != values.timezone),
        }
    }
    pub(super) fn reminder_editor(&mut self, binding: DraftBinding) -> Option<&mut TextEdit> {
        if !self.reminder_surface(binding.stamp, binding.epoch)
            || self.reminders_ui.model.conflict()
        {
            return None;
        }
        Some(&mut self.reminders_ui.zone)
    }
    pub(super) fn reminder_intent(&mut self, binding: DraftBinding, intent: ReminderIntent) {
        match intent {
            ReminderIntent::Reset => self.reset_reminder_at(binding.stamp, binding.epoch),
            ReminderIntent::Save => self.save_reminder_at(binding.stamp, binding.epoch),
            ReminderIntent::SystemZone => self.system_zone_at(binding.stamp, binding.epoch),
        }
    }
    pub(super) fn number_read(&self, field: Number) -> Option<NumberRead<'_>> {
        Some(NumberRead {
            stamp: self.standard_stamp(field.surface()),
            editor: self.numeric_ui.get(field)?,
            enabled: self.standard_number_enabled(field),
        })
    }
    pub(super) fn knowledge_picker_read(
        &self,
        service: AiService,
    ) -> Option<KnowledgePickerRead<'_>> {
        let stamp = self.standard_stamp(StandardSurface::Rag);
        Some(KnowledgePickerRead {
            stamp,
            picker: self.knowledge_ui.picker(service)?,
            enabled: self.knowledge_picker_enabled(stamp, service),
        })
    }
    pub(super) fn knowledge_restore(&self) -> HistoryGenerationMode {
        self.knowledge_ui.model.restore()
    }
    pub(super) fn standard_control_at(
        &mut self,
        stamp: StandardStamp,
        action: super::features::standard_controls::ControlEdit,
    ) {
        use super::features::standard_controls::ControlEdit;
        let allowed = match action {
            ControlEdit::Minigame { .. } => stamp.surface == StandardSurface::Minigames,
            ControlEdit::IgnoreRequests { .. }
            | ControlEdit::DesktopAllowed { .. }
            | ControlEdit::DesktopWatchAllowed { .. } => stamp.surface == StandardSurface::GameMod,
            ControlEdit::FixedRetryDelay { .. } => {
                stamp.surface == StandardSurface::GenerationRetries
            }
            ControlEdit::CurrentGap { .. } | ControlEdit::HistoryGaps { .. } => {
                stamp.surface == StandardSurface::HistoryTiming
            }
            ControlEdit::ImageQuality { .. }
            | ControlEdit::QualityPercentage { .. }
            | ControlEdit::ImageDescription { .. }
            | ControlEdit::ImageDetail { .. } => stamp.surface == StandardSurface::VisionHistory,
            ControlEdit::AutomaticDialogue { .. } | ControlEdit::GameMaster { .. } => {
                stamp.surface == StandardSurface::Dialogue
            }
            ControlEdit::Roleplay { .. } => stamp.surface == StandardSurface::Roleplay,
            ControlEdit::GameLink { .. } | ControlEdit::Asr { .. } => false,
            ControlEdit::ScreenOnSend { .. } => stamp.surface == StandardSurface::ImageOptions,
            ControlEdit::Screen { .. } => stamp.surface == StandardSurface::Screen,
            ControlEdit::Webcam { .. } => stamp.surface == StandardSurface::Webcam,
            ControlEdit::GameVoice { .. } => matches!(
                stamp.surface,
                StandardSurface::GameMod | StandardSurface::Chat
            ),
            ControlEdit::GameImages { .. } | ControlEdit::GameCamera { .. } => {
                stamp.surface == StandardSurface::GameCamera
            }
            ControlEdit::Visibility { .. } => stamp.surface == StandardSurface::Visibility,
            ControlEdit::ArchiveRetention { .. }
            | ControlEdit::RequestArchive { .. }
            | ControlEdit::HidePrivate { .. } => stamp.surface == StandardSurface::Privacy,
            ControlEdit::ChatVoice { .. }
            | ControlEdit::ChatTimestamps { .. }
            | ControlEdit::ChatSystem { .. }
            | ControlEdit::Structured { .. }
            | ControlEdit::StructuredExpanded { .. } => stamp.surface == StandardSurface::Chat,
        };
        if allowed && self.standard_surface(stamp, stamp.surface) {
            self.apply_standard_control(action);
        }
    }
    fn apply_standard_control(&mut self, action: super::features::standard_controls::ControlEdit) {
        use super::features::standard_controls::Candidate;
        let Some(values) = self.settings.as_ref().map(|snapshot| &snapshot.values) else {
            return;
        };
        match action.candidate(values) {
            Some(Candidate::Standard(edit)) => self.save_standard(edit),
            Some(Candidate::VoiceInGame(enabled)) => self.edit_settings(Edit::VoiceInGame(enabled)),
            Some(Candidate::VoiceInChat(enabled)) => self.edit_settings(Edit::VoiceInChat(enabled)),
            Some(Candidate::AsrEnabled(enabled)) => self.edit_settings(Edit::AsrEnabled(enabled)),
            Some(Candidate::Visibility(area, enabled)) => {
                self.edit_settings(Edit::Visibility(area, enabled))
            }
            Some(Candidate::HidePrivate(enabled)) => self.edit_settings(Edit::HidePrivate(enabled)),
            Some(Candidate::Structured(mode)) => self.edit_settings(Edit::Structured(mode)),
            None => {}
        }
    }
    pub(super) fn sandbox_capability_at(
        &mut self,
        binding: super::sandbox_state::InspectorBinding,
        action: super::features::standard_controls::ControlEdit,
    ) {
        use super::features::standard_controls::ControlEdit;
        if !self.inspector_current(binding, super::sandbox_state::InspectorTab::Session)
            || !self.sandbox_live()
            || self.settings_locked()
        {
            return;
        }
        if matches!(
            action,
            ControlEdit::GameLink { .. }
                | ControlEdit::Screen { .. }
                | ControlEdit::Webcam { .. }
                | ControlEdit::ChatVoice { .. }
                | ControlEdit::Asr { .. }
        ) {
            self.apply_standard_control(action);
        }
    }
    pub(super) fn chat_visibility_binding(&self) -> Option<ChatVisibilityBinding> {
        use super::settings_state::Tab;
        use super::shell_route::Mount;
        match self.mount() {
            Mount::Settings(Tab::General) => Some(ChatVisibilityBinding::Settings(
                self.standard_stamp(StandardSurface::Chat),
            )),
            Mount::Page(super::state::Page::Sandbox) if self.sandbox_debug_mounted() => {
                Some(ChatVisibilityBinding::Sandbox(self.inspector_binding()))
            }
            _ => None,
        }
    }
    pub(super) fn chat_visibility_at(
        &mut self,
        binding: Option<ChatVisibilityBinding>,
        action: super::features::standard_controls::ControlEdit,
    ) {
        use super::features::standard_controls::ControlEdit;
        if !matches!(
            action,
            ControlEdit::ChatSystem { .. }
                | ControlEdit::ChatTimestamps { .. }
                | ControlEdit::Structured { .. }
                | ControlEdit::StructuredExpanded { .. }
        ) {
            return;
        }
        match binding {
            Some(ChatVisibilityBinding::Settings(stamp)) => self.standard_control_at(stamp, action),
            Some(ChatVisibilityBinding::Sandbox(binding))
                if self.inspector_current(binding, super::sandbox_state::InspectorTab::Debug)
                    && self.standard_editable() =>
            {
                self.apply_standard_control(action)
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn topic_edit_follows_the_active_retrieval_sources() {
        let mut settings = AppSettings::initial_profile();
        let toggle = |values: &AppSettings| {
            ModelsEdit::TopicEnabled {
                observed: values.history_generation.continuity.enabled,
            }
            .candidate(values)
            .is_some()
        };
        settings.history_generation.mode = HistoryGenerationMode::Keyword;
        settings.history_generation.search_history = true;
        settings.history_generation.search_memory = true;
        assert!(toggle(&settings));
        settings.native_knowledge.0 = Some(NativeKnowledgeSelection {
            embedding: neuromita::settings::InstalledWorkerReference {
                package_id: "semantic".into(),
                model_id: "fixture".into(),
            },
            cache_entries: 1024,
            fusion: FusionMode::Union,
            reranker: None,
        });
        for mode in [HistoryGenerationMode::Keyword, HistoryGenerationMode::Fts] {
            settings.history_generation.mode = mode;
            settings.history_generation.search_memory = true;
            assert!(!toggle(&settings));
            settings.history_generation.search_memory = false;
            assert!(toggle(&settings));
        }
        settings.history_generation.mode = HistoryGenerationMode::Vector;
        assert!(toggle(&settings));
        settings.history_generation.search_history = false;
        assert!(!toggle(&settings));
    }

    #[test]
    fn memory_profile_and_forgetting_are_independent_revision_checked_edits() {
        use neuromita::settings::MemoryProfile;
        let mut values = AppSettings::initial_profile();
        let profile = ModelsEdit::MemoryProfile(MemoryProfile::Large);
        profile.candidate(&values).unwrap().project(&mut values);
        assert_eq!(MemoryProfile::detect(&values), Some(MemoryProfile::Large));
        assert!(!values.memory.auto_forget);
        ModelsEdit::AutoForget { observed: false }
            .candidate(&values)
            .unwrap()
            .project(&mut values);
        assert!(values.memory.auto_forget);
        assert!(
            ModelsEdit::AutoForget { observed: false }
                .candidate(&values)
                .is_none()
        );
        assert_eq!(MemoryProfile::detect(&values), Some(MemoryProfile::Large));
    }

    #[test]
    fn dialogue_arrows_use_visible_input_and_reject_invalid_drafts() {
        for (field, observed, text, step, expected) in [
            (Number::DialogueRounds, 1, " 5 ", 1, 6),
            (Number::DialogueChainTurns, 24, "5", 1, 6),
            (Number::DialogueChainTurns, 24, "200", 1, 200),
            (Number::DialogueContinuations, 3, "1", -1, 0),
            (Number::DialogueContinuations, 3, "0", -1, 0),
            (Number::RetryAttempts, 0, "2", 1, 3),
            (Number::HistoryGapMinutes, 60, "20", 1, 21),
            (Number::QualityStep, 5, "10", 1, 11),
        ] {
            assert_eq!(field.input_value(text, observed, step), Some(expected));
        }
        for (field, invalid) in [
            (Number::DialogueRounds, "0"),
            (Number::DialogueChainTurns, "201"),
            (Number::DialogueContinuations, "13"),
            (Number::DialogueContinuations, ""),
            (Number::RetryAttempts, ""),
            (Number::HistoryGapMinutes, ""),
            (Number::QualityStep, ""),
        ] {
            for step in [-1, 0, 1] {
                assert_eq!(field.input_value(invalid, 3, step), None);
            }
        }
        assert_eq!(Number::ScreenQuality.input_value("50", 80, 1), Some(85));
    }

    #[test]
    fn dialogue_draft_is_separate_from_applied_policy_until_confirmed() {
        let mut settings = AppSettings::initial_profile();
        let mut drafts = NumberDrafts::default();
        drafts.observe(&settings);
        let field = Number::DialogueChainTurns;
        drafts.get_mut(field).unwrap().replace_text("5".to_owned());
        settings.dialogue.maximum_continuations = 0;
        drafts.observe(&settings);
        let text = &drafts.get(field).unwrap().text;
        assert_eq!(text, "5");
        assert!(field.has_dialogue_draft(text, &settings));
        let next = field.input_value(text, field.value(&settings), 0).unwrap();
        let Some(NumericChange::Standard(Section::Dialogue(policy))) = field.edit(&settings, next)
        else {
            panic!("expected dialogue settings")
        };
        assert_eq!(
            policy,
            neuromita::settings::DialogueSettings {
                maximum_chain_turns: 5,
                ..settings.dialogue
            }
        );
        drafts.submit(field, next, true);
        drafts.reject();
        assert!(!field.has_dialogue_draft(&drafts.get(field).unwrap().text, &settings));
        settings.dialogue = policy;
        drafts.observe(&settings);
        assert_eq!(drafts.get(field).unwrap().text, "5");
        assert!(!field.has_dialogue_draft(&drafts.get(field).unwrap().text, &settings));
    }

    #[test]
    fn capture_numeric_settings_update_only_the_selected_source() {
        let baseline = AppSettings::initial_profile();
        let Some(NumericChange::Standard(Section::Capture(screen))) =
            Number::ScreenQuality.edit(&baseline, 35)
        else {
            panic!("capture settings")
        };
        assert_eq!(screen.jpeg_quality, 35);
        assert_eq!(screen.camera, baseline.capture.camera);
        screen.validate().unwrap();

        let Some(NumericChange::Standard(Section::Capture(webcam))) =
            Number::WebcamWidth.edit(&baseline, 960)
        else {
            panic!("capture settings")
        };
        assert_eq!(webcam.camera.size.width, 960);
        assert_eq!(webcam.screen_size, baseline.capture.screen_size);
        assert_eq!(webcam.jpeg_quality, baseline.capture.jpeg_quality);
        webcam.validate().unwrap();
        let Some(NumericChange::Standard(Section::Capture(game_camera))) =
            Number::GameCameraFrames.edit(&baseline, 2)
        else {
            panic!("capture settings")
        };
        let mut expected = baseline.capture.clone();
        expected.game_camera.frames_to_send = 2;
        assert_eq!(game_camera, expected);
        game_camera.validate().unwrap();
        assert_eq!(Number::ScreenQuality.bounds(), (1, 100, 5));
        assert_eq!(Number::WebcamHeight.bounds(), (2, 4096, 16));
    }

    #[test]
    fn native_knowledge_numbers_preserve_model_and_unrelated_policy() {
        use neuromita::settings::{InstalledWorkerReference, NativeRerankerSelection};
        let model = InstalledWorkerReference {
            package_id: "semantic".into(),
            model_id: "fixture".into(),
        };
        let selection = NativeKnowledgeSelection {
            embedding: model.clone(),
            cache_entries: 1024,
            fusion: FusionMode::Intersect {
                min_methods: 2,
                require_vector: true,
            },
            reranker: Some(NativeRerankerSelection {
                model,
                weight_per_mille: 500,
                limit: 8,
            }),
        };
        let mut baseline = AppSettings::initial_profile();
        baseline.native_knowledge.0 = Some(selection.clone());
        let Some(NumericChange::Knowledge(next)) = Number::RagMinMethods.edit(&baseline, 3) else {
            panic!("native policy")
        };
        assert_eq!(
            next.fusion,
            FusionMode::Intersect {
                min_methods: 3,
                require_vector: true
            }
        );
        assert_eq!(next.embedding, selection.embedding);
        assert_eq!(next.reranker, selection.reranker);
        assert_eq!(next.cache_entries, selection.cache_entries);
        assert!(Number::RagRrfK.edit(&baseline, 60).is_none());
        let Some(NumericChange::Knowledge(next)) = Number::RagRerankWeight.edit(&baseline, 750)
        else {
            panic!("reranking policy")
        };
        assert_eq!(next.reranker.as_ref().unwrap().weight_per_mille, 750);
        assert_eq!(next.fusion, selection.fusion);
        assert_eq!(Number::RagRerankWeight.parse("0.750"), Some(750));
    }

    #[test]
    fn numeric_draft_roundtrip_and_external_mcp_conflict() {
        let v = AppSettings::initial_profile();
        let mut numbers = NumberDrafts::default();
        numbers.observe(&v);
        assert_eq!(Number::Dedup.parse("0.850"), Some(850));
        assert_eq!(Number::Dedup.parse("0.8501"), None);
        let mut mcp = McpUi::default();
        mcp.observe(&v.mcp);
        let mut web = WebDraft::default();
        web.observe(&v.tools.web);
        let field = Field::Enabled;
        assert!(mcp.model.toggle(mcp.model.epoch(), field, v.mcp.enabled));
        let mut next = v.clone();
        next.mcp.allow_content = !next.mcp.allow_content;
        mcp.observe(&next.mcp);
        assert!(mcp.model.conflict());
        mcp.load(&next.mcp);
        assert!(!mcp.dirty() && !mcp.model.conflict());
        web.endpoint
            .replace_text("https://search.example.org/search");
        web.hosts.replace_text("Docs.Example.org");
        let draft = web.value(&v.tools).unwrap();
        assert_eq!(draft.web.reader_allowed_hosts, ["docs.example.org"]);
        assert!(!draft.web.enabled);
        web.endpoint
            .replace_text("http://search.example.org/search");
        assert!(web.value(&v.tools).is_err());
        next.tools.web.search_endpoint = Some("https://other.example.org/search".into());
        web.observe(&next.tools.web);
        assert!(web.model.conflict());
        web.load(&next.tools.web);
        assert!(!web.dirty() && !web.model.conflict());
    }
    #[test]
    fn numeric_draft_rejection_preserves_other_and_unsubmitted_fields() {
        let v = AppSettings::initial_profile();
        let mut numbers = NumberDrafts::default();
        numbers.observe(&v);
        numbers
            .get_mut(Number::BubbleWidth)
            .unwrap()
            .replace_text("777");
        numbers
            .get_mut(Number::ChatFont)
            .unwrap()
            .replace_text("18");
        numbers.reject();
        numbers.observe(&v);
        assert_eq!(numbers.get(Number::ChatFont).unwrap().text, "18");
        assert_eq!(numbers.get(Number::BubbleWidth).unwrap().text, "777");
        numbers.submit(Number::ChatFont, 18, true);
        numbers.reject();
        assert_eq!(
            numbers.get(Number::ChatFont).unwrap().text,
            Number::ChatFont.display(Number::ChatFont.value(&v))
        );
        assert_eq!(numbers.get(Number::BubbleWidth).unwrap().text, "777");
        let mut external = v.clone();
        external.interface.font_size = 24;
        numbers.submit(Number::ChatFont, 20, true);
        numbers.observe(&external);
        numbers.finish_if_idle(false);
        numbers
            .get_mut(Number::ChatFont)
            .unwrap()
            .replace_text("25");
        numbers.reject();
        assert_eq!(numbers.get(Number::ChatFont).unwrap().text, "25");
        assert_eq!(numbers.get(Number::BubbleWidth).unwrap().text, "777");
    }
}
