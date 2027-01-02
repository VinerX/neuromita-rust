use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Component, PathBuf},
};

use super::{SettingsError, SpeechSettings};
use crate::generation_contract::{ModelMemoryAddPolicy, ToolSettings};
use crate::reminder_contract::{LocalTimePolicy, TimeZoneId};

pub use crate::voice::Volume;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VoiceSettings {
    pub volume: Volume,
    pub in_launcher: bool,
    pub in_game: bool,
    pub voice: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaptureSize {
    pub width: u16,
    pub height: u16,
}
impl Default for CaptureSize {
    fn default() -> Self {
        Self {
            width: 1280,
            height: 1280,
        }
    }
}
impl CaptureSize {
    fn valid(self) -> bool {
        [self.width, self.height]
            .into_iter()
            .all(|n| (2..=4096).contains(&n))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CameraCaptureSettings {
    pub device_id: Option<String>,
    pub interval_ms: u32,
    pub jpeg_quality: u8,
    pub size: CaptureSize,
}
impl Default for CameraCaptureSettings {
    fn default() -> Self {
        Self {
            device_id: None,
            interval_ms: 1000,
            jpeg_quality: 80,
            size: CaptureSize {
                width: 640,
                height: 480,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GameCameraSettings {
    pub enabled: bool,
    #[serde(rename = "continuous_opt_in")]
    pub continuous: bool,
    #[serde(
        default,
        rename = "continuous",
        skip_serializing,
        deserialize_with = "discard_retired_capture_flag"
    )]
    retired_continuous: RetiredCaptureFlag,
    pub on_demand: bool,
    pub interval_ms: u32,
    pub max_frames: u8,
    pub frames_to_send: u8,
    pub jpeg_quality: u8,
}

impl GameCameraSettings {
    pub const MAX_FRAMES: u8 = crate::vision::MAX_GAME_CAMERA_FRAMES as u8;
    pub const MAX_BUFFER_FRAMES: u8 = 32;
    pub const INTERVAL_MS: std::ops::RangeInclusive<u32> = 500..=60_000;
}

impl Default for GameCameraSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            continuous: false,
            retired_continuous: RetiredCaptureFlag,
            on_demand: true,
            interval_ms: 5000,
            max_frames: 8,
            frames_to_send: crate::vision::MAX_CAPTURE_FRAMES as u8,
            jpeg_quality: 40,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaptureSettings {
    #[serde(default = "allow_existing_capability")]
    pub screen_allowed: bool,
    #[serde(default = "allow_existing_capability")]
    pub webcam_allowed: bool,
    #[serde(default = "allow_existing_capability")]
    pub game_images_allowed: bool,
    #[serde(default)]
    pub screen_on_send: bool,
    // Legacy values are readable without retaining any automatic behavior.
    #[serde(
        default,
        rename = "enabled",
        skip_serializing,
        deserialize_with = "discard_retired_capture_flag"
    )]
    retired_enabled: RetiredCaptureFlag,
    #[serde(
        default,
        rename = "auto_attach_screen",
        skip_serializing,
        deserialize_with = "discard_retired_capture_flag"
    )]
    retired_auto_attach: RetiredCaptureFlag,
    pub interval_ms: u32,
    pub jpeg_quality: u8,
    #[serde(default)]
    pub screen_size: CaptureSize,
    #[serde(default)]
    pub camera: CameraCaptureSettings,
    #[serde(default)]
    pub game_camera: GameCameraSettings,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct RetiredCaptureFlag;

fn discard_retired_capture_flag<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<RetiredCaptureFlag, D::Error> {
    serde::de::IgnoredAny::deserialize(deserializer).map(|_| RetiredCaptureFlag)
}

impl CaptureSettings {
    pub fn effective_game_camera(&self) -> GameCameraSettings {
        GameCameraSettings {
            enabled: self.game_images_allowed && self.game_camera.enabled,
            ..self.game_camera
        }
    }

    pub fn validate(&self) -> Result<(), SettingsError> {
        if !(100..=60_000).contains(&self.interval_ms)
            || !(100..=60_000).contains(&self.camera.interval_ms)
            || !(1..=100).contains(&self.jpeg_quality)
            || !(1..=100).contains(&self.camera.jpeg_quality)
            || !self.screen_size.valid()
            || !self.camera.size.valid()
            || self.camera.device_id.as_ref().is_some_and(|id| {
                id.trim().is_empty() || id.len() > 4096 || id.chars().any(char::is_control)
            })
        {
            return Err(SettingsError::Validation(
                "invalid capture interval, JPEG quality, dimensions or camera device".into(),
            ));
        }
        let game = self.game_camera;
        if !GameCameraSettings::INTERVAL_MS.contains(&game.interval_ms)
            || !(1..=100).contains(&game.jpeg_quality)
            || !(1..=GameCameraSettings::MAX_BUFFER_FRAMES).contains(&game.max_frames)
            || !(1..=GameCameraSettings::MAX_FRAMES).contains(&game.frames_to_send)
        {
            return Err(SettingsError::Validation(
                "invalid in-game camera capture settings".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    Russian,
    English,
    Locale(crate::localization::LocaleId),
}

impl Language {
    pub fn from_locale(locale: crate::localization::LocaleId) -> Self {
        match locale.as_str() {
            "ru" => Self::Russian,
            "en" => Self::English,
            _ => Self::Locale(locale),
        }
    }

    pub fn locale(&self) -> crate::localization::LocaleId {
        match self {
            Self::Russian => crate::localization::LocaleId::russian(),
            Self::English => crate::localization::LocaleId::english(),
            Self::Locale(locale) => locale.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StructuredDisplayMode {
    #[default]
    Off,
    Brief,
    Json,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ChatPresentationSettings {
    pub hardcore_all_characters: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hardcore_history_character: Option<crate::identity::CharacterId>,
    pub sandbox_all_characters: bool,
    pub max_bubble_width: u16,
    pub show_timestamps: bool,
    pub show_system_messages: bool,
    pub structured_expanded_by_default: bool,
}
impl Default for ChatPresentationSettings {
    fn default() -> Self {
        Self {
            hardcore_all_characters: true,
            hardcore_history_character: None,
            sandbox_all_characters: false,
            max_bubble_width: 600,
            show_timestamps: true,
            show_system_messages: true,
            structured_expanded_by_default: false,
        }
    }
}
impl ChatPresentationSettings {
    pub fn validate(self) -> Result<(), SettingsError> {
        if self.max_bubble_width > 8192 {
            return Err(SettingsError::Validation(
                "message bubble width must be 0..8192".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InterfaceSettings {
    pub language: Language,
    pub font_size: u16,
    pub visibility: SettingsVisibility,
    pub hide_private: bool,
    #[serde(default)]
    pub structured_display: StructuredDisplayMode,
    #[serde(default)]
    pub chat_presentation: ChatPresentationSettings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SettingsArea {
    Api,
    Characters,
    Voice,
    Language,
    Asr,
    AiEngine,
    Games,
    Models,
    Images,
    Updates,
    Datasets,
}

impl SettingsArea {
    pub const ALL: [Self; 11] = [
        Self::Api,
        Self::Characters,
        Self::Voice,
        Self::Language,
        Self::Asr,
        Self::AiEngine,
        Self::Games,
        Self::Models,
        Self::Images,
        Self::Updates,
        Self::Datasets,
    ];
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    try_from = "BTreeMap<SettingsArea, bool>",
    into = "BTreeMap<SettingsArea, bool>"
)]
pub struct SettingsVisibility(BTreeMap<SettingsArea, bool>);

impl SettingsVisibility {
    pub fn all_visible() -> Self {
        Self(
            SettingsArea::ALL
                .into_iter()
                .map(|area| (area, true))
                .collect(),
        )
    }
    pub fn is_visible(&self, area: SettingsArea) -> bool {
        self.0[&area]
    }
    pub fn set_visible(&mut self, area: SettingsArea, visible: bool) {
        self.0.insert(area, visible);
    }
}

impl TryFrom<BTreeMap<SettingsArea, bool>> for SettingsVisibility {
    type Error = String;
    fn try_from(values: BTreeMap<SettingsArea, bool>) -> Result<Self, Self::Error> {
        if values.len() != SettingsArea::ALL.len()
            || SettingsArea::ALL
                .iter()
                .any(|area| !values.contains_key(area))
        {
            return Err("visibility must explicitly contain every settings area".into());
        }
        Ok(Self(values))
    }
}

impl From<SettingsVisibility> for BTreeMap<SettingsArea, bool> {
    fn from(value: SettingsVisibility) -> Self {
        value.0
    }
}

pub use crate::generation_contract::{OperationPresets, PresetSelection};

pub use crate::generation_contract::{CharacterSettings, PresetDeletion};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryProfile {
    Optimized,
    Balanced,
    Large,
}

impl MemoryProfile {
    pub fn limits(self) -> (u8, u8, u8) {
        match self {
            Self::Optimized => (20, 20, 20),
            Self::Balanced => (35, 50, 50),
            Self::Large => (50, 75, 75),
        }
    }

    pub fn apply(self, values: &mut AppSettings) {
        let (messages, capacity, results) = self.limits();
        values.history_generation.active_messages = messages;
        values.history_generation.limit_without_retrieval = true;
        values.history_generation.max_results = results;
        values.memory.apply_python_capacity(capacity.into());
    }

    pub(super) fn same_limits(before: &AppSettings, after: &AppSettings) -> bool {
        let (a, b) = (&before.history_generation, &after.history_generation);
        a.active_messages == b.active_messages
            && a.limit_without_retrieval == b.limit_without_retrieval
            && a.max_results == b.max_results
            && before.memory.active_capacity == after.memory.active_capacity
            && before.memory.prompt_fact_limit == after.memory.prompt_fact_limit
            && before.memory.prompt_char_limit == after.memory.prompt_char_limit
    }

    pub fn detect(values: &AppSettings) -> Option<Self> {
        let history = values.history_generation;
        [Self::Optimized, Self::Balanced, Self::Large]
            .into_iter()
            .find(|profile| {
                let (messages, capacity, results) = profile.limits();
                history.limit_without_retrieval
                    && history.active_messages == messages
                    && history.max_results == results
                    && values.memory.active_capacity == u16::from(capacity)
                    && values.memory.prompt_fact_limit == u16::from(capacity)
                    && values.memory.prompt_char_limit
                        == MemorySettings::profile_chars(capacity.into())
            })
    }
}

/// Prompt admission and model-proposed writes. Manual edits use MemoryCommand.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MemorySettings {
    pub active_capacity: u16,
    pub auto_forget: bool,
    pub forget_use_retrieval: bool,
    pub prompt_fact_limit: u16,
    pub prompt_char_limit: u32,
    pub model_add_dedup_enabled: bool,
    pub threshold_per_mille: u16,
}

impl Default for MemorySettings {
    fn default() -> Self {
        Self {
            active_capacity: 50,
            auto_forget: false,
            forget_use_retrieval: true,
            prompt_fact_limit: Self::SHORTLIST,
            prompt_char_limit: Self::SHORTLIST_CHARS,
            model_add_dedup_enabled: false,
            threshold_per_mille: 800,
        }
    }
}

impl MemorySettings {
    pub const CAPACITY_RANGE: std::ops::RangeInclusive<u16> =
        1..=crate::memory::MAX_ACTIVE_FACTS as u16;
    pub(crate) fn eviction_policy(self) -> Option<crate::memory::EvictionPolicy> {
        self.auto_forget.then_some(crate::memory::EvictionPolicy {
            limit: self.active_capacity,
            use_retrieval: self.forget_use_retrieval,
        })
    }

    pub const SHORTLIST: u16 = neuromita_knowledge::memory_context::SHORTLIST;
    pub const SHORTLIST_CHARS: u32 = neuromita_knowledge::memory_context::DEFAULT_PROMPT_CHARS;
    pub const MAX_PROMPT_CHARS: u32 = Self::profile_chars(Self::MAX_PROMPT_FACTS);

    // Keep room for the retrieval block, both delimiters and UUID/priority per active fact.
    const fn profile_chars(count: u16) -> u32 {
        Self::SHORTLIST_CHARS + 128 + count as u32 * (crate::memory::MAX_FACT_CHARS as u32 + 64)
    }

    pub(super) fn apply_python_capacity(&mut self, capacity: u16) {
        self.active_capacity = capacity;
        self.prompt_fact_limit = capacity.max(Self::SHORTLIST);
        self.prompt_char_limit = Self::profile_chars(self.prompt_fact_limit);
    }
    pub const MAX_PROMPT_FACTS: u16 = crate::memory::MAX_ACTIVE_FACTS as u16;

    pub fn validate(self) -> Result<(), SettingsError> {
        if !Self::CAPACITY_RANGE.contains(&self.active_capacity) {
            return Err(SettingsError::Validation(
                "invalid active memory capacity".into(),
            ));
        }
        if !(Self::SHORTLIST_CHARS..=Self::MAX_PROMPT_CHARS).contains(&self.prompt_char_limit) {
            return Err(SettingsError::Validation(
                "invalid memory prompt character limit".into(),
            ));
        }
        if !(Self::SHORTLIST..=Self::MAX_PROMPT_FACTS).contains(&self.prompt_fact_limit) {
            return Err(SettingsError::Validation(
                "invalid prompt fact limit".into(),
            ));
        }
        if !(500..=1000).contains(&self.threshold_per_mille) {
            return Err(SettingsError::Validation(
                "model memory dedup threshold must be 500..1000 per mille".into(),
            ));
        }
        Ok(())
    }

    pub fn model_add_policy(self) -> ModelMemoryAddPolicy {
        if self.model_add_dedup_enabled {
            ModelMemoryAddPolicy::Lexical {
                threshold_per_mille: self.threshold_per_mille,
            }
        } else {
            ModelMemoryAddPolicy::Ordinary
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryGenerationMode {
    #[default]
    Off,
    Keyword,
    Fts,
    Vector,
    Fusion,
    KeywordFts,
    VectorFts,
    VectorKeywordFts,
}

impl HistoryGenerationMode {
    pub fn keyword(self) -> bool {
        matches!(
            self,
            Self::Keyword | Self::KeywordFts | Self::Fusion | Self::VectorKeywordFts
        )
    }
    pub fn fts(self) -> bool {
        matches!(
            self,
            Self::Fts | Self::KeywordFts | Self::VectorFts | Self::VectorKeywordFts
        )
    }
    pub fn vector(self) -> bool {
        matches!(
            self,
            Self::Vector | Self::Fusion | Self::VectorFts | Self::VectorKeywordFts
        )
    }
    pub fn from_sources(keyword: bool, fts: bool, vector: bool) -> Self {
        match (keyword, fts, vector) {
            (false, false, false) => Self::Off,
            (true, false, false) => Self::Keyword,
            (false, true, false) => Self::Fts,
            (true, true, false) => Self::KeywordFts,
            (false, false, true) => Self::Vector,
            (true, false, true) => Self::Fusion,
            (false, true, true) => Self::VectorFts,
            (true, true, true) => Self::VectorKeywordFts,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HistoryContinuity {
    pub enabled: bool,
    pub turns: u8,
    pub max_records: u8,
    pub decay_percent: u8,
}

impl Default for HistoryContinuity {
    fn default() -> Self {
        Self {
            enabled: true,
            turns: 4,
            max_records: 4,
            decay_percent: 70,
        }
    }
}

impl HistoryContinuity {
    pub const MAX_TURNS: u8 = 20;
    pub const MAX_RECORDS: u8 = 8;
    pub const MIN_DECAY: u8 = 10;
    pub const MAX_DECAY: u8 = 95;

    fn is_default(&self) -> bool {
        *self == Self::default()
    }

    fn validate(self) -> Result<(), SettingsError> {
        if !(1..=Self::MAX_TURNS).contains(&self.turns)
            || !(1..=Self::MAX_RECORDS).contains(&self.max_records)
            || !(Self::MIN_DECAY..=Self::MAX_DECAY).contains(&self.decay_percent)
        {
            return Err(SettingsError::Validation(
                "history continuity requires 1..=20 turns, 1..=8 references and 10..=95 percent retention".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HistoryGenerationSettings {
    #[serde(skip_serializing_if = "Self::default_enabled")]
    pub search_history: bool,
    #[serde(skip_serializing_if = "Self::default_enabled")]
    pub search_memory: bool,
    #[serde(skip_serializing_if = "Self::default_enabled")]
    pub use_relations: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub inline_graph: bool,
    #[serde(skip_serializing_if = "Self::default_enabled")]
    pub use_rrf: bool,
    #[serde(skip_serializing_if = "Self::default_weights")]
    pub method_weights: crate::retrieval_contract::RankWeights,
    #[serde(skip_serializing_if = "Self::default_enabled")]
    pub use_reranker: bool,
    pub mode: HistoryGenerationMode,
    pub max_results: u8,
    pub max_content_chars: u16,
    /// Recent conversational messages retained verbatim in a bounded window.
    pub active_messages: u8,
    /// Legacy Rust profiles sent full history when retrieval was disabled.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub limit_without_retrieval: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub query_tail: Option<HistoryQueryTail>,
    #[serde(skip_serializing_if = "HistoryContinuity::is_default")]
    pub continuity: HistoryContinuity,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryQueryRole {
    Player,
    #[default]
    Conversation,
    Assistant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HistoryQueryTail {
    pub messages: u8,
    pub role: HistoryQueryRole,
    pub max_chars_per_message: u16,
}

impl HistoryQueryTail {
    pub const MAX_MESSAGES: u8 = 3;
    pub const MAX_CHARS_PER_MESSAGE: u16 = 1200;
}

impl Default for HistoryQueryTail {
    fn default() -> Self {
        Self {
            messages: 2,
            role: HistoryQueryRole::Conversation,
            max_chars_per_message: Self::MAX_CHARS_PER_MESSAGE,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RetrievalProfiles(pub BTreeMap<String, HistoryGenerationSettings>);
impl RetrievalProfiles {
    pub fn with_new_profile(
        &self,
        name: &str,
        settings: HistoryGenerationSettings,
    ) -> Option<Self> {
        if self.0.contains_key(name) {
            return None;
        }
        let mut next = self.clone();
        next.0.insert(name.into(), settings);
        next.validate().ok()?;
        Some(next)
    }

    pub fn validate(&self) -> Result<(), SettingsError> {
        if self.0.len() > 32 {
            return Err(SettingsError::Validation(
                "Too many retrieval profiles".into(),
            ));
        }
        for (name, settings) in &self.0 {
            if name.trim() != name
                || name.is_empty()
                || name.chars().count() > 64
                || name.chars().any(char::is_control)
            {
                return Err(SettingsError::Validation(
                    "Invalid retrieval profile name".into(),
                ));
            }
            settings.validate()?;
        }
        Ok(())
    }
}

impl Default for HistoryGenerationSettings {
    fn default() -> Self {
        Self {
            mode: HistoryGenerationMode::Off,
            search_memory: true,
            search_history: true,
            use_relations: true,
            inline_graph: false,
            use_rrf: true,
            method_weights: Default::default(),
            use_reranker: true,
            max_results: 4,
            max_content_chars: 600,
            active_messages: 8,
            limit_without_retrieval: false,
            query_tail: None,
            continuity: HistoryContinuity::default(),
        }
    }
}

#[test]
fn history_runtime_is_loaded_only_for_model_backed_searches() {
    use HistoryGenerationMode::*;
    for mode in [
        Off,
        Keyword,
        Fts,
        KeywordFts,
        Vector,
        Fusion,
        VectorFts,
        VectorKeywordFts,
    ] {
        for (search_history, search_memory) in
            [(true, true), (false, true), (true, false), (false, false)]
        {
            let settings = HistoryGenerationSettings {
                mode,
                search_history,
                search_memory,
                ..Default::default()
            };
            let expected = match mode {
                Off | KeywordFts => false,
                Keyword | Fts => search_memory,
                Vector | Fusion | VectorFts | VectorKeywordFts => search_history || search_memory,
            };
            assert_eq!(
                settings.requires_model_runtime(),
                expected,
                "{mode:?} memory={search_memory}"
            );
        }
    }
}

impl HistoryGenerationSettings {
    /// Continuity needs a single ranking shared by all enabled sources.
    pub fn supports_continuity(&self, has_embedding: bool) -> bool {
        if self.mode == HistoryGenerationMode::Off || !(self.search_history || self.search_memory) {
            return false;
        }
        let semantic = has_embedding && self.requires_model_runtime();
        self.mode.vector() == semantic
    }

    pub(crate) fn for_generation(mut self) -> Self {
        if self.mode.vector() && !self.search_history && !self.search_memory {
            // Disabling both sources must not expose the archived turns to the model.
            self.mode = HistoryGenerationMode::Off;
            self.limit_without_retrieval = true;
        }
        self
    }

    pub(crate) fn requires_model_runtime(&self) -> bool {
        self.for_generation().mode.vector()
            || (self.search_memory
                && matches!(
                    self.mode,
                    HistoryGenerationMode::Keyword | HistoryGenerationMode::Fts
                ))
    }

    fn default_enabled(enabled: &bool) -> bool {
        *enabled
    }
    fn default_weights(weights: &crate::retrieval_contract::RankWeights) -> bool {
        *weights == Default::default()
    }

    pub const ACTIVE_RANGE: std::ops::RangeInclusive<u8> = 1..=64;
    pub const MAX_RESULTS: u8 = 75;
    pub const RESULT_RANGE: std::ops::RangeInclusive<u8> = 1..=Self::MAX_RESULTS;

    pub(crate) fn valid_limit(limit: usize) -> bool {
        (1..=usize::from(Self::MAX_RESULTS)).contains(&limit)
    }
    pub const CONTENT_RANGE: std::ops::RangeInclusive<u16> = 64..=1200;

    pub fn validate(self) -> Result<(), SettingsError> {
        if !Self::RESULT_RANGE.contains(&self.max_results)
            || !Self::CONTENT_RANGE.contains(&self.max_content_chars)
            || !Self::ACTIVE_RANGE.contains(&self.active_messages)
        {
            return Err(SettingsError::Validation(format!(
                "history generation requires 1..={} results, 64..=1200 characters and 1..=64 active messages",
                Self::MAX_RESULTS
            )));
        }
        if !self.method_weights.valid() {
            return Err(SettingsError::Validation(
                "retrieval method weights must be within 1..=200 percent".into(),
            ));
        }
        self.continuity.validate()?;
        if let Some(tail) = self.query_tail
            && (tail.messages > HistoryQueryTail::MAX_MESSAGES
                || !(1..=HistoryQueryTail::MAX_CHARS_PER_MESSAGE)
                    .contains(&tail.max_chars_per_message))
        {
            return Err(SettingsError::Validation(format!(
                "history query tail requires 0..={} messages and 1..={} characters per message",
                HistoryQueryTail::MAX_MESSAGES,
                HistoryQueryTail::MAX_CHARS_PER_MESSAGE,
            )));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DocumentGenerationSource {
    pub root: PathBuf,
    pub index: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DocumentGenerationSettings {
    pub sources: BTreeMap<crate::identity::CharacterId, DocumentGenerationSource>,
    pub max_results: u8,
    pub max_content_chars: u16,
}

impl Default for DocumentGenerationSettings {
    fn default() -> Self {
        Self {
            sources: BTreeMap::new(),
            max_results: 3,
            max_content_chars: 500,
        }
    }
}

impl DocumentGenerationSettings {
    pub fn validate(&self) -> Result<(), SettingsError> {
        if !(1..=4).contains(&self.max_results) || !(64..=800).contains(&self.max_content_chars) {
            return Err(SettingsError::Validation(
                "document generation requires 1..=4 results and 64..=800 characters per result"
                    .into(),
            ));
        }
        for source in self.sources.values() {
            if !source.root.is_absolute()
                || !source.index.is_absolute()
                || source.index.starts_with(&source.root)
                || source.index == source.root
                || [source.root.as_path(), source.index.as_path()]
                    .iter()
                    .any(|path| {
                        path.components().any(|component| {
                            matches!(component, Component::ParentDir | Component::CurDir)
                        })
                    })
            {
                return Err(SettingsError::Validation(
                    "document generation requires absolute canonical-form source and independent index paths".into(),
                ));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemindersSettings {
    pub enabled: bool,
    pub timezone: TimeZoneId,
    pub policy: LocalTimePolicy,
}

impl RemindersSettings {
    pub fn initial_profile() -> Self {
        // Deterministic declared profile: the initial zone is always UTC and
        // never depends on the host. A local zone is set explicitly through
        // SettingsApi or the `zone` terminal command.
        Self {
            enabled: true,
            timezone: TimeZoneId::utc(),
            policy: LocalTimePolicy::LENIENT,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuideLevel {
    #[default]
    Basic,
    Advanced,
    Full,
}

impl GuideLevel {
    pub fn from_index(index: i32) -> Self {
        match index {
            1 => Self::Advanced,
            2 => Self::Full,
            _ => Self::Basic,
        }
    }

    pub const fn index(self) -> i32 {
        match self {
            Self::Basic => 0,
            Self::Advanced => 1,
            Self::Full => 2,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[derive(Default)]
pub struct OnboardingSettings {
    pub eula_accepted: bool,
    #[serde(default)]
    pub guide_level: GuideLevel,
    #[serde(default = "legacy_guide_completed")]
    pub guide_completed: bool,
    #[serde(default)]
    pub guide_page: u8,
}

const fn legacy_guide_completed() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GameLinkSettings {
    pub enabled: bool,
    pub ignore_requests: bool,
    pub desktop_allowed: bool,
    pub desktop_watch_allowed: bool,
}

impl Default for GameLinkSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            ignore_requests: false,
            desktop_allowed: true,
            desktop_watch_allowed: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DialogueTiming {
    pub current_gap: bool,
    pub history_markers: bool,
    pub minimum_minutes: u32,
}

impl Default for DialogueTiming {
    fn default() -> Self {
        Self {
            current_gap: true,
            history_markers: true,
            minimum_minutes: 60,
        }
    }
}

impl DialogueTiming {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DialogueRetries {
    /// Zero inherits the provider preset. Otherwise includes the first request.
    pub attempts: u8,
    pub fixed_delay: bool,
    pub delay_ms: u32,
    pub max_delay_ms: u32,
}

impl Default for DialogueRetries {
    fn default() -> Self {
        Self {
            attempts: 0,
            fixed_delay: false,
            delay_ms: 200,
            max_delay_ms: 120_000,
        }
    }
}

impl DialogueRetries {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HistoryImageQuality {
    pub enabled: bool,
    pub percentage: bool,
    pub start: u32,
    pub initial: u8,
    pub minimum: u8,
    pub step: u8,
}

impl Default for HistoryImageQuality {
    fn default() -> Self {
        Self {
            enabled: false,
            percentage: false,
            start: 25,
            initial: 75,
            minimum: 30,
            step: 5,
        }
    }
}

impl HistoryImageQuality {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }

    fn valid(self) -> bool {
        self.initial <= 100 && self.minimum <= 100 && (1..=100).contains(&self.step)
    }

    pub(crate) fn at(self, index: usize, length: usize) -> Option<u8> {
        if !self.enabled || index >= length {
            return None;
        }
        let start = if self.percentage {
            length.saturating_mul(self.start.min(100) as usize) / 100
        } else {
            self.start as usize
        };
        let delta = index.checked_sub(start)?.saturating_mul(self.step as usize);
        Some(
            self.initial
                .saturating_sub(delta.min(255) as u8)
                .max(self.minimum),
        )
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageDescriptionDetail {
    Brief,
    #[default]
    Normal,
    Detailed,
}

impl ImageDescriptionDetail {
    fn is_default(&self) -> bool {
        *self == Self::Normal
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DialogueSettings {
    #[serde(skip_serializing_if = "DialogueRetries::is_default")]
    pub retries: DialogueRetries,
    #[serde(skip_serializing_if = "DialogueTiming::is_default")]
    pub timing: DialogueTiming,
    #[serde(skip_serializing_if = "ImageDescriptionDetail::is_default")]
    pub image_description_detail: ImageDescriptionDetail,
    #[serde(skip_serializing_if = "HistoryImageQuality::is_default")]
    pub image_quality: HistoryImageQuality,
    pub image_inline_description: bool,
    pub history_image_keep_recent: u8,
    pub roleplay_mode: super::RoleplayMode,
    pub game_master_enabled: bool,
    pub game_master_repeat: u8,
    pub automatic: bool,
    pub minimum_rounds: u8,
    pub maximum_chain_turns: u8,
    pub maximum_continuations: u8,
}

impl Default for DialogueSettings {
    fn default() -> Self {
        Self {
            retries: DialogueRetries::default(),
            timing: DialogueTiming::default(),
            image_description_detail: ImageDescriptionDetail::default(),
            image_quality: HistoryImageQuality::default(),
            image_inline_description: false,
            history_image_keep_recent: crate::generation_contract::DEFAULT_RECENT_IMAGES,
            roleplay_mode: super::RoleplayMode::Off,
            game_master_enabled: false,
            game_master_repeat: 2,
            automatic: true,
            minimum_rounds: 1,
            maximum_chain_turns: 24,
            maximum_continuations: 3,
        }
    }
}

impl DialogueSettings {
    pub const HISTORY_IMAGE_KEEP_RECENT: std::ops::RangeInclusive<u8> =
        0..=crate::generation_contract::HISTORY_IMAGE_LIMIT;
    pub const GAME_MASTER_REPEAT: std::ops::RangeInclusive<u8> = 1..=100;
    pub const ROUNDS: std::ops::RangeInclusive<u8> = 1..=24;
    pub const CHAIN_TURNS: std::ops::RangeInclusive<u8> = 1..=200;
    pub const CONTINUATIONS: std::ops::RangeInclusive<u8> = 0..=12;

    pub fn validate(&self) -> Result<(), SettingsError> {
        if self.retries.attempts > 5
            || !self.image_quality.valid()
            || !Self::HISTORY_IMAGE_KEEP_RECENT.contains(&self.history_image_keep_recent)
            || !Self::GAME_MASTER_REPEAT.contains(&self.game_master_repeat)
            || !Self::ROUNDS.contains(&self.minimum_rounds)
            || !Self::CHAIN_TURNS.contains(&self.maximum_chain_turns)
            || !Self::CONTINUATIONS.contains(&self.maximum_continuations)
        {
            return Err(SettingsError::Validation("invalid dialogue limits".into()));
        }
        Ok(())
    }
}

fn allow_existing_capability() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MinigameSettings {
    pub enabled: bool,
    pub allow_with_unity: bool,
    pub chess: bool,
    pub sea_battle: bool,
}

impl Default for MinigameSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            allow_with_unity: true,
            chess: true,
            sea_battle: true,
        }
    }
}

impl MinigameSettings {
    pub fn permits_start(self, game: crate::identity::GameId, unity_connected: bool) -> bool {
        self.enabled
            && (!unity_connected || self.allow_with_unity)
            && match game {
                crate::identity::GameId::Chess => self.chess,
                crate::identity::GameId::SeaBattle => self.sea_battle,
            }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BeatSettings {
    pub enabled: bool,
    pub media_root: Option<PathBuf>,
}

impl BeatSettings {
    pub fn validate(&self) -> Result<(), SettingsError> {
        if self.media_root.as_ref().is_some_and(|p| !p.is_absolute())
            || (self.enabled && self.media_root.is_none())
        {
            return Err(SettingsError::Validation(
                "Beat Sync requires an explicit absolute music directory".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalControlSettings {
    pub enabled: bool,
}

impl Default for LocalControlSettings {
    fn default() -> Self {
        Self { enabled: true }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArchiveRetention {
    #[default]
    Manual,
    Day,
    Week,
    Month,
}

impl ArchiveRetention {
    pub const ALL: [Self; 4] = [Self::Manual, Self::Day, Self::Week, Self::Month];

    pub fn duration(self) -> Option<std::time::Duration> {
        let days = match self {
            Self::Manual => return None,
            Self::Day => 1,
            Self::Week => 7,
            Self::Month => 30,
        };
        Some(std::time::Duration::from_secs(days * 86400))
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequestArchiveSettings {
    pub enabled: bool,
    #[serde(default)]
    pub retention: ArchiveRetention,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppSettings {
    #[serde(default)]
    pub request_archive: RequestArchiveSettings,
    #[serde(default)]
    pub local_control: LocalControlSettings,
    #[serde(default)]
    pub beats: BeatSettings,
    #[serde(default)]
    pub minigames: MinigameSettings,
    #[serde(default)]
    pub dialogue: DialogueSettings,
    #[serde(default)]
    pub game_link: GameLinkSettings,
    pub mcp: super::McpSettings,
    #[serde(default)]
    pub onboarding: OnboardingSettings,
    pub voice: VoiceSettings,
    pub capture: CaptureSettings,
    pub interface: InterfaceSettings,
    pub reminders: RemindersSettings,
    pub speech: SpeechSettings,
    #[serde(default)]
    pub native_workers: super::NativeWorkerSettings,
    #[serde(default)]
    pub worker_inference: super::WorkerInferenceSettings,
    #[serde(default)]
    pub native_knowledge: super::NativeKnowledgeSettings,
    #[serde(default)]
    pub tensorrt: super::TensorRtSettings,
    #[serde(default)]
    pub memory: MemorySettings,
    #[serde(default)]
    pub history_generation: HistoryGenerationSettings,
    #[serde(default)]
    pub retrieval_profiles: RetrievalProfiles,
    #[serde(default)]
    pub document_generation: DocumentGenerationSettings,
    #[serde(default)]
    pub tools: ToolSettings,
}

impl AppSettings {
    pub fn initial_profile() -> Self {
        Self {
            beats: BeatSettings::default(),
            game_link: GameLinkSettings::default(),
            minigames: MinigameSettings::default(),
            dialogue: DialogueSettings::default(),
            mcp: super::McpSettings::default(),
            request_archive: RequestArchiveSettings::default(),
            local_control: LocalControlSettings::default(),
            onboarding: OnboardingSettings::default(),
            voice: VoiceSettings {
                volume: Volume::new(80).expect("valid default volume"),
                in_launcher: false,
                in_game: false,
                voice: "default".into(),
            },
            capture: CaptureSettings {
                screen_allowed: true,
                webcam_allowed: true,
                game_images_allowed: true,
                screen_on_send: false,
                retired_enabled: RetiredCaptureFlag,
                retired_auto_attach: RetiredCaptureFlag,
                interval_ms: 1000,
                jpeg_quality: 80,
                screen_size: CaptureSize::default(),
                camera: CameraCaptureSettings::default(),
                game_camera: GameCameraSettings::default(),
            },
            interface: InterfaceSettings {
                language: Language::Russian,
                font_size: 14,
                visibility: SettingsVisibility::all_visible(),
                hide_private: true,
                structured_display: StructuredDisplayMode::Off,
                chat_presentation: ChatPresentationSettings::default(),
            },
            reminders: RemindersSettings::initial_profile(),
            speech: SpeechSettings::default(),
            native_workers: super::NativeWorkerSettings::default(),
            worker_inference: super::WorkerInferenceSettings::default(),
            native_knowledge: super::NativeKnowledgeSettings::default(),
            tensorrt: super::TensorRtSettings::default(),
            memory: MemorySettings::default(),
            history_generation: HistoryGenerationSettings::default(),
            retrieval_profiles: Default::default(),
            document_generation: DocumentGenerationSettings::default(),
            tools: ToolSettings {
                enabled: true,
                ..ToolSettings::default()
            },
        }
    }
    pub fn validate(&self) -> Result<(), SettingsError> {
        self.validate_changes(None)
    }
}

fn validate_voice(voice: &VoiceSettings) -> Result<(), SettingsError> {
    if voice.voice.trim().is_empty() {
        return Err(SettingsError::Validation(
            "voice identifier must not be empty".into(),
        ));
    }
    Ok(())
}

fn validate_interface(interface: &InterfaceSettings) -> Result<(), SettingsError> {
    interface.chat_presentation.validate()?;
    if !(6..=96).contains(&interface.font_size) {
        return Err(SettingsError::Validation(
            "font size must be between 6 and 96".into(),
        ));
    }
    Ok(())
}

mod sealed {
    pub trait Sealed: Sized {
        const DOMAIN: super::super::SettingsDomain;
        fn validate_section(&self) -> Result<(), super::SettingsError>;
        fn owner(sections: &super::SectionOwners) -> &super::SectionOwner<Self>;
        fn commit_to(self, sections: &mut super::SectionOwners, revision: u64);
    }
}
pub trait SettingsSection: sealed::Sealed + Clone + PartialEq + Send + Sync + 'static {
    fn read(settings: &AppSettings) -> Self;
    fn replace(self, settings: &mut AppSettings);
}

/// Each editor serializes drafts only for its own section. The publication
/// lock is taken briefly to read or commit a consistent set of values.
pub struct SectionOwner<T> {
    pub(super) value: T,
    pub(super) revision: u64,
    pub(super) editor: std::sync::Arc<std::sync::Mutex<()>>,
}

impl<T> SectionOwner<T> {
    fn new(value: T, revision: u64) -> Self {
        Self {
            value,
            revision,
            editor: Default::default(),
        }
    }

    fn commit(&mut self, value: T, revision: u64) {
        self.value = value;
        self.revision = revision;
    }
}

macro_rules! sections {
    ($($ty:ty => $field:ident $(: $validate:expr)?),* $(,)?) => {
        pub struct SectionOwners {
            $($field: SectionOwner<$ty>,)*
        }

        $(
            impl sealed::Sealed for $ty {
                const DOMAIN: super::SettingsDomain = super::persistence::section_domain!($field);
                fn validate_section(&self) -> Result<(), SettingsError> {
                    $(($validate)(self)?;)?
                    Ok(())
                }
                fn owner(sections: &SectionOwners) -> &SectionOwner<Self> {
                    &sections.$field
                }
                fn commit_to(self, sections: &mut SectionOwners, revision: u64) {
                    sections.$field.commit(self, revision);
                }
            }
            impl SettingsSection for $ty {
                fn read(settings: &AppSettings) -> Self { settings.$field.clone() }
                fn replace(self, settings: &mut AppSettings) { settings.$field = self; }
            }
        )*
        impl AppSettings {
            pub(super) fn validate_changes(&self, before: Option<&Self>) -> Result<(), SettingsError> {
                $(if before.is_none_or(|old| old.$field != self.$field) {
                    sealed::Sealed::validate_section(&self.$field)?;
                })*
                Ok(())
            }
        }

        impl SectionOwners {
            pub(super) fn new(values: AppSettings, revision: u64) -> Self {
                Self { $($field: SectionOwner::new(values.$field, revision),)* }
            }

            pub(super) fn project(&self) -> AppSettings {
                AppSettings { $($field: self.$field.value.clone(),)* }
            }

            pub(super) fn commit(&mut self, next: &AppSettings, revision: u64) {
                $(if self.$field.value != next.$field {
                    self.$field.commit(next.$field.clone(), revision);
                })*
            }
        }
    };
}

sections! {
    OnboardingSettings => onboarding,
    VoiceSettings => voice: validate_voice,
    SpeechSettings => speech: |v: &SpeechSettings| v.validate(),
    super::NativeWorkerSettings => native_workers: |v: &super::NativeWorkerSettings| v.validate(),
    super::WorkerInferenceSettings => worker_inference: |v: &super::WorkerInferenceSettings| v.validate(),
    super::NativeKnowledgeSettings => native_knowledge: |v: &super::NativeKnowledgeSettings| v.validate(),
    super::TensorRtSettings => tensorrt: |v: &super::TensorRtSettings| v.validate(),
    MemorySettings => memory: |v: &MemorySettings| v.validate(),
    HistoryGenerationSettings => history_generation: |v: &HistoryGenerationSettings| v.validate(),
    RetrievalProfiles => retrieval_profiles: |v: &RetrievalProfiles| v.validate(),
    DocumentGenerationSettings => document_generation: |v: &DocumentGenerationSettings| v.validate(),
    CaptureSettings => capture: |v: &CaptureSettings| v.validate(),
    InterfaceSettings => interface: validate_interface,
    RemindersSettings => reminders,
    ToolSettings => tools: |v: &ToolSettings| v.validate().map_err(|error| SettingsError::Validation(error.to_string())),
    super::McpSettings => mcp: |v: &super::McpSettings| v.validate(),
    RequestArchiveSettings => request_archive,
    LocalControlSettings => local_control,
    GameLinkSettings => game_link,
    MinigameSettings => minigames,
    DialogueSettings => dialogue: |v: &DialogueSettings| v.validate(),
    BeatSettings => beats: |v: &BeatSettings| v.validate(),
}

#[derive(Debug, Clone)]
pub struct SectionSnapshot<T> {
    pub revision: u64,
    pub value: T,
}

#[cfg(test)]
mod structured_display_tests {
    use super::*;

    #[test]
    fn image_history_quality_matches_python_window() {
        let mut policy = HistoryImageQuality::default();
        assert_eq!(policy.at(27, 40), None);
        policy.enabled = true;
        assert_eq!(policy.at(24, 40), None);
        assert_eq!(policy.at(25, 40), Some(75));
        assert_eq!(policy.at(27, 40), Some(65));
        assert_eq!(policy.at(39, 40), Some(30));
        policy.percentage = true;
        assert_eq!(policy.at(1, 11), None);
        assert_eq!(policy.at(2, 11), Some(75));
        policy.minimum = 0;
        assert_eq!(policy.at(39, 40), Some(0));
        assert_eq!(policy.at(40, 40), None);
        policy.step = 0;
        assert!(!policy.valid());
    }

    #[test]
    fn image_history_is_opt_in_and_respects_the_media_budget() {
        let old: DialogueSettings = serde_json::from_str("{}").unwrap();
        assert!(!old.image_inline_description);
        assert_eq!(old.history_image_keep_recent, 1);
        for n in [0, 1, 4, 5] {
            let settings = DialogueSettings {
                history_image_keep_recent: n,
                ..old
            };
            assert_eq!(settings.validate().is_ok(), n <= 4);
        }
    }

    #[test]
    fn capture_profiles_are_validated_and_old_settings_get_source_defaults() {
        let initial = AppSettings::initial_profile();
        let mut serialized = serde_json::to_value(&initial).unwrap();
        let capture = serialized["capture"].as_object_mut().unwrap();
        capture.insert("enabled".into(), serde_json::json!(true));
        capture.insert("auto_attach_screen".into(), serde_json::json!(true));
        capture.remove("screen_on_send");
        let camera = capture
            .get_mut("game_camera")
            .unwrap()
            .as_object_mut()
            .unwrap();
        camera.remove("continuous_opt_in");
        camera.insert("continuous".into(), serde_json::json!(true));
        let compat: AppSettings = serde_json::from_value(serialized.clone()).unwrap();
        let rewritten = serde_json::to_value(&compat).unwrap();
        assert!(rewritten["capture"].get("enabled").is_none());
        assert!(rewritten["capture"].get("auto_attach_screen").is_none());
        assert!(!compat.capture.screen_on_send);
        assert!(!compat.capture.game_camera.continuous);
        assert!(compat.capture.game_camera.on_demand);
        assert!(
            rewritten["capture"]["game_camera"]
                .get("continuous")
                .is_none()
        );
        assert_eq!(
            rewritten["capture"]["game_camera"]["continuous_opt_in"],
            false
        );
        let capture = serialized["capture"].as_object_mut().unwrap();
        capture.remove("screen_size");
        capture.remove("camera");
        capture.remove("game_camera");
        capture.remove("game_images_allowed");
        let mut restored: AppSettings = serde_json::from_value(serialized).unwrap();
        assert_eq!(restored.capture, initial.capture);
        restored.capture.camera.device_id = Some("@device_pnp_second".into());
        restored.capture.camera.interval_ms = 5500;
        restored.capture.camera.size = CaptureSize {
            width: 320,
            height: 240,
        };
        restored.capture.screen_on_send = true;
        restored.capture.game_camera.enabled = true;
        restored.capture.game_camera.continuous = true;
        restored.capture.game_camera.frames_to_send = 2;
        restored.capture.validate().unwrap();
        for invalid in [0, GameCameraSettings::MAX_FRAMES + 1] {
            let mut value = restored.capture.clone();
            value.game_camera.frames_to_send = invalid;
            assert!(value.validate().is_err());
        }
        assert_eq!(
            serde_json::from_value::<AppSettings>(serde_json::to_value(&restored).unwrap())
                .unwrap(),
            restored
        );
        for invalid in [0, 1, 4097] {
            let mut value = restored.capture.clone();
            value.camera.size.width = invalid;
            assert!(value.validate().is_err());
        }
        let mut value = restored.capture.clone();
        value.camera.device_id = Some("bad\nvalue".into());
        assert!(value.validate().is_err());
        let mut value = restored.capture.clone();
        value.interval_ms = 60_001;
        assert!(value.validate().is_err());
    }

    #[test]
    fn historical_onboarding_without_guide_level_defaults_to_basic() {
        let mut value = serde_json::to_value(AppSettings::initial_profile()).unwrap();
        value["onboarding"]
            .as_object_mut()
            .unwrap()
            .remove("guide_level");
        let decoded: AppSettings = serde_json::from_value(value).unwrap();
        assert_eq!(decoded.onboarding.guide_level, GuideLevel::Basic);
        for level in [GuideLevel::Basic, GuideLevel::Advanced, GuideLevel::Full] {
            let mut saved = decoded.clone();
            saved.onboarding.guide_level = level;
            let serialized = serde_json::to_value(&saved).unwrap();
            let restored: AppSettings = serde_json::from_value(serialized).unwrap();
            assert_eq!(restored.onboarding.guide_level, level);
        }
    }

    #[test]
    fn guide_progress_is_backward_compatible_but_fresh_profiles_start_unfinished() {
        let fresh = AppSettings::initial_profile();
        assert!(!fresh.onboarding.guide_completed);
        assert_eq!(fresh.onboarding.guide_page, 0);
        let mut legacy = serde_json::to_value(&fresh).unwrap();
        legacy["onboarding"]["eula_accepted"] = serde_json::json!(true);
        legacy["onboarding"]
            .as_object_mut()
            .unwrap()
            .remove("guide_completed");
        legacy["onboarding"]
            .as_object_mut()
            .unwrap()
            .remove("guide_page");
        let legacy: AppSettings = serde_json::from_value(legacy).unwrap();
        assert!(legacy.onboarding.eula_accepted);
        assert!(legacy.onboarding.guide_completed);
        let mut new = fresh;
        new.onboarding.guide_completed = true;
        new.onboarding.guide_page = 12;
        let roundtrip: AppSettings =
            serde_json::from_value(serde_json::to_value(&new).unwrap()).unwrap();
        assert_eq!(new, roundtrip);
    }

    #[test]
    fn invalid_persisted_guide_level_is_rejected() {
        let mut value = serde_json::to_value(AppSettings::initial_profile()).unwrap();
        value["onboarding"]["guide_level"] = serde_json::json!("unknown");
        assert!(serde_json::from_value::<AppSettings>(value).is_err());
    }

    #[test]
    fn chat_presentation_defaults_and_validation() {
        let mut value = serde_json::to_value(AppSettings::initial_profile()).unwrap();
        value["interface"]
            .as_object_mut()
            .unwrap()
            .remove("chat_presentation");
        let mut decoded: AppSettings = serde_json::from_value(value).unwrap();
        assert_eq!(
            decoded.interface.chat_presentation,
            ChatPresentationSettings::default()
        );
        decoded.interface.chat_presentation = ChatPresentationSettings {
            max_bubble_width: 0,
            show_timestamps: false,
            show_system_messages: false,
            structured_expanded_by_default: true,
            ..Default::default()
        };
        decoded.validate().unwrap();
        assert_eq!(
            serde_json::from_value::<AppSettings>(serde_json::to_value(&decoded).unwrap()).unwrap(),
            decoded
        );
        decoded.interface.chat_presentation.max_bubble_width = 8193;
        assert!(decoded.validate().is_err());
    }

    #[test]
    fn historical_settings_without_structured_display_default_to_off() {
        let mut value = serde_json::to_value(AppSettings::initial_profile()).unwrap();
        value["interface"]
            .as_object_mut()
            .unwrap()
            .remove("structured_display");
        let decoded: AppSettings = serde_json::from_value(value).unwrap();
        assert_eq!(
            decoded.interface.structured_display,
            StructuredDisplayMode::Off
        );
        for mode in [StructuredDisplayMode::Brief, StructuredDisplayMode::Json] {
            let mut updated = decoded.clone();
            updated.interface.structured_display = mode;
            let again: AppSettings =
                serde_json::from_value(serde_json::to_value(updated).unwrap()).unwrap();
            assert_eq!(again.interface.structured_display, mode);
        }
    }
}
